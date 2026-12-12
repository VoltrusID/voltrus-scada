//! S7 linear scaling end to end against the repository's S7 simulator
//! (`s7-sim`): a raw INT is read as an engineering value, an engineering value
//! is written back as the raw INT, in the server process and through the
//! driver process (`src/driver_host.rs`). A test binary of its own, so the
//! process-wide driver registry is not shared with the other tests.
#![cfg(all(unix, feature = "s7"))]

use std::time::{Duration, Instant};

use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, WriteOp, host_for};
use voltrus::poller_manager::PollerManager;
use voltrus::s7::{S7Scaling, S7Tag};
use voltrus::storage::Storage;

async fn wait_for(what: &str, within: Duration, mut f: impl AsyncFnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < within {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scaled_s7_tags_read_and_write_engineering_values() {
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
    let url = format!("127.0.0.1:{port}");
    let scaling = S7Scaling {
        raw_min: 0.0,
        raw_max: 27648.0,
        eng_min: 0.0,
        eng_max: 10.0,
        clamp: true,
    };
    // DB1.DBW200 (an INT the simulator leaves alone), scaled; the same word unscaled.
    let mut level = S7Tag::resolve("DB1.DBW200", "int").unwrap();
    level.name = Some("level".into());
    level.scaling = Some(scaling);
    let mut raw = S7Tag::resolve("DB1.DBW200", "int").unwrap();
    raw.name = Some("raw".into());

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

    // In the server process: 2.5 (engineering) goes out as raw 6912.
    let direct = voltrus::s7::write_tag(&url, 0, 1, &level, 2.5).await;
    assert!(direct.success, "in-process write: {:?}", direct.error);
    // Outside the clamped range: refused, nothing sent.
    let refused = voltrus::s7::write_tag(&url, 0, 1, &level, 12.0).await;
    assert!(!refused.success);

    let config = voltrus::s7::S7DeviceConfig {
        id: "s7s".into(),
        url: url.clone(),
        rack: 0,
        slot: 1,
        interval_ms: 100,
        tags: vec![level.clone(), raw],
    };
    pm.start_s7(config).await;
    wait_for("the scaled value", Duration::from_secs(20), async || {
        cache.get_device_metric("s7s", "level").await == Some(2.5)
            && cache.get_device_metric("s7s", "raw").await == Some(6912.0)
    })
    .await;

    // Through the driver process: the scaling travels with the tag.
    let host = host_for("s7").expect("s7 is isolated");
    let r = host
        .write(WriteOp::S7 {
            url: url.clone(),
            rack: 0,
            slot: 1,
            tag: level.clone(),
            value: 7.5,
        })
        .await;
    assert!(r.success, "isolated write: {:?}", r.error);
    wait_for(
        "the written value read back",
        Duration::from_secs(5),
        async || {
            cache.get_device_metric("s7s", "level").await == Some(7.5)
                && cache.get_device_metric("s7s", "raw").await == Some(20736.0)
        },
    )
    .await;

    pm.stop("s7s").await;
    sim.kill().ok();
    sim.wait().ok();
}
