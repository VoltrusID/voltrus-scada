//! IEC 104 and DNP3 in driver processes (`src/driver_host.rs`), against
//! in-process simulators: values, sequence-of-events records forwarded to the
//! server, commands on the driver's own session, the redundant-pair role passed
//! to the driver (IEC 104 STARTDT/STOPDT), and a `kill -9` of the driver.
//! A test binary of its own: the driver registry and the node role are process-wide.
#![cfg(all(unix, feature = "iec104", feature = "dnp3"))]

use std::time::{Duration, Instant};

use mt_iec104::{ControlPoint, Dpi, Outstation, OutstationConfig, Point, PointValue, TypeId};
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

fn kill9(protocol: &str) -> u32 {
    let pid = processes()
        .into_iter()
        .find(|(p, _)| *p == protocol)
        .map(|(_, pid)| pid)
        .expect("a driver process");
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    pid
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn iec104_and_dnp3_run_in_driver_processes() {
    // Events the drivers record reach the server's event sink.
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(10_000);
    voltrus::events::forward_to(ev_tx);

    let cache = DeviceCache::new();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["iec104".into(), "dnp3".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });

    // ── IEC 104 ──
    let (sim, _sim_events) = Outstation::start(
        OutstationConfig {
            bind_addr: "127.0.0.1".into(),
            port: 0,
            points: vec![Point {
                ca: 1,
                ioa: 1001,
                name: String::new(),
                value: PointValue::Double(Dpi::Off),
                quality: 0,
                time_tagged: true,
                deadband: 0.0,
                group: 0,
                cyclic: false,
            }],
            controls: vec![ControlPoint {
                ca: 1,
                ioa: 2001,
                name: "cb".into(),
                type_id: TypeId::C_DC_NA_1,
                select_required: true,
                feedback_ioa: Some(1001),
                refuse: false,
                operate_ms: 50,
            }],
            ..OutstationConfig::default()
        },
        None,
    )
    .await
    .unwrap();
    let device: voltrus::models::Iec104Device = serde_json::from_str(&format!(
        r#"{{"id":7,"name":"S","endpoints":["127.0.0.1:{}"],"gi_interval_secs":0,"points":[{{"name":"cb","ca":1,"ioa":1001}}],"created_at":0,"updated_at":0}}"#,
        sim.local_addr().port()
    ))
    .unwrap();
    pm.start_iec104(&device).await;
    let id = device.cache_id();
    let first = wait_for("the IEC 104 value", Duration::from_secs(15), async || {
        cache.get_device_metric(&id, "cb").await == Some(1.0)
    })
    .await;
    println!(
        "MEASURED IEC 104 value through the driver process after {} ms",
        first.as_millis()
    );

    // A double command on the station's connection in the driver process.
    let iec = host_for("iec104").expect("iec104 is isolated");
    let t = Instant::now();
    let r = iec
        .write(WriteOp::Iec104 {
            cache_id: id.clone(),
            source_config: r#"{"ca":1,"ioa":2001,"type":"double"}"#.into(),
            value: 2.0,
        })
        .await;
    assert!(r.success, "IEC 104 command: {:?}", r.error);
    wait_for(
        "the feedback after the command",
        Duration::from_secs(5),
        async || cache.get_device_metric(&id, "cb").await == Some(2.0),
    )
    .await;
    println!(
        "MEASURED IEC 104 command through the driver process, feedback seen after {} ms",
        t.elapsed().as_millis()
    );
    // The spontaneous change came with a time tag: an event record reached the server.
    let got_event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ev_rx.recv().await {
                Some(e) if e.device_id == id => return true,
                Some(_) => continue,
                None => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(got_event, "IEC 104 events are forwarded to the server");

    // The redundant-pair role reaches the driver: passive stops data transfer.
    voltrus::node_role::set(false, true);
    wait_for(
        "STOPDT on a passive node",
        Duration::from_secs(5),
        async || sim.started_connections() == 0,
    )
    .await;
    let refused = iec
        .write(WriteOp::Iec104 {
            cache_id: id.clone(),
            source_config: r#"{"ca":1,"ioa":2001,"type":"double"}"#.into(),
            value: 1.0,
        })
        .await;
    assert!(!refused.success, "no command from a passive node");
    voltrus::node_role::set(true, false);
    wait_for("STARTDT again", Duration::from_secs(5), async || {
        sim.started_connections() == 1
    })
    .await;

    // kill -9 of the IEC 104 driver: the station comes back.
    kill9("iec104");
    wait_for("the station offline", Duration::from_secs(5), async || {
        !cache.is_device_online(&id).await
    })
    .await;
    let back = wait_for("the station back", Duration::from_secs(20), async || {
        cache.is_device_online(&id).await && cache.get_device_metric(&id, "cb").await.is_some()
    })
    .await;
    println!(
        "MEASURED kill -9 of the IEC 104 driver: values again {} ms after the station went offline",
        back.as_millis()
    );

    // ── DNP3 ──
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let outstation = voltrus::dnp3::outstation::serve(
        listener,
        voltrus::dnp3::outstation::OutstationConfig::default(),
    )
    .await;
    let config: voltrus::models::Dnp3DeviceConfig = serde_json::from_value(serde_json::json!({
        "id": "dnp3_9", "ip": "127.0.0.1", "port": port, "master_address": 1,
        "outstation_address": 10, "event_scan_interval_ms": 200, "enable_unsolicited": false,
        "integrity_poll_interval_secs": 0,
        "points": [{"group_num": 30, "variation": 1, "point_index": 2, "name": "ai2", "scale": 1.0}]
    }))
    .unwrap();
    pm.start_dnp3(config).await;
    let first = wait_for("the DNP3 value", Duration::from_secs(15), async || {
        cache.get_device_metric("dnp3_9", "ai2").await == Some(200.0)
    })
    .await;
    println!(
        "MEASURED DNP3 value through the driver process after {} ms",
        first.as_millis()
    );

    let dnp3 = host_for("dnp3").expect("dnp3 is isolated");
    // An integrity poll on the driver's session.
    let r = dnp3
        .write(WriteOp::Dnp3Integrity {
            device_key: "dnp3_9".into(),
        })
        .await;
    assert!(r.success, "integrity poll: {:?}", r.error);
    // A CROB (select before operate) on the driver's session.
    let r = dnp3
        .write(WriteOp::Dnp3 {
            device_key: "dnp3_9".into(),
            source_config: r#"{"point_index":1,"group":12}"#.into(),
            value: 1.0,
            endpoint: None,
        })
        .await;
    assert!(r.success, "DNP3 CROB: {:?}", r.error);
    assert!(
        outstation.read(|db| db.binary_outputs[1]),
        "the outstation latched the output"
    );
    // A new analog value arrives through the event scan.
    outstation.update(|db| db.set_analog_input(2, 321));
    wait_for("the DNP3 change", Duration::from_secs(10), async || {
        cache.get_device_metric("dnp3_9", "ai2").await == Some(321.0)
    })
    .await;

    kill9("dnp3");
    wait_for(
        "the DNP3 device offline",
        Duration::from_secs(5),
        async || !cache.is_device_online("dnp3_9").await,
    )
    .await;
    let back = wait_for(
        "the DNP3 device back",
        Duration::from_secs(20),
        async || {
            cache.is_device_online("dnp3_9").await
                && cache.get_device_metric("dnp3_9", "ai2").await == Some(321.0)
        },
    )
    .await;
    println!(
        "MEASURED kill -9 of the DNP3 driver: values again {} ms after the device went offline",
        back.as_millis()
    );

    pm.stop("dnp3_9").await;
    pm.stop(&id).await;
}
