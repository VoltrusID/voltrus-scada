//! Custom web pages: page tokens, the live WebSocket, the served modules
//! (docs/custom-web-ui.md).

use super::*;
use crate::tag_api::{TagSnapshot, TagValue};
use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn app_with_users() -> (Router, AppState) {
    let state = seeded_admin_app_state().await;
    for (name, role) in [("olivia", "operator"), ("victor", "viewer")] {
        let hash = crate::api::auth::hash_password("password-123");
        state
            .storage
            .create_user(name, &hash, "", role)
            .await
            .unwrap();
    }
    state
        .storage
        .create_data_source(
            "dev1.speed",
            "Speed",
            "rpm",
            "#fff",
            0.0,
            100.0,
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
        .unwrap();
    (create_router(state.clone()), state)
}

async fn cookie(app: &Router, username: &str) -> String {
    let password = if username == "admin" {
        "admin"
    } else {
        "password-123"
    };
    format!(
        "voltrus_token={}",
        login_cookie(app, username, password).await
    )
}

async fn token(app: &Router, username: &str, query: &str) -> (StatusCode, Value) {
    let c = cookie(app, username).await;
    send_request(
        app,
        "POST",
        &format!("/api/v1/live/token{query}"),
        None,
        Some(&c),
        None,
    )
    .await
}

fn snapshot(values: &[(&str, i64, f64)]) -> TagSnapshot {
    TagSnapshot::from_pairs(values.iter().map(|(k, id, v)| {
        (
            k.to_string(),
            TagValue {
                id: *id,
                value: *v,
                status: "normal",
                quality: crate::quality::Quality::Good,
                ts_ms: Some(1_765_400_000_000),
            },
        )
    }))
}

#[tokio::test]
async fn tokens_follow_the_role_and_admins_get_none() {
    let (app, _) = app_with_users().await;
    let (status, body) = token(&app, "admin", "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "admin_refused");

    let (status, body) = token(&app, "olivia", "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["can_write"], true);
    assert!(body["token"].as_str().unwrap().starts_with("vlt1."));

    let (_, body) = token(&app, "olivia", "?read_only=true").await;
    assert_eq!(body["can_write"], false);

    let (_, body) = token(&app, "victor", "").await;
    assert_eq!(body["can_write"], false);
    assert_eq!(body["role"], "viewer");

    let (status, _) = send_request(&app, "POST", "/api/v1/live/token", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_page_token_is_not_a_session() {
    let (app, _) = app_with_users().await;
    let (_, body) = token(&app, "olivia", "").await;
    let page = body["token"].as_str().unwrap();
    let (status, _) = send_request(
        &app,
        "GET",
        "/api/v1/data-sources",
        None,
        Some(&format!("voltrus_token={page}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn modules_and_listing_are_served() {
    let (app, _) = app_with_users().await;
    for path in ["/custom/voltrus-live.js", "/custom/voltrus-components.js"] {
        let res = tower::ServiceExt::oneshot(
            app.clone(),
            http::Request::builder()
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/javascript")
        );
        assert!(res.headers().contains_key("content-security-policy"));
    }
    let res = tower::ServiceExt::oneshot(
        app.clone(),
        http::Request::builder()
            .uri("/custom/")
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = tower::ServiceExt::oneshot(
        app,
        http::Request::builder()
            .uri("/custom/..%2FCargo.toml")
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(app: Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    addr
}

async fn open(addr: std::net::SocketAddr, token: &str) -> (Ws, Value) {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/live/ws"))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type": "hello", "token": token, "version": 1}).to_string(),
    ))
    .await
    .unwrap();
    let first = next(&mut ws).await;
    (ws, first)
}

/// The next JSON message, skipping heartbeats.
async fn next(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
            .await
            .expect("a message in time")
            .expect("open socket")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if v["type"] != "heartbeat" {
                return v;
            }
        }
    }
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

#[tokio::test]
async fn live_socket_snapshot_then_only_changes() {
    let (app, state) = app_with_users().await;
    let (_, body) = token(&app, "olivia", "").await;
    let page = body["token"].as_str().unwrap().to_string();
    let id = state.storage.list_data_sources(None).await.unwrap()[0].id;
    state.ws_manager.publish_tags(snapshot(&[
        ("dev1.speed", id, 12.5),
        ("dev1.other", 99, 1.0),
    ]));
    let addr = serve(app).await;

    let (mut ws, welcome) = open(addr, &page).await;
    assert_eq!(welcome["type"], "welcome", "{welcome}");
    assert_eq!(welcome["can_write"], true);
    assert_eq!(welcome["user"], "olivia");

    send(
        &mut ws,
        json!({"type": "subscribe", "id": "s1", "tags": ["dev1.speed", "nope"]}),
    )
    .await;
    let snap = next(&mut ws).await;
    assert_eq!(snap["type"], "snapshot", "{snap}");
    assert_eq!(snap["values"]["dev1.speed"]["v"], 12.5);
    assert_eq!(snap["meta"]["dev1.speed"]["unit"], "rpm");
    assert_eq!(snap["meta"]["dev1.speed"]["max"], 100.0);
    assert!(snap["meta"]["dev1.speed"]["limits"].is_object());
    assert!(
        snap["meta"]["dev1.speed"]
            .get("history_silence_ms")
            .is_some()
    );
    let err = next(&mut ws).await;
    assert_eq!(err["code"], "unknown_tags");
    assert_eq!(err["tags"], json!(["nope"]));

    // Another tag changes too, but only the subscribed one that changed goes out.
    state.ws_manager.publish_tags(snapshot(&[
        ("dev1.speed", id, 13.0),
        ("dev1.other", 99, 2.0),
    ]));
    let upd = next(&mut ws).await;
    assert_eq!(upd["type"], "update", "{upd}");
    assert_eq!(upd["values"].as_object().unwrap().len(), 1);
    assert_eq!(upd["values"]["dev1.speed"]["v"], 13.0);

    // The tag is not writable: refused by its write policy, with the request id.
    send(
        &mut ws,
        json!({"type": "write", "req": "r1", "tag": "dev1.speed", "value": 5}),
    )
    .await;
    let res = next(&mut ws).await;
    assert_eq!(res["type"], "write_result", "{res}");
    assert_eq!(res["req"], "r1");
    assert_eq!(res["status"], "rejected");
    assert_eq!(res["code"], "not_writable");

    // get and find: the same tag API as scripts (docs/scripting.md).
    send(
        &mut ws,
        json!({"type": "get", "req": "g1", "tags": ["dev1.speed", "nope"]}),
    )
    .await;
    let got = next(&mut ws).await;
    assert_eq!(got["type"], "values", "{got}");
    assert_eq!(got["values"]["dev1.speed"]["v"], 13.0);
    assert_eq!(got["values"]["nope"], Value::Null);
    send(
        &mut ws,
        json!({"type": "find", "req": "f1", "query": {"key": "dev1.*"}}),
    )
    .await;
    let found = next(&mut ws).await;
    assert_eq!(found["type"], "found", "{found}");
    assert_eq!(found["tags"][0]["key"], "dev1.speed");
    assert_eq!(found["tags"][0]["unit"], "rpm");
    send(
        &mut ws,
        json!({"type": "subscribe", "id": "q", "query": {"device": "dev1"}}),
    )
    .await;
    let snap = next(&mut ws).await;
    assert_eq!(snap["type"], "snapshot", "{snap}");
    assert_eq!(snap["id"], "q");
    assert_eq!(snap["values"]["dev1.speed"]["v"], 13.0);

    send(&mut ws, json!({"type": "ping"})).await;
    assert_eq!(next(&mut ws).await["type"], "pong");
    send(&mut ws, json!({"type": "dpConnect"})).await;
    assert_eq!(next(&mut ws).await["code"], "bad_message");
}

#[tokio::test]
async fn read_only_pages_cannot_write_and_bad_tokens_are_closed() {
    let (app, state) = app_with_users().await;
    let (_, body) = token(&app, "victor", "").await;
    let page = body["token"].as_str().unwrap().to_string();
    let id = state.storage.list_data_sources(None).await.unwrap()[0].id;
    state
        .ws_manager
        .publish_tags(snapshot(&[("dev1.speed", id, 1.0)]));
    let addr = serve(app).await;

    let (mut ws, welcome) = open(addr, &page).await;
    assert_eq!(welcome["can_write"], false);
    send(
        &mut ws,
        json!({"type": "write", "req": "w", "tag": "dev1.speed", "value": 5}),
    )
    .await;
    let res = next(&mut ws).await;
    assert_eq!(res["code"], "read_only", "{res}");
    send(
        &mut ws,
        json!({"type": "ack_alarm", "req": "a", "alarm": 1}),
    )
    .await;
    let res = next(&mut ws).await;
    assert_eq!(res["type"], "ack_result");
    assert_eq!(res["code"], "read_only");

    let (_, err) = open(addr, "vlt1.forged.token").await;
    assert_eq!(err["code"], "unauthorized");
}

#[tokio::test]
async fn foreign_origins_are_refused() {
    let (app, _) = app_with_users().await;
    let addr = serve(app).await;
    let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{addr}/api/v1/live/ws"),
    )
    .unwrap();
    req.headers_mut()
        .insert("origin", "https://evil.example".parse().unwrap());
    let err = tokio_tungstenite::connect_async(req).await.unwrap_err();
    assert!(err.to_string().contains("403"), "{err}");
}
