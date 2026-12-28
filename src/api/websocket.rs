use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

use super::AppState;
use crate::ws_manager::WsFrame;
use crate::ws_types::{ClientMessage, ServerMessage};

/// GET /api/v1/ws -- WebSocket upgrade endpoint.
///
/// The client must send an `Auth` message (MessagePack-encoded `ClientMessage::Auth`)
/// within 30 seconds of connecting. After successful authentication the connection
/// is registered with `WsManager` and the client can subscribe to tags and issue
/// tag writes.
#[utoipa::path(
    get,
    path = "/api/v1/ws",
    tag = "Stream",
    responses(
        (status = 101, description = "Switching protocols: MessagePack frames in both directions"),
    ),
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn websocket_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    jar: axum_extra::extract::cookie::CookieJar,
) -> impl IntoResponse {
    let cookie_token = jar.get("voltrus_token").map(|c| c.value().to_string());
    let refresh_cookie = jar.get("voltrus_refresh").map(|c| c.value().to_string());
    let header_key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .filter(|k| !k.is_empty())
        .map(str::to_string);
    // A browser session that must change its password first is refused
    // before the upgrade, with the same 403 as the REST API.
    if header_key.is_none()
        && let Some(token) = &cookie_token
        && let Some((_, user)) =
            crate::api::auth_middleware::verify_session_user(&state, token).await
        && crate::api::auth_middleware::password_change_pending(&state, &user)
    {
        return crate::api::auth_middleware::password_change_required_response();
    }
    ws.on_upgrade(move |socket| {
        handle_socket(socket, state, cookie_token, header_key, refresh_cookie)
    })
    .into_response()
}

/// How often an open socket re-reads its user or key, so a disabled or deleted
/// user, or a revoked or expired key, loses the live feed within this delay
/// even if it never writes.
pub(super) const RECHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Who is on the other end of a socket. Only the identity is kept: the role is
/// read from the database again on every write and every [`RECHECK_INTERVAL`].
#[derive(Clone, Debug)]
pub(super) enum WsPrincipal {
    User(String),
    ApiKey(i64),
}

impl WsPrincipal {
    fn name(&self) -> String {
        match self {
            WsPrincipal::User(username) => username.clone(),
            WsPrincipal::ApiKey(id) => format!("api_key:{id}"),
        }
    }

    /// The principal's current role, or `None` when it may no longer use the
    /// socket. Fails closed on a storage error.
    pub(super) async fn current_role(&self, state: &AppState) -> Option<String> {
        match self {
            WsPrincipal::User(username) => {
                let user = state.storage.get_user_by_username(username).await.ok()??;
                // A user who must change their password (flagged after the
                // socket opened) loses the feed like a disabled one.
                let usable = !user.disabled
                    && !crate::api::auth_middleware::password_change_pending(state, &user);
                usable.then_some(user.role)
            }
            WsPrincipal::ApiKey(id) => {
                let (permissions, role) = state.storage.api_key_access(*id).await.ok()??;
                Some(super::effective_key_role(&role, &permissions).to_string())
            }
        }
    }
}

/// What an open socket or event stream was granted when it opened: the role,
/// and for a person the sign-in session it belongs to. Checked every
/// [`RECHECK_INTERVAL`]; a stream whose grant no longer holds is closed, and
/// the client reconnects with what it has now.
#[derive(Clone, Debug)]
pub(super) struct Grant {
    pub role: String,
    pub session: SessionTie,
}

/// How a person's stream is tied to their sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SessionTie {
    /// The browser session (refresh-token chain) that began at this time
    /// (Unix seconds): it ends at sign-out, a password change elsewhere, an
    /// admin revoking it, or its end of life.
    Refresh { started_at: i64 },
    /// Only an access token was presented: the stream ends when it expires
    /// (Unix milliseconds).
    Expires { exp_ms: u64 },
    /// API keys and sign-in-provider tokens are checked by other means.
    None,
}

/// A refresh token rotated by a refresh is revoked just before its successor
/// is stored; a session counts as open for this long after a revocation.
#[cfg(not(test))]
const SESSION_GRACE_SECS: i64 = 10;
/// Tests revoke and check within the same second.
#[cfg(test)]
const SESSION_GRACE_SECS: i64 = -1;

impl SessionTie {
    /// The tie of a session whose access token has `claims`, from the
    /// `voltrus_refresh` cookie of the same request when it belongs to the
    /// same user, else the access token's expiry.
    pub(super) async fn of(
        state: &AppState,
        claims: &crate::models::TokenClaims,
        refresh_cookie: Option<&str>,
    ) -> Self {
        if let Some(raw) = refresh_cookie.filter(|r| !r.is_empty()) {
            let hash = crate::api::auth::hash_refresh_token(raw);
            if let Ok(Some(rt)) = state.storage.get_refresh_token_by_hash(&hash).await
                && rt.username == claims.username
                && rt.revoked_at.is_none()
            {
                return SessionTie::Refresh {
                    started_at: rt.session_started_at.unwrap_or(rt.created_at),
                };
            }
        }
        SessionTie::Expires { exp_ms: claims.exp }
    }

    /// Whether the session is still open. Fails closed on a storage error.
    pub(super) async fn alive(&self, state: &AppState, username: &str) -> bool {
        match self {
            SessionTie::Refresh { started_at } => state
                .storage
                .session_alive(username, *started_at, SESSION_GRACE_SECS)
                .await
                .unwrap_or(false),
            SessionTie::Expires { exp_ms } => (crate::timeutil::now_millis() as u64) < *exp_ms,
            SessionTie::None => true,
        }
    }
}

impl WsPrincipal {
    /// Whether the stream may stay open: the principal may still use it
    /// ([`WsPrincipal::current_role`]), its role is the one it was granted,
    /// and a person's session is still open.
    pub(super) async fn still_granted(&self, state: &AppState, grant: &Grant) -> bool {
        let Some(role) = self.current_role(state).await else {
            return false;
        };
        if role != grant.role {
            return false;
        }
        match self {
            WsPrincipal::User(username) => grant.session.alive(state, username).await,
            WsPrincipal::ApiKey(_) => true,
        }
    }
}

/// Whether the socket loop keeps going after a client message.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum After {
    Continue,
    /// The principal's access is gone: close the socket.
    Close,
}

// -- Socket handler --------------------------------------------------------

async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    cookie_token: Option<String>,
    header_key: Option<String>,
    refresh_cookie: Option<String>,
) {
    let (mut sink, mut stream) = socket.split();

    // 1. Obtain credentials: an X-API-Key header on the upgrade request, else the
    //    session cookie, else the token (session token or API key) of an Auth message.
    let token = if let Some(t) = header_key.clone().or(cookie_token) {
        t
    } else {
        // No cookie – wait for a MessagePack Auth message (non-browser clients).
        let first_msg: Message = match timeout(Duration::from_secs(30), stream.next()).await {
            Ok(Some(Ok(msg))) => msg,
            Ok(Some(Err(e))) => {
                log_receive_error("error receiving first message", &e);
                return;
            }
            Ok(None) | Err(_) => {
                tracing::info!("WS: client disconnected before authentication");
                return;
            }
        };

        let data = match first_msg.into_data() {
            d if !d.is_empty() => d,
            _ => {
                let _ = send_msg(
                    &mut sink,
                    &ServerMessage::AuthError {
                        message: "First message must be a binary Auth message".to_string(),
                    },
                )
                .await;
                return;
            }
        };

        let client_msg: ClientMessage = match rmp_serde::from_slice(&data) {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!("WS: failed to decode first message: {}", e);
                let _ = send_msg(
                    &mut sink,
                    &ServerMessage::AuthError {
                        message: format!("Invalid MessagePack: {}", e),
                    },
                )
                .await;
                return;
            }
        };

        match client_msg {
            ClientMessage::Auth { token } => token,
            _ => {
                let _ = send_msg(
                    &mut sink,
                    &ServerMessage::AuthError {
                        message: "First message must be Auth".to_string(),
                    },
                )
                .await;
                return;
            }
        }
    };

    // 3. Validate the credentials and read the current role.
    let principal = if header_key.is_none()
        && let Some((claims, user)) =
            crate::api::auth_middleware::verify_session_user(&state, &token).await
    {
        if crate::api::auth_middleware::password_change_pending(&state, &user) {
            let _ = send_msg(
                &mut sink,
                &ServerMessage::AuthError {
                    message: format!(
                        "{}: {}",
                        crate::api::auth_middleware::PASSWORD_CHANGE_REQUIRED,
                        crate::api::auth_middleware::PASSWORD_CHANGE_REQUIRED_MESSAGE
                    ),
                },
            )
            .await;
            return;
        }
        let tie = SessionTie::of(&state, &claims, refresh_cookie.as_deref()).await;
        Some((WsPrincipal::User(claims.username), tie))
    } else {
        crate::api::auth_middleware::authenticate_api_key(&state, &token)
            .await
            .map(|(_, key)| (WsPrincipal::ApiKey(key.id), SessionTie::None))
    };
    let Some((principal, grant)) = (match principal {
        Some((p, session)) => p
            .current_role(&state)
            .await
            .map(|role| (p, Grant { role, session })),
        None => None,
    }) else {
        let _ = send_msg(
            &mut sink,
            &ServerMessage::AuthError {
                message: "Invalid or expired token".to_string(),
            },
        )
        .await;
        return;
    };

    let username = principal.name();

    // 4. Determine permissions from role.
    let permissions = role_to_permissions(&grant.role);

    // 5. Generate a unique connection ID.
    let conn_id = format!(
        "ws-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );

    tracing::info!("WS: user={} role={} conn={}", username, grant.role, conn_id);

    // 6. Register with WsManager and get the receiver for outgoing messages.
    let mut rx = state
        .ws_manager
        .connect(conn_id.clone(), username.clone(), permissions.clone());

    // 7. Send AuthOk.
    if let Err(e) = send_msg(
        &mut sink,
        &ServerMessage::AuthOk {
            user: username.clone(),
            permissions: permissions.clone(),
        },
    )
    .await
    {
        tracing::warn!("WS: failed to send AuthOk: {}", e);
        state.ws_manager.disconnect(&conn_id);
        return;
    }
    // Which devices answer: only changes are broadcast from here on. Read
    // after registering, so a change in between is not lost.
    for link in state.cache.device_links().await {
        if send_msg(&mut sink, &link).await.is_err() {
            state.ws_manager.disconnect(&conn_id);
            return;
        }
    }

    // 8. Main loop: select between outgoing WsManager messages and
    //    incoming WebSocket frames from the client.
    let conn_id_loop = conn_id.clone();
    let ws_manager_loop = state.ws_manager.clone();
    let state_loop = state.clone();
    let mut recheck = tokio::time::interval_at(
        tokio::time::Instant::now() + RECHECK_INTERVAL,
        RECHECK_INTERVAL,
    );

    // Access changes anywhere (a role, a sign-out, a revoked key) are
    // checked at once, not only every RECHECK_INTERVAL.
    let mut access = crate::storage::ACCESS.subscribe();
    // A stop or a hand-over of the active role asks clients to reconnect
    // (crate::lifecycle): they come back at once, to whichever node serves them.
    let mut reconnect = crate::lifecycle::subscribe_reconnect();
    loop {
        tokio::select! {
            Ok(()) = reconnect.changed() => {
                let _ = sink
                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: crate::lifecycle::RECONNECT_CLOSE_CODE,
                        reason: "service restart: reconnect".into(),
                    })))
                    .await;
                tracing::info!("WS: asked conn={} to reconnect", conn_id);
                break;
            }
            _ = recheck.tick() => {
                if !principal.still_granted(&state_loop, &grant).await {
                    tracing::info!("WS: {} lost access, closing conn={}", username, conn_id);
                    close_revoked(&mut sink).await;
                    break;
                }
            }
            Ok(()) = access.changed() => {
                if !principal.still_granted(&state_loop, &grant).await {
                    tracing::info!("WS: {} lost access, closing conn={}", username, conn_id);
                    close_revoked(&mut sink).await;
                    break;
                }
            }
            // Outgoing message from WsManager broadcast channel
            msg = rx.recv() => {
                match msg {
                    Some(frame) => {
                        let result = match frame {
                            WsFrame::Binary(bytes) => {
                                sink.send(Message::Binary(bytes)).await
                            }
                            WsFrame::Message(server_msg) => {
                                send_msg(&mut sink, &server_msg).await
                            }
                        };
                        if result.is_err() {
                            break;
                        }
                    }
                    None => {
                        // Channel closed -- manager dropped
                        break;
                    }
                }
            }
            // Incoming WebSocket frame from client
            frame = stream.next() => {
                match frame {
                    Some(Ok(Message::Binary(data))) => {
                        let client_msg = match rmp_serde::from_slice::<ClientMessage>(&data) {
                            Ok(m) => m,
                            Err(e) => {
                                tracing::warn!("WS: decode error: {}", e);
                                continue;
                            }
                        };
                        let after = handle_client_message(
                            &client_msg,
                            &conn_id_loop,
                            &ws_manager_loop,
                            &state_loop,
                            &principal,
                            Some(&grant),
                        ).await;
                        if after == After::Close {
                            close_revoked(&mut sink).await;
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        let _ = sink.send(Message::Pong(data)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break;
                    }
                    Some(Ok(Message::Text(_))) => {
                        tracing::debug!(
                            "WS: ignoring text frame (expected binary MessagePack)"
                        );
                    }
                    Some(Ok(Message::Pong(_))) => {
                        // Pong responses are handled automatically by tungstenite
                    }
                    Some(Err(e)) => {
                        log_receive_error("recv error", &e);
                        break;
                    }
                }
            }
        }
    }

    state_loop.collab.disconnect(&state_loop, &conn_id_loop);
    ws_manager_loop.disconnect(&conn_id_loop);
    tracing::info!("WS: disconnected conn={}", conn_id);
}

// -- Client message dispatch -----------------------------------------------

/// Tell the client why the socket closes (policy violation, 1008).
async fn close_revoked(sink: &mut futures_util::stream::SplitSink<WebSocket, Message>) {
    let _ = sink
        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
            code: 1008,
            reason: "credentials revoked or account disabled".into(),
        })))
        .await;
}

/// Whether a connection may still edit screens (live Designer sessions,
/// docs/collaboration.md). Checked again whenever access changed anywhere
/// since its last check ([`crate::storage::ACCESS`]: a role, a password, a
/// disabled user, a sign-out, a revoked key), so a downgrade or revocation
/// takes effect at its next message instead of at the periodic recheck. One
/// that may no longer edit leaves every session: `Err` says what the socket
/// does next.
async fn collab_access(
    state: &AppState,
    conn_id: &str,
    screen: &str,
    principal: &WsPrincipal,
    grant: Option<&Grant>,
) -> Result<(), After> {
    let generation = *crate::storage::ACCESS.borrow();
    if state.collab.verified(conn_id) == Some(generation) {
        return Ok(());
    }
    let role = principal.current_role(state).await;
    let alive = match (&role, grant, principal) {
        (Some(_), Some(g), WsPrincipal::User(user)) => {
            g.role == *role.as_ref().unwrap_or(&g.role) && g.session.alive(state, user).await
        }
        _ => true,
    };
    match role {
        Some(r) if alive && super::auth_middleware::role_allows_configuration(&r) => {
            state.collab.set_verified(conn_id, generation);
            Ok(())
        }
        Some(r) if alive => {
            tracing::warn!("WS: {} (role={r}) may not edit screens", principal.name());
            refuse_editing(
                state,
                conn_id,
                screen,
                "editing screens needs a role that may configure",
            );
            Err(After::Continue)
        }
        _ => {
            refuse_editing(
                state,
                conn_id,
                screen,
                "credentials revoked or account disabled",
            );
            Err(After::Close)
        }
    }
}

/// A connection that may not edit leaves every session; told `forbidden`
/// for each, and for `screen` when it was not in that one.
fn refuse_editing(state: &AppState, conn_id: &str, screen: &str, message: &str) {
    let member = state
        .collab
        .session(screen)
        .is_some_and(|s| s.member_conns().iter().any(|c| c == conn_id));
    state.collab.revoke(state, conn_id, "forbidden", message);
    if !member {
        state.ws_manager.send_to(
            conn_id,
            ServerMessage::DesignError {
                screen: screen.to_string(),
                code: "forbidden".into(),
                message: message.to_string(),
                reload: false,
            },
        );
    }
}

pub(super) async fn handle_client_message(
    msg: &ClientMessage,
    conn_id: &str,
    ws_manager: &Arc<crate::ws_manager::WsManager>,
    state: &AppState,
    principal: &WsPrincipal,
    grant: Option<&Grant>,
) -> After {
    let username = principal.name();
    let username = username.as_str();
    match msg {
        ClientMessage::Subscribe { tag_ids } => {
            ws_manager.subscribe(conn_id, tag_ids);
            tracing::debug!("WS: user={} subscribed to {} tags", username, tag_ids.len());
        }

        ClientMessage::Unsubscribe { tag_ids } => {
            ws_manager.unsubscribe(conn_id, tag_ids);
            tracing::debug!(
                "WS: user={} unsubscribed from {} tags",
                username,
                tag_ids.len()
            );
        }

        ClientMessage::TagWrite {
            tag_id,
            value,
            command_id,
            reason,
            signature,
        } => {
            let cmd_id = command_id.clone().unwrap_or_else(next_command_id);

            // The role is read again here: one granted at connect time may have
            // been taken away since.
            let Some(role) = principal.current_role(state).await else {
                reject_write(
                    ws_manager,
                    conn_id,
                    cmd_id,
                    "Credentials revoked or account disabled",
                );
                return After::Close;
            };
            if !super::role_allows_operation(&role) {
                tracing::warn!(
                    "WS: user={} (role={}) denied tag write to {}",
                    username,
                    role,
                    tag_id
                );
                reject_write(
                    ws_manager,
                    conn_id,
                    cmd_id,
                    "Tag writes need the operator, demo, admin or integration role",
                );
                return After::Continue;
            }

            let origin = match principal {
                WsPrincipal::ApiKey(_) => crate::edition::ActionOrigin::ApiKey,
                _ => crate::edition::ActionOrigin::Session,
            };
            let actor = super::commands::Actor {
                username,
                role: &role,
                origin,
            };
            handle_tag_write(
                state,
                conn_id,
                &actor,
                tag_id,
                *value,
                reason.clone(),
                signature.clone().map(Into::into),
                cmd_id,
            )
            .await;
        }

        ClientMessage::Ping => {
            // Application-level ping: the web client takes a missing Pong as
            // a dead socket (the WS protocol's own ping/pong is separate).
            ws_manager.send_to(conn_id, ServerMessage::Pong);
        }

        ClientMessage::Auth { .. } => {
            tracing::debug!("WS: ignoring duplicate Auth message");
        }

        ClientMessage::DesignJoin {
            screen,
            protocol,
            epoch,
        } => {
            // Only roles that configure edit screens; the role is read again,
            // as for a write.
            state.collab.set_verified(conn_id, u64::MAX);
            if let Err(after) = collab_access(state, conn_id, screen, principal, grant).await {
                return after;
            }
            state
                .collab
                .join(
                    state,
                    conn_id,
                    username,
                    screen,
                    *protocol,
                    epoch.as_deref(),
                )
                .await;
        }

        ClientMessage::DesignSync { screen, data } => {
            if let Err(after) = collab_access(state, conn_id, screen, principal, grant).await {
                return after;
            }
            state.collab.sync(state, conn_id, screen, data).await;
        }

        ClientMessage::DesignAwareness { screen, data } => {
            if let Err(after) = collab_access(state, conn_id, screen, principal, grant).await {
                return after;
            }
            state.collab.awareness(state, conn_id, screen, data);
        }

        ClientMessage::DesignLeave { screen } => {
            state.collab.leave(state, conn_id, screen);
        }

        ClientMessage::DesignFlush { screen } => {
            if let Err(after) = collab_access(state, conn_id, screen, principal, grant).await {
                return after;
            }
            state.collab.flush_request(state, conn_id, screen).await;
        }
    }
    After::Continue
}

// -- Tag write handling: through the command queue -------------------------

/// A command id for a write whose client did not choose one.
fn next_command_id() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "ws-{}-{}",
        crate::timeutil::now_millis(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// Answer a refused write to the connection that asked for it.
fn reject_write(
    ws_manager: &crate::ws_manager::WsManager,
    conn_id: &str,
    command_id: String,
    reason: &str,
) {
    ws_manager.send_to(
        conn_id,
        ServerMessage::CommandAck {
            command_id,
            status: "rejected".to_string(),
            device_response: Some(reason.to_string()),
            latency_ms: None,
            signature_required: None,
        },
    );
}

/// A write over the WebSocket takes the same road as `POST /tags/{id}/write`:
/// the tag's write policy is checked and the command is queued with an audit
/// entry naming the user. The queue processor delivers it and broadcasts the
/// `sent`, `acked` or `failed` acknowledgements under the same command id; the
/// requester is told right away only when the write is refused (`rejected`, with the
/// reason); otherwise its first `CommandAck` for the command id is the final outcome
/// (`acked`, `failed` or `expired`), the intermediate `sent` and `queued` going to the
/// other connections only.
///
/// A write the edition wants signed is answered with `signature_required` set
/// on the `CommandAck` (status `signature_required`, or `rejected` for a wrong
/// password); the client resends it with `signature`.
#[allow(clippy::too_many_arguments)]
async fn handle_tag_write(
    state: &AppState,
    conn_id: &str,
    actor: &super::commands::Actor<'_>,
    tag_id: &str,
    value: f64,
    reason: Option<String>,
    signature: Option<crate::models::SignatureInput>,
    cmd_id: String,
) {
    let username = actor.username;
    if !crate::node_role::is_active() {
        reject_write(
            &state.ws_manager,
            conn_id,
            cmd_id,
            crate::node_role::NOT_ACTIVE_MESSAGE,
        );
        return;
    }
    let data_source_id: i64 = match tag_id.parse() {
        Ok(id) => id,
        Err(_) => {
            tracing::warn!("WS: tag_id '{}' is not numeric, skipping write", tag_id);
            reject_write(
                &state.ws_manager,
                conn_id,
                cmd_id,
                "Tag id must be the numeric data source id",
            );
            return;
        }
    };

    let submission = super::commands::TagWriteSubmission {
        tag_id: data_source_id,
        value,
        policy: "immediate".to_string(),
        scheduled_at: None,
        reason,
        command_id: Some(cmd_id.clone()),
    };
    // Registered before the command exists: the queue may answer within milliseconds.
    state.ws_manager.expect_final_ack(&cmd_id, conn_id);
    match super::commands::submit_tag_write(state, actor, submission, signature.as_ref()).await {
        Ok(cmd) => {
            // No answer yet: the requester's first `CommandAck` for this id is the
            // queue's final one (`acked`, `failed`, `expired`), as it was the device's
            // answer when writes went straight to the device.
            tracing::info!(
                "WS: user={} queued write {}={value} as command {}",
                username,
                data_source_id,
                cmd.id
            );
        }
        Err(refusal) => {
            state.ws_manager.forget_command(&cmd_id);
            let message = refusal.message();
            tracing::warn!(
                "WS: user={} write to data source {} refused: {}",
                username,
                data_source_id,
                message
            );
            let prompt = match &refusal {
                super::commands::WriteError::Signature(e) => {
                    e.prompt()
                        .map(|(action, req)| crate::ws_types::WsSignatureRequired {
                            action: action.to_string(),
                            meaning: req.meaning.clone(),
                        })
                }
                _ => None,
            };
            match prompt {
                Some(required) => {
                    let missing = matches!(
                        refusal,
                        super::commands::WriteError::Signature(
                            super::signature::SignatureError::Required { .. }
                        )
                    );
                    state.ws_manager.send_to(
                        conn_id,
                        ServerMessage::CommandAck {
                            command_id: cmd_id,
                            status: if missing {
                                "signature_required"
                            } else {
                                "rejected"
                            }
                            .to_string(),
                            device_response: Some(message),
                            latency_ms: None,
                            signature_required: Some(required),
                        },
                    );
                }
                None => reject_write(&state.ws_manager, conn_id, cmd_id, &message),
            }
        }
    }
}

// -- Helpers ----------------------------------------------------------------

/// Map a user role to a list of permission strings.
pub(super) fn role_to_permissions(role: &str) -> Vec<String> {
    if role == "admin" {
        vec!["read".to_string(), "write".to_string(), "admin".to_string()]
    } else if super::role_allows_operation(role) {
        vec!["read".to_string(), "write".to_string()]
    } else {
        vec!["read".to_string()]
    }
}

/// Encode a `ServerMessage` as MessagePack and send it as a binary WS frame.
async fn send_msg(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: &ServerMessage,
) -> Result<(), axum::Error> {
    let bytes = rmp_serde::to_vec_named(msg)
        .map_err(|e| axum::Error::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    sink.send(Message::Binary(bytes.into())).await
}

/// A peer that vanished without saying goodbye: the TCP connection was reset or
/// broken, or closed without the WebSocket closing handshake. Browsers do this
/// whenever a tab is closed or a phone leaves the Wi-Fi, so it is not a fault.
/// Walks the error chain because the cause sits under axum's and tungstenite's
/// wrappers.
fn is_routine_disconnect(err: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::ErrorKind;
    let mut current = Some(err);
    while let Some(e) = current {
        if let Some(io) = e.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
                    | ErrorKind::UnexpectedEof
                    | ErrorKind::NotConnected
            )
        {
            return true;
        }
        // tungstenite's `ProtocolError::ResetWithoutClosingHandshake`, and its
        // `ConnectionClosed` / `AlreadyClosed`, which are not public through axum.
        let text = e.to_string();
        if text.contains("without closing handshake")
            || text.contains("Connection closed normally")
            || text.contains("closed connection")
        {
            return true;
        }
        current = e.source();
    }
    false
}

/// Log a receive failure: a client that just went away at debug, anything else
/// (a malformed frame, an oversized message) at warn.
fn log_receive_error(what: &str, err: &axum::Error) {
    if is_routine_disconnect(err) {
        tracing::debug!("WS: client went away ({what}): {err}");
    } else {
        tracing::warn!("WS: {what}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::seeded_admin_app_state;
    use crate::ws_manager::WsFrame;
    use std::collections::HashMap;
    use tokio::sync::mpsc::Receiver;

    fn write_msg(tag_id: &str, command_id: &str) -> ClientMessage {
        ClientMessage::TagWrite {
            tag_id: tag_id.to_string(),
            value: 42.0,
            command_id: Some(command_id.to_string()),
            reason: None,
            signature: None,
        }
    }

    /// The only message in the queue: (command id, status, device response).
    fn only_ack(rx: &mut Receiver<WsFrame>) -> (String, String, Option<String>) {
        let ack = match rx.try_recv() {
            Ok(WsFrame::Message(ServerMessage::CommandAck {
                command_id,
                status,
                device_response,
                ..
            })) => (command_id, status, device_response),
            other => panic!("expected a CommandAck, got {other:?}"),
        };
        assert!(rx.try_recv().is_err(), "exactly one answer");
        ack
    }

    /// A write the server accepted sends the requester nothing yet.
    fn assert_accepted(rx: &mut Receiver<WsFrame>) {
        assert!(
            rx.try_recv().is_err(),
            "an accepted write is answered when the command is final"
        );
    }

    /// Two connected clients and a Modbus tag on a device the store does not know, so a
    /// permitted write fails. The tag's cache value starts at 1.0.
    async fn setup(writable: bool) -> (AppState, Receiver<WsFrame>, Receiver<WsFrame>, i64) {
        let state = seeded_admin_app_state().await;
        let requester = state
            .ws_manager
            .connect("me".into(), "admin".into(), vec![]);
        let other = state
            .ws_manager
            .connect("other".into(), "admin".into(), vec![]);
        let id = state
            .storage
            .create_data_source(
                "dev1.temp",
                "Temp",
                "",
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
        if writable {
            state
                .storage
                .update_write_policy(
                    id,
                    &crate::models::WritePolicyUpdate {
                        writable: Some(true),
                        write_min: None,
                        write_max: None,
                        write_max_rate: None,
                        write_requires_reason: None,
                        write_deadband: None,
                    },
                )
                .await
                .unwrap();
        }
        state
            .cache
            .update("dev1", HashMap::from([("temp".to_string(), 1.0)]), false)
            .await;
        (state, requester, other, id)
    }

    /// Handle `msg` from the signed-in user `username`.
    async fn dispatch(state: &AppState, username: &str, msg: ClientMessage) -> After {
        dispatch_as(state, &WsPrincipal::User(username.to_string()), msg).await
    }

    async fn dispatch_as(state: &AppState, principal: &WsPrincipal, msg: ClientMessage) -> After {
        handle_client_message(&msg, "me", &state.ws_manager, state, principal, None).await
    }

    async fn add_user(state: &AppState, username: &str, role: &str) -> i64 {
        state
            .storage
            .create_user(username, &crate::api::auth::hash_password("pw"), "", role)
            .await
            .unwrap();
        state
            .storage
            .get_user_by_username(username)
            .await
            .unwrap()
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn read_only_user_write_is_rejected_to_the_requester_only() {
        let (state, mut me, mut other, id) = setup(true).await;
        add_user(&state, "watcher", "viewer").await;
        let after = dispatch(&state, "watcher", write_msg(&id.to_string(), "c1")).await;
        assert_eq!(after, After::Continue, "a refused write keeps the socket");

        let (command_id, status, reason) = only_ack(&mut me);
        assert_eq!((command_id.as_str(), status.as_str()), ("c1", "rejected"));
        assert!(
            reason
                .unwrap()
                .contains("operator, demo, admin or integration role")
        );
        assert!(other.try_recv().is_err(), "nobody else is told");
        assert_eq!(state.cache.get_metric_value("temp").await, Some(1.0));
    }

    /// A stream is tied to the role it was granted and to its sign-in
    /// session: a role change, a revoked session (sign-out, password change
    /// elsewhere) or an expired access token ends it.
    #[tokio::test]
    async fn the_grant_ends_with_the_session_or_a_role_change() {
        let (state, _me, _other, _) = setup(false).await;
        let uid = add_user(&state, "olga", "operator").await;
        let now = crate::timeutil::now_secs();
        state
            .storage
            .create_session_refresh_token("olga", "h1", now + 3600, now, now - 5, now)
            .await
            .unwrap();
        let principal = WsPrincipal::User("olga".into());
        let grant = Grant {
            role: "operator".into(),
            session: SessionTie::Refresh {
                started_at: now - 5,
            },
        };
        assert!(principal.still_granted(&state, &grant).await);

        // A refresh rotates the token: the session goes on.
        state.storage.revoke_refresh_token("h1").await.unwrap();
        state
            .storage
            .create_session_refresh_token("olga", "h2", now + 3600, now, now - 5, now)
            .await
            .unwrap();
        assert!(principal.still_granted(&state, &grant).await);

        // Demoted: the grant no longer holds.
        state.storage.update_user_role(uid, "viewer").await.unwrap();
        assert!(!principal.still_granted(&state, &grant).await);
        state
            .storage
            .update_user_role(uid, "operator")
            .await
            .unwrap();

        // Signed out everywhere (a password change elsewhere): over.
        state
            .storage
            .revoke_all_user_refresh_tokens("olga")
            .await
            .unwrap();
        assert!(!principal.still_granted(&state, &grant).await);

        // Only an access token: over once it expires.
        let expiring = |exp_ms: u64| Grant {
            role: "operator".into(),
            session: SessionTie::Expires { exp_ms },
        };
        let now_ms = crate::timeutil::now_millis() as u64;
        assert!(
            principal
                .still_granted(&state, &expiring(now_ms + 60_000))
                .await
        );
        assert!(!principal.still_granted(&state, &expiring(now_ms - 1)).await);
    }

    /// An application-level Ping is answered with a Pong to that socket only.
    #[tokio::test]
    async fn ping_is_answered_with_pong() {
        let (state, mut me, mut other, _) = setup(false).await;
        add_user(&state, "watcher", "viewer").await;
        let after = dispatch(&state, "watcher", ClientMessage::Ping).await;
        assert_eq!(after, After::Continue);
        assert!(matches!(
            me.try_recv(),
            Ok(WsFrame::Message(ServerMessage::Pong))
        ));
        assert!(other.try_recv().is_err());
    }

    /// The WebSocket follows the REST rule: a demo user may write.
    #[tokio::test]
    async fn demo_user_write_is_queued() {
        let (state, mut me, _other, id) = setup(true).await;
        add_user(&state, "demo1", "demo").await;
        dispatch(&state, "demo1", write_msg(&id.to_string(), "c1")).await;
        assert_accepted(&mut me);
        let cmd = state.storage.get_command("c1").await.unwrap().unwrap();
        assert_eq!(cmd.created_by, "demo1");
    }

    /// The role is read on every write: a user demoted or disabled after
    /// connecting loses the right at once, and a disabled one loses the socket.
    #[tokio::test]
    async fn demoted_or_disabled_user_is_rechecked_on_write() {
        let (state, mut me, _other, id) = setup(true).await;
        let uid = add_user(&state, "demo1", "demo").await;
        let principal = WsPrincipal::User("demo1".into());

        state.storage.update_user_role(uid, "viewer").await.unwrap();
        let after = dispatch_as(&state, &principal, write_msg(&id.to_string(), "c1")).await;
        assert_eq!(after, After::Continue);
        assert_eq!(only_ack(&mut me).1, "rejected");

        state.storage.set_user_disabled(uid, true).await.unwrap();
        let after = dispatch_as(&state, &principal, write_msg(&id.to_string(), "c2")).await;
        assert_eq!(after, After::Close, "a disabled user's socket is closed");
        assert_eq!(only_ack(&mut me).1, "rejected");
        assert!(principal.current_role(&state).await.is_none());
        assert!(state.storage.get_command("c2").await.unwrap().is_none());
    }

    /// Keys: integration writes, read-only refused, a revoked key's socket closes
    /// (on its next write here; the periodic re-check uses the same lookup).
    #[tokio::test]
    async fn api_key_sockets_follow_the_key() {
        let (state, mut me, _other, id) = setup(true).await;
        let (ro, _) = state
            .storage
            .create_api_key("ro", "admin", None, "[]", "api")
            .await
            .unwrap();
        let (int, _) = state
            .storage
            .create_api_key("int", "admin", None, "[]", "integration")
            .await
            .unwrap();

        let after = dispatch_as(
            &state,
            &WsPrincipal::ApiKey(ro),
            write_msg(&id.to_string(), "c1"),
        )
        .await;
        assert_eq!(after, After::Continue);
        assert_eq!(only_ack(&mut me).1, "rejected");

        dispatch_as(
            &state,
            &WsPrincipal::ApiKey(int),
            write_msg(&id.to_string(), "c2"),
        )
        .await;
        assert_accepted(&mut me);

        state.storage.revoke_api_key(int).await.unwrap();
        let principal = WsPrincipal::ApiKey(int);
        assert!(principal.current_role(&state).await.is_none());
        let after = dispatch_as(&state, &principal, write_msg(&id.to_string(), "c3")).await;
        assert_eq!(after, After::Close);
        assert_eq!(only_ack(&mut me).1, "rejected");
    }

    #[tokio::test]
    async fn refused_writes_answer_the_requester() {
        let (state, mut me, mut other, id) = setup(false).await;

        // Non-numeric id.
        dispatch(&state, "admin", write_msg("not-a-number", "c1")).await;
        let (command_id, status, _) = only_ack(&mut me);
        assert_eq!((command_id.as_str(), status.as_str()), ("c1", "rejected"));

        // Unknown data source.
        dispatch(&state, "admin", write_msg("9999", "c2")).await;
        let (command_id, status, _) = only_ack(&mut me);
        assert_eq!((command_id.as_str(), status.as_str()), ("c2", "rejected"));

        // Not writable.
        dispatch(&state, "admin", write_msg(&id.to_string(), "c3")).await;
        let (command_id, status, reason) = only_ack(&mut me);
        assert_eq!((command_id.as_str(), status.as_str()), ("c3", "rejected"));
        assert!(reason.unwrap().contains("not writable"));

        assert!(other.try_recv().is_err(), "nobody else is told");
        assert_eq!(state.cache.get_metric_value("temp").await, Some(1.0));
    }

    async fn set_policy(state: &AppState, id: i64, update: crate::models::WritePolicyUpdate) {
        state
            .storage
            .update_write_policy(id, &update)
            .await
            .unwrap();
    }

    fn writable_with(
        configure: impl FnOnce(&mut crate::models::WritePolicyUpdate),
    ) -> crate::models::WritePolicyUpdate {
        let mut update = crate::models::WritePolicyUpdate {
            writable: Some(true),
            write_min: None,
            write_max: None,
            write_max_rate: None,
            write_requires_reason: None,
            write_deadband: None,
        };
        configure(&mut update);
        update
    }

    async fn assert_rejected(
        state: &AppState,
        me: &mut Receiver<WsFrame>,
        id: i64,
        command_id: &str,
        expected: &str,
    ) {
        let (got_id, status, reason) = only_ack(me);
        assert_eq!((got_id.as_str(), status.as_str()), (command_id, "rejected"));
        assert!(
            reason.as_deref().unwrap().contains(expected),
            "{reason:?} should mention {expected:?}"
        );
        assert!(
            state
                .storage
                .get_command(command_id)
                .await
                .unwrap()
                .is_none(),
            "a refused write is not queued"
        );
        let _ = id;
    }

    #[tokio::test]
    async fn permitted_write_is_queued_and_audited() {
        let (state, mut me, mut other, id) = setup(true).await;
        set_policy(
            &state,
            id,
            writable_with(|p| p.write_requires_reason = Some(true)),
        )
        .await;

        let msg = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: 42.0,
            command_id: Some("c1".into()),
            reason: Some("raise setpoint for test run".into()),
            signature: None,
        };
        dispatch(&state, "admin", msg).await;

        assert_accepted(&mut me);
        assert!(other.try_recv().is_err(), "nobody else is told");

        let cmd = state.storage.get_command("c1").await.unwrap().unwrap();
        assert_eq!(cmd.created_by, "admin");
        assert_eq!(cmd.status, "pending");
        assert_eq!(cmd.value, "42");
        assert_eq!(cmd.data_source_id, id);
        assert_eq!(cmd.device_ref, "dev1");

        let audit = state.storage.get_command_audit("c1").await.unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].new_status, "pending");
        assert_eq!(audit[0].changed_by, "admin");
        assert_eq!(
            audit[0].reason.as_deref(),
            Some("raise setpoint for test run")
        );

        assert_eq!(
            state.cache.get_metric_value("temp").await,
            Some(1.0),
            "the cache changes when the device acknowledges, not when the write is queued"
        );
    }

    #[tokio::test]
    async fn write_without_command_id_gets_a_generated_one() {
        let (state, mut me, _other, id) = setup(true).await;
        let msg = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: 5.0,
            command_id: None,
            reason: None,
            signature: None,
        };
        dispatch(&state, "admin", msg).await;
        assert_accepted(&mut me);
        let commands = state
            .storage
            .list_commands(&crate::models::CommandQuery::default())
            .await
            .unwrap();
        assert_eq!(commands.len(), 1);
        assert!(commands[0].id.starts_with("ws-"), "{}", commands[0].id);
        assert_eq!(commands[0].created_by, "admin");
    }

    /// What the queue publishes for a command, as a broadcast.
    fn queue_says(state: &AppState, command_id: &str, status: &str, response: Option<&str>) {
        state
            .ws_manager
            .broadcast_command_ack(ServerMessage::CommandAck {
                command_id: command_id.to_string(),
                status: status.to_string(),
                device_response: response.map(str::to_string),
                latency_ms: None,
                signature_required: None,
            });
    }

    fn ack_of(rx: &mut Receiver<WsFrame>) -> (String, String, Option<String>) {
        match rx.try_recv() {
            Ok(WsFrame::Binary(bytes)) => match rmp_serde::from_slice::<ServerMessage>(&bytes) {
                Ok(ServerMessage::CommandAck {
                    command_id,
                    status,
                    device_response,
                    ..
                }) => (command_id, status, device_response),
                other => panic!("expected a CommandAck, got {other:?}"),
            },
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    /// The requester sees one acknowledgement of its command, the final one (clients of the
    /// direct write took the first as the outcome); the others see every step.
    #[tokio::test]
    async fn requester_gets_only_the_final_acknowledgement_others_get_every_step() {
        let (state, mut me, mut other, id) = setup(true).await;
        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        assert_accepted(&mut me);

        queue_says(&state, "c1", "sent", None);
        assert!(
            me.try_recv().is_err(),
            "`sent` is not the requester's outcome"
        );
        queue_says(&state, "c1", "queued", Some("device busy"));
        assert!(me.try_recv().is_err(), "nor is a retry");
        queue_says(&state, "c1", "acked", Some("OK"));
        let (command_id, status, response) = ack_of(&mut me);
        assert_eq!((command_id.as_str(), status.as_str()), ("c1", "acked"));
        assert_eq!(response.as_deref(), Some("OK"));
        assert!(me.try_recv().is_err(), "exactly one answer");

        let steps: Vec<String> = (0..3).map(|_| ack_of(&mut other).1).collect();
        assert_eq!(steps, ["sent", "queued", "acked"]);
    }

    #[tokio::test]
    async fn a_failed_command_is_the_requesters_final_answer() {
        let (state, mut me, _other, id) = setup(true).await;
        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        queue_says(&state, "c1", "sent", None);
        queue_says(&state, "c1", "failed", Some("Modbus device not found"));
        let (_, status, response) = ack_of(&mut me);
        assert_eq!(status, "failed");
        assert_eq!(response.as_deref(), Some("Modbus device not found"));
        assert!(me.try_recv().is_err());
    }

    /// Commands from REST or another connection are not held back from anyone, and a
    /// disconnected requester leaves nothing behind.
    #[tokio::test]
    async fn only_the_submitting_connection_is_filtered() {
        let (state, mut me, mut other, id) = setup(true).await;
        queue_says(&state, "rest-1", "sent", None);
        assert_eq!(ack_of(&mut me).1, "sent");
        assert_eq!(ack_of(&mut other).1, "sent");

        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        assert!(state.ws_manager.disconnect("me"));
        queue_says(&state, "c1", "sent", None);
        assert_eq!(ack_of(&mut other).1, "sent");
        queue_says(&state, "c1", "acked", None);
        assert_eq!(ack_of(&mut other).1, "acked");
    }

    #[tokio::test]
    async fn write_outside_the_range_is_refused() {
        let (state, mut me, _other, id) = setup(true).await;
        set_policy(
            &state,
            id,
            writable_with(|p| {
                p.write_min = Some(Some(10.0));
                p.write_max = Some(Some(50.0));
            }),
        )
        .await;

        dispatch(&state, "admin", write_msg(&id.to_string(), "low")).await; // 42 is inside
        assert_accepted(&mut me);

        let too_high = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: 51.0,
            command_id: Some("high".into()),
            reason: None,
            signature: None,
        };
        dispatch(&state, "admin", too_high).await;
        assert_rejected(&state, &mut me, id, "high", "above maximum").await;

        let too_low = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: 9.0,
            command_id: Some("low2".into()),
            reason: None,
            signature: None,
        };
        dispatch(&state, "admin", too_low).await;
        assert_rejected(&state, &mut me, id, "low2", "below minimum").await;
    }

    #[tokio::test]
    async fn write_that_is_not_finite_is_refused() {
        let (state, mut me, _other, id) = setup(true).await;
        let msg = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: f64::NAN,
            command_id: Some("nan".into()),
            reason: None,
            signature: None,
        };
        dispatch(&state, "admin", msg).await;
        assert_rejected(&state, &mut me, id, "nan", "Invalid numeric value").await;
    }

    #[tokio::test]
    async fn write_requiring_a_reason_is_refused_without_one() {
        let (state, mut me, _other, id) = setup(true).await;
        set_policy(
            &state,
            id,
            writable_with(|p| p.write_requires_reason = Some(true)),
        )
        .await;

        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        assert_rejected(&state, &mut me, id, "c1", "Reason is required").await;

        let blank = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value: 42.0,
            command_id: Some("c2".into()),
            reason: Some("   ".into()),
            signature: None,
        };
        dispatch(&state, "admin", blank).await;
        assert_rejected(&state, &mut me, id, "c2", "Reason is required").await;
    }

    #[tokio::test]
    async fn write_within_the_deadband_is_refused() {
        let (state, mut me, _other, id) = setup(true).await;
        set_policy(
            &state,
            id,
            writable_with(|p| p.write_deadband = Some(Some(5.0))),
        )
        .await;
        state
            .cache
            .update("dev1", HashMap::from([("temp".to_string(), 40.0)]), false)
            .await;

        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await; // |42 - 40| <= 5
        assert_rejected(&state, &mut me, id, "c1", "deadband").await;
    }

    #[tokio::test]
    async fn write_over_the_rate_limit_is_refused() {
        let (state, mut me, _other, id) = setup(true).await;
        set_policy(
            &state,
            id,
            writable_with(|p| p.write_max_rate = Some(Some(1))),
        )
        .await;

        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        assert_accepted(&mut me);

        dispatch(&state, "admin", write_msg(&id.to_string(), "c2")).await;
        assert_rejected(&state, &mut me, id, "c2", "Rate limit").await;
    }

    #[tokio::test]
    async fn reusing_a_command_id_is_refused() {
        let (state, mut me, _other, id) = setup(true).await;
        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        assert_accepted(&mut me);

        dispatch(&state, "admin", write_msg(&id.to_string(), "c1")).await;
        let (_, status, reason) = only_ack(&mut me);
        assert_eq!(status, "rejected");
        assert!(reason.unwrap().contains("already in use"));
        assert_eq!(
            state.storage.get_command_audit("c1").await.unwrap().len(),
            1
        );
    }

    /// What the server's `recv()` returns when the client ends the connection
    /// in a given way, as `(is_routine_disconnect, error text)`. Uses a real
    /// socket so the error is the one tungstenite produces, not a hand-made one.
    async fn server_receive_error(
        client_action: impl AsyncFnOnce(&mut tokio::net::TcpStream),
    ) -> (bool, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (tx, rx) = tokio::sync::oneshot::channel::<(bool, String)>();
        let tx = Arc::new(std::sync::Mutex::new(Some(tx)));
        let app = axum::Router::new().route(
            "/ws",
            axum::routing::get(move |ws: WebSocketUpgrade| {
                let tx = tx.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let verdict = match socket.recv().await {
                            Some(Err(e)) => (is_routine_disconnect(&e), e.to_string()),
                            other => (false, format!("no error: {other:?}")),
                        };
                        if let Some(tx) = tx.lock().unwrap().take() {
                            let _ = tx.send(verdict);
                        }
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                  Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            )
            .await
            .unwrap();
        let mut head = [0u8; 12];
        client.read_exact(&mut head).await.unwrap();
        assert_eq!(&head, b"HTTP/1.1 101", "upgrade accepted");

        client_action(&mut client).await;
        drop(client);

        let verdict = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .expect("server noticed the disconnect")
            .unwrap();
        server.abort();
        verdict
    }

    #[tokio::test]
    async fn a_client_that_closes_the_tcp_stream_is_a_routine_disconnect() {
        let (routine, text) = server_receive_error(async |_client| {}).await;
        assert!(routine, "closed without a closing handshake: {text}");
    }

    #[tokio::test]
    async fn a_reset_connection_is_a_routine_disconnect() {
        let (routine, text) = server_receive_error(async |client| {
            client.set_zero_linger().unwrap();
        })
        .await;
        assert!(routine, "connection reset: {text}");
    }

    #[tokio::test]
    async fn a_protocol_violation_is_still_a_real_error() {
        use tokio::io::AsyncWriteExt;
        // An unmasked client frame: a client bug, not a vanished peer.
        let (routine, text) = server_receive_error(async |client| {
            client.write_all(&[0x82, 0x01, 0x41]).await.unwrap();
        })
        .await;
        assert!(!routine, "must stay a warning: {text}");
    }

    #[test]
    fn io_errors_wrapped_by_the_stack_are_classified_by_kind() {
        use std::io::{Error, ErrorKind};
        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::BrokenPipe,
            ErrorKind::ConnectionAborted,
        ] {
            assert!(is_routine_disconnect(&axum::Error::new(Error::from(kind))));
        }
        for kind in [ErrorKind::PermissionDenied, ErrorKind::InvalidData] {
            assert!(!is_routine_disconnect(&axum::Error::new(Error::from(kind))));
        }
    }
}
