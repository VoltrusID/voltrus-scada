//! What the driver process costs a BACnet value on its way to the server's
//! cache: a present value changed on `bacnet-sim` (by a WriteProperty from the
//! test), timed until the cache shows it, polling every 50 ms, with the driver
//! in the server process and in a driver process. A test binary of its own.
#![cfg(all(unix, feature = "bacnet"))]

use std::time::{Duration, Instant};

use voltrus::cache::DeviceCache;
use voltrus::driver_host::DriverIsolationConfig;
use voltrus::poller_manager::PollerManager;
use voltrus::storage::Storage;

fn sim() -> (std::process::Child, u16) {
    let port = {
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.local_addr().unwrap().port()
    };
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_bacnet-sim"))
        .args(["--port", &port.to_string(), "--device", "100"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    (child, port)
}

fn config(port: u16) -> voltrus::models::BacnetDeviceConfig {
    serde_json::from_value(serde_json::json!({
        "id": "bacnet_l", "ip": "127.0.0.1", "port": port, "device_instance": 100,
        "interval_ms": 50, "cov_enabled": false, "cov_lifetime": 0,
        "objects": [{"object_type": "analogOutput", "object_instance": 1,
                     "property": "presentValue", "name": "sp", "cov_increment": 0.0}]
    }))
    .unwrap()
}

async fn median(cache: &DeviceCache, port: u16, n: usize) -> Duration {
    let mut t = Vec::new();
    for i in 1..=n {
        let v = 10.0 + i as f64;
        let start = Instant::now();
        let r = voltrus::bacnet::write_property(
            "127.0.0.1",
            port,
            "analogOutput",
            1,
            "presentValue",
            v,
            8,
        )
        .await;
        assert!(r.success, "{:?}", r.error);
        loop {
            if cache.get_device_metric("bacnet_l", "sp").await == Some(v) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        t.push(start.elapsed());
    }
    t.sort();
    t[n / 2]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bacnet_change_to_cache_in_process_and_in_a_driver_process() {
    let net = || voltrus::network::NetworkManager::new(Vec::new());
    // In the server process.
    let (mut sim_a, port_a) = sim();
    let cache_a = DeviceCache::new();
    let pm_a = PollerManager::new(cache_a.clone(), Storage::new_in_memory().unwrap(), net());
    pm_a.start_bacnet(config(port_a)).await;
    for _ in 0..1000 {
        if cache_a.get_device_metric("bacnet_l", "sp").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let inproc = median(&cache_a, port_a, 40).await;
    pm_a.stop("bacnet_l").await;
    sim_a.kill().ok();
    sim_a.wait().ok();

    // In a driver process.
    let (mut sim_b, port_b) = sim();
    let cache_b = DeviceCache::new();
    let pm_b = PollerManager::new(cache_b.clone(), Storage::new_in_memory().unwrap(), net())
        .with_driver_isolation(&DriverIsolationConfig {
            protocols: vec!["bacnet".into()],
            executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
        });
    pm_b.start_bacnet(config(port_b)).await;
    for _ in 0..1000 {
        if cache_b.get_device_metric("bacnet_l", "sp").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let isolated = median(&cache_b, port_b, 40).await;
    pm_b.stop("bacnet_l").await;
    sim_b.kill().ok();
    sim_b.wait().ok();
    println!(
        "MEASURED BACnet change -> server cache (50 ms poll), median of 40: in the server process {} us, through a driver process {} us",
        inproc.as_micros(),
        isolated.as_micros()
    );
}
