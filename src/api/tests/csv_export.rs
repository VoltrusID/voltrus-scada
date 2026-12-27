//! `GET /api/v1/export/csv` answers stored history. It used to answer the
//! simulator's numbers for every tag, device tags included.
use super::*;
use axum::body::Body;
use http::{Request, StatusCode};
use tower::ServiceExt;

async fn setup() -> (Router, crate::storage::Storage, String) {
    let state = seeded_admin_app_state().await;
    let storage = state.storage.clone();
    let app = create_router(state);
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    (app, storage, cookie)
}

async fn create_tag(app: &Router, cookie: &str, body: serde_json::Value) -> i64 {
    let (status, answer) = send_request(
        app,
        "POST",
        "/api/v1/data-sources",
        None,
        Some(cookie),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    answer["id"].as_i64().unwrap()
}

/// Names must follow the naming convention; keys may hold any character.
fn modbus(key: &str, device: &str) -> serde_json::Value {
    serde_json::json!({"key": key, "name": "Tag", "source_type": "modbus", "device_id": device})
}

async fn store(
    storage: &crate::storage::Storage,
    device: &str,
    metric: &str,
    samples: &[(i64, f64)],
) {
    let rows: Vec<(String, i64, String, f64)> = samples
        .iter()
        .map(|&(ts, v)| (device.to_string(), ts, metric.to_string(), v))
        .collect();
    storage.insert_batch(&rows).await.unwrap();
}

async fn get_csv(app: &Router, cookie: &str, query: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/export/csv?{query}"))
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn csv(app: &Router, cookie: &str, query: &str) -> String {
    let (status, text) = get_csv(app, cookie, query).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    text
}

#[tokio::test]
async fn a_stored_series_exports_its_own_values_and_nothing_before_them() {
    let (app, storage, cookie) = setup().await;
    create_tag(&app, &cookie, modbus("dc_voltage_a", "inv-1")).await;
    let first = crate::timeutil::now_secs() - 600;
    store(
        &storage,
        "inv-1",
        "dc_voltage_a",
        &[(first, 569.25), (first + 7, 0.0042), (first + 300, 571.0)],
    )
    .await;

    // Exactly the samples, at their own times: no row for the 20 minutes of
    // the window before the first one, and no rounding to two decimals.
    assert_eq!(
        csv(&app, &cookie, "sensor=dc_voltage_a&range=30m").await,
        format!(
            "timestamp,dc_voltage_a\n{first},569.25\n{},0.0042\n{},571\n",
            first + 7,
            first + 300
        )
    );
}

#[tokio::test]
async fn a_tag_without_data_exports_no_values() {
    let (app, _storage, cookie) = setup().await;
    create_tag(&app, &cookie, modbus("empty", "inv-1")).await;
    // Types with no poller of their own, or no feed, are not simulations either.
    for (key, source_type) in [("plc", "voltrus-plc"), ("fed", "api"), ("odd", "bacnet")] {
        create_tag(
            &app,
            &cookie,
            serde_json::json!({"key": key, "name": key, "source_type": source_type, "device_id": "7"}),
        )
        .await;
    }
    for key in ["empty", "plc", "fed", "odd"] {
        for extra in ["", "&agg=avg", "&detail=full"] {
            let query = format!("sensor={key}&range=30m{extra}");
            assert_eq!(
                csv(&app, &cookie, &query).await,
                format!("timestamp,{key}\n"),
                "{query}"
            );
        }
    }
}

#[tokio::test]
async fn protocol_and_expression_tags_export_their_stored_history() {
    let (app, storage, cookie) = setup().await;
    create_tag(
        &app,
        &cookie,
        serde_json::json!({
            "key": "Plant E2E:Reactor Temperature", "name": "Reactor Temperature",
            "source_type": "opcua", "device_id": "3",
        }),
    )
    .await;
    create_tag(
        &app,
        &cookie,
        serde_json::json!({
            "key": "power", "name": "Power", "source_type": "modbus", "device_id": "inv-1",
            "source_config": {"expression": "{volts} * {amps}"},
        }),
    )
    .await;
    let ts = crate::timeutil::now_secs() - 300;
    store(&storage, "opcua_3", "Reactor Temperature", &[(ts, 84.5)]).await;
    store(&storage, "inv-1", "volts", &[(ts, 200.0), (ts + 60, 100.0)]).await;
    store(&storage, "inv-1", "amps", &[(ts, 3.0)]).await;

    assert_eq!(
        csv(
            &app,
            &cookie,
            "sensor=Plant%20E2E%3AReactor%20Temperature&range=30m"
        )
        .await,
        format!("timestamp,Plant E2E:Reactor Temperature\n{ts},84.5\n")
    );
    // Only where every input has a sample.
    assert_eq!(
        csv(&app, &cookie, "sensor=power&range=30m").await,
        format!("timestamp,power\n{ts},600\n")
    );
}

#[tokio::test]
async fn a_tag_fed_through_the_cache_exports_and_trends_what_was_stored() {
    let (app, storage, cookie) = setup().await;
    let id = create_tag(
        &app,
        &cookie,
        serde_json::json!({"key": "rate", "name": "Rate", "source_type": "api", "device_id": "flow_1"}),
    )
    .await;
    let ts = crate::timeutil::now_secs() - 300;
    store(&storage, "flow_1", "rate", &[(ts, 12.5)]).await;

    assert_eq!(
        csv(&app, &cookie, "sensor=rate&range=30m").await,
        format!("timestamp,rate\n{ts},12.5\n")
    );
    let (_, body) = send_request(
        &app,
        "GET",
        "/api/v1/history?range=30m&sensor=rate&keyed_by=id",
        None,
        Some(&cookie),
        None,
    )
    .await;
    let series = &body["data"][id.to_string()];
    assert_eq!(series["values"], serde_json::json!([12.5]));
    assert_eq!(series["start"], ts * 1000);
}

#[tokio::test]
async fn several_tags_share_rows_and_leave_missing_samples_empty() {
    let (app, storage, cookie) = setup().await;
    create_tag(&app, &cookie, modbus("a", "plc-1")).await;
    create_tag(&app, &cookie, modbus("b", "plc-2")).await;
    let ts = crate::timeutil::now_secs() - 300;
    store(&storage, "plc-1", "a", &[(ts, 1.0), (ts + 10, 2.0)]).await;
    store(&storage, "plc-2", "b", &[(ts + 10, 20.0), (ts + 13, 30.0)]).await;

    assert_eq!(
        csv(&app, &cookie, "sensor=a,b&range=30m").await,
        format!(
            "timestamp,a,b\n{ts},1,\n{},2,20\n{},,30\n",
            ts + 10,
            ts + 13
        )
    );
}

#[tokio::test]
async fn aggregation_matches_the_history_of_the_same_query() {
    let (app, storage, cookie) = setup().await;
    create_tag(&app, &cookie, modbus("p", "plc-1")).await;
    // Two samples in one 10 s bucket of the 30 min range, one in a later one.
    let bucket = (crate::timeutil::now_secs() - 600) / 10 * 10;
    store(
        &storage,
        "plc-1",
        "p",
        &[(bucket + 1, 10.0), (bucket + 2, 30.0), (bucket + 41, 7.0)],
    )
    .await;

    assert_eq!(
        csv(&app, &cookie, "sensor=p&range=30m&agg=avg").await,
        format!("timestamp,p\n{bucket},20\n{},7\n", bucket + 40)
    );
    assert_eq!(
        csv(&app, &cookie, "sensor=p&range=30m&agg=minmax").await,
        format!(
            "timestamp,p,p.min,p.max\n{bucket},20,10,30\n{},7,7,7\n",
            bucket + 40
        )
    );
}

#[tokio::test]
async fn a_device_picks_one_of_the_tags_that_share_a_key() {
    let (app, storage, cookie) = setup().await;
    let ts = crate::timeutil::now_secs() - 300;
    for (device, value) in [("plc-1", 50.0), ("plc-2", 60.0)] {
        create_tag(&app, &cookie, modbus("frequency", device)).await;
        store(&storage, device, "frequency", &[(ts, value)]).await;
    }
    assert_eq!(
        csv(&app, &cookie, "sensor=frequency&device=plc-2&range=30m").await,
        format!("timestamp,frequency\n{ts},60\n")
    );
}

#[tokio::test]
async fn tag_keys_cannot_break_the_header_or_start_a_formula() {
    let (app, storage, cookie) = setup().await;
    let ts = crate::timeutil::now_secs() - 300;
    for (key, param, header) in [
        ("Tank 1, level", "Tank%201%2C%20level", "\"Tank 1, level\""),
        ("say \"hi\"", "say%20%22hi%22", "\"say \"\"hi\"\"\""),
        ("=1+1", "%3D1%2B1", "'=1+1"),
        ("@x,y", "%40x%2Cy", "\"'@x,y\""),
    ] {
        create_tag(&app, &cookie, modbus(key, "plc-1")).await;
        store(&storage, "plc-1", key, &[(ts, 4.5)]).await;
        assert_eq!(
            csv(&app, &cookie, &format!("sensor={param}&range=30m")).await,
            format!("timestamp,{header}\n{ts},4.5\n"),
            "{key}"
        );
    }
}

/// `GET /api/v1/data/export` wrote names as they are, so a comma moved the value
/// into another column.
#[tokio::test]
async fn the_telemetry_export_quotes_device_and_metric_names() {
    let (app, storage, cookie) = setup().await;
    let ts = crate::timeutil::now_secs() - 300;
    store(&storage, "Line 1, PLC", "say \"hi\"", &[(ts, 1.5)]).await;
    store(&storage, "plc-2", "=1+1", &[(ts - 10, -2.0)]).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/data/export?format=csv")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(bytes.to_vec()).unwrap(),
        format!(
            "timestamp,device,metric,value\n{ts},\"Line 1, PLC\",\"say \"\"hi\"\"\",1.5\n{},plc-2,'=1+1,-2\n",
            ts - 10
        )
    );
}

/// `random_walk` is what a tag made through the API is by default, and values can
/// be pushed for it. The live value was the pushed one, its history made up.
#[tokio::test]
async fn a_fed_tag_of_a_simulated_type_answers_what_was_stored() {
    let (app, storage, cookie) = setup().await;
    create_tag(
        &app,
        &cookie,
        serde_json::json!({
            "key": "fed", "name": "Fed", "source_type": "random_walk", "device_id": "gw-1",
            "source_config": {"expression": "{other} * 2"},
        }),
    )
    .await;
    // Shares the device; nothing was pushed for it.
    create_tag(
        &app,
        &cookie,
        serde_json::json!({
            "key": "sim", "name": "Sim", "source_type": "constant", "base_val": 42.0,
            "device_id": "gw-1",
        }),
    )
    .await;
    let bucket = (crate::timeutil::now_secs() - 3000) / 10 * 10;
    store(
        &storage,
        "gw-1",
        "fed",
        &[(bucket, 10.0), (bucket + 2, 20.0)],
    )
    .await;

    assert_eq!(
        csv(&app, &cookie, "sensor=fed&range=1h").await,
        format!("timestamp,fed\n{bucket},10\n{},20\n", bucket + 2)
    );
    assert_eq!(
        csv(&app, &cookie, "sensor=fed&range=1h&agg=avg").await,
        format!("timestamp,fed\n{bucket},15\n")
    );
    // A range without samples is empty, not generated.
    assert_eq!(
        csv(&app, &cookie, "sensor=fed&range=30m").await,
        "timestamp,fed\n"
    );
    let (_, body) = send_request(
        &app,
        "GET",
        "/api/v1/history?range=1h&device=gw-1",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        body["data"]["fed"]["values"],
        serde_json::json!([10.0, 20.0])
    );
    assert_eq!(body["data"]["sim"]["count"], 360);

    // Also once the samples are packed into blocks.
    storage
        .pack_history(crate::timeutil::now_secs(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        csv(&app, &cookie, "sensor=fed&range=30m").await,
        "timestamp,fed\n"
    );
}

/// Simulated tags have no stored history; their generated one is the design.
#[tokio::test]
async fn simulated_tags_still_export_generated_values() {
    let (app, _storage, cookie) = setup().await;
    create_tag(
        &app,
        &cookie,
        serde_json::json!({"key": "sim", "name": "Sim", "source_type": "constant", "base_val": 42.0}),
    )
    .await;
    let text = csv(&app, &cookie, "sensor=sim&range=30m").await;
    let rows: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(rows.len(), 180);
    assert!(rows.iter().all(|r| r.ends_with(",42")), "{}", rows[0]);
}

/// The live value: only a simulation may be generated. A Voltrus PLC tag or a
/// tag nothing feeds used to read as a good number ("0.00 NORMAL").
#[tokio::test]
async fn a_tag_that_is_not_simulated_is_never_given_a_live_value() {
    let (app, _storage, cookie) = setup().await;
    for source_type in ["modbus", "voltrus-plc", "api", "bacnet", "constant"] {
        create_tag(
            &app,
            &cookie,
            serde_json::json!({
                "key": source_type, "name": source_type, "source_type": source_type,
                "device_id": "7", "base_val": 5.0,
            }),
        )
        .await;
    }
    let (_, body) = send_request(&app, "GET", "/api/v1/data", None, Some(&cookie), None).await;
    for tag in body.as_array().unwrap() {
        if tag["key"] == "constant" {
            assert_eq!(
                (&tag["value"], &tag["status"]),
                (&5.0.into(), &"normal".into())
            );
        } else {
            assert!(tag["value"].is_null(), "{tag}");
            assert_eq!(tag["status"], "offline", "{tag}");
        }
    }
}

/// A tag of a simulated type whose device is fed from outside is no simulation:
/// while the device is offline it has no live value.
#[tokio::test]
async fn a_fed_simulated_tag_has_no_value_while_its_device_is_offline() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    create_tag(
        &app,
        &cookie,
        serde_json::json!({"key": "flow", "name": "Flow", "source_type": "constant",
            "device_id": "line-1", "base_val": 5.0}),
    )
    .await;
    let live = async || {
        let (_, body) = send_request(&app, "GET", "/api/v1/data", None, Some(&cookie), None).await;
        (body[0]["value"].clone(), body[0]["status"].clone())
    };
    assert_eq!(live().await, (5.0.into(), "normal".into()), "never fed");
    let fed = [("flow".to_string(), 12.5)].into();
    state.cache.update("line-1", fed, false).await;
    assert_eq!(live().await, (12.5.into(), "normal".into()));
    state
        .cache
        .set_status("line-1", crate::models::DeviceStatus::Offline)
        .await;
    assert_eq!(live().await, (serde_json::Value::Null, "offline".into()));
}
