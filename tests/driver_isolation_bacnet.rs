//! BACnet/IP in a driver process (`src/driver_host.rs`) against the
//! repository's BACnet simulator (`bacnet-sim`): reading and writing a present
//! value through the driver process, and a `kill -9` of the driver. A test
//! binary of its own: the driver registry is process-wide.
#![cfg(all(unix, feature = "bacnet"))]

use std::time::{Duration, Instant};

use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, WriteOp, host_for, processes};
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
async fn bacnet_runs_in_the_driver_process_and_survives_its_crash() {
    let port = {
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.local_addr().unwrap().port()
    };
    let mut sim = std::process::Command::new(env!("CARGO_BIN_EXE_bacnet-sim"))
        .args(["--port", &port.to_string(), "--device", "100"])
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
        protocols: vec!["bacnet".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::models::BacnetDeviceConfig = serde_json::from_value(serde_json::json!({
        "id": "bacnet_1", "ip": "127.0.0.1", "port": port, "device_instance": 100,
        "interval_ms": 200, "cov_enabled": false, "cov_lifetime": 0,
        "objects": [{"object_type": "analogOutput", "object_instance": 1,
                     "property": "presentValue", "name": "sp", "cov_increment": 0.0}]
    }))
    .unwrap();
    pm.start_bacnet(config).await;
    let first = wait_for("a BACnet value", Duration::from_secs(20), async || {
        cache.is_device_online("bacnet_1").await
            && cache.get_device_metric("bacnet_1", "sp").await.is_some()
    })
    .await;
    println!(
        "MEASURED first BACnet value through the driver process after {} ms",
        first.as_millis()
    );

    let host = host_for("bacnet").expect("bacnet is isolated");
    let t = Instant::now();
    let r = host
        .write(WriteOp::Bacnet {
            ip: "127.0.0.1".into(),
            port,
            object_type: "analogOutput".into(),
            object_instance: 1,
            property: "presentValue".into(),
            value: 23.5,
            priority: 8,
        })
        .await;
    assert!(r.success, "BACnet write: {:?}", r.error);
    wait_for(
        "the written value read back",
        Duration::from_secs(5),
        async || cache.get_device_metric("bacnet_1", "sp").await == Some(23.5),
    )
    .await;
    println!(
        "MEASURED BACnet write through the driver process, read back after {} ms",
        t.elapsed().as_millis()
    );

    let pid = processes()
        .into_iter()
        .find(|(p, _)| *p == "bacnet")
        .map(|(_, pid)| pid)
        .unwrap();
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_for("the device offline", Duration::from_secs(5), async || {
        !cache.is_device_online("bacnet_1").await
    })
    .await;
    let back = wait_for("polling again", Duration::from_secs(20), async || {
        cache.is_device_online("bacnet_1").await
    })
    .await;
    println!(
        "MEASURED kill -9 of the BACnet driver: values again {} ms after the device went offline",
        back.as_millis()
    );
    pm.stop("bacnet_1").await;
    sim.kill().ok();
    sim.wait().ok();
}
