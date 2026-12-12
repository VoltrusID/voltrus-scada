//! What the driver process costs an IEC 104 value on its way to the server's
//! cache: a spontaneous change of a float on an in-process outstation, timed
//! until the cache shows it, with the driver in the server process and in a
//! driver process. Prints the medians; a test binary of its own.
#![cfg(all(unix, feature = "iec104"))]

use std::time::{Duration, Instant};

use mt_iec104::{Outstation, OutstationConfig, Point, PointValue};
use voltrus::cache::DeviceCache;
use voltrus::driver_host::DriverIsolationConfig;
use voltrus::poller_manager::PollerManager;
use voltrus::storage::Storage;

async fn outstation() -> mt_iec104::OutstationHandle {
    let (sim, _ev) = Outstation::start(
        OutstationConfig {
            bind_addr: "127.0.0.1".into(),
            port: 0,
            points: vec![Point {
                ca: 1,
                ioa: 3001,
                name: String::new(),
                value: PointValue::Float(0.0),
                quality: 0,
                time_tagged: true,
                deadband: 0.0,
                group: 0,
                cyclic: false,
            }],
            ..OutstationConfig::default()
        },
        None,
    )
    .await
    .unwrap();
    sim
}

fn station(port: u16) -> voltrus::models::Iec104Device {
    serde_json::from_str(&format!(
        r#"{{"id":5,"name":"L","endpoints":["127.0.0.1:{port}"],"gi_interval_secs":0,"points":[{{"name":"f","ca":1,"ioa":3001}}],"created_at":0,"updated_at":0}}"#
    ))
    .unwrap()
}

/// Median time from a change on the outstation to the cache, over `n` changes.
async fn median(
    sim: &mt_iec104::OutstationHandle,
    cache: &DeviceCache,
    id: &str,
    n: usize,
) -> Duration {
    let mut t = Vec::with_capacity(n);
    for i in 1..=n {
        let v = i as f64 * 1.5;
        let start = Instant::now();
        assert!(sim.set_value(1, 3001, v));
        loop {
            if cache.get_device_metric(id, "f").await == Some(v) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "change {i} never arrived"
            );
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        t.push(start.elapsed());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    t.sort();
    t[n / 2]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn iec104_change_to_cache_in_process_and_in_a_driver_process() {
    // In the server process.
    let sim_a = outstation().await;
    let cache_a = DeviceCache::new();
    let dev_a = station(sim_a.local_addr().port());
    let task = tokio::spawn(voltrus::iec104::poll_iec104_device(
        dev_a.cache_id(),
        dev_a.station.clone(),
        cache_a.clone(),
    ));
    let id = dev_a.cache_id();
    for _ in 0..500 {
        if cache_a.get_device_metric(&id, "f").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let inproc = median(&sim_a, &cache_a, &id, 50).await;
    task.abort();

    // In a driver process.
    let sim_b = outstation().await;
    let cache_b = DeviceCache::new();
    let pm = PollerManager::new(
        cache_b.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["iec104".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let dev_b = station(sim_b.local_addr().port());
    pm.start_iec104(&dev_b).await;
    for _ in 0..1000 {
        if cache_b.get_device_metric(&id, "f").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let isolated = median(&sim_b, &cache_b, &id, 50).await;
    pm.stop(&id).await;
    println!(
        "MEASURED IEC 104 change -> server cache, median of 50: in the server process {} us, through a driver process {} us",
        inproc.as_micros(),
        isolated.as_micros()
    );
}
