//! Scripts with the tag API (docs/scripting.md): tags.find/get/write through
//! the Test route (writes only checked), and a script running as a service
//! that writes on every change of a subscribed tag.

use super::*;
use crate::tag_api::{TagSnapshot, TagValue};
use http::StatusCode;
use serde_json::json;

async fn setup() -> (Router, AppState, String, i64) {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let mut ids = Vec::new();
    for key in ["dev1.flow", "dev1.kpi"] {
        ids.push(
            state
                .storage
                .create_data_source(
                    key,
                    key,
                    "m3/h",
                    "#fff",
                    0.0,
                    1000.0,
                    0.0,
                    0.0,
                    0.0,
                    0,
                    1,
                    "modbus",
                    r#"{"address":40001}"#,
                    "dev1",
                    None,
                    "line",
                )
                .await
                .unwrap(),
        );
    }
    let admin = format!(
        "voltrus_token={}",
        login_cookie(&app, "admin", "admin").await
    );
    let (status, _) = send_request(
        &app,
        "PATCH",
        &format!("/api/v1/data-sources/{}/write-policy", ids[1]),
        None,
        Some(&admin),
        Some(json!({"writable": true, "write_max": 500.0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    (app, state, admin, ids[0])
}

fn snapshot(flow_id: i64, flow: f64) -> TagSnapshot {
    let tag = |id, value| TagValue {
        id,
        value,
        status: "normal",
        quality: crate::quality::Quality::Good,
        ts_ms: Some(1),
    };
    TagSnapshot::from_pairs([
        ("dev1.flow".to_string(), tag(flow_id, flow)),
        ("dev1.kpi".to_string(), tag(flow_id + 1, 0.0)),
    ])
}

async fn create_script(app: &Router, admin: &str, name: &str, source: &str) -> i64 {
    let (status, body) = send_request(
        app,
        "POST",
        "/api/v1/scripts",
        None,
        Some(admin),
        Some(json!({"name": name, "source": source})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_i64().unwrap()
}

#[tokio::test]
async fn test_route_reads_finds_uses_modules_and_only_checks_writes() {
    let (app, state, admin, flow_id) = setup().await;
    state.ws_manager.publish_tags(snapshot(flow_id, 40.0));
    create_script(
        &app,
        &admin,
        "utils",
        "exports.kpi = function (flow) { return flow * 2.5; };",
    )
    .await;
    let id = create_script(
        &app,
        &admin,
        "kpi",
        "var u = use('utils');\n\
         function main() {\n\
           var found = tags.find({key: 'dev1.*'});\n\
           var ok = tags.write('dev1.kpi', u.kpi(tags.value('dev1.flow')));\n\
           var high = tags.write('dev1.kpi', 900);\n\
           return {keys: found.map(function (t) { return t.key; }), ok: ok.status, high: high.status, unit: found[0].unit};\n\
         }",
    )
    .await;
    let (status, body) = send_request(
        &app,
        "POST",
        &format!("/api/v1/scripts/{id}/test"),
        None,
        Some(&admin),
        Some(json!({"input": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["success"], true, "{body}");
    let out: serde_json::Value = serde_json::from_str(body["output"].as_str().unwrap()).unwrap();
    assert_eq!(out["keys"], json!(["dev1.flow", "dev1.kpi"]));
    assert_eq!(out["ok"], "dry_run");
    assert_eq!(out["high"], "rejected");
    assert_eq!(out["unit"], "m3/h");
    // A test run queues nothing.
    assert!(
        state
            .storage
            .get_queued_commands()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_subscribed_script_writes_on_every_change() {
    let (app, state, admin, flow_id) = setup().await;
    state.ws_manager.publish_tags(snapshot(flow_id, 10.0));
    create_script(
        &app,
        &admin,
        "follow",
        "tags.subscribe(['dev1.flow'], function (v, info, key) {\n\
           tags.write('dev1.kpi', v * 2, {reason: 'kpi of ' + key});\n\
         });",
    )
    .await;
    crate::script_service::spawn(
        state.storage.clone(),
        state.cache.clone(),
        state.ws_manager.clone(),
    );

    // The first value goes out at once (like dpConnect's answer), then each change.
    let queued = wait_for_commands(&state, 1).await;
    assert_eq!(queued[0].created_by, "script:follow");
    state.ws_manager.publish_tags(snapshot(flow_id, 30.0));
    let queued = wait_for_commands(&state, 2).await;
    let values: Vec<String> = queued.iter().map(|c| c.value.clone()).collect();
    assert!(values.iter().any(|v| v.starts_with("60")), "{values:?}");
    // An unchanged snapshot calls nothing.
    state.ws_manager.publish_tags(snapshot(flow_id, 30.0));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(state.storage.get_queued_commands().await.unwrap().len(), 2);

    let status = crate::script_service::status();
    let svc = status.iter().find(|s| s.name == "follow").unwrap();
    assert_eq!(svc.state, "running");
    assert_eq!(svc.tags, 1);
}

async fn wait_for_commands(state: &AppState, n: usize) -> Vec<crate::models::Command> {
    for _ in 0..100 {
        let q = state.storage.get_queued_commands().await.unwrap();
        if q.len() >= n {
            return q;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no {n} queued commands");
}

#[tokio::test]
async fn an_internal_tag_is_made_through_the_api_and_found_by_scripts() {
    let (app, _state, admin, _) = setup().await;
    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/data-sources",
        None,
        Some(&admin),
        Some(json!({"key": "p1_specific_energy", "name": "P-1 specific energy", "unit": "kW/(m3/h)", "source_type": "internal", "device_id": "plc9"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = create_script(
        &app,
        &admin,
        "find_internal",
        "function main() { return tags.find({device: 'internal'}); }",
    )
    .await;
    let (_, body) = send_request(
        &app,
        "POST",
        &format!("/api/v1/scripts/{id}/test"),
        None,
        Some(&admin),
        Some(json!({"input": {}})),
    )
    .await;
    let out: serde_json::Value = serde_json::from_str(body["output"].as_str().unwrap()).unwrap();
    assert_eq!(out[0]["key"], "p1_specific_energy", "{out}");
    assert_eq!(
        out[0]["device"], "internal",
        "a device given for an internal tag is ignored"
    );
}
