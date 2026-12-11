//! `GET /api/v1/live/ws`: the JSON WebSocket of custom web pages.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::timeout;

use super::super::websocket::{Grant, WsPrincipal};
use super::AppState;
use super::protocol::{self, Bucket, ClientMsg};
use super::token::PageClaims;
use crate::tag_api::{TagSnapshot, TagSub};
use crate::ws_types::ServerMessage;

type Sink = SplitSink<WebSocket, Message>;

/// A snapshot older than this is rebuilt for a new subscription (no device
/// has updated the cache since, or no page was connected).
const SNAPSHOT_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(2);
/// A write with no final acknowledgement by then is reported `queued`.
const WRITE_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// How often held values (`min_interval_ms`) are looked at again.
const FLUSH_TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// Live connections open now (`custom_ui.max_connections`).
static LIVE_CONNECTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts a live connection while it is held.
struct LiveConnection;

impl LiveConnection {
    fn new() -> Self {
        LIVE_CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}

impl Drop for LiveConnection {
    fn drop(&mut self) {
        LIVE_CONNECTIONS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether a browser page from `origin` may connect: this server's own origin
/// (the `Host` the request came to), or one of `custom_ui.allowed_origins`.
pub fn origin_allowed(origin: &str, host: Option<&str>, allowed: &[String]) -> bool {
    let origin = origin.trim_end_matches('/').to_ascii_lowercase();
    if allowed.contains(&origin) {
        return true;
    }
    let Some(host) = host.map(str::to_ascii_lowercase) else {
        return false;
    };
    origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .is_some_and(|o| o == host)
}

pub async fn live_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let settings = super::settings();
    if !settings.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Browsers always send Origin; other clients (scripts, gateways) may not,
    // and still need a page token.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
        if !origin_allowed(origin, host, &settings.allowed_origins) {
            tracing::warn!("live: refused a connection from origin {origin}");
            return (
                StatusCode::FORBIDDEN,
                axum::Json(json!({"error": "origin not allowed (custom_ui.allowed_origins)", "code": "origin_refused"})),
            )
                .into_response();
        }
    }
    if LIVE_CONNECTIONS.load(std::sync::atomic::Ordering::Relaxed) >= settings.max_connections {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({"error": "too many live connections (custom_ui.max_connections)", "code": "too_many_connections"})),
        )
            .into_response();
    }
    ws.max_message_size(protocol::MAX_MESSAGE_BYTES)
        .max_frame_size(protocol::MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| run(socket, state))
        .into_response()
}

/// Send one JSON message; `Err` when the client is gone or does not take it
/// within [`protocol::SEND_TIMEOUT`] (the connection then closes: a client that
/// cannot keep up gets the newest values when it reconnects, not a backlog).
async fn send(sink: &mut Sink, msg: &Value) -> Result<(), ()> {
    let text = msg.to_string();
    match timeout(
        protocol::SEND_TIMEOUT,
        sink.send(Message::Text(text.into())),
    )
    .await
    {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}

async fn close(sink: &mut Sink, code: u16, reason: &str) {
    let _ = timeout(
        std::time::Duration::from_secs(2),
        sink.send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.to_string().into(),
        }))),
    )
    .await;
}

/// Wait for `hello` and check its token. `Err` is the error to send before closing.
async fn hello(
    state: &AppState,
    stream: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<(PageClaims, WsPrincipal, Grant), Value> {
    let first = match timeout(protocol::HELLO_TIMEOUT, stream.next()).await {
        Ok(Some(Ok(Message::Text(t)))) => t,
        Ok(Some(Ok(_))) => {
            return Err(protocol::error(
                "bad_message",
                "the first message must be a JSON hello",
                None,
            ));
        }
        _ => return Err(protocol::error("hello_timeout", "no hello in time", None)),
    };
    let msg: ClientMsg = serde_json::from_str(first.as_str())
        .map_err(|e| protocol::error("bad_message", format!("invalid message: {e}"), None))?;
    let ClientMsg::Hello { token, version } = msg else {
        return Err(protocol::error(
            "bad_message",
            "the first message must be hello",
            None,
        ));
    };
    if version.is_some_and(|v| v != protocol::PROTOCOL_VERSION) {
        return Err(protocol::error(
            "unsupported_version",
            format!("this server speaks version {}", protocol::PROTOCOL_VERSION),
            None,
        ));
    }
    let now = crate::timeutil::now_millis() as u64;
    let claims = super::token::verify(&token, &state.auth_secret, now)
        .ok_or_else(|| protocol::error("unauthorized", "invalid or expired page token", None))?;
    let principal = claims.principal();
    let grant = Grant {
        role: claims.role.clone(),
        session: claims.tie(),
    };
    if super::token::role_refused(&claims.role) || !principal.still_granted(state, &grant).await {
        return Err(protocol::error(
            "unauthorized",
            "the account behind this token changed or was signed out",
            None,
        ));
    }
    Ok((claims, principal, grant))
}

/// The newest snapshot, rebuilt from the cache when it is stale.
async fn current_snapshot(state: &AppState) -> Arc<TagSnapshot> {
    let snap = state.ws_manager.tag_receiver().borrow().clone();
    if snap
        .built_at
        .is_some_and(|t| t.elapsed() < SNAPSHOT_MAX_AGE)
    {
        return snap;
    }
    let Ok(sources) = state.storage.list_data_sources(None).await else {
        return snap;
    };
    let devices = state.cache.get_all().await;
    let now = crate::timeutil::now_secs() as f64;
    let sensors = crate::api::data::evaluate_data_sources(&sources, &devices, now);
    state
        .ws_manager
        .publish_tags(TagSnapshot::from_sensors(&sensors, Some(&snap)));
    state.ws_manager.tag_receiver().borrow().clone()
}

fn alarm_json(a: &crate::models::Alarm) -> Value {
    json!({
        "id": a.id,
        "tag": a.source_key,
        "name": a.source_name,
        "severity": a.severity,
        "priority": a.priority,
        "state": a.state,
        "message": a.message,
        "value": serde_json::Number::from_f64(a.value).map_or(Value::Null, Value::Number),
        "ts": a.triggered_at,
        "acknowledged_by": a.acknowledged_by,
    })
}

/// The open alarms: not resolved (active, acknowledged or shelved).
async fn open_alarms(state: &AppState) -> Vec<Value> {
    let names = tag_names(state).await;
    state
        .storage
        .list_alarms(None, 1000)
        .await
        .unwrap_or_default()
        .iter()
        .filter(|a| a.resolved_at.is_none() && a.state != "resolved")
        .map(|a| {
            let mut v = alarm_json(a);
            name_alarm(&mut v, &names);
            v
        })
        .collect()
}

/// Tag key to its configured name.
async fn tag_names(state: &AppState) -> HashMap<String, String> {
    state
        .storage
        .list_data_sources(None)
        .await
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|ds| (ds.key, ds.name))
        .collect()
}

/// Give an alarm without a stored name its tag's name.
fn name_alarm(alarm: &mut Value, names: &HashMap<String, String>) {
    let has_name = alarm["name"].as_str().is_some_and(|n| !n.is_empty());
    if !has_name
        && let Some(tag) = alarm["tag"].as_str()
        && let Some(name) = names.get(tag)
    {
        alarm["name"] = json!(name);
    }
}

/// An alarm event as the page gets it, `None` for other messages.
fn alarm_event(msg: &ServerMessage) -> Option<Value> {
    match msg {
        ServerMessage::Alarm {
            alarm_id,
            tag_id,
            severity,
            message,
            value,
            ts,
        } => Some(json!({
            "event": "raised",
            "alarm": {
                "id": alarm_id, "tag": tag_id, "severity": severity, "state": "active",
                "message": message,
                "value": serde_json::Number::from_f64(*value).map_or(Value::Null, Value::Number),
                "ts": ts,
            }
        })),
        ServerMessage::AlarmUpdate {
            alarm_id,
            tag_id,
            event,
            state,
            actor,
            ts,
        } => Some(json!({
            "event": event,
            "alarm": {"id": alarm_id, "tag": tag_id, "state": state, "ts": ts, "actor": actor}
        })),
        _ => None,
    }
}

fn next_command_id() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "live-{}-{}",
        crate::timeutil::now_millis(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// One connection's state after `hello`.
struct Conn {
    state: AppState,
    claims: PageClaims,
    principal: WsPrincipal,
    tag_subs: HashMap<String, TagSub>,
    alarm_subs: Vec<String>,
    /// Command id to the page's request id and when it was sent.
    writes: HashMap<String, (String, Instant)>,
    messages: Bucket,
    write_bucket: Bucket,
}

/// What the loop does after a client message.
enum Next {
    Continue,
    Close(u16, &'static str),
}

impl Conn {
    fn tag_count(&self) -> usize {
        self.tag_subs.values().map(TagSub::tag_count).sum()
    }

    fn sub_count(&self) -> usize {
        self.tag_subs.len() + self.alarm_subs.len()
    }

    async fn handle(&mut self, sink: &mut Sink, text: &str) -> Result<Next, ()> {
        let now = Instant::now();
        if !self.messages.take(now) {
            send(
                sink,
                &protocol::error("rate_limited", "too many messages; slow down", None),
            )
            .await?;
            return Ok(Next::Continue);
        }
        let msg: ClientMsg = match serde_json::from_str(text) {
            Ok(m) => m,
            Err(e) => {
                send(
                    sink,
                    &protocol::error("bad_message", format!("invalid message: {e}"), None),
                )
                .await?;
                return Ok(Next::Continue);
            }
        };
        match msg {
            ClientMsg::Hello { .. } => {
                send(
                    sink,
                    &protocol::error("bad_message", "already said hello", None),
                )
                .await?;
            }
            ClientMsg::Ping => send(sink, &json!({"type": "pong"})).await?,
            ClientMsg::Subscribe {
                id,
                tags,
                query,
                deadband,
                min_interval_ms,
            } => {
                let replacing = self.tag_subs.get(&id).map_or(0, TagSub::tag_count);
                let is_new = !self.tag_subs.contains_key(&id) && !self.alarm_subs.contains(&id);
                if is_new && self.sub_count() >= protocol::MAX_SUBSCRIPTIONS {
                    let e = protocol::error(
                        "too_many_subscriptions",
                        format!(
                            "at most {} subscriptions per connection",
                            protocol::MAX_SUBSCRIPTIONS
                        ),
                        Some(("id", &id)),
                    );
                    return send(sink, &e).await.map(|_| Next::Continue);
                }
                let tags = match (tags, query) {
                    (Some(tags), None) => tags,
                    (None, Some(q)) => {
                        let snap = current_snapshot(&self.state).await;
                        match crate::tag_api::find(&self.state.storage, Some(&snap), &q).await {
                            Ok(found) => found
                                .iter()
                                .filter_map(|t| t["key"].as_str().map(str::to_string))
                                .collect(),
                            Err(_) => {
                                let e = protocol::error(
                                    "internal",
                                    "the query failed",
                                    Some(("id", &id)),
                                );
                                return send(sink, &e).await.map(|_| Next::Continue);
                            }
                        }
                    }
                    _ => {
                        let e = protocol::error(
                            "bad_message",
                            "give either tags or query",
                            Some(("id", &id)),
                        );
                        return send(sink, &e).await.map(|_| Next::Continue);
                    }
                };
                let mut sub = TagSub::new(tags, deadband, min_interval_ms);
                if self.tag_count() - replacing + sub.tag_count()
                    > protocol::MAX_TAGS_PER_CONNECTION
                {
                    let e = protocol::error(
                        "too_many_tags",
                        format!(
                            "at most {} tags per connection",
                            protocol::MAX_TAGS_PER_CONNECTION
                        ),
                        Some(("id", &id)),
                    );
                    return send(sink, &e).await.map(|_| Next::Continue);
                }
                self.alarm_subs.retain(|a| *a != id);
                let snap = current_snapshot(&self.state).await;
                let (values, unknown) = sub.snapshot(&snap, now);
                let meta = self.meta(values.keys()).await;
                self.tag_subs.insert(id.clone(), sub);
                send(
                    sink,
                    &json!({"type": "snapshot", "id": id, "values": values, "meta": meta}),
                )
                .await?;
                if !unknown.is_empty() {
                    let mut e = protocol::error(
                        "unknown_tags",
                        "these tags do not exist",
                        Some(("id", &id)),
                    );
                    e["tags"] = json!(unknown);
                    send(sink, &e).await?;
                }
            }
            ClientMsg::Get { req, tags } => {
                let snap = current_snapshot(&self.state).await;
                let values: serde_json::Map<String, Value> = tags
                    .iter()
                    .take(protocol::MAX_TAGS_PER_CONNECTION)
                    .map(|k| {
                        (
                            k.clone(),
                            snap.get(k)
                                .map(crate::tag_api::value_json)
                                .unwrap_or(Value::Null),
                        )
                    })
                    .collect();
                send(
                    sink,
                    &json!({"type": "values", "req": req, "values": values}),
                )
                .await?;
            }
            ClientMsg::Find { req, query } => {
                let snap = query
                    .quality
                    .is_some()
                    .then_some(current_snapshot(&self.state).await);
                let msg = match crate::tag_api::find(&self.state.storage, snap.as_deref(), &query)
                    .await
                {
                    Ok(tags) => json!({"type": "found", "req": req, "tags": tags}),
                    Err(_) => protocol::error("internal", "the query failed", Some(("req", &req))),
                };
                send(sink, &msg).await?;
            }
            ClientMsg::SubscribeAlarms { id } => {
                let is_new = !self.tag_subs.contains_key(&id) && !self.alarm_subs.contains(&id);
                if is_new && self.sub_count() >= protocol::MAX_SUBSCRIPTIONS {
                    let e = protocol::error(
                        "too_many_subscriptions",
                        format!(
                            "at most {} subscriptions per connection",
                            protocol::MAX_SUBSCRIPTIONS
                        ),
                        Some(("id", &id)),
                    );
                    return send(sink, &e).await.map(|_| Next::Continue);
                }
                self.tag_subs.remove(&id);
                if !self.alarm_subs.contains(&id) {
                    self.alarm_subs.push(id.clone());
                }
                let active = open_alarms(&self.state).await;
                send(sink, &json!({"type": "alarms", "id": id, "active": active})).await?;
            }
            ClientMsg::Unsubscribe { id } => {
                self.tag_subs.remove(&id);
                self.alarm_subs.retain(|a| *a != id);
            }
            ClientMsg::Write {
                req,
                tag,
                value,
                reason,
            } => return self.write(sink, req, tag, value, reason, now).await,
            ClientMsg::AckAlarm { req, alarm } => {
                return self.ack_alarm(sink, req, alarm, now).await;
            }
        }
        Ok(Next::Continue)
    }

    /// Name, unit, decimals and range of `keys`.
    async fn meta<'a>(&self, keys: impl Iterator<Item = &'a String>) -> Value {
        let sources = self
            .state
            .storage
            .list_data_sources(None)
            .await
            .unwrap_or_default();
        let by_key: HashMap<&str, &crate::models::DataSource> = sources
            .iter()
            .rev()
            .map(|ds| (ds.key.as_str(), ds))
            .collect();
        let mut out = serde_json::Map::new();
        for k in keys {
            if let Some(ds) = by_key.get(k.as_str()) {
                out.insert(k.clone(), protocol::tag_meta(ds));
            }
        }
        Value::Object(out)
    }

    /// The role, read again, when it may still operate; else the answer to send.
    async fn operating_role(&self) -> Result<String, (&'static str, &'static str, bool)> {
        if !self.claims.write {
            return Err(("read_only", "this page token may not write", false));
        }
        let Some(role) = self.principal.current_role(&self.state).await else {
            return Err((
                "unauthorized",
                "credentials revoked or account disabled",
                true,
            ));
        };
        if role != self.claims.role || !super::super::role_allows_operation(&role) {
            return Err(("forbidden", "this account may not write", false));
        }
        Ok(role)
    }

    async fn ack_alarm(
        &mut self,
        sink: &mut Sink,
        req: String,
        alarm: i64,
        now: Instant,
    ) -> Result<Next, ()> {
        let answer = |ok: bool, code: &str, message: &str| json!({"type": "ack_result", "req": req, "ok": ok, "code": code, "message": message});
        if !self.write_bucket.take(now) {
            send(
                sink,
                &answer(false, "rate_limited", "too many requests; slow down"),
            )
            .await?;
            return Ok(Next::Continue);
        }
        let role = match self.operating_role().await {
            Ok(role) => role,
            Err((code, message, close)) => {
                send(sink, &answer(false, code, message)).await?;
                return Ok(if close {
                    Next::Close(1008, "credentials revoked or account disabled")
                } else {
                    Next::Continue
                });
            }
        };
        let user = super::super::AuthUser {
            username: self.claims.sub.clone(),
            role,
        };
        let origin = match self.principal {
            WsPrincipal::ApiKey(_) => crate::edition::ActionOrigin::ApiKey,
            WsPrincipal::User(_) => crate::edition::ActionOrigin::Session,
        };
        let res =
            super::super::alarms::acknowledge_alarm_as(&self.state, &user, origin, alarm, None)
                .await;
        let msg = match res {
            Ok(r) if r.status().is_success() => answer(true, "ok", "acknowledged"),
            Ok(r) if r.status() == StatusCode::PRECONDITION_REQUIRED => answer(
                false,
                "signature_required",
                "this alarm must be acknowledged with a signature in the HMI",
            ),
            Ok(r) => answer(
                false,
                "refused",
                r.status().canonical_reason().unwrap_or("refused"),
            ),
            Err(_) => answer(false, "internal", "the alarm could not be acknowledged"),
        };
        send(sink, &msg).await?;
        Ok(Next::Continue)
    }

    async fn write(
        &mut self,
        sink: &mut Sink,
        req: String,
        tag: String,
        value: f64,
        reason: Option<String>,
        now: Instant,
    ) -> Result<Next, ()> {
        let reject = |code: &str, message: &str| json!({"type": "write_result", "req": req, "status": "rejected", "code": code, "message": message});
        if !self.claims.write {
            send(sink, &reject("read_only", "this page token may not write")).await?;
            return Ok(Next::Continue);
        }
        if !self.write_bucket.take(now) {
            send(sink, &reject("rate_limited", "too many writes; slow down")).await?;
            return Ok(Next::Continue);
        }
        if !value.is_finite() {
            send(
                sink,
                &reject("invalid", "the value must be a finite number"),
            )
            .await?;
            return Ok(Next::Continue);
        }
        if !crate::node_role::is_active() {
            send(
                sink,
                &reject("not_active", crate::node_role::NOT_ACTIVE_MESSAGE),
            )
            .await?;
            return Ok(Next::Continue);
        }
        // The role is read again: one granted at connect time may be gone.
        let role = match self.operating_role().await {
            Ok(role) => role,
            Err((code, message, close)) => {
                send(sink, &reject(code, message)).await?;
                return Ok(if close {
                    Next::Close(1008, "credentials revoked or account disabled")
                } else {
                    Next::Continue
                });
            }
        };
        let latest = self.state.ws_manager.tag_receiver().borrow().clone();
        let id = match latest.get(&tag) {
            Some(t) => Some(t.id),
            None => current_snapshot(&self.state).await.get(&tag).map(|t| t.id),
        };
        let Some(id) = id else {
            send(sink, &reject("unknown_tag", "no such tag")).await?;
            return Ok(Next::Continue);
        };
        let cmd_id = next_command_id();
        let origin = match self.principal {
            WsPrincipal::ApiKey(_) => crate::edition::ActionOrigin::ApiKey,
            WsPrincipal::User(_) => crate::edition::ActionOrigin::Session,
        };
        let actor = super::super::commands::Actor {
            username: &self.claims.sub,
            role: &role,
            origin,
        };
        let submission = super::super::commands::TagWriteSubmission {
            tag_id: id,
            value,
            policy: "immediate".to_string(),
            scheduled_at: None,
            reason,
            command_id: Some(cmd_id.clone()),
        };
        // Registered first: the queue may answer within milliseconds.
        self.writes.insert(cmd_id.clone(), (req.clone(), now));
        match super::super::commands::submit_tag_write(&self.state, &actor, submission, None).await
        {
            Ok(_) => {
                tracing::info!(
                    "live: {} queued write {tag}={value} as command {cmd_id}",
                    self.claims.sub
                );
            }
            Err(refusal) => {
                self.writes.remove(&cmd_id);
                let code = match &refusal {
                    super::super::commands::WriteError::NotFound(_) => "unknown_tag",
                    super::super::commands::WriteError::NotWritable(_) => "not_writable",
                    super::super::commands::WriteError::Invalid(_) => "invalid",
                    super::super::commands::WriteError::RateLimited(_) => "rate_limited",
                    super::super::commands::WriteError::Signature(_) => "signature_required",
                    super::super::commands::WriteError::Internal(_) => "internal",
                };
                send(sink, &reject(code, &refusal.message())).await?;
            }
        }
        Ok(Next::Continue)
    }

    /// The final acknowledgement of one of this page's writes.
    fn write_result(&mut self, msg: &ServerMessage) -> Option<Value> {
        let ServerMessage::CommandAck {
            command_id,
            status,
            device_response,
            latency_ms,
            ..
        } = msg
        else {
            return None;
        };
        if !matches!(
            status.as_str(),
            "acked" | "failed" | "expired" | "cancelled"
        ) {
            return None;
        }
        let (req, _) = self.writes.remove(command_id)?;
        Some(json!({
            "type": "write_result", "req": req, "status": status, "command": command_id,
            "message": device_response, "latency_ms": latency_ms,
        }))
    }

    /// Writes still unanswered after [`WRITE_WAIT`]: reported `queued` (the
    /// device is slow or offline; the command stays in the queue).
    fn overdue_writes(&mut self) -> Vec<Value> {
        let overdue: Vec<String> = self
            .writes
            .iter()
            .filter(|(_, (_, at))| at.elapsed() >= WRITE_WAIT)
            .map(|(id, _)| id.clone())
            .collect();
        overdue
            .into_iter()
            .filter_map(|id| {
                let (req, _) = self.writes.remove(&id)?;
                Some(
                    json!({"type": "write_result", "req": req, "status": "queued", "command": id,
                    "message": "no answer from the device yet; the command stays queued"}),
                )
            })
            .collect()
    }

    /// Send what changed in every tag subscription.
    async fn push_changes(&mut self, sink: &mut Sink, snap: &TagSnapshot) -> Result<(), ()> {
        let now = Instant::now();
        for (id, sub) in self.tag_subs.iter_mut() {
            let values = sub.changes(snap, now);
            if !values.is_empty() {
                send(sink, &json!({"type": "update", "id": id, "values": values})).await?;
            }
        }
        Ok(())
    }

    fn pending(&self) -> bool {
        self.tag_subs.values().any(|s| s.pending)
    }
}

async fn run(socket: WebSocket, state: AppState) {
    let _consumer = state.ws_manager.tag_consumer();
    let _counted = LiveConnection::new();
    let (mut sink, mut stream) = socket.split();
    let (claims, principal, grant) = match hello(&state, &mut stream).await {
        Ok(ok) => ok,
        Err(e) => {
            let _ = send(&mut sink, &e).await;
            close(&mut sink, 1008, "unauthorized").await;
            return;
        }
    };
    tracing::info!(
        "live: {} connected (role {}, write {})",
        claims.sub,
        claims.role,
        claims.write
    );
    // Subscribed before anything can be written or raised.
    let mut alarms_rx = state.ws_manager.subscribe_alarm_events();
    let mut acks_rx = state.ws_manager.subscribe_command_events();
    let mut live_rx = state.ws_manager.tag_receiver();
    live_rx.borrow_and_update();
    let welcome = json!({
        "type": "welcome",
        "version": protocol::PROTOCOL_VERSION,
        "user": claims.sub,
        "role": claims.role,
        "can_write": claims.write,
        "heartbeat_ms": protocol::HEARTBEAT.as_millis() as u64,
        "limits": {
            "max_message_bytes": protocol::MAX_MESSAGE_BYTES,
            "max_subscriptions": protocol::MAX_SUBSCRIPTIONS,
            "max_tags": protocol::MAX_TAGS_PER_CONNECTION,
            "idle_timeout_ms": protocol::IDLE_TIMEOUT.as_millis() as u64,
            "messages_per_second": protocol::MESSAGES_PER_SECOND,
            "writes_per_second": protocol::WRITES_PER_SECOND,
        },
    });
    if send(&mut sink, &welcome).await.is_err() {
        return;
    }
    let now = Instant::now();
    let mut conn = Conn {
        state: state.clone(),
        claims,
        principal,
        tag_subs: HashMap::new(),
        alarm_subs: Vec::new(),
        writes: HashMap::new(),
        messages: Bucket::new(protocol::MESSAGES_PER_SECOND, now),
        write_bucket: Bucket::new(protocol::WRITES_PER_SECOND, now),
    };
    let mut last_rx = Instant::now();
    let mut heartbeat = tokio::time::interval(protocol::HEARTBEAT);
    heartbeat.tick().await;
    let mut flush = tokio::time::interval(FLUSH_TICK);
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut recheck = tokio::time::interval_at(
        tokio::time::Instant::now() + super::super::websocket::RECHECK_INTERVAL,
        super::super::websocket::RECHECK_INTERVAL,
    );
    let mut access = crate::storage::ACCESS.subscribe();
    let mut reconnect = crate::lifecycle::subscribe_reconnect();

    loop {
        tokio::select! {
            Ok(()) = reconnect.changed() => {
                close(&mut sink, crate::lifecycle::RECONNECT_CLOSE_CODE, "service restart: reconnect").await;
                break;
            }
            _ = recheck.tick() => {
                if !conn.principal.still_granted(&state, &grant).await {
                    let _ = send(&mut sink, &protocol::error("unauthorized", "credentials revoked or account changed", None)).await;
                    close(&mut sink, 1008, "credentials revoked or account changed").await;
                    break;
                }
            }
            Ok(()) = access.changed() => {
                if !conn.principal.still_granted(&state, &grant).await {
                    let _ = send(&mut sink, &protocol::error("unauthorized", "credentials revoked or account changed", None)).await;
                    close(&mut sink, 1008, "credentials revoked or account changed").await;
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if last_rx.elapsed() >= protocol::IDLE_TIMEOUT {
                    let _ = send(&mut sink, &protocol::error("idle_timeout", "nothing received for too long", None)).await;
                    close(&mut sink, 1001, "idle").await;
                    break;
                }
                let mut out = conn.overdue_writes();
                out.push(json!({"type": "heartbeat", "ts": crate::timeutil::now_millis()}));
                let mut failed = false;
                for m in &out {
                    if send(&mut sink, m).await.is_err() { failed = true; break; }
                }
                if failed { break; }
            }
            r = live_rx.changed() => {
                if r.is_err() { break; }
                // Only the newest snapshot counts: values that changed again
                // while the page was busy go out once, as their latest value.
                let snap = live_rx.borrow_and_update().clone();
                if conn.push_changes(&mut sink, &snap).await.is_err() { break; }
            }
            _ = flush.tick(), if conn.pending() => {
                let snap = live_rx.borrow().clone();
                if conn.push_changes(&mut sink, &snap).await.is_err() { break; }
            }
            r = alarms_rx.recv(), if !conn.alarm_subs.is_empty() => {
                let msgs: Vec<Value> = match r {
                    Ok(msg) => match alarm_event(&msg) {
                        Some(mut ev) => {
                            if ev["event"] == "raised" {
                                name_alarm(&mut ev["alarm"], &tag_names(&state).await);
                            }
                            conn.alarm_subs.iter().map(|id| {
                            let mut m = ev.clone();
                            m["type"] = json!("alarm");
                            m["id"] = json!(id);
                            m
                        }).collect()
                        }
                        None => Vec::new(),
                    },
                    // Missed some: send the open alarms again.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let active = open_alarms(&state).await;
                        conn.alarm_subs.iter().map(|id| json!({"type": "alarms", "id": id, "active": active})).collect()
                    }
                    Err(_) => break,
                };
                let mut failed = false;
                for m in &msgs {
                    if send(&mut sink, m).await.is_err() { failed = true; break; }
                }
                if failed { break; }
            }
            r = acks_rx.recv(), if !conn.writes.is_empty() => {
                match r {
                    Ok(msg) => {
                        if let Some(m) = conn.write_result(&msg)
                            && send(&mut sink, &m).await.is_err() { break; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
            frame = stream.next() => {
                last_rx = Instant::now();
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        match conn.handle(&mut sink, text.as_str()).await {
                            Ok(Next::Continue) => {}
                            Ok(Next::Close(code, reason)) => { close(&mut sink, code, reason).await; break; }
                            Err(()) => break,
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        if send(&mut sink, &protocol::error("bad_message", "send JSON text frames", None)).await.is_err() { break; }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        tracing::debug!("live: receive error: {e}");
                        break;
                    }
                }
            }
        }
    }
    tracing::info!("live: {} disconnected", conn.claims.sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_origin_and_listed_origins_only() {
        let none: Vec<String> = vec![];
        assert!(origin_allowed(
            "http://plant:3000",
            Some("plant:3000"),
            &none
        ));
        assert!(origin_allowed(
            "https://Plant:3000/",
            Some("plant:3000"),
            &none
        ));
        assert!(!origin_allowed(
            "https://evil.example",
            Some("plant:3000"),
            &none
        ));
        assert!(!origin_allowed(
            "http://plant:3001",
            Some("plant:3000"),
            &none
        ));
        assert!(!origin_allowed("http://plant:3000", None, &none));
        let listed = vec!["https://hmi.example.com".to_string()];
        assert!(origin_allowed(
            "https://hmi.example.com",
            Some("plant:3000"),
            &listed
        ));
    }

    #[test]
    fn alarm_events_map() {
        let ev = alarm_event(&ServerMessage::AlarmUpdate {
            alarm_id: 4,
            tag_id: "t".into(),
            event: "acknowledged".into(),
            state: "acknowledged".into(),
            actor: Some("op".into()),
            ts: 9,
        })
        .unwrap();
        assert_eq!(ev["event"], "acknowledged");
        assert_eq!(ev["alarm"]["actor"], "op");
        assert!(alarm_event(&ServerMessage::Pong).is_none());
    }
}
