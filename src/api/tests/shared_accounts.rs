//! `shared_accounts` and `login_hint`: one read-only login shared with the
//! public on a demo server.

use super::*;
use crate::api::shared_accounts::{PublicDemo, check_no_shared_admins};
use axum::body::Body;
use axum::extract::ConnectInfo;
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

const GUEST_PW: &str = "voltrus-demo";

/// Seeded admin plus `guest` (viewer, shared) and `ops` (viewer, not shared).
async fn demo_state(shared: &[&str], hint: Option<&str>) -> AppState {
    let mut state = seeded_admin_app_state().await;
    for name in ["guest", "ops"] {
        state
            .storage
            .create_user(
                name,
                &crate::api::auth::hash_password(GUEST_PW),
                "",
                "viewer",
            )
            .await
            .unwrap();
    }
    state.public_demo = Arc::new(PublicDemo {
        shared_accounts: shared.iter().map(|s| s.to_string()).collect(),
        login_hint: hint.map(str::to_string),
    });
    state
}

/// POST /auth/login from `ip`; returns the status, the body and the
/// access-token cookie (on success).
async fn login(
    app: &Router,
    username: &str,
    password: &str,
    ip: &str,
) -> (StatusCode, Value, Option<String>) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"username": username, "password": password}).to_string(),
        ))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        format!("{ip}:40000")
            .parse::<std::net::SocketAddr>()
            .unwrap(),
    ));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookie =
        extract_cookie_value(resp.headers(), "voltrus_token").map(|t| format!("voltrus_token={t}"));
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body, cookie)
}

async fn signed_in(app: &Router, username: &str, password: &str) -> String {
    let (status, body, cookie) = login(app, username, password, "10.0.0.1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    cookie.unwrap()
}

async fn change_password(app: &Router, cookie: &str, old: &str) -> (StatusCode, Value) {
    send_request(
        app,
        "POST",
        "/api/v1/auth/change-password",
        None,
        Some(cookie),
        Some(json!({"old_password": old, "new_password": "something-new-123"})),
    )
    .await
}

#[tokio::test]
async fn shared_account_cannot_change_its_password() {
    let app = create_router(demo_state(&["guest"], None).await);
    let guest = signed_in(&app, "guest", GUEST_PW).await;
    let (status, body) = change_password(&app, &guest, GUEST_PW).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["error"],
        "This is a shared demo account; its password can't be changed"
    );
    // The old password still works.
    signed_in(&app, "guest", GUEST_PW).await;

    // Another viewer is not affected.
    let ops = signed_in(&app, "ops", GUEST_PW).await;
    let (status, body) = change_password(&app, &ops, GUEST_PW).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn shared_account_cannot_change_its_preferences() {
    let app = create_router(demo_state(&["guest"], None).await);
    let guest = signed_in(&app, "guest", GUEST_PW).await;
    let ops = signed_in(&app, "ops", GUEST_PW).await;
    let writes = [
        ("/api/v1/settings/ui-theme", json!({"theme": "light"})),
        ("/api/v1/settings/ui-lang", json!({"lang": "de"})),
        ("/api/v1/shortcuts", json!({})),
        ("/api/v1/nav-shortcuts", json!({})),
    ];
    for (uri, body) in &writes {
        let (status, resp) =
            send_request(&app, "PUT", uri, None, Some(&guest), Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {resp}");
        assert!(
            resp["error"]
                .as_str()
                .unwrap()
                .contains("shared demo account"),
            "{resp}"
        );
        let (status, resp) =
            send_request(&app, "PUT", uri, None, Some(&ops), Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {resp}");
    }
    // Reading them still works.
    let (status, theme) = send_request(
        &app,
        "GET",
        "/api/v1/settings/ui-theme",
        None,
        Some(&guest),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(theme["theme"], "dark");
}

#[tokio::test]
async fn one_address_guessing_a_shared_account_does_not_block_others() {
    let app = create_router(demo_state(&["guest"], None).await);
    let mut limited = false;
    for _ in 0..6 {
        let (status, _, _) = login(&app, "guest", "wrong", "10.3.0.1").await;
        limited |= status == StatusCode::TOO_MANY_REQUESTS;
    }
    assert!(limited, "the guessing address is rate limited");
    let (status, body, _) = login(&app, "guest", GUEST_PW, "10.3.0.2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn session_reports_a_shared_account_and_never_asks_for_a_new_password() {
    let state = demo_state(&["guest"], None).await;
    state
        .storage
        .set_must_change_password("guest", true)
        .await
        .unwrap();
    let app = create_router(state);
    let (status, body, cookie) = login(&app, "guest", GUEST_PW, "10.5.0.1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["shared"], true);
    assert_eq!(body["must_change_password"], false);
    let (_, me) = send_request(
        &app,
        "GET",
        "/api/v1/auth/me",
        None,
        Some(&cookie.unwrap()),
        None,
    )
    .await;
    assert_eq!(me["shared"], true);

    let ops = signed_in(&app, "ops", GUEST_PW).await;
    let (_, me) = send_request(&app, "GET", "/api/v1/auth/me", None, Some(&ops), None).await;
    assert_eq!(me["shared"], false);
}

#[tokio::test]
async fn login_hint_is_on_the_public_providers_endpoint() {
    let hint = "Demo: sign in as guest / voltrus-demo";
    let app = create_router(demo_state(&["guest"], Some(hint)).await);
    let (status, body) =
        send_request(&app, "GET", "/api/v1/auth/providers", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["login_hint"], hint);

    let app = create_router(seeded_admin_app_state().await);
    let (_, body) = send_request(&app, "GET", "/api/v1/auth/providers", None, None, None).await;
    assert_eq!(body["login_hint"], Value::Null);
}

#[tokio::test]
async fn an_admin_in_shared_accounts_stops_the_server_and_is_never_shared() {
    let state = demo_state(&["guest", "admin"], None).await;
    let err = check_no_shared_admins(&state.storage, &state.public_demo)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("'admin'"), "{err}");
    assert!(err.contains("admin account"), "{err}");

    // A viewer, or an account that does not exist yet, is fine.
    let ok = demo_state(&["guest", "not-created-yet"], None).await;
    check_no_shared_admins(&ok.storage, &ok.public_demo)
        .await
        .unwrap();

    // Should an admin be listed anyway (promoted after startup), it keeps the
    // normal rules: it can change its password and is reported as not shared.
    let app = create_router(state);
    let admin = signed_in(&app, "admin", "admin").await;
    let (_, me) = send_request(&app, "GET", "/api/v1/auth/me", None, Some(&admin), None).await;
    assert_eq!(me["shared"], false);
    let (status, body) = change_password(&app, &admin, "admin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[test]
fn config_trims_and_limits_the_login_hint() {
    use std::io::Write;
    let load = |yaml: &str| {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(yaml.as_bytes()).unwrap();
        crate::config::load_config(f.path().to_str().unwrap())
    };

    let config =
        load("shared_accounts: [\" guest \"]\nlogin_hint: \"  Demo: guest / voltrus-demo \"\n")
            .unwrap();
    assert_eq!(config.shared_accounts, vec!["guest".to_string()]);
    assert_eq!(
        config.login_hint.as_deref(),
        Some("Demo: guest / voltrus-demo")
    );

    let config = load("login_hint: \"   \"\n").unwrap();
    assert_eq!(config.login_hint, None);
    assert!(load("").unwrap().shared_accounts.is_empty());

    let long = "x".repeat(201);
    let err = load(&format!("login_hint: \"{long}\"\n")).unwrap_err();
    assert!(format!("{err:#}").contains("at most 200"), "{err:#}");
    assert!(load(&format!("login_hint: \"{}\"\n", "x".repeat(200))).is_ok());
    assert!(load("login_hint: \"line one\\nline two\"\n").is_err());
    assert!(load("shared_accounts: [\"\"]\n").is_err());
}

/// Gap C of the public demo audit: a viewer sees the plant, not how the
/// server reaches it.
#[tokio::test]
async fn a_viewer_sees_no_metrics_page_addresses_or_host_details() {
    let state = demo_state(&["guest"], None).await;
    state
        .storage
        .create_modbus_device("plc1", "PLC 1", "10.20.30.40", 1502, 1, 1000, "big", &[])
        .await
        .unwrap();
    state
        .storage
        .create_device("plc1", "PLC 1", 0)
        .await
        .unwrap();
    let (_, api_key) = state
        .storage
        .create_api_key("scraper", "admin", None, "read", "api")
        .await
        .unwrap();
    let app = create_router(state);
    let guest = signed_in(&app, "guest", GUEST_PW).await;
    let ops = signed_in(&app, "ops", GUEST_PW).await;
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);

    for viewer in [&guest, &ops] {
        for uri in [
            "/metrics",
            "/api/v1/integration/connection-info",
            "/api/v1/networks",
        ] {
            let (status, body) = send_request(&app, "GET", uri, None, Some(viewer), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        }
        let (status, list) = send_request(
            &app,
            "GET",
            "/api/v1/modbus-devices",
            None,
            Some(viewer),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list[0]["name"], "PLC 1");
        assert!(
            list[0]["ip"].is_null() && list[0]["port"].is_null(),
            "{list}"
        );
        let (status, one) = send_request(
            &app,
            "GET",
            "/api/v1/modbus-devices/plc1",
            None,
            Some(viewer),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{one}");
        assert!(one["device"]["ip"].is_null(), "{one}");
        let (_, topology) = send_request(
            &app,
            "GET",
            "/api/v1/docs/topology",
            None,
            Some(viewer),
            None,
        )
        .await;
        assert!(!topology.to_string().contains("10.20.30.40"), "{topology}");
        let (status, system) =
            send_request(&app, "GET", "/api/v1/system", None, Some(viewer), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(system["hostname"], "");
    }

    // The admin sees all of it.
    for uri in [
        "/metrics",
        "/api/v1/integration/connection-info",
        "/api/v1/networks",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("cookie", &admin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
    }
    let (_, list) = send_request(
        &app,
        "GET",
        "/api/v1/modbus-devices",
        None,
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(list[0]["ip"], "10.20.30.40");
    assert_eq!(list[0]["port"], 1502);
    let (_, topology) = send_request(
        &app,
        "GET",
        "/api/v1/docs/topology",
        None,
        Some(&admin),
        None,
    )
    .await;
    assert!(
        topology.to_string().contains("10.20.30.40:1502"),
        "{topology}"
    );

    // A scraper with an API key still reads /metrics.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("X-API-Key", &api_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}
