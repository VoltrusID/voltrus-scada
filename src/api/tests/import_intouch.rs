use super::*;
use axum::body::Body;
use http::{Request, StatusCode};
use tower::ServiceExt;

const DB: &str = include_str!("../../../tests/fixtures/intouch/DB.CSV");
const DDE: &str = include_str!("../../../tests/fixtures/intouch/dde.cfg");
const BOUNDARY: &str = "----VoltrusInTouchTest";

fn multipart(parts: &[(&str, &str)]) -> String {
    let mut body = String::new();
    for (name, content) in parts {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n{content}\r\n"
        ));
    }
    body.push_str(&format!("--{BOUNDARY}--\r\n"));
    body
}

async fn post(
    app: &Router,
    uri: &str,
    cookie: Option<&str>,
    ctype: &str,
    body: String,
) -> (StatusCode, String) {
    let mut req = Request::builder().method("POST").uri(uri);
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    let resp = app
        .clone()
        .oneshot(
            req.header("content-type", ctype)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn intouch_import_needs_a_session() {
    let app = test_app();
    let (status, _) = post(
        &app,
        "/api/v1/import/intouch",
        None,
        &format!("multipart/form-data; boundary={BOUNDARY}"),
        multipart(&[("dbdump", DB)]),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn intouch_preview_writes_nothing_then_the_project_imports() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let options =
        r#"{"critical_max_priority": 100, "devices": {"PLC1": {"host": "127.0.0.1", "slot": 1}}}"#;
    let (status, body) = post(
        &app,
        "/api/v1/import/intouch",
        Some(&cookie),
        &format!("multipart/form-data; boundary={BOUNDARY}"),
        multipart(&[("dbdump", DB), ("dde_cfg", DDE), ("options", options)]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["report"]["imported"]["tag_total"], 17);
    assert_eq!(
        v["report"]["skipped_by_reason"]["galaxy_reference"]["count"],
        1
    );
    assert_eq!(v["plan"]["dry_run"], true);
    assert!(v["plan"]["totals"]["create"].as_u64().unwrap() > 17);
    assert!(
        state.storage.list_s7_devices().await.unwrap().is_empty(),
        "preview wrote"
    );

    let yaml = v["project_yaml"].as_str().unwrap().to_string();
    let (status, body) = post(
        &app,
        "/api/v1/project/import",
        Some(&cookie),
        "application/yaml",
        yaml,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let devices = state.storage.list_s7_devices().await.unwrap();
    let plc1 = devices.iter().find(|d| d.name == "PLC1").unwrap();
    assert!(plc1.enabled);
    let tags = state.storage.list_s7_tags(plc1.id).await.unwrap();
    assert!(tags.iter().any(|t| t.scaling.is_some()));
}

#[tokio::test]
async fn intouch_import_refuses_bad_input() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let ctype = format!("multipart/form-data; boundary={BOUNDARY}");
    let (status, body) = post(
        &app,
        "/api/v1/import/intouch",
        Some(&cookie),
        &ctype,
        multipart(&[("dde_cfg", DDE)]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = post(
        &app,
        "/api/v1/import/intouch",
        Some(&cookie),
        &ctype,
        multipart(&[("dbdump", "a,b\n1,2\n")]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = post(
        &app,
        "/api/v1/import/intouch",
        Some(&cookie),
        &ctype,
        multipart(&[
            ("dbdump", DB),
            ("options", "{\"critical_max_priority\": \"high\"}"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
