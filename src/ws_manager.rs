use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use dashmap::DashMap;
use tokio::sync::mpsc::{self, Receiver, Sender};

use crate::tag_api::TagSnapshot;
use crate::ws_types::ServerMessage;

const WS_CHANNEL_CAPACITY: usize = 64;

/// Pre-encoded WS frame. Cheap to clone (Arc reference bump).
#[derive(Clone, Debug)]
pub enum WsFrame {
    /// A pre-encoded MessagePack binary frame (zero-copy clone via Bytes).
    Binary(Bytes),
    /// A message that needs per-connection filtering (tag subscription check).
    /// Will be encoded by the WS handler before sending.
    Message(ServerMessage),
}

/// Per-connection state.
struct WsConnection {
    user_id: String,
    permissions: Vec<String>,
    subscribed_tags: HashSet<String>,
    subscribe_all: bool,
    tx: Sender<WsFrame>,
}

/// Tracks all active WebSocket connections, their subscriptions, and
/// provides broadcast helpers for pushing messages to the right set of peers.
pub struct WsManager {
    connections: DashMap<String, WsConnection>,
    /// Command id to the connection that submitted it over the WebSocket. Until the
    /// command reaches a final state that connection is not sent the queue's
    /// intermediate acknowledgements (`sent`, `queued`): clients of the original
    /// direct write take the first acknowledgement of their command id as its
    /// outcome, so the first one they see has to be the final one.
    origins: DashMap<String, String>,
    /// Every alarm message also goes here, for server-side listeners (flows
    /// with an alarm trigger).
    alarm_events: tokio::sync::broadcast::Sender<ServerMessage>,
    /// Bumped when a connection opens or changes what it subscribes to: the
    /// live broadcaster sends only changed tags, so it sends every tag once
    /// after this moves, at once (see `api::stream`): with every device
    /// offline nothing else would wake it for the new client.
    generation: tokio::sync::watch::Sender<u64>,
    /// The latest value of every tag, for scripts that subscribe to tags and
    /// other consumers of the tag API (`crate::tag_api`). Published by the data
    /// broadcaster while `tag_consumers` is above zero; a slow consumer skips to
    /// the newest one.
    live: tokio::sync::watch::Sender<Arc<TagSnapshot>>,
    tag_consumers: AtomicUsize,
    /// Every command acknowledgement, for listeners outside the MessagePack
    /// sockets.
    command_events: tokio::sync::broadcast::Sender<ServerMessage>,
}

/// Whether a command status is final: nothing follows it.
fn is_final_status(status: &str) -> bool {
    matches!(status, "acked" | "failed" | "expired" | "cancelled")
}

impl std::fmt::Debug for WsManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsManager")
            .field("connection_count", &self.connections.len())
            .finish()
    }
}

impl WsManager {
    pub fn new() -> Self {
        Self {
            connections: DashMap::new(),
            origins: DashMap::new(),
            alarm_events: tokio::sync::broadcast::channel(256).0,
            generation: tokio::sync::watch::channel(0).0,
            live: tokio::sync::watch::channel(Arc::new(TagSnapshot::default())).0,
            tag_consumers: AtomicUsize::new(0),
            command_events: tokio::sync::broadcast::channel(256).0,
        }
    }

    // ── Tag API consumers (crate::tag_api) ─────────────────────────────

    /// Count a tag consumer in; the guard counts it out when dropped.
    pub fn tag_consumer(self: &Arc<Self>) -> TagConsumerGuard {
        self.tag_consumers.fetch_add(1, Ordering::Relaxed);
        TagConsumerGuard(self.clone())
    }

    /// Consumers counted in.
    pub fn tag_consumer_count(&self) -> usize {
        self.tag_consumers.load(Ordering::Relaxed)
    }

    /// Publish the latest values to the consumers.
    pub fn publish_tags(&self, snapshot: TagSnapshot) {
        self.live.send_replace(Arc::new(snapshot));
    }

    /// The latest published values, and a receiver that wakes on the next.
    pub fn tag_receiver(&self) -> tokio::sync::watch::Receiver<Arc<TagSnapshot>> {
        self.live.subscribe()
    }

    /// Every command acknowledgement from now on.
    pub fn subscribe_command_events(&self) -> tokio::sync::broadcast::Receiver<ServerMessage> {
        self.command_events.subscribe()
    }

    /// Note that `conn_id` submitted command `command_id`, so its final acknowledgement is
    /// the first one that connection receives for it (see `origins`).
    pub fn expect_final_ack(&self, command_id: &str, conn_id: &str) {
        self.origins
            .insert(command_id.to_string(), conn_id.to_string());
    }

    /// Stop holding back intermediate acknowledgements of a command (it was refused after all).
    pub fn forget_command(&self, command_id: &str) {
        self.origins.remove(command_id);
    }

    /// Register a new connection. Returns the receiver half that the WS handler
    /// task will poll for outgoing messages.
    pub fn connect(
        &self,
        conn_id: String,
        user_id: String,
        permissions: Vec<String>,
    ) -> Receiver<WsFrame> {
        let (tx, rx) = mpsc::channel(WS_CHANNEL_CAPACITY);
        self.connections.insert(
            conn_id,
            WsConnection {
                user_id,
                permissions,
                subscribed_tags: HashSet::new(),
                subscribe_all: false,
                tx,
            },
        );
        self.bump_generation();
        rx
    }

    /// Changes whenever a connection opens or (re)subscribes; see `generation`.
    pub fn generation(&self) -> u64 {
        *self.generation.borrow()
    }

    /// Wakes when [`Self::generation`] moves.
    pub fn generation_receiver(&self) -> tokio::sync::watch::Receiver<u64> {
        self.generation.subscribe()
    }

    fn bump_generation(&self) {
        self.generation.send_modify(|g| *g += 1);
    }

    /// Remove a connection. Returns `true` if the connection existed.
    pub fn disconnect(&self, conn_id: &str) -> bool {
        self.origins.retain(|_, origin| origin != conn_id);
        self.connections.remove(conn_id).is_some()
    }

    /// Subscribe a connection to specific tag keys.
    pub fn subscribe(&self, conn_id: &str, tag_ids: &[String]) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribed_tags.extend(tag_ids.iter().cloned());
        }
        self.bump_generation();
    }

    /// Unsubscribe a connection from specific tag keys.
    pub fn unsubscribe(&self, conn_id: &str, tag_ids: &[String]) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            for tag in tag_ids {
                conn.subscribed_tags.remove(tag);
            }
        }
    }

    /// Toggle subscribe-all mode. When enabled, the connection receives every
    /// tag update regardless of its per-tag subscriptions.
    pub fn subscribe_all(&self, conn_id: &str, enabled: bool) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribe_all = enabled;
        }
        self.bump_generation();
    }

    /// Check whether a connection has a given permission string.
    pub fn has_permission(&self, conn_id: &str, permission: &str) -> bool {
        self.connections
            .get(conn_id)
            .map(|conn| conn.permissions.iter().any(|p| p == permission))
            .unwrap_or(false)
    }

    // ── Broadcast helpers ──────────────────────────────────────────────

    /// Encode a message to MessagePack into a reusable buffer, then broadcast
    /// the shared bytes to all connections.
    pub fn broadcast_preencoded_with_buf(&self, msg: &ServerMessage, buf: &mut Vec<u8>) {
        buf.clear();
        let mut se = rmp_serde::Serializer::new(&mut *buf).with_struct_map();
        if serde::Serialize::serialize(msg, &mut se).is_err() {
            return;
        }
        let frame = WsFrame::Binary(Bytes::copy_from_slice(buf));
        self.send_frame_to_all(frame);
    }

    /// Encode a message to MessagePack once, then broadcast the shared
    /// bytes to all connections. Zero-copy per connection (Bytes is Arc-backed).
    pub fn broadcast_preencoded(&self, msg: &ServerMessage) {
        let mut buf = Vec::new();
        self.broadcast_preencoded_with_buf(msg, &mut buf);
    }

    /// Broadcast a single tag update to every connection that is subscribed to the
    /// tag or has `subscribe_all` enabled.
    pub fn broadcast_tag_update(&self, tag_id: &str, msg: ServerMessage) {
        let frame = WsFrame::Message(msg);
        let mut stale = Vec::new();
        for mut entry in self.connections.iter_mut() {
            let conn = entry.value_mut();
            if conn.subscribe_all || conn.subscribed_tags.contains(tag_id) {
                match conn.tx.try_send(frame.clone()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        stale.push(entry.key().clone());
                    }
                    Err(mpsc::error::TrySendError::Full(_)) => {}
                }
            }
        }
        for id in stale {
            self.connections.remove(&id);
        }
    }

    /// Broadcast an alarm message to all connections.
    pub fn broadcast_alarm(&self, msg: ServerMessage) {
        self.broadcast_preencoded(&msg);
        let _ = self.alarm_events.send(msg);
    }

    /// Alarm raised (`Alarm`) and state change (`AlarmUpdate`) messages, as
    /// they are broadcast.
    pub fn subscribe_alarm_events(&self) -> tokio::sync::broadcast::Receiver<ServerMessage> {
        self.alarm_events.subscribe()
    }

    /// Tell every connection that `changes` moved to a new state: one
    /// `AlarmUpdate` per alarm. `actor` is the user behind it, `None` for the
    /// system.
    pub fn broadcast_alarm_updates(
        &self,
        event: &str,
        actor: Option<&str>,
        changes: &[crate::models::AlarmTransition],
    ) {
        let ts = crate::timeutil::now_secs();
        for change in changes {
            self.broadcast_alarm(ServerMessage::AlarmUpdate {
                alarm_id: change.alarm_id,
                tag_id: change.source_key.clone(),
                event: event.to_string(),
                state: change.state.clone(),
                actor: actor.map(str::to_string),
                ts,
            });
        }
    }

    /// Broadcast HA status to all connected clients.
    pub fn broadcast_ha_status(&self, msg: ServerMessage) {
        self.broadcast_preencoded(&msg);
    }

    /// Broadcast a command acknowledgement to all connections.
    ///
    /// The connection that submitted the command over the WebSocket gets only its final
    /// acknowledgement (`acked`, `failed`, `expired`, `cancelled`); everyone else gets all.
    pub fn broadcast_command_ack(&self, msg: ServerMessage) {
        if self.command_events.receiver_count() > 0 {
            let _ = self.command_events.send(msg.clone());
        }
        if let ServerMessage::CommandAck {
            command_id, status, ..
        } = &msg
        {
            if is_final_status(status) {
                self.origins.remove(command_id);
            } else if let Some(origin) = self.origins.get(command_id).map(|o| o.clone()) {
                let mut buf = Vec::new();
                let mut se = rmp_serde::Serializer::new(&mut buf).with_struct_map();
                if serde::Serialize::serialize(&msg, &mut se).is_ok() {
                    self.send_frame_to_all_except(WsFrame::Binary(Bytes::from(buf)), &origin);
                }
                return;
            }
        }
        self.broadcast_preencoded(&msg);
    }

    /// Send a message to one connection only. Returns `false` when the
    /// connection is gone or its queue is full.
    pub fn send_to(&self, conn_id: &str, msg: ServerMessage) -> bool {
        let Some(conn) = self.connections.get(conn_id) else {
            return false;
        };
        conn.tx.try_send(WsFrame::Message(msg)).is_ok()
    }

    /// Broadcast a device-status change to all connections.
    pub fn broadcast_device_status(&self, msg: ServerMessage) {
        self.broadcast_preencoded(&msg);
    }

    /// Whether a connection is open.
    pub fn has_connection(&self, conn_id: &str) -> bool {
        self.connections.contains_key(conn_id)
    }

    /// Current number of active connections.
    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    // ── Internal ───────────────────────────────────────────────────────

    fn send_frame_to_all(&self, frame: WsFrame) {
        self.send_frame_to_all_except(frame, "");
    }

    fn send_frame_to_all_except(&self, frame: WsFrame, except: &str) {
        let mut stale = Vec::new();
        for mut entry in self.connections.iter_mut() {
            if entry.key() == except {
                continue;
            }
            match entry.value_mut().tx.try_send(frame.clone()) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    stale.push(entry.key().clone());
                }
                Err(mpsc::error::TrySendError::Full(_)) => {}
            }
        }
        for id in stale {
            self.connections.remove(&id);
        }
    }
}

/// Counts a tag consumer while it is held (see [`WsManager::tag_consumer`]).
pub struct TagConsumerGuard(Arc<WsManager>);

impl Drop for TagConsumerGuard {
    fn drop(&mut self) {
        self.0.tag_consumers.fetch_sub(1, Ordering::Relaxed);
    }
}

// ── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: create a WsManager and connect a test connection.
    fn make_manager_and_connect(
        conn_id: &str,
        user_id: &str,
        permissions: Vec<&str>,
    ) -> (WsManager, Receiver<WsFrame>) {
        let mgr = WsManager::new();
        let rx = mgr.connect(
            conn_id.to_string(),
            user_id.to_string(),
            permissions.iter().map(|s| s.to_string()).collect(),
        );
        (mgr, rx)
    }

    #[test]
    fn test_connect_disconnect() {
        let mgr = WsManager::new();
        assert_eq!(mgr.connection_count(), 0);

        let _rx = mgr.connect(
            "c1".to_string(),
            "user1".to_string(),
            vec!["read".to_string()],
        );
        assert_eq!(mgr.connection_count(), 1);

        assert!(mgr.disconnect("c1"));
        assert_eq!(mgr.connection_count(), 0);
        assert!(!mgr.disconnect("c1")); // already gone
    }

    #[tokio::test]
    async fn test_subscribe_unsubscribe() {
        let mgr = WsManager::new();
        let _rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);

        mgr.subscribe("c1", &["tag_a".to_string(), "tag_b".to_string()]);

        // Sending a broadcast for an unsubscribed tag should not deliver.
        mgr.broadcast_tag_update(
            "tag_z",
            ServerMessage::TagUpdate {
                tag_id: "tag_z".to_string(),
                value: 1.0,
                quality: "good".to_string(),
                ts: 0,
                simulated: false,
                data_quality: None,
                ts_ms: None,
            },
        );

        // Sending for a subscribed tag should deliver (we verify via subscribe_all next).
        // For now just check disconnect removes it.
        mgr.disconnect("c1");
        assert_eq!(mgr.connection_count(), 0);
    }

    #[tokio::test]
    async fn test_subscribe_all() {
        let mgr = WsManager::new();
        let mut rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);

        // Without subscribe_all, a broadcast for an unknown tag should not arrive.
        mgr.broadcast_tag_update(
            "tag_x",
            ServerMessage::TagUpdate {
                tag_id: "tag_x".to_string(),
                value: 1.0,
                quality: "good".to_string(),
                ts: 0,
                simulated: false,
                data_quality: None,
                ts_ms: None,
            },
        );
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));

        // Enable subscribe_all
        mgr.subscribe_all("c1", true);

        mgr.broadcast_tag_update(
            "tag_x",
            ServerMessage::TagUpdate {
                tag_id: "tag_x".to_string(),
                value: 2.0,
                quality: "good".to_string(),
                ts: 1,
                simulated: false,
                data_quality: None,
                ts_ms: None,
            },
        );
        match rx.try_recv() {
            Ok(WsFrame::Message(ServerMessage::TagUpdate { value, .. })) => {
                assert!((value - 2.0).abs() < f64::EPSILON)
            }
            other => panic!("expected TagUpdate with value 2.0, got {:?}", other),
        }
    }

    #[test]
    fn test_has_permission() {
        let mgr = WsManager::new();
        let _rx = mgr.connect(
            "c1".to_string(),
            "admin".to_string(),
            vec!["read".to_string(), "write".to_string()],
        );

        assert!(mgr.has_permission("c1", "read"));
        assert!(mgr.has_permission("c1", "write"));
        assert!(!mgr.has_permission("c1", "admin"));

        // Non-existent connection
        assert!(!mgr.has_permission("ghost", "read"));
    }

    #[tokio::test]
    async fn test_broadcast_alarm() {
        let mgr = WsManager::new();
        let mut rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);

        mgr.broadcast_alarm(ServerMessage::Alarm {
            alarm_id: 42,
            tag_id: "sensor.temp".to_string(),
            severity: "critical".to_string(),
            message: "overheat".to_string(),
            value: 99.0,
            ts: 100,
        });

        match rx.try_recv() {
            Ok(WsFrame::Binary(bytes)) => {
                // Verify it's valid MessagePack
                let msg: ServerMessage = rmp_serde::from_slice(&bytes).unwrap();
                match msg {
                    ServerMessage::Alarm { alarm_id, .. } => assert_eq!(alarm_id, 42),
                    _ => panic!("expected Alarm"),
                }
            }
            other => panic!("expected Binary frame, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_broadcast_command_ack() {
        let mgr = WsManager::new();
        let mut rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);

        mgr.broadcast_command_ack(ServerMessage::CommandAck {
            command_id: "cmd-001".to_string(),
            status: "acked".to_string(),
            device_response: Some("OK".to_string()),
            latency_ms: Some(12),
            signature_required: None,
        });

        match rx.try_recv() {
            Ok(WsFrame::Binary(bytes)) => {
                let msg: ServerMessage = rmp_serde::from_slice(&bytes).unwrap();
                match msg {
                    ServerMessage::CommandAck {
                        command_id,
                        latency_ms,
                        ..
                    } => {
                        assert_eq!(command_id, "cmd-001");
                        assert_eq!(latency_ms, Some(12));
                    }
                    _ => panic!("expected CommandAck"),
                }
            }
            other => panic!("expected Binary frame, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_send_to_reaches_only_the_named_connection() {
        let mgr = WsManager::new();
        let mut rx1 = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);
        let mut rx2 = mgr.connect("c2".to_string(), "user2".to_string(), vec![]);

        let ack = ServerMessage::CommandAck {
            command_id: "cmd-001".to_string(),
            status: "acked".to_string(),
            device_response: None,
            latency_ms: None,
            signature_required: None,
        };
        assert!(mgr.send_to("c1", ack.clone()));
        assert!(!mgr.send_to("gone", ack));

        assert!(matches!(
            rx1.try_recv(),
            Ok(WsFrame::Message(ServerMessage::CommandAck { .. }))
        ));
        assert!(rx2.try_recv().is_err());
    }

    #[tokio::test]
    async fn test_broadcast_device_status() {
        let mgr = WsManager::new();
        let mut rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);

        mgr.broadcast_device_status(ServerMessage::DeviceStatus {
            device_id: "plc-01".to_string(),
            online: true,
            latency_ms: Some(5),
        });

        match rx.try_recv() {
            Ok(WsFrame::Binary(bytes)) => {
                let msg: ServerMessage = rmp_serde::from_slice(&bytes).unwrap();
                match msg {
                    ServerMessage::DeviceStatus {
                        device_id, online, ..
                    } => {
                        assert_eq!(device_id, "plc-01");
                        assert!(online);
                    }
                    _ => panic!("expected DeviceStatus"),
                }
            }
            other => panic!("expected Binary frame, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_disconnect_removes_connection() {
        let mgr = WsManager::new();
        let _rx = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);
        let _rx2 = mgr.connect("c2".to_string(), "user2".to_string(), vec![]);
        assert_eq!(mgr.connection_count(), 2);

        mgr.disconnect("c1");
        assert_eq!(mgr.connection_count(), 1);
        assert!(!mgr.has_permission("c1", "read")); // gone

        mgr.disconnect("c2");
        assert_eq!(mgr.connection_count(), 0);
    }

    #[tokio::test]
    async fn test_preencoded_broadcast_shares_bytes() {
        let mgr = WsManager::new();
        let mut rx1 = mgr.connect("c1".to_string(), "user1".to_string(), vec![]);
        let mut rx2 = mgr.connect("c2".to_string(), "user2".to_string(), vec![]);

        mgr.broadcast_preencoded(&ServerMessage::Pong);

        let frame1 = rx1.try_recv().unwrap();
        let frame2 = rx2.try_recv().unwrap();

        // Both should be pre-encoded binary frames
        match (&frame1, &frame2) {
            (WsFrame::Binary(b1), WsFrame::Binary(b2)) => {
                // Same underlying bytes
                assert_eq!(b1.as_ref(), b2.as_ref());
            }
            _ => panic!("expected Binary frames"),
        }
    }
}
