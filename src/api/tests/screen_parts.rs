//! Screen parts (docs/screen-format.md): the image library, malformed parts
//! refused on save, script actions run as the operator from the published
//! screen only and only as the part says, and tag renames reaching actions.

use super::*;
use base64::Engine;
use http::StatusCode;
use serde_json::json;
use tower::ServiceExt;

fn tiny_png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAEUlEQVR4nGP4z8DwH4QZMBgAoXkL9U3EmgcAAAAASUVORK5CYII=")
        .unwrap()
}

async fn raw(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: &str,
    ctype: &str,
    body: Vec<u8>,
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let req = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", cookie)
        .header("content-type", ctype)
        .body(axum::body::Body::from(body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, headers, bytes.to_vec())
}

fn part(id: &str, ty: &str, config: serde_json::Value) -> serde_json::Value {
    json!({"equipment_id": id, "equipment_type": ty, "equipment_name": id, "x": 10, "y": 10, "width": 100, "height": 40,
        "rotation": 0, "sensor_bindings": "[]", "config": config.to_string()})
}

#[tokio::test]
async fn images_are_stored_once_served_safely_and_kept_while_shown() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let png = tiny_png();

    let (status, _, body) = raw(
        &app,
        "POST",
        "/api/v1/images?name=pump.png",
        &admin,
        "image/png",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let info: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let id = info["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 64);
    assert_eq!(
        (
            info["width"].as_u64(),
            info["height"].as_u64(),
            info["mime"].as_str()
        ),
        (Some(2), Some(3), Some("image/png"))
    );
    // The same bytes again (declared as something else): one image; the type comes from the bytes.
    let (status, _, again) = raw(
        &app,
        "POST",
        "/api/v1/images",
        &admin,
        "application/octet-stream",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&again).unwrap()["id"],
        id
    );
    // Not an image (SVG can carry script): refused.
    let (status, _, _) = raw(
        &app,
        "POST",
        "/api/v1/images",
        &admin,
        "image/svg+xml",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, list) = send_request(&app, "GET", "/api/v1/images", None, Some(&admin), None).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["name"], "pump.png");

    let (status, headers, bytes) = raw(
        &app,
        "GET",
        &format!("/api/v1/images/{id}"),
        &admin,
        "",
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, png);
    assert_eq!(headers["content-type"], "image/png");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert!(
        headers["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let (status, _, _) = raw(&app, "GET", "/api/v1/images/../../etc", &admin, "", vec![]).await;
    assert_ne!(status, StatusCode::OK);

    // A screen shows it: it cannot be deleted until no screen does.
    let (_, screen) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&admin),
        Some(json!({"name": "Plant"})),
    )
    .await;
    let screen = screen["id"].as_str().unwrap().to_string();
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": [part("logo", "image", json!({"image": id, "fit": "contain"}))]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send_request(
        &app,
        "DELETE",
        &format!("/api/v1/images/{id}"),
        None,
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["used_by"], json!([screen]));
    send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": []})),
    )
    .await;
    let (status, _) = send_request(
        &app,
        "DELETE",
        &format!("/api/v1/images/{id}"),
        None,
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // An operator sees images but does not upload them.
    create_user_via_api(&app, &admin, "ops", "operator").await;
    let ops = format!(
        "voltrus_token={}",
        login_cookie(&app, "ops", USER_PASSWORD).await
    );
    let (status, _) = send_request(&app, "GET", "/api/v1/images", None, Some(&ops), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = raw(&app, "POST", "/api/v1/images", &ops, "image/png", png).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn malformed_parts_are_refused_on_save_and_named() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let (_, screen) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&admin),
        Some(json!({"name": "Plant"})),
    )
    .await;
    let screen = screen["id"].as_str().unwrap().to_string();
    let good = vec![
        part(
            "tank",
            "shape",
            json!({"shape": "rect", "fill": "#ccc", "fillPercent": 40}),
        ),
        part(
            "pipe",
            "shape",
            json!({"shape": "polyline", "points": [[0, 5], [100, 5]], "dash": "dash"}),
        ),
        part(
            "lbl",
            "text",
            json!({"text": "T-1", "fontWeight": "bold", "actions": [{"do": "open", "screen": "pump", "as": "popup"}]}),
        ),
        json!({"equipment_id": "__screen", "equipment_type": "screen", "equipment_name": "Screen", "x": 0, "y": 0, "width": 1280,
            "height": 720, "rotation": 0, "sensor_bindings": "[]", "config": json!({"kind": "replace"}).to_string()}),
    ];
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": good})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let bad = vec![
        part("tank", "shape", json!({"shape": "star"})),
        part(
            "btn",
            "text",
            json!({"actions": [{"do": "write", "tag": "p/run", "mode": "smash"}]}),
        ),
    ];
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-layout"),
        None,
        Some(&admin),
        Some(json!({"equipment": bad, "connections": []})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let err = body["error"].as_str().unwrap();
    assert!(
        err.contains("tank: config.shape") && err.contains("btn: config.actions[0].mode"),
        "{err}"
    );
    // Nothing was written.
    let (_, rows) = send_request(
        &app,
        "GET",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(rows["items"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn script_actions_run_as_the_operator_from_the_published_screen_only() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) = send_request(&app, "POST", "/api/v1/scripts", None, Some(&admin),
        Some(json!({"name": "note", "source": "function main(input) { return {who: input.user, text: input.text, widget: input.widget}; }"}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    send_request(
        &app,
        "POST",
        "/api/v1/scripts",
        None,
        Some(&admin),
        Some(json!({"name": "other", "source": "function main() { return 1; }"})),
    )
    .await;
    let (_, screen) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&admin),
        Some(json!({"name": "Ops"})),
    )
    .await;
    let screen = screen["id"].as_str().unwrap().to_string();
    let items = vec![
        part(
            "ask",
            "text",
            json!({"actions": [{"do": "open", "screen": "x"}, {"do": "script", "script": "note", "prompt": "Note", "maxLength": 10}]}),
        ),
        part(
            "plain",
            "text",
            json!({"actions": [{"do": "script", "script": "note"}]}),
        ),
    ];
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": items})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    create_user_via_api(&app, &admin, "ops", "operator").await;
    let ops = format!(
        "voltrus_token={}",
        login_cookie(&app, "ops", USER_PASSWORD).await
    );
    let run = |cookie: String, body: serde_json::Value| {
        let app = app.clone();
        let uri = format!("/api/v1/screens/{screen}/actions/run");
        async move { send_request(&app, "POST", &uri, None, Some(&cookie), Some(body)).await }
    };

    let (status, out) = run(
        ops.clone(),
        json!({"widget": "ask", "action": 1, "text": "pump ok"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["success"], true, "{out}");
    let output: serde_json::Value = serde_json::from_str(out["output"].as_str().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"who": "ops", "text": "pump ok", "widget": "ask"})
    );
    // Only as the part says: text only where it asks, within its length; only script actions; only parts on the screen.
    assert_eq!(
        run(ops.clone(), json!({"widget": "ask", "action": 1}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        run(
            ops.clone(),
            json!({"widget": "ask", "action": 1, "text": "far too long a note"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        run(
            ops.clone(),
            json!({"widget": "plain", "action": 0, "text": "x"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        run(ops.clone(), json!({"widget": "ask", "action": 0}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        run(ops.clone(), json!({"widget": "nope", "action": 0}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        run(
            ops.clone(),
            json!({"widget": "plain", "action": 0, "script": "other"})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        run(ops.clone(), json!({"widget": "plain", "action": 0}))
            .await
            .1["success"],
        true
    );
    // A viewer cannot run them.
    create_user_via_api(&app, &admin, "eyes", "viewer").await;
    let eyes = format!(
        "voltrus_token={}",
        login_cookie(&app, "eyes", USER_PASSWORD).await
    );
    assert_eq!(
        run(eyes, json!({"widget": "plain", "action": 0})).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn a_tag_rename_rewrites_action_and_slider_refs() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, tag) = send_request(
        &app,
        "POST",
        "/api/v1/data-sources",
        None,
        Some(&admin),
        Some(json!({"key": "pump_cmd", "name": "Pump command", "device_id": "skid"})),
    )
    .await;
    assert!(status.is_success(), "{tag}");
    let id = tag["id"].as_i64().unwrap();
    let dev = tag["device_id"].as_str().unwrap_or("skid").to_string();
    let (_, screen) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&admin),
        Some(json!({"name": "Skid"})),
    )
    .await;
    let screen = screen["id"].as_str().unwrap().to_string();
    let items = vec![part(
        "btn",
        "shape",
        json!({"shape": "rect",
        "actions": [{"do": "write", "tag": format!("{dev}/pump_cmd"), "mode": "toggle"}],
        "slider": {"tag": format!("{dev}/pump_cmd"), "axis": "x", "min": 0, "max": 1, "travel": 50}}),
    )];
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": items})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/data-sources/{id}"),
        None,
        Some(&admin),
        Some(json!({"key": "pump_start"})),
    )
    .await;
    assert!(status.is_success(), "{body}");
    let (_, rows) = send_request(
        &app,
        "GET",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        None,
    )
    .await;
    let config: serde_json::Value =
        serde_json::from_str(rows["items"][0]["config"].as_str().unwrap()).unwrap();
    assert_eq!(config["actions"][0]["tag"], format!("{dev}/pump_start"));
    assert_eq!(config["slider"]["tag"], format!("{dev}/pump_start"));
}

#[tokio::test]
async fn an_internal_tag_rename_rewrites_bindings_and_actions() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, tag) = send_request(
        &app,
        "POST",
        "/api/v1/data-sources",
        None,
        Some(&admin),
        Some(json!({"key": "mode_sel", "name": "Mode", "source_type": "internal"})),
    )
    .await;
    assert!(status.is_success(), "{tag}");
    let id = tag["id"].as_i64().unwrap();
    let (_, screen) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&admin),
        Some(json!({"name": "Modes"})),
    )
    .await;
    let screen = screen["id"].as_str().unwrap().to_string();
    let items = vec![part(
        "btn",
        "text",
        json!({"text": "Mode",
        "actions": [{"do": "write", "tag": "internal/mode_sel", "mode": "value", "value": 2},
                    {"do": "input", "tag": "internal/mode_sel", "min": 0, "max": 9}],
        "bindings": {"visible": {"kind": "expr", "expr": "{internal/mode_sel} > 0"},
                     "value": {"kind": "tag", "tag": "internal/mode_sel"}}}),
    )];
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        Some(json!({"items": items})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The tag manager sends the whole tag back with the new key.
    let (_, list) = send_request(
        &app,
        "GET",
        "/api/v1/data-sources",
        None,
        Some(&admin),
        None,
    )
    .await;
    let mut full = list
        .as_array()
        .and_then(|a| a.iter().find(|t| t["id"].as_i64() == Some(id)).cloned())
        .unwrap_or_else(|| panic!("tag {id} not listed: {list}"));
    full["key"] = json!("mode_select");
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/data-sources/{id}"),
        None,
        Some(&admin),
        Some(full),
    )
    .await;
    assert!(status.is_success(), "{body}");
    let (_, rows) = send_request(
        &app,
        "GET",
        &format!("/api/v1/screens/{screen}/scada-equipment"),
        None,
        Some(&admin),
        None,
    )
    .await;
    let config: serde_json::Value =
        serde_json::from_str(rows["items"][0]["config"].as_str().unwrap()).unwrap();
    assert_eq!(config["actions"][0]["tag"], "internal/mode_select");
    assert_eq!(config["actions"][1]["tag"], "internal/mode_select");
    assert_eq!(
        config["bindings"]["visible"]["expr"],
        "{internal/mode_select} > 0"
    );
    assert_eq!(config["bindings"]["value"]["tag"], "internal/mode_select");
}

#[tokio::test]
async fn the_screen_list_names_each_screens_kind() {
    let app = test_app_with_seeded_admin().await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let mut ids = Vec::new();
    for name in ["Main", "Pump popup", "Plant 3D"] {
        let (_, screen) = send_request(
            &app,
            "POST",
            "/api/v1/screens",
            None,
            Some(&admin),
            Some(json!({"name": name})),
        )
        .await;
        ids.push(screen["id"].as_str().unwrap().to_string());
    }
    let mut settings = part("__screen", "screen", json!({"kind": "popup"}));
    settings["width"] = json!(400);
    settings["height"] = json!(300);
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{}/scada-equipment", ids[1]),
        None,
        Some(&admin),
        Some(json!({"items": [settings]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = send_request(&app, "GET", "/api/v1/screens", None, Some(&admin), None).await;
    let kind = |id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .map(|s| s["screen_kind"].clone())
            .unwrap()
    };
    assert_eq!(kind(&ids[0]), "replace");
    assert_eq!(kind(&ids[1]), "popup");

    // A 3D screen: `view: "3d"` on its settings row, then 3D rows.
    let mut settings = part(
        "__screen",
        "screen",
        json!({"kind": "replace", "view": "3d"}),
    );
    settings["width"] = json!(1920);
    settings["height"] = json!(1080);
    let tank = part("tk1", "model3d", json!({"model": "tank", "h": 6}));
    let (status, body) = send_request(
        &app,
        "PUT",
        &format!("/api/v1/screens/{}/scada-equipment", ids[2]),
        None,
        Some(&admin),
        Some(json!({"items": [settings, tank]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = send_request(&app, "GET", "/api/v1/screens", None, Some(&admin), None).await;
    let view = |id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .map(|s| s["screen_view"].clone())
            .unwrap()
    };
    assert_eq!(view(&ids[0]), "2d");
    assert_eq!(view(&ids[1]), "2d");
    assert_eq!(view(&ids[2]), "3d");
}
