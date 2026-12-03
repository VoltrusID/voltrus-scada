//! Security log entries for sign-in, sign-out, password change and refused
//! requests, and the detection thresholds that raise an operator alarm.

use super::*;
use crate::security::{AuditEvent, AuditLogger, SECURITY_ALARM_SOURCE};
use axum::body::Body;
use axum::extract::ConnectInfo;
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;
use tower::ServiceExt;

async fn events(state: &AppState, event_type: &str) -> Vec<crate::models::SecurityEvent> {
    state
        .storage
        .list_security_events(Some(event_type), None, None, None, 100, 0)
        .await
        .unwrap()
}

async fn security_alarms(state: &AppState) -> Vec<crate::models::Alarm> {
    state
        .storage
        .list_alarms(None, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|a| a.source_key == SECURITY_ALARM_SOURCE)
        .collect()
}

/// POST /auth/login from `ip`: the status, the body and the Set-Cookie values.
async fn login_from(
    app: &Router,
    username: &str,
    password: &str,
    ip: &str,
) -> (StatusCode, Value, String) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"username": username, "password": password}).to_string(),
        ))
        .unwrap();
    let addr = std::net::SocketAddr::new(ip.parse().unwrap(), 40000);
    req.extensions_mut().insert(ConnectInfo(addr));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies = ["voltrus_token", "voltrus_refresh"]
        .iter()
        .filter_map(|name| {
            extract_cookie_value(resp.headers(), name).map(|v| format!("{name}={v}"))
        })
        .collect::<Vec<_>>()
        .join("; ");
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        cookies,
    )
}

async fn set_thresholds(state: &AppState, t: crate::models::SecurityThresholds) {
    state.storage.update_security_thresholds(&t).await.unwrap();
    state.intrusion_detector.reload_thresholds();
}

#[tokio::test]
async fn sign_in_and_sign_out_are_logged_but_a_refresh_is_not() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let (status, body, cookies) = login_from(&app, "admin", "admin", "10.1.2.3").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let signed_in = events(&state, "login_success").await;
    assert_eq!(signed_in.len(), 1);
    assert_eq!(signed_in[0].username.as_deref(), Some("admin"));
    assert_eq!(signed_in[0].source_ip.as_deref(), Some("10.1.2.3"));

    let (status, _) = send_request(
        &app,
        "POST",
        "/api/v1/auth/refresh",
        None,
        Some(&cookies),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        events(&state, "login_success").await.len(),
        1,
        "a refresh is no sign-in"
    );

    let (status, _) = send_request(
        &app,
        "POST",
        "/api/v1/auth/logout",
        None,
        Some(&cookies),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let out = events(&state, "logout").await;
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].username.as_deref(), Some("admin"));

    // Signing out without a session logs nothing.
    let (status, _) = send_request(&app, "POST", "/api/v1/auth/logout", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(events(&state, "logout").await.len(), 1);
}

fn drain(rx: &mut Receiver<AuditEvent>) -> Vec<AuditEvent> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test]
async fn a_self_service_password_change_is_audited() {
    let mut state = seeded_admin_app_state().await;
    let (logger, mut rx) = AuditLogger::new();
    state.audit_logger = logger;
    let app = create_router(state);
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/auth/change-password",
        None,
        Some(&cookie),
        Some(json!({"old_password": "admin", "new_password": "a-new-password-9"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = drain(&mut rx);
    let entry = entries
        .iter()
        .find(|e| e.action == "change_password")
        .expect("audit entry");
    assert_eq!(entry.username, "admin");
    assert_eq!(entry.resource, "user:admin");
}

#[tokio::test]
async fn a_refused_route_is_logged_once_a_minute_per_user_and_route() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let admin = format!("voltrus_token={}", admin_cookie(&app).await);
    create_user_via_api(&app, &admin, "viewer1", "viewer").await;
    let viewer = format!(
        "voltrus_token={}",
        login_cookie(&app, "viewer1", USER_PASSWORD).await
    );
    for _ in 0..3 {
        let (status, _) =
            send_request(&app, "GET", "/api/v1/audit", None, Some(&viewer), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let denied = events(&state, "access_denied").await;
    assert_eq!(denied.len(), 1, "{denied:?}");
    assert_eq!(denied[0].username.as_deref(), Some("viewer1"));
    let details = denied[0].details.as_deref().unwrap();
    assert!(details.contains("GET /api/v1/audit"), "{details}");
    assert!(details.contains("role viewer"), "{details}");

    // Another route is its own entry.
    let (status, _) = send_request(&app, "GET", "/api/v1/users", None, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(events(&state, "access_denied").await.len(), 2);
}

#[tokio::test]
async fn failed_sign_ins_over_the_threshold_raise_one_alarm() {
    let state = seeded_admin_app_state().await;
    set_thresholds(
        &state,
        crate::models::SecurityThresholds {
            failed_login_threshold: 3,
            failed_login_window_secs: 60,
            ..Default::default()
        },
    )
    .await;
    let app = create_router(state.clone());
    for _ in 0..4 {
        let (status, _, _) = login_from(&app, "admin", "wrong", "198.51.100.7").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let crossed = events(&state, "failed_login_threshold").await;
    // Once for the address, once for the account; the fourth adds nothing.
    assert_eq!(crossed.len(), 2, "{crossed:?}");
    assert!(crossed.iter().all(|e| e.severity == "critical"));
    assert!(
        crossed
            .iter()
            .any(|e| e.source_ip.as_deref() == Some("198.51.100.7"))
    );
    assert!(
        crossed
            .iter()
            .any(|e| e.username.as_deref() == Some("admin"))
    );
    let alarms = security_alarms(&state).await;
    assert_eq!(alarms.len(), 1, "one alarm per kind and minute");
    assert_eq!(alarms[0].alarm_type, "event");
    assert!(
        alarms[0].message.contains("failed sign-ins"),
        "{}",
        alarms[0].message
    );
    assert!(
        !alarms[0].message.contains("admin"),
        "the alarm names no account"
    );
}

#[tokio::test]
async fn unauthorised_requests_over_the_threshold_raise_an_alarm() {
    let state = seeded_admin_app_state().await;
    set_thresholds(
        &state,
        crate::models::SecurityThresholds {
            suspicious_401_threshold: 3,
            suspicious_401_window_secs: 60,
            ..Default::default()
        },
    )
    .await;
    let app = create_router(state.clone());
    for _ in 0..2 {
        let (status, _) = send_request(&app, "GET", "/api/v1/live", None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert!(events(&state, "auth_401_threshold").await.is_empty());
    assert!(security_alarms(&state).await.is_empty());
    let (status, _) = send_request(&app, "GET", "/api/v1/live", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(events(&state, "auth_401_threshold").await.len(), 1);
    assert_eq!(events(&state, "auth_401").await.len(), 3);
    assert_eq!(security_alarms(&state).await.len(), 1);
}

#[tokio::test]
async fn rate_limited_requests_over_the_threshold_raise_an_alarm() {
    let state = seeded_admin_app_state().await;
    set_thresholds(
        &state,
        crate::models::SecurityThresholds {
            rate_limit_threshold: 2,
            rate_limit_window_secs: 60,
            ..Default::default()
        },
    )
    .await;
    let app = create_router(state.clone());
    let ip = "203.0.113.20";
    let mut limited = 0;
    for _ in 0..(crate::security::LOGIN_MAX_ATTEMPTS + 2) {
        let (status, _, _) = login_from(&app, "admin", "wrong", ip).await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            limited += 1;
        }
    }
    assert_eq!(limited, 2);
    let crossed = events(&state, "rate_limit_threshold").await;
    assert_eq!(crossed.len(), 1, "{crossed:?}");
    assert_eq!(crossed[0].source_ip.as_deref(), Some(ip));
    let alarms = security_alarms(&state).await;
    assert!(
        alarms.iter().any(|a| a.message.contains("rate-limited")),
        "{alarms:?}"
    );
}

#[tokio::test]
async fn health_names_devices_only_to_a_signed_in_caller() {
    let state = seeded_admin_app_state().await;
    seed_cache(&state.cache).await;
    let app = create_router(state);
    let (status, body) = send_request(&app, "GET", "/api/v1/health", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok"}));

    // A forged or expired session gets the same.
    let (_, body) = send_request(
        &app,
        "GET",
        "/api/v1/health",
        None,
        Some("voltrus_token=bogus"),
        None,
    )
    .await;
    assert_eq!(body, json!({"status": "ok"}));

    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) =
        send_request(&app, "GET", "/api/v1/health", None, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert!(body["devices"]["plts_1"].is_string(), "{body}");
}
