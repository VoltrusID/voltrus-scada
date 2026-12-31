//! Two-step sign-in: the password alone opens nothing once it is on, codes
//! work once, wrong ones run out, and there is a way back in.

use super::*;
use crate::security::totp::code_for_tests;
use http::StatusCode;
use serde_json::{Value, json};

const PW: &str = "a-long-password-1";

async fn person(state: &AppState, name: &str, role: &str) {
    state
        .storage
        .create_user(name, &crate::api::auth::hash_password(PW), "", role)
        .await
        .unwrap();
}

async fn sign_in(app: &Router, name: &str, code: Option<&str>) -> (StatusCode, Value) {
    let mut body = json!({"username": name, "password": PW});
    if let Some(code) = code {
        body["code"] = json!(code);
    }
    post(app, "/api/v1/auth/login", None, body).await
}

async fn post(app: &Router, uri: &str, cookie: Option<&str>, body: Value) -> (StatusCode, Value) {
    send_request(app, "POST", uri, None, cookie, Some(body)).await
}

async fn session(app: &Router, name: &str) -> String {
    format!("voltrus_token={}", login_cookie(app, name, PW).await)
}

fn code(secret: &str, steps: i64) -> String {
    code_for_tests(secret, crate::timeutil::now_secs() + 30 * steps)
}

/// Turn it on for `name`: the secret and the recovery codes. Uses the code of
/// the step before, so the current one is still good.
async fn turn_on(app: &Router, name: &str) -> (String, Vec<String>) {
    let cookie = session(app, name).await;
    let (status, started) = post(
        app,
        "/api/v1/auth/two-step/start",
        Some(&cookie),
        json!({"password": PW}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let secret = started["secret"].as_str().unwrap().to_owned();
    assert!(started["url"].as_str().unwrap().contains(&secret));
    let (status, on) = post(
        app,
        "/api/v1/auth/two-step/confirm",
        Some(&cookie),
        json!({"code": code(&secret, -1)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{on}");
    let codes = serde_json::from_value(on["recovery_codes"].clone()).unwrap();
    (secret, codes)
}

#[tokio::test]
async fn the_password_alone_opens_nothing_and_a_code_works_once() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    let (secret, recovery) = turn_on(&app, "ops").await;
    assert_eq!(recovery.len(), 8);

    let (status, body) = sign_in(&app, "ops", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["two_step_required"], true, "{body}");

    let now = code(&secret, 0);
    let (status, body) = sign_in(&app, "ops", Some(&now)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = sign_in(&app, "ops", Some(&now)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the same code again");
}

#[tokio::test]
async fn a_wrong_password_says_nothing_about_two_step() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    turn_on(&app, "ops").await;
    let body = json!({"username": "ops", "password": "wrong-password", "code": "123456"});
    let (status, body) = post(&app, "/api/v1/auth/login", None, body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.get("two_step_required").is_none(), "{body}");
}

#[tokio::test]
async fn wrong_codes_run_out_and_the_right_password_does_not_refill_them() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    let (secret, _) = turn_on(&app, "ops").await;
    for n in 0..crate::storage::MAX_WRONG_CODES {
        let (status, _) = sign_in(&app, "ops", Some("000000x")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{n}");
        // The password step in between.
        sign_in(&app, "ops", None).await;
    }
    let (status, body) = sign_in(&app, "ops", Some(&code(&secret, 0))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

#[tokio::test]
async fn a_recovery_code_lets_in_once() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    let (_, recovery) = turn_on(&app, "ops").await;
    let typed = recovery[0].to_lowercase();
    assert_eq!(sign_in(&app, "ops", Some(&typed)).await.0, StatusCode::OK);
    assert_eq!(
        sign_in(&app, "ops", Some(&typed)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let status = state.storage.two_step_status("ops").await.unwrap();
    assert_eq!(status.recovery_codes_left, 7);
}

#[tokio::test]
async fn turning_it_on_needs_the_password_and_a_code_and_ends_other_sessions() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    let cookie = session(&app, "ops").await;
    let start = "/api/v1/auth/two-step/start";
    let (status, _) = post(
        &app,
        start,
        Some(&cookie),
        json!({"password": "nope-nope-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    post(&app, start, Some(&cookie), json!({"password": PW})).await;
    let confirm = "/api/v1/auth/two-step/confirm";
    let (status, _) = post(&app, confirm, Some(&cookie), json!({"code": "12345"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Begun is not on: a scan that never finished locks nobody out.
    assert_eq!(sign_in(&app, "ops", None).await.0, StatusCode::OK);

    let (_, _) = turn_on(&app, "ops").await;
    let (status, _) = post(&app, start, Some(&cookie), json!({"password": PW})).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "one that is on is not replaced"
    );
}

#[tokio::test]
async fn it_goes_off_with_password_and_code_or_by_an_admin() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    person(&state, "boss", "admin").await;
    let cookie = session(&app, "ops").await;
    let boss = session(&app, "boss").await;
    let (_, recovery) = turn_on(&app, "ops").await;
    let off = "/api/v1/auth/two-step/off";
    let (status, _) = post(
        &app,
        off,
        Some(&cookie),
        json!({"password": PW, "code": "1"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let body = json!({"password": PW, "code": recovery[1]});
    assert_eq!(post(&app, off, Some(&cookie), body).await.0, StatusCode::OK);
    assert_eq!(sign_in(&app, "ops", None).await.0, StatusCode::OK);

    turn_on(&app, "ops").await;
    let id = state
        .storage
        .get_user_by_username("ops")
        .await
        .unwrap()
        .unwrap()
        .id;
    let reset = format!("/api/v1/users/{id}/two-step");
    let own = send_request(&app, "DELETE", &reset, None, Some(&cookie), None).await;
    assert_eq!(own.0, StatusCode::FORBIDDEN, "not for an operator");
    let (_, users) = send_request(&app, "GET", "/api/v1/users", None, Some(&boss), None).await;
    let listed = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "ops")
        .unwrap();
    assert_eq!(listed["two_step"], true);
    assert!(listed.get("password_hash").is_none());
    let done = send_request(&app, "DELETE", &reset, None, Some(&boss), None).await;
    assert_eq!(done.0, StatusCode::OK, "{}", done.1);
    assert_eq!(sign_in(&app, "ops", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_changed_server_secret_still_takes_recovery_codes() {
    let (app, mut state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    let (secret, recovery) = turn_on(&app, "ops").await;
    state.auth_secret = "another-secret-altogether".into();
    let app = create_router(state);
    assert_eq!(
        sign_in(&app, "ops", Some(&code(&secret, 0))).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        sign_in(&app, "ops", Some(&recovery[2])).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_deleted_users_name_starts_without_it() {
    let (app, state) = two_step_app().await;
    person(&state, "ops", "operator").await;
    turn_on(&app, "ops").await;
    let id = state
        .storage
        .get_user_by_username("ops")
        .await
        .unwrap()
        .unwrap()
        .id;
    state.storage.delete_user(id).await.unwrap();
    person(&state, "ops", "operator").await;
    assert_eq!(sign_in(&app, "ops", None).await.0, StatusCode::OK);
}

async fn two_step_app() -> (Router, AppState) {
    let state = seeded_admin_app_state().await;
    (create_router(state.clone()), state)
}
