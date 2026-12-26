//! `first_sign_in` on `GET /api/v1/auth/providers`: the sign-in page's help for
//! a new customer, given only on the server's own computer and only while the
//! generated admin password is unused.

use super::*;
use crate::api::shared_accounts::PublicDemo;
use axum::body::Body;
use axum::extract::ConnectInfo;
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

/// A server on its first start, and the folder that holds its database.
async fn new_server() -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::new(dir.path().join("data.db").to_str().unwrap()).unwrap();
    storage.seed_database(&[]).await.unwrap();
    let mut state = seeded_admin_app_state().await;
    state.storage = storage;
    (state, dir)
}

fn password_in(dir: &tempfile::TempDir) -> String {
    let path = dir.path().join(crate::storage::INITIAL_ADMIN_PASSWORD_FILE);
    std::fs::read_to_string(path).unwrap().trim().to_string()
}

async fn providers(state: &AppState, peer: &str, headers: &[(&str, &str)]) -> Value {
    let mut req = Request::builder().uri("/api/v1/auth/providers");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(peer.parse::<std::net::SocketAddr>().unwrap()));
    let resp = create_router(state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

const LOCAL: &str = "127.0.0.1:51000";
const LOCAL_HOST: (&str, &str) = ("host", "localhost:3000");

#[tokio::test]
async fn a_browser_on_the_server_is_told_where_the_password_is_but_not_the_password() {
    let (state, dir) = new_server().await;
    for (peer, host) in [
        (LOCAL, "localhost:3000"),
        ("[::1]:51000", "[::1]:3000"),
        ("[::ffff:127.0.0.1]:51000", "127.0.0.1:3000"),
    ] {
        let body = providers(&state, peer, &[("host", host)]).await;
        assert_eq!(body["first_sign_in"], "data_folder", "{peer} {host}");
        let text = body.to_string();
        assert!(!text.contains(&password_in(&dir)), "{text}");
        assert!(!text.contains(dir.path().to_str().unwrap()), "{text}");
    }
}

#[tokio::test]
async fn nobody_else_learns_that_the_password_is_unused() {
    let (state, _dir) = new_server().await;
    let refused: &[(&str, &[(&str, &str)])] = &[
        // Another computer, whatever it claims.
        ("192.168.1.50:51000", &[LOCAL_HOST]),
        (
            "192.168.1.50:51000",
            &[LOCAL_HOST, ("x-forwarded-for", "127.0.0.1")],
        ),
        // Through a proxy or tunnel on this computer.
        (LOCAL, &[LOCAL_HOST, ("x-forwarded-for", "203.0.113.9")]),
        (LOCAL, &[LOCAL_HOST, ("x-forwarded-for", "127.0.0.1")]),
        (LOCAL, &[LOCAL_HOST, ("x-forwarded-proto", "https")]),
        (LOCAL, &[LOCAL_HOST, ("x-real-ip", "203.0.113.9")]),
        (LOCAL, &[LOCAL_HOST, ("forwarded", "for=203.0.113.9")]),
        (LOCAL, &[LOCAL_HOST, ("cf-connecting-ip", "203.0.113.9")]),
        (LOCAL, &[LOCAL_HOST, ("via", "1.1 proxy")]),
        // By another name, or none.
        (LOCAL, &[("host", "scada.example.com")]),
        (LOCAL, &[]),
    ];
    for (peer, headers) in refused {
        let body = providers(&state, peer, headers).await;
        assert_eq!(body["first_sign_in"], Value::Null, "{peer} {headers:?}");
    }
}

#[tokio::test]
async fn the_help_goes_once_the_admin_has_chosen_a_password() {
    let (state, dir) = new_server().await;
    let password = password_in(&dir);
    let app = create_router(state.clone());
    let cookie = format!(
        "voltrus_token={}",
        login_cookie(&app, "admin", &password).await
    );
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["first_sign_in"], "data_folder", "signed in only");

    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/auth/change-password",
        None,
        Some(&cookie),
        Some(json!({"old_password": password, "new_password": "a-new-password-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["first_sign_in"], Value::Null);

    // A file that stayed behind (restored from a backup) does not bring it back.
    let file = dir.path().join(crate::storage::INITIAL_ADMIN_PASSWORD_FILE);
    std::fs::write(&file, "old").unwrap();
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["first_sign_in"], Value::Null);
}

#[tokio::test]
async fn no_help_without_the_file() {
    let (state, dir) = new_server().await;
    std::fs::remove_file(dir.path().join(crate::storage::INITIAL_ADMIN_PASSWORD_FILE)).unwrap();
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["first_sign_in"], Value::Null);
}

#[tokio::test]
async fn a_configured_hint_or_a_public_demo_shows_no_first_use_help() {
    let (mut state, _dir) = new_server().await;
    state.public_demo = Arc::new(PublicDemo {
        shared_accounts: vec![],
        login_hint: Some("Ask the control room for a login".into()),
    });
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["login_hint"], "Ask the control room for a login");
    assert_eq!(body["first_sign_in"], Value::Null);

    state.public_demo = Arc::new(PublicDemo {
        shared_accounts: vec!["guest".into()],
        login_hint: None,
    });
    let body = providers(&state, LOCAL, &[LOCAL_HOST]).await;
    assert_eq!(body["first_sign_in"], Value::Null);
}
