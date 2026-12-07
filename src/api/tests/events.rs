use super::*;
use http::StatusCode;

/// GET /api/v1/events answers stored events, filtered and newest first; it needs a sign-in.
#[tokio::test]
async fn events_are_listed_newest_first_and_filtered() {
    let state = seeded_admin_app_state().await;
    let ev = |metric: &str, source: Option<i64>, recv: i64| crate::events::EventRecord {
        device_id: "iec104_1".into(),
        metric: metric.into(),
        source_ts_ms: source,
        recv_ts_ms: recv,
        value: 2.0,
        quality: crate::quality::Quality::Good,
        quality_detail: 0,
        cause: "spont".into(),
        flags: 0,
    };
    state
        .storage
        .insert_events(vec![
            ev("cb", Some(1_000), 5_000),
            ev("cb", Some(3_000), 5_100),
            ev("p", None, 2_000),
        ])
        .await
        .unwrap();
    let app = create_router(state);
    let (status, _) = send_request(&app, "GET", "/api/v1/events", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) =
        send_request(&app, "GET", "/api/v1/events", None, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    let times: Vec<i64> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            e["source_ts_ms"]
                .as_i64()
                .unwrap_or_else(|| e["recv_ts_ms"].as_i64().unwrap())
        })
        .collect();
    assert_eq!(times, [3_000, 2_000, 1_000]);
    let (_, body) = send_request(
        &app,
        "GET",
        "/api/v1/events?metric=cb&to_ms=2000",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["cause"], "spont");
}
