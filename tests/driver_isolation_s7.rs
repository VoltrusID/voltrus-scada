//! S7 in the driver process (`src/driver_host.rs`), against the repository's S7
//! simulator (`s7-sim`): reading and writing tags only. A test binary of its own,
//! so the process-wide driver registry is not shared with the other tests.
#![cfg(all(unix, feature = "s7"))]

use std::time::{Duration, Instant};

use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, WriteOp, host_for};
use voltrus::poller_manager::PollerManager;
use voltrus::storage::Storage;

async fn wait_for(what: &str, within: Duration, mut f: impl AsyncFnMut() -> bool) -> Duration {
    let t = Instant::now();
    while t.elapsed() < within {
        if f().await {
            return t.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_tags_are_read_and_written_through_the_driver_process() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut sim = std::process::Command::new(env!("CARGO_BIN_EXE_s7-sim"))
        .args(["--port", &port.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let cache = DeviceCache::new();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["s7".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    // DB1.DBD100: a REAL the simulator leaves alone.
    let tag = serde_json::json!({"area": "d_b", "db_number": 1, "offset": 100, "bit_offset": 0,
                                 "data_type": "real", "length": 1, "name": "sp"});
    let config: voltrus::s7::S7DeviceConfig = serde_json::from_value(serde_json::json!({
        "id": "s7w", "url": format!("127.0.0.1:{port}"), "rack": 0, "slot": 1,
        "interval_ms": 100, "tags": [tag]
    }))
    .unwrap();
    pm.start_s7(config.clone()).await;
    wait_for(
        "the S7 device online",
        Duration::from_secs(20),
        async || {
            cache.is_device_online("s7w").await
                && cache.get_device_metric("s7w", "sp").await.is_some()
        },
    )
    .await;
    let direct = voltrus::s7::write_tag(
        &config.url,
        0,
        1,
        &serde_json::from_value(tag.clone()).unwrap(),
        1.5,
    )
    .await;
    assert!(direct.success, "in-process S7 write: {:?}", direct.error);
    let host = host_for("s7").expect("s7 is isolated");
    let mut took = Vec::new();
    for v in [42.5_f64, 17.25, 99.0] {
        let t = Instant::now();
        let r = host
            .write(WriteOp::S7 {
                url: config.url.clone(),
                rack: 0,
                slot: 1,
                tag: serde_json::from_value(tag.clone()).unwrap(),
                value: v,
            })
            .await;
        took.push(t.elapsed());
        assert!(r.success, "S7 write failed: {:?}", r.error);
        wait_for(
            "the written value read back",
            Duration::from_secs(5),
            async || cache.get_device_metric("s7w", "sp").await == Some(v),
        )
        .await;
    }
    println!(
        "MEASURED S7 writes through the driver process, read back by its poller: {:?} ms",
        took.iter().map(|d| d.as_millis()).collect::<Vec<_>>()
    );
    pm.stop("s7w").await;
    sim.kill().ok();
    sim.wait().ok();
}
