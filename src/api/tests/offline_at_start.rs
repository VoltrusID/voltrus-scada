//! A device that is already off when the server starts: a client that connects
//! afterwards is told so at once, as when the device stops later.

use super::*;
use crate::models::DeviceStatus;
use crate::ws_types::{ClientMessage, ServerMessage, TagUpdateEntry};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Tags `plc.temp` of the device that is off, `new.temp` of one not tried
/// yet, and the live broadcaster running.
async fn started() -> (AppState, std::net::SocketAddr, String) {
    let mut state = seeded_admin_app_state().await;
    // The cache reports device links to the clients, as in the server.
    state.cache = state
        .cache
        .clone()
        .with_ws_manager(state.ws_manager.clone());
    for device in ["plc", "new"] {
        state
            .storage
            .create_data_source(
                &format!("{device}.temp"),
                "Temp",
                "",
                "",
                0.0,
                100.0,
                0.0,
                0.0,
                0.0,
                0,
                1,
                "modbus",
                "{}",
                device,
                None,
                "gauge",
            )
            .await
            .unwrap();
    }
    crate::api::stream::spawn_data_broadcaster(
        state.cache.clone(),
        state.storage.clone(),
        Some(state.ws_manager.clone()),
    );
    // The poller's first attempt fails before anyone looks.
    tokio::task::yield_now().await;
    state.cache.set_status("plc", DeviceStatus::Offline).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let app = create_router(state.clone());
    let token = login_cookie(&app, "admin", "admin").await;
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
    (state, addr, token)
}

/// Sign in as the native console does.
async fn connect(addr: std::net::SocketAddr, token: String) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/ws"))
        .await
        .unwrap();
    let auth = rmp_serde::to_vec_named(&ClientMessage::Auth { token }).unwrap();
    ws.send(Message::binary(auth)).await.unwrap();
    ws
}

/// What the client knows once `done` says it is enough: device links and the
/// last update of each tag. No device does anything meanwhile.
async fn until(
    ws: &mut Ws,
    what: &str,
    done: impl Fn(&HashMap<String, bool>, &HashMap<String, TagUpdateEntry>) -> bool,
) -> (HashMap<String, bool>, HashMap<String, TagUpdateEntry>) {
    let (mut links, mut tags) = (HashMap::new(), HashMap::new());
    let wait = async {
        while !done(&links, &tags) {
            let Message::Binary(bytes) = ws.next().await.unwrap().unwrap() else {
                continue;
            };
            match rmp_serde::from_slice(&bytes).unwrap() {
                ServerMessage::DeviceStatus {
                    device_id, online, ..
                } => {
                    links.insert(device_id, online);
                }
                ServerMessage::TagUpdateBatch { updates } => {
                    tags.extend(updates.into_iter().map(|u| (u.tag_id.clone(), u)));
                }
                _ => {}
            }
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(3), wait).await;
    assert!(in_time.is_ok(), "{what}: got {links:?} and {tags:?}");
    (links, tags)
}

#[tokio::test]
async fn a_client_learns_at_once_that_a_device_was_off_at_the_start() {
    let (state, addr, token) = started().await;
    let mut ws = connect(addr, token).await;
    let (links, tags) = until(&mut ws, "link and tags", |links, tags| {
        !links.is_empty() && tags.len() == 2
    })
    .await;
    assert_eq!(links, HashMap::from([("plc".to_string(), false)]));
    let off = &tags["plc.temp"];
    assert!(off.value.is_nan());
    assert_eq!(off.quality, "offline");
    assert_eq!(off.data_quality.as_deref(), Some("bad_comm_failure"));
    let untried = &tags["new.temp"];
    assert!(untried.value.is_nan());
    assert_eq!(untried.data_quality.as_deref(), Some("bad_no_value"));

    // It comes back: online with a good value.
    state
        .cache
        .update("plc", HashMap::from([("temp".into(), 21.5)]), false)
        .await;
    let (links, tags) = until(&mut ws, "recovery", |links, tags| {
        links.contains_key("plc") && tags.contains_key("plc.temp")
    })
    .await;
    assert!(links["plc"]);
    assert_eq!(tags["plc.temp"].value, 21.5);
    assert_eq!(tags["plc.temp"].quality, "normal");
    assert_eq!(tags["plc.temp"].data_quality.as_deref(), Some("good"));
}

/// A tag its answering device does not give is not called offline.
#[tokio::test]
async fn a_tag_an_answering_device_does_not_give_has_no_value_yet() {
    let (state, addr, token) = started().await;
    state
        .cache
        .update("new", HashMap::from([("other".into(), 1.0)]), false)
        .await;
    let mut ws = connect(addr, token).await;
    let (links, tags) = until(&mut ws, "link and tags", |links, tags| {
        links.len() == 2 && tags.len() == 2
    })
    .await;
    assert!(links["new"]);
    assert_eq!(
        tags["new.temp"].data_quality.as_deref(),
        Some("bad_no_value")
    );
}
