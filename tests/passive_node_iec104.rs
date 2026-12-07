//! A passive node of a redundant pair holds a stopped IEC 104 connection (with standby polling):
//! no STARTDT, no data, commands refused. Promotion starts data transfer; demotion stops it with
//! STOPDT. A test binary of its own, because the node role is process-wide.

#![cfg(feature = "iec104")]

use std::time::Duration;

use mt_iec104::{ControlPoint, Dpi, Outstation, OutstationConfig, Point, PointValue, TypeId};
use voltrus::cache::DeviceCache;
use voltrus::models::Iec104Station;

async fn eventually(what: &str, mut want: impl FnMut() -> bool) {
    for _ in 0..250 {
        if want() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not happen within 5 s");
}

#[tokio::test]
async fn only_the_active_node_starts_data_transfer_and_commands() {
    let (sim, _events) = Outstation::start(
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
    let station: Iec104Station = serde_json::from_str(&format!(
        r#"{{"name":"S","endpoints":["127.0.0.1:{}"],"gi_interval_secs":0,"points":[{{"name":"cb","ca":1,"ioa":1001}}]}}"#,
        sim.local_addr().port()
    ))
    .unwrap();

    // Passive with standby polling: connected, never started.
    voltrus::node_role::set(false, true);
    let cache = DeviceCache::new();
    let id = "iec104_passive".to_string();
    let task = tokio::spawn(voltrus::iec104::poll_iec104_device(
        id.clone(),
        station,
        cache.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        sim.started_connections(),
        0,
        "the passive node sends no STARTDT"
    );
    assert_eq!(
        cache.get_device_metric(&id, "cb").await,
        None,
        "and receives no data"
    );
    let refused =
        voltrus::iec104::commands::execute(&id, r#"{"ca":1,"ioa":2001,"type":"double"}"#, 2.0)
            .await;
    assert_eq!(
        refused.error.as_deref(),
        Some(voltrus::node_role::NOT_ACTIVE_MESSAGE)
    );

    // Promotion: STARTDT on the existing connection, then GI.
    voltrus::node_role::set(true, false);
    eventually("started", || sim.started_connections() == 1).await;
    for _ in 0..250 {
        if cache.get_device_metric(&id, "cb").await == Some(1.0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        cache.get_device_metric(&id, "cb").await,
        Some(1.0),
        "GI after promotion"
    );

    // Demotion (with standby polling): STOPDT, the connection stays.
    voltrus::node_role::set(false, true);
    eventually("stopped", || sim.started_connections() == 0).await;
    task.abort();
}
