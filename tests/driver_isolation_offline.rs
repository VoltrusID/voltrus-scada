//! Driver isolation (`src/driver_host.rs`): a device that does not answer its
//! driver process is offline in the server too, while the process runs on.
#![cfg(feature = "modbus")]

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, restarts_of};
use voltrus::models::DeviceStatus;
use voltrus::poller_manager::PollerManager;
use voltrus::quality::Quality;
use voltrus::storage::Storage;

/// A Modbus TCP server that reads `value` from every register, until aborted
/// (its connections close with it).
async fn device(port: u16, value: u16) -> tokio::task::JoinHandle<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((mut s, _)) = listener.accept().await {
            connections.spawn(async move {
                let mut req = [0u8; 12];
                while s.read_exact(&mut req).await.is_ok() {
                    let qty = u16::from_be_bytes([req[10], req[11]]);
                    let mut out = req[..4].to_vec();
                    out.extend_from_slice(&(qty * 2 + 3).to_be_bytes());
                    out.extend_from_slice(&[req[6], req[7], (qty * 2) as u8]);
                    for _ in 0..qty {
                        out.extend_from_slice(&value.to_be_bytes());
                    }
                    if s.write_all(&out).await.is_err() {
                        return;
                    }
                }
            });
        }
    })
}

async fn wait_for(what: &str, mut f: impl AsyncFnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_does_not_answer_its_driver_process_is_offline_in_the_server() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let cache = DeviceCache::new();
    let mut values = cache.subscribe();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["modbus".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::models::DeviceConfig = serde_yaml_neo::from_str(&format!(
        "id: plc\nip: 127.0.0.1\nport: {port}\nunit_id: 1\ninterval_ms: 50\nregisters:\n  - name: v\n    address: 0\n    type: uint16\n"
    ))
    .unwrap();
    let status = async || cache.get_statuses().await.get("plc").cloned();
    let reads = async |want: f64| {
        cache.is_device_online("plc").await
            && cache.get_device_metric("plc", "v").await == Some(want)
    };

    // Off from the start: offline, not unknown.
    pm.start(config).await;
    wait_for("the device that is off to be offline", async || {
        status().await.as_deref() == Some("offline")
    })
    .await;

    let on = device(port, 42).await;
    wait_for("the first value", async || reads(42.0).await).await;

    // Switched off while running: offline, the last value kept as bad.
    on.abort();
    let _ = on.await;
    wait_for("the device to go offline", async || {
        !cache.is_device_online("plc").await
    })
    .await;
    let last = cache.get_reading("plc", "v").await.unwrap();
    assert_eq!((last.value, last.quality), (42.0, Quality::BadCommFailure));

    let _on = device(port, 43).await;
    wait_for("the device to come back", async || reads(43.0).await).await;
    assert_eq!(restarts_of("modbus"), 0, "the driver process ran on");

    // Flows run on new values, not on a lost link.
    while let Ok(snap) = values.try_recv() {
        assert_eq!(snap.status, DeviceStatus::Online);
    }
}
