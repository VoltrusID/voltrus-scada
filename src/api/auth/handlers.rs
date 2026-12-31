use axum::Json;
use axum::extract::{ConnectInfo, Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum_extra::extract::CookieJar;
use serde_json::json;
use std::net::SocketAddr;

use super::*;

/// The answer to every refused password sign-in: a wrong password, an unknown
/// user and a locked account look the same, so the answer does not tell
/// which accounts exist.
pub const LOGIN_REFUSED: &str = "Invalid credentials, or too many attempts: try again later";

fn extract_user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = crate::models::LoginRequest,
    responses(
        (status = 200, body = serde_json::Value),
        (status = 401),
        (status = 403),
        (status = 429),
    ),
    tag = "Auth",
)]
pub async fn login(
    State(state): State<AppState>,
    Extension(crate::security::ClientIp(client_ip)): Extension<crate::security::ClientIp>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<impl IntoResponse, AppError> {
    let secure = state
        .cookie_secure
        .resolve(crate::security::request_is_https(
            peer.as_ref().map(|Extension(ConnectInfo(p))| p),
            &headers,
        ));
    let source_ip = Some(client_ip.clone());
    let user_agent = extract_user_agent(&headers);
    let listed_shared = state.public_demo.is_listed(&body.username);
    // Failures count per address (IPv6: per /64); this machine is not
    // counted across accounts (see counts_per_address).
    let source = crate::security::throttle_key(&client_ip);
    let count_source = counts_per_address(&client_ip);
    // The in-memory per-username limit is kept per address, or one address
    // typing wrong passwords would shut everyone else out of the account.
    let rate_key_user = format!("login:{}@{}", body.username, source);

    // Check username-based rate limit
    if !state.login_rate_limiter.is_allowed(&rate_key_user) {
        state
            .intrusion_detector
            .record_rate_limited(&state, &client_ip)
            .await;
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Too many login attempts. Please try again later."})),
        )
            .into_response());
    }

    let start_time = std::time::Instant::now();
    let target_duration = std::time::Duration::from_millis(300);

    // Perform login logic
    let user = state.storage.get_user_by_username(&body.username).await?;
    let shared = user
        .as_ref()
        .is_some_and(|u| state.public_demo.is_shared(&u.username, &u.role));
    if listed_shared && !shared && user.is_some() {
        tracing::warn!(
            "shared_accounts lists '{}', but it is an admin account: not treated as shared",
            body.username
        );
    }
    // Failures are counted per (account, address), per address and per
    // account (storage/login_failures.rs), from before the password is
    // checked. A shared account counts none: anyone could lock it for
    // everyone. Unknown usernames count for the address only.
    let now_secs = crate::timeutil::now_secs();
    let attempt = if shared {
        Ok(None)
    } else {
        state
            .storage
            .begin_login_attempt(
                user.as_ref().map(|u| u.username.as_str()),
                &source,
                count_source,
                now_secs,
            )
            .await?
            .map(Some)
    };
    let (response_status, response_json, new_jar) = match attempt {
        Err(block) => {
            // Only existing accounts lock (per address or backing off), so
            // those answer like a wrong password. The address lock applies
            // to every name and may say so.
            let (status, error, details) = match block {
                crate::storage::LoginBlock::Pair { .. } => (
                    StatusCode::UNAUTHORIZED,
                    LOGIN_REFUSED,
                    "Attempted login on an account locked for this address",
                ),
                crate::storage::LoginBlock::Source { .. } => (
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many login attempts. Please try again later.",
                    "Attempted login from an address locked after too many failures",
                ),
                crate::storage::LoginBlock::Account { .. } => (
                    StatusCode::UNAUTHORIZED,
                    LOGIN_REFUSED,
                    "Attempted login from a new address while the account is backing off",
                ),
            };
            let _ = state
                .storage
                .insert_security_event(&crate::models::CreateSecurityEvent {
                    event_type: "login_locked".into(),
                    severity: "warning".into(),
                    source_ip: source_ip.clone(),
                    user_agent: user_agent.clone(),
                    username: Some(body.username.clone()),
                    details: Some(details.into()),
                })
                .await;
            state
                .intrusion_detector
                .record_failed_login(
                    &state,
                    &client_ip,
                    user.as_ref().map(|u| u.username.as_str()),
                )
                .await;
            (status, json!({"error": error}), jar)
        }
        Ok(attempt) => match user {
            Some(user) => {
                check_password_and_login(
                    state,
                    body,
                    user,
                    jar,
                    &rate_key_user,
                    &client_ip,
                    attempt,
                    user_agent.clone(),
                    secure,
                    shared,
                )
                .await
            }
            None => {
                state.login_rate_limiter.record_attempt(&rate_key_user);
                if let Some(attempt) = attempt {
                    let _ = state.storage.fail_login_attempt(attempt).await;
                }
                let _ = state
                    .storage
                    .insert_security_event(&crate::models::CreateSecurityEvent {
                        event_type: "login_failed".into(),
                        severity: "warning".into(),
                        source_ip: source_ip.clone(),
                        user_agent: user_agent.clone(),
                        username: Some(body.username.clone()),
                        details: Some("Unknown username".into()),
                    })
                    .await;
                state
                    .intrusion_detector
                    .record_failed_login(&state, &client_ip, None)
                    .await;
                (
                    StatusCode::UNAUTHORIZED,
                    json!({"error": LOGIN_REFUSED}),
                    jar,
                )
            }
        },
    };

    // Timing attack mitigation: ensure response takes at least target_duration
    let elapsed = start_time.elapsed();
    if elapsed < target_duration {
        tokio::time::sleep(target_duration - elapsed).await;
    }

    Ok((new_jar, (response_status, Json(response_json))).into_response())
}

/// Whether failures from `client_ip` count towards the address's own limit
/// across all accounts. Not for this machine: it is where the native console
/// and a local reverse proxy connect from, and a proxy that does not pass the
/// client address on (see `trusted_proxy`) would make every user one address,
/// so a few typos across the plant would lock everyone out of sign-in.
fn counts_per_address(client_ip: &str) -> bool {
    !crate::security::is_loopback(client_ip)
}

async fn check_password_and_login(
    state: AppState,
    body: LoginRequest,
    user: User,
    jar: CookieJar,
    rate_key_user: &str,
    client_ip: &str,
    attempt: Option<crate::storage::LoginAttempt>,
    user_agent: Option<String>,
    secure: bool,
    shared: bool,
) -> (StatusCode, serde_json::Value, CookieJar) {
    let source_ip = Some(client_ip.to_string());
    if !verify_password(&body.password, &user.password_hash) {
        state.login_rate_limiter.record_attempt(rate_key_user);
        // A shared account counts no failures: anyone could lock it for everyone.
        let outcome = match attempt {
            Some(attempt) => state
                .storage
                .fail_login_attempt(attempt)
                .await
                .unwrap_or_default(),
            None => crate::storage::FailureOutcome::default(),
        };
        if outcome.pair_locked {
            tracing::warn!(
                "Sign-in to {} from {client_ip} locked after too many wrong passwords",
                user.username
            );
        }
        if outcome.source_locked {
            tracing::warn!("Sign-in from {client_ip} locked after too many wrong passwords");
        }
        if outcome.account_backoff {
            tracing::warn!(
                "Account {} is backing off sign-ins from new addresses after too many wrong passwords",
                user.username
            );
        }

        let _ = state
            .storage
            .insert_security_event(&crate::models::CreateSecurityEvent {
                event_type: "login_failed".into(),
                severity: "warning".into(),
                source_ip: source_ip.clone(),
                user_agent: user_agent.clone(),
                username: Some(body.username.clone()),
                details: Some(if shared {
                    "Invalid password (shared account)".to_string()
                } else {
                    format!(
                        "Invalid password (attempt {} from this address)",
                        outcome.pair_failures
                    )
                }),
            })
            .await;
        state
            .intrusion_detector
            .record_failed_login(&state, client_ip, Some(&user.username))
            .await;

        return (
            StatusCode::UNAUTHORIZED,
            json!({"error": LOGIN_REFUSED}),
            jar,
        );
    }

    // Two-step sign-in: the password alone opens nothing. Its attempt is
    // taken back without clearing the count, so knowing the password gives no
    // fresh budget; wrong codes have a limit of their own.
    if !user.disabled && !shared {
        match second_step(&state, &user, body.code.as_deref()).await {
            Ok(SecondStep::Passed(details)) => {
                if let Some(details) = details {
                    tracing::warn!("{details}");
                    log_code_event(
                        &state,
                        "login_recovery_code",
                        client_ip,
                        &user_agent,
                        &user,
                        details,
                    )
                    .await;
                }
            }
            Ok(SecondStep::Refused {
                status,
                error,
                event,
            }) => {
                if let Some(attempt) = attempt {
                    let _ = state.storage.cancel_login_attempt(attempt).await;
                }
                if let Some(details) = event {
                    log_code_event(
                        &state,
                        "login_failed",
                        client_ip,
                        &user_agent,
                        &user,
                        details.into(),
                    )
                    .await;
                    state
                        .intrusion_detector
                        .record_failed_login(&state, client_ip, Some(&user.username))
                        .await;
                }
                return (
                    status,
                    json!({"error": error, "two_step_required": true}),
                    jar,
                );
            }
            // Unknown is not off: no session without an answer.
            Err(e) => {
                tracing::error!(
                    "Could not check two-step sign-in of {}: {e:#}",
                    user.username
                );
                if let Some(attempt) = attempt {
                    let _ = state.storage.cancel_login_attempt(attempt).await;
                }
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "Sign-in could not be checked. Try again."}),
                    jar,
                );
            }
        }
    }

    // The password was right: take the attempt back and clear this
    // address's count (a disabled account too, its password is not guessed).
    if let Some(attempt) = attempt {
        let _ = state.storage.succeed_login_attempt(attempt).await;
    }
    if user.disabled {
        let _ = state
            .storage
            .insert_security_event(&crate::models::CreateSecurityEvent {
                event_type: "login_disabled".into(),
                severity: "warning".into(),
                source_ip,
                user_agent,
                username: Some(body.username.clone()),
                details: Some("Login on a disabled account".into()),
            })
            .await;
        return (
            StatusCode::FORBIDDEN,
            json!({"error": "Account disabled"}),
            jar,
        );
    }

    // Successful login — reset failed attempts, then open the session.
    state.login_rate_limiter.cleanup();
    // An expired password (add-on password policy) is answered like a
    // password the admin asked to change.
    let password_expired = !shared && state.ext.password_expired(&user).await;
    // Kept on the account until the password is changed, so every session of
    // the user (this one, others already open, the WebSocket) is held to the
    // change, not only this sign-in's answer.
    if password_expired && !user.must_change_password {
        let _ = state
            .storage
            .set_must_change_password(&body.username, true)
            .await;
    }
    let policy = state.ext.session_policy(&body.username, &user.role).await;
    let jar = issue_session_with_policy(
        &state.storage,
        &state.auth_secret,
        secure,
        jar,
        &body.username,
        &user.role,
        &policy,
    )
    .await;
    // Refreshes are not sign-ins and are not logged; SSO sign-ins log their
    // own `login_success` (add-on edition).
    let _ = state
        .storage
        .insert_security_event(&crate::models::CreateSecurityEvent {
            event_type: "login_success".into(),
            severity: "info".into(),
            source_ip,
            user_agent,
            username: Some(body.username.clone()),
            details: Some(format!("Password sign-in (role {})", user.role)),
        })
        .await;
    (
        StatusCode::OK,
        json!({
            "ok": true,
            "username": body.username,
            "role": user.role,
            // Nobody can change a shared account's password, so never ask.
            "must_change_password": (user.must_change_password || password_expired) && !shared,
            "password_expired": password_expired,
            "shared": shared,
            "session": super::session_json(&policy),
        }),
        jar,
    )
}

enum SecondStep {
    /// Off, or the code was right; with a note for the log when a recovery
    /// code was spent.
    Passed(Option<String>),
    Refused {
        status: StatusCode,
        error: &'static str,
        /// For the security log; none for the first ask.
        event: Option<&'static str>,
    },
}

async fn second_step(
    state: &AppState,
    user: &User,
    code: Option<&str>,
) -> anyhow::Result<SecondStep> {
    use crate::storage::CodeCheck;
    let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) else {
        let on = state.storage.two_step_status(&user.username).await?.enabled;
        return Ok(if on {
            SecondStep::Refused {
                status: StatusCode::UNAUTHORIZED,
                error: "Enter the code of your authenticator app",
                event: None,
            }
        } else {
            SecondStep::Passed(None)
        });
    };
    let now = crate::timeutil::now_secs();
    let outcome = state
        .storage
        .check_two_step(&user.username, &state.auth_secret, code, now)
        .await?;
    Ok(match outcome {
        None | Some(CodeCheck::Right) => SecondStep::Passed(None),
        Some(CodeCheck::Recovery { left }) => SecondStep::Passed(Some(format!(
            "{} signed in with a recovery code ({left} left)",
            user.username
        ))),
        Some(CodeCheck::Wrong) => SecondStep::Refused {
            status: StatusCode::UNAUTHORIZED,
            error: "That code is not right",
            event: Some("Right password, wrong two-step code"),
        },
        Some(CodeCheck::Locked) => SecondStep::Refused {
            status: StatusCode::TOO_MANY_REQUESTS,
            error: super::two_step::LOCKED,
            event: Some("Right password, two-step codes locked after too many wrong ones"),
        },
    })
}

async fn log_code_event(
    state: &AppState,
    event_type: &str,
    client_ip: &str,
    user_agent: &Option<String>,
    user: &User,
    details: String,
) {
    let _ = state
        .storage
        .insert_security_event(&crate::models::CreateSecurityEvent {
            event_type: event_type.into(),
            severity: "warning".into(),
            source_ip: Some(client_ip.to_string()),
            user_agent: user_agent.clone(),
            username: Some(user.username.clone()),
            details: Some(details),
        })
        .await;
}

/// Open a login session for an authenticated user: a signed access token and a
/// rotating refresh token, both set as the `voltrus_token` and `voltrus_refresh`
/// cookies. Local login and add-on sign-in providers (SSO) share it so every
/// session looks the same to the rest of the server.
///
/// Other sessions of the same user (another browser or device) keep their
/// refresh tokens; only the refresh token this client presents is replaced by
/// the new one.
///
/// The session gets no limit beyond the core's; use
/// [`issue_session_with_policy`] with the edition's
/// [`crate::edition::Extension::session_policy`] to cap the first access
/// token too (refreshes apply the policy either way).
pub async fn issue_session(
    storage: &crate::storage::Storage,
    auth_secret: &str,
    cookie_secure: bool,
    jar: CookieJar,
    username: &str,
    role: &str,
) -> CookieJar {
    issue_session_with_policy(
        storage,
        auth_secret,
        cookie_secure,
        jar,
        username,
        role,
        &crate::edition::SessionPolicy::default(),
    )
    .await
}

/// [`issue_session`] under a session policy: the access token lives no longer
/// than the idle timeout or the session's absolute lifetime.
pub async fn issue_session_with_policy(
    storage: &crate::storage::Storage,
    auth_secret: &str,
    cookie_secure: bool,
    jar: CookieJar,
    username: &str,
    role: &str,
    policy: &crate::edition::SessionPolicy,
) -> CookieJar {
    if let Some(old) = jar.get("voltrus_refresh") {
        let old_hash = hash_refresh_token(old.value());
        let _ = storage.revoke_refresh_token(&old_hash).await;
    }

    let now = crate::timeutil::now_secs();
    let ttl_ms = super::access_ttl_ms(policy, now, now);
    let access_token = create_token_with_ttl(username, role, auth_secret, ttl_ms);

    // Generate refresh token
    let refresh_token_raw = generate_refresh_token();
    let refresh_hash = hash_refresh_token(&refresh_token_raw);
    let refresh_expires = now + REFRESH_TOKEN_EXPIRY_SECS;
    let _ = storage
        .create_session_refresh_token(username, &refresh_hash, refresh_expires, now, now, now)
        .await;

    let access_cookie = super::access_cookie(access_token, cookie_secure, ttl_ms);

    let refresh_cookie =
        axum_extra::extract::cookie::Cookie::build(("voltrus_refresh", refresh_token_raw))
            .http_only(true)
            .secure(cookie_secure)
            .same_site(axum_extra::extract::cookie::SameSite::Strict)
            .max_age(time::Duration::seconds(REFRESH_TOKEN_EXPIRY_SECS))
            .path("/")
            .build();

    jar.add(access_cookie).add(refresh_cookie)
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses(
        (status = 200, body = serde_json::Value),
    ),
    tag = "Auth",
)]
pub async fn logout(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
) -> impl IntoResponse {
    // The user is the refresh token's, else the access token's; a request
    // with neither signs nobody out and is not logged.
    let mut username = None;
    if let Some(refresh_cookie) = jar.get("voltrus_refresh") {
        let refresh_hash = hash_refresh_token(refresh_cookie.value());
        if let Ok(Some(rt)) = state.storage.get_refresh_token_by_hash(&refresh_hash).await
            && rt.revoked_at.is_none()
        {
            username = Some(rt.username);
        }
        let _ = state.storage.revoke_refresh_token(&refresh_hash).await;
    }
    if username.is_none()
        && let Some(token) = jar.get("voltrus_token")
    {
        username = verify_token(token.value(), &state.auth_secret).map(|c| c.username);
    }
    if let Some(username) = username {
        let ip = crate::security::client_ip_from_parts(
            peer.as_ref().map(|Extension(ConnectInfo(p))| *p),
            &headers,
        );
        let _ = state
            .storage
            .insert_security_event(&crate::models::CreateSecurityEvent {
                event_type: "logout".into(),
                severity: "info".into(),
                source_ip: Some(ip),
                user_agent: extract_user_agent(&headers),
                username: Some(username),
                details: Some("Signed out".into()),
            })
            .await;
    }

    let access_cookie = axum_extra::extract::cookie::Cookie::build(("voltrus_token", ""))
        .max_age(time::Duration::seconds(0))
        .path("/")
        .build();
    let refresh_cookie = axum_extra::extract::cookie::Cookie::build(("voltrus_refresh", ""))
        .max_age(time::Duration::seconds(0))
        .path("/")
        .build();
    (
        jar.add(access_cookie).add(refresh_cookie),
        Json(json!({"ok": true})),
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    responses(
        (status = 200, body = serde_json::Value),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn auth_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> impl IntoResponse {
    let token = jar.get("voltrus_token").map(|c| c.value()).unwrap_or("");
    if token.is_empty() {
        // An API key (the command-line client's `voltrus whoami`): its
        // effective role, and `api_key:<id>` as the name.
        if let Some(key) = headers
            .get("X-API-Key")
            .and_then(|h| h.to_str().ok())
            .filter(|k| !k.is_empty())
            && let Some((user, _)) =
                crate::api::auth_middleware::authenticate_api_key(&state, key).await
        {
            return Json(json!({
                "authenticated": true,
                "username": user.username,
                "role": user.role,
                "api_key": true,
            }));
        }
        return Json(json!({"authenticated": false}));
    }
    match crate::api::auth_middleware::verify_session_user(&state, token).await {
        Some((claims, user)) => {
            let shared = state.public_demo.is_shared(&claims.username, &claims.role);
            let policy = state
                .ext
                .session_policy(&claims.username, &claims.role)
                .await;
            // A reloaded page learns here that the session may only change
            // the password (every other call answers 403
            // `password_change_required`).
            let must_change = crate::api::auth_middleware::password_change_pending(&state, &user);
            let password_expired = must_change && state.ext.password_expired(&user).await;
            Json(json!({
                "authenticated": true,
                "username": claims.username,
                "role": claims.role,
                "shared": shared,
                "must_change_password": must_change,
                "password_expired": password_expired,
                "session": super::session_json(&policy),
            }))
        }
        None => Json(json!({"authenticated": false})),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/refresh",
    responses(
        (status = 200, body = serde_json::Value),
        (status = 401),
    ),
    tag = "Auth",
)]
pub async fn refresh_token(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<impl IntoResponse, AppError> {
    let secure = state
        .cookie_secure
        .resolve(crate::security::request_is_https(
            peer.as_ref().map(|Extension(ConnectInfo(p))| p),
            &headers,
        ));
    let refresh_token = jar.get("voltrus_refresh").map(|c| c.value()).unwrap_or("");
    if refresh_token.is_empty() {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "unauthorized"})),
        )
            .into_response());
    }

    let refresh_hash = hash_refresh_token(refresh_token);
    let valid = match state
        .storage
        .get_refresh_token_by_hash(&refresh_hash)
        .await?
    {
        Some(rt) if rt.revoked_at.is_none() && rt.expires_at > crate::timeutil::now_secs() => {
            // Revoke old token (rotation)
            let _ = state.storage.revoke_refresh_token(&rt.token_hash).await;
            // A deleted or disabled account gets no new session, even from a
            // refresh token that was never revoked.
            state
                .storage
                .get_user_by_username(&rt.username)
                .await?
                .filter(|user| !user.disabled)
                .map(|user| (user, rt))
        }
        _ => None,
    };
    match valid {
        Some((user, rt)) => {
            // Session limits of the add-on edition (none in Core).
            let now = crate::timeutil::now_secs();
            let policy = state.ext.session_policy(&user.username, &user.role).await;
            let started = rt.session_started_at.unwrap_or(rt.created_at);
            let last_active = rt.last_activity_at.unwrap_or(rt.created_at);
            if let Some(end) = super::session_ended(&policy, started, last_active, now) {
                return Ok((
                    clear_session_cookies(jar),
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": end.message(), "code": end.code()})),
                    ),
                )
                    .into_response());
            }

            // A password that expired since sign-in holds the session to a
            // change, as at sign-in (the hook is asked again on every refresh).
            let shared = state.public_demo.is_shared(&user.username, &user.role);
            if !shared && !user.must_change_password && state.ext.password_expired(&user).await {
                let _ = state
                    .storage
                    .set_must_change_password(&user.username, true)
                    .await;
            }

            // Create new tokens
            let ttl_ms = super::access_ttl_ms(&policy, started, now);
            let new_access =
                create_token_with_ttl(&user.username, &user.role, &state.auth_secret, ttl_ms);
            let new_refresh_raw = generate_refresh_token();
            let new_refresh_hash = hash_refresh_token(&new_refresh_raw);
            let refresh_expires = now + REFRESH_TOKEN_EXPIRY_SECS;
            let _ = state
                .storage
                .create_session_refresh_token(
                    &user.username,
                    &new_refresh_hash,
                    refresh_expires,
                    now,
                    started,
                    last_active,
                )
                .await;

            let access_cookie = super::access_cookie(new_access, secure, ttl_ms);

            let refresh_cookie =
                axum_extra::extract::cookie::Cookie::build(("voltrus_refresh", new_refresh_raw))
                    .http_only(true)
                    .secure(secure)
                    .same_site(axum_extra::extract::cookie::SameSite::Strict)
                    .max_age(time::Duration::seconds(REFRESH_TOKEN_EXPIRY_SECS))
                    .path("/")
                    .build();

            let jar = jar.add(access_cookie).add(refresh_cookie);
            Ok((jar, Json(json!({"ok": true}))).into_response())
        }
        None => {
            // Clear cookies on invalid refresh
            let access_cookie = axum_extra::extract::cookie::Cookie::build(("voltrus_token", ""))
                .max_age(time::Duration::seconds(0))
                .path("/")
                .build();
            let refresh_cookie =
                axum_extra::extract::cookie::Cookie::build(("voltrus_refresh", ""))
                    .max_age(time::Duration::seconds(0))
                    .path("/")
                    .build();
            let jar = jar.add(access_cookie).add(refresh_cookie);
            Ok((
                jar,
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "unauthorized"})),
                ),
            )
                .into_response())
        }
    }
}

/// Expire both session cookies.
fn clear_session_cookies(jar: CookieJar) -> CookieJar {
    let access_cookie = axum_extra::extract::cookie::Cookie::build(("voltrus_token", ""))
        .max_age(time::Duration::seconds(0))
        .path("/")
        .build();
    let refresh_cookie = axum_extra::extract::cookie::Cookie::build(("voltrus_refresh", ""))
        .max_age(time::Duration::seconds(0))
        .path("/")
        .build();
    jar.add(access_cookie).add(refresh_cookie)
}

#[utoipa::path(
    post,
    path = "/api/v1/seed",
    responses(
        (status = 200, body = serde_json::Value),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn seed(State(state): State<AppState>) -> Result<impl IntoResponse, AppError> {
    state.storage.seed_database(&[]).await?;
    Ok(Json(json!({"ok": true})))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/change-password",
    request_body = crate::models::ChangePasswordRequest,
    responses(
        (status = 200, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn change_password(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    jar: CookieJar,
    Json(body): Json<ChangePasswordRequest>,
) -> Result<impl IntoResponse, AppError> {
    if state.public_demo.is_shared(&auth.username, &auth.role) {
        return Err(AppError::forbidden(
            crate::api::shared_accounts::SHARED_ACCOUNT_REFUSAL,
        ));
    }
    if let Err(message) = check_password_length(&body.new_password) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response());
    }
    let user = state
        .storage
        .get_user_by_username(&auth.username)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;

    // Guesses of the current password are counted like wrong signature
    // passwords, so a session left open cannot be used to find it.
    use crate::api::signature::{SessionPassword, check_session_password};
    match check_session_password(
        &state,
        &user.username,
        &body.old_password,
        &user.password_hash,
    )
    .await?
    {
        SessionPassword::Right => {}
        SessionPassword::Wrong { locked: false, .. } => {
            return Ok((
                StatusCode::FORBIDDEN,
                Json(json!({"error": "Current password is incorrect"})),
            )
                .into_response());
        }
        SessionPassword::Wrong { locked: true, .. } | SessionPassword::Locked => {
            return Ok((
                StatusCode::FORBIDDEN,
                Json(json!({"error": "Too many wrong passwords. Try again later."})),
            )
                .into_response());
        }
    }
    if let Err(message) = check_password_policy(
        &state,
        &user.username,
        &user.role,
        &body.new_password,
        crate::edition::PasswordChangeKind::SelfService,
    )
    .await
    {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response());
    }

    let hash = hash_password(&body.new_password);
    state.storage.update_user_password(user.id, &hash).await?;
    // Sign out every other session of the user (a stolen session must not
    // outlive the password it was opened with); this one keeps its refresh token.
    let own_refresh = jar
        .get("voltrus_refresh")
        .map(|c| hash_refresh_token(c.value()));
    state
        .storage
        .revoke_other_user_refresh_tokens(&user.username, own_refresh.as_deref())
        .await?;
    if user.username == "admin" {
        crate::storage::remove_initial_admin_password(state.storage.db_path());
    }
    state
        .ext
        .password_changed(
            &user.username,
            &hash,
            crate::edition::PasswordChangeKind::SelfService,
        )
        .await;
    state.audit_logger.log(crate::security::AuditEvent {
        action: "change_password".to_string(),
        username: user.username.clone(),
        resource: format!("user:{}", user.username),
        details: Some("self_service".to_string()),
    });
    Ok(Json(json!({"ok": true})).into_response())
}

/// Fewest characters (not bytes) a new password may have.
pub(crate) const MIN_PASSWORD_CHARS: usize = 8;

/// The core's minimum length. `Err` is the message for the user.
pub(crate) fn check_password_length(new_password: &str) -> Result<(), String> {
    if new_password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(format!(
            "Password must be at least {MIN_PASSWORD_CHARS} characters"
        ));
    }
    Ok(())
}

/// The policy for every password set through the API, by the user or by an
/// admin: the core's minimum length, then the add-on edition's policy
/// ([`crate::edition::Extension::validate_new_password`]). `Err` is the
/// message for the user.
pub(crate) async fn check_password_policy(
    state: &AppState,
    username: &str,
    role: &str,
    new_password: &str,
    kind: crate::edition::PasswordChangeKind,
) -> Result<(), String> {
    check_password_length(new_password)?;
    let check = crate::edition::PasswordCheck {
        username: username.to_string(),
        role: role.to_string(),
        new_password: new_password.to_string(),
        kind,
    };
    state.ext.validate_new_password(&check).await
}
