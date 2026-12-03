//! IEC 62443 CR 2.1: settings that hold secrets (SMTP password, AI provider
//! key, webhook headers, MQTT broker users), egress jobs and the audit log
//! are for admins only, not the `demo` role or `integration` API keys.

use super::*;
use http::StatusCode;
use serde_json::{Value, json};

const ADMIN_ONLY: &[(&str, &str)] = &[
    ("GET", "/api/v1/settings/smtp"),
    ("PUT", "/api/v1/settings/smtp"),
    ("POST", "/api/v1/settings/smtp/test"),
    ("PUT", "/api/v1/ai/settings"),
    ("POST", "/api/v1/ai/settings/test"),
    ("GET", "/api/v1/egress/jobs"),
    ("POST", "/api/v1/egress/jobs"),
    ("GET", "/api/v1/egress/jobs/1"),
    ("PUT", "/api/v1/egress/jobs/1"),
    ("DELETE", "/api/v1/egress/jobs/1"),
    ("POST", "/api/v1/egress/jobs/1/run"),
    ("GET", "/api/v1/audit"),
    ("GET", "/api/v1/audit/export"),
    ("POST", "/api/v1/integration/webhooks/outbound"),
    ("DELETE", "/api/v1/integration/webhooks/outbound/1"),
    ("POST", "/api/v1/integration/webhooks/outbound/1/test"),
    #[cfg(feature = "mqtt-broker")]
    ("PUT", "/api/v1/mqtt-broker/config"),
    #[cfg(feature = "mqtt-broker")]
    ("DELETE", "/api/v1/mqtt-broker/config"),
    #[cfg(feature = "mqtt-broker")]
    ("POST", "/api/v1/mqtt-broker/start"),
    #[cfg(feature = "mqtt-broker")]
    ("POST", "/api/v1/mqtt-broker/stop"),
];

/// Seeded admin, a `demo` user and an `integration` API key.
async fn setup() -> (Router, String, String, String) {
    let state = seeded_admin_app_state().await;
    let hash = crate::api::auth::hash_password("demo-password");
    state
        .storage
        .create_user("visitor", &hash, "", "demo")
        .await
        .unwrap();
    let app = create_router(state);
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    let demo = format!(
        "voltrus_token={}",
        login_cookie(&app, "visitor", "demo-password").await
    );
    let (status, key) = send_request(
        &app,
        "POST",
        "/api/v1/api-keys",
        None,
        Some(&admin),
        Some(json!({"name": "ci", "role": "integration"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{key}");
    let key = key["key"].as_str().unwrap().to_string();
    (app, admin, demo, key)
}

#[tokio::test]
async fn test_secret_routes_refuse_demo_and_integration_keys() {
    let (app, admin, demo, key) = setup().await;
    for &(method, path) in ADMIN_ONLY {
        let (status, body) =
            send_request(&app, method, path, None, Some(&demo), Some(json!({}))).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "demo {method} {path}: {body}"
        );
        let (status, body) =
            send_request(&app, method, path, Some(&key), None, Some(json!({}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "key {method} {path}: {body}");
    }
    // The admin passes the role check (whatever the handler then answers).
    for path in [
        "/api/v1/settings/smtp",
        "/api/v1/egress/jobs",
        "/api/v1/audit",
    ] {
        let (status, body) = send_request(&app, "GET", path, None, Some(&admin), None).await;
        assert_eq!(status, StatusCode::OK, "admin GET {path}: {body}");
    }
}

/// The demo role keeps the ordinary configuration it had.
#[tokio::test]
async fn test_demo_still_configures_the_plant() {
    let (app, _admin, demo, key) = setup().await;
    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/screens",
        None,
        Some(&demo),
        Some(json!({"name": "Demo screen"})),
    )
    .await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/data-sources",
        Some(&key),
        None,
        Some(json!({"key": "ci_tag", "name": "ci_tag"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _) =
        send_request(&app, "GET", "/api/v1/ai/settings", None, Some(&demo), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the masked AI settings stay readable"
    );
}

/// Webhook header values and URL credentials are shown to admins only.
#[tokio::test]
async fn test_outbound_webhook_secrets_masked_for_demo() {
    let (app, admin, demo, _key) = setup().await;
    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/integration/webhooks/outbound",
        None,
        Some(&admin),
        Some(json!({
            "name": "hook",
            "url": "https://user:hunter2@hooks.example.com/in",
            "headers": "{\"Authorization\": \"Bearer s3cr3t-token\"}"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let list = |cookie: String| {
        let app = app.clone();
        async move {
            send_request(
                &app,
                "GET",
                "/api/v1/integration/webhooks/outbound",
                None,
                Some(&cookie),
                None,
            )
            .await
            .1
            .to_string()
        }
    };
    let shown = list(demo).await;
    assert!(
        !shown.contains("hunter2") && !shown.contains("s3cr3t-token"),
        "{shown}"
    );
    let shown = list(admin).await;
    assert!(shown.contains("s3cr3t-token"), "{shown}");
}

// ── SMTP: the stored password follows only the same server ──

async fn smtp_app() -> (Router, String, AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut state = seeded_admin_app_state().await;
    state.config_path = dir
        .path()
        .join("config.yaml")
        .to_string_lossy()
        .into_owned();
    let app = create_router(state.clone());
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    (app, admin, state, dir)
}

async fn put_smtp(app: &Router, admin: &str, body: Value) -> (StatusCode, Value) {
    send_request(
        app,
        "PUT",
        "/api/v1/settings/smtp",
        None,
        Some(admin),
        Some(body),
    )
    .await
}

fn smtp(host: &str, password: &str) -> Value {
    json!({
        "host": host, "port": 587, "username": "alarms@plant.example",
        "password": password, "encryption": "starttls"
    })
}

#[tokio::test]
async fn test_smtp_mask_keeps_password_only_for_same_server() {
    let (app, admin, state, _dir) = smtp_app().await;
    let (status, body) = put_smtp(&app, &admin, smtp("mail.plant.example", "real-secret")).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Same server, account and encryption: the mask keeps the password.
    let mut same = smtp("mail.plant.example", "********");
    same["from_name"] = json!("Plant alarms");
    let (status, body) = put_smtp(&app, &admin, same).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        state.smtp_config.read().await.as_ref().unwrap().password,
        "real-secret"
    );

    // Another host, port, user name or encryption with the mask (or no
    // password) is refused, and the stored settings stay as they were.
    let mut changes = vec![
        smtp("attacker.example", "********"),
        json!({"host": "attacker.example", "port": 587, "username": "alarms@plant.example", "encryption": "starttls"}),
    ];
    let mut port = smtp("mail.plant.example", "********");
    port["port"] = json!(2525);
    changes.push(port);
    let mut user = smtp("mail.plant.example", "********");
    user["username"] = json!("someone@else.example");
    changes.push(user);
    let mut enc = smtp("mail.plant.example", "********");
    enc["encryption"] = json!("none");
    changes.push(enc);
    for change in changes {
        let (status, body) = put_smtp(&app, &admin, change.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{change}: {body}");
        assert!(
            body["error"].as_str().unwrap().contains("password again"),
            "{body}"
        );
        let cfg = state.smtp_config.read().await;
        let cfg = cfg.as_ref().unwrap();
        assert_eq!(
            (cfg.host.as_str(), cfg.password.as_str()),
            ("mail.plant.example", "real-secret")
        );
    }

    // Moving to another server with the password typed again works.
    let (status, body) = put_smtp(&app, &admin, smtp("smtp.new.example", "new-secret")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cfg = state.smtp_config.read().await;
    assert_eq!(cfg.as_ref().unwrap().host, "smtp.new.example");
    assert_eq!(cfg.as_ref().unwrap().password, "new-secret");
}
