//! The driver against the mt-iec104 controlled station simulator over localhost TCP.

use std::time::Duration;

use mt_iec104::{ControlPoint, Dpi, Outstation, OutstationConfig, Point, PointValue, TypeId};

use crate::cache::DeviceCache;
use crate::models::Iec104Station;
use crate::quality::{Quality, detail};

fn point(ioa: u32, value: PointValue) -> Point {
    Point {
        ca: 1,
        ioa,
        name: String::new(),
        value,
        quality: 0,
        time_tagged: true,
        deadband: 0.0,
        group: 0,
        cyclic: false,
    }
}

async fn simulator() -> mt_iec104::OutstationHandle {
    let (handle, _events) = Outstation::start(
        OutstationConfig {
            bind_addr: "127.0.0.1".into(),
            port: 0,
            points: vec![
                point(1001, PointValue::Double(Dpi::Off)),
                point(3001, PointValue::Float(4.2)),
            ],
            controls: vec![ControlPoint {
                ca: 1,
                ioa: 2001,
                name: "cb".into(),
                type_id: TypeId::C_DC_NA_1,
                select_required: true,
                feedback_ioa: Some(1001),
                refuse: false,
                operate_ms: 100,
            }],
            ..OutstationConfig::default()
        },
        None,
    )
    .await
    .unwrap();
    handle
}

fn station(port: u16) -> Iec104Station {
    serde_json::from_str(&format!(
        r#"{{"name":"S","endpoints":["127.0.0.1:{port}"],"gi_interval_secs":0,
            "points":[{{"name":"cb","ca":1,"ioa":1001}},{{"name":"p","ca":1,"ioa":3001,"scale":1000}}]}}"#
    ))
    .unwrap()
}

/// Wait up to 5 s for `want` to hold.
async fn eventually(what: &str, mut want: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if want().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not happen within 5 s");
}

#[tokio::test]
async fn interrogation_spontaneous_data_commands_and_connection_loss() {
    let sim = simulator().await;
    let cache = DeviceCache::new();
    let id = "iec104_it1".to_string();
    let task = tokio::spawn(super::poll_iec104_device(
        id.clone(),
        station(sim.local_addr().port()),
        cache.clone(),
    ));

    // General interrogation on start: the breaker (DPI 1 = off) and P scaled to kW.
    eventually("GI values in the cache", async || {
        cache.get_device_metric(&id, "cb").await == Some(1.0)
    })
    .await;
    let p = cache.get_device_metric(&id, "p").await.unwrap();
    assert!((p - 4200.0).abs() < 0.5, "{p}");

    // Spontaneous, time-tagged: the value carries the station's time and its quality detail.
    sim.set_quality(1, 3001, mt_iec104::elements::quality::SB);
    eventually("substituted flag", async || {
        cache
            .get_all()
            .await
            .iter()
            .any(|s| s.device_id == id && s.quality_detail.get("p") == Some(&detail::SUBSTITUTED))
    })
    .await;
    let reading = cache.get_reading(&id, "p").await.unwrap();
    assert_eq!(reading.quality, Quality::Uncertain);

    // A breaker close through the tag-write path: select, execute, termination, then the
    // position follows (intermediate, then on = 2).
    let result = super::commands::execute(&id, r#"{"ca":1,"ioa":2001,"type":"double"}"#, 2.0).await;
    assert!(result.success, "{result:?}");
    assert!(result.device_response.unwrap().contains("actterm"));
    eventually("breaker closed", async || {
        cache.get_device_metric(&id, "cb").await == Some(2.0)
    })
    .await;

    // An unconfigured command address is refused by the station, and said so.
    let refused =
        super::commands::execute(&id, r#"{"ca":1,"ioa":2999,"type":"double"}"#, 1.0).await;
    assert!(!refused.success);
    assert!(
        refused.error.unwrap().contains("refused"),
        "negative confirmation"
    );

    // The station goes away: every value turns BadCommFailure.
    sim.stop();
    eventually("offline after the connection drops", async || {
        cache
            .get_reading(&id, "cb")
            .await
            .is_some_and(|r| r.quality == Quality::BadCommFailure)
    })
    .await;
    task.abort();
}
