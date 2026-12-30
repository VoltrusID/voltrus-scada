//! Model Context Protocol server built into the Voltrus server.
//!
//! One endpoint, `POST /mcp`, speaks MCP's Streamable HTTP transport in its
//! stateless form: every JSON-RPC request is answered in the HTTP response as
//! `application/json`, there are no sessions and no server-initiated stream
//! (`GET`/`DELETE` answer 405, which the transport allows).
//!
//! Authentication is the REST API's: an `X-API-Key` header, an
//! `Authorization: Bearer <api key>` header (what MCP clients send), or a
//! session cookie. Tools run in-process against the same handlers the REST
//! routes use, so validation, write policy and audit behaviour cannot drift.
//! Authorisation is per tool: read tools need any authenticated principal,
//! operating tools (write_tag, acknowledge_alarm, start/stop_flow) need an
//! operating role ([`crate::api::role_allows_operation`]) and configuration
//! tools the role the REST configuration routes need
//! ([`crate::api::role_allows_configuration`]). Admin-only operations
//! (users, roles, API keys, licence, security) have no tool at all; the
//! whole-project export/import and the catalog import are the exceptions, and
//! only a signed-in admin may call them (`Access::AdminRead`/`AdminWrite`).
//!
//! Guardrails (`mcp:` in the config, state in [`crate::security::McpGuard`]):
//! a read-only mode that hides and refuses write tools, a two-step
//! confirmation for `write_tag` and destructive tools (`confirm_action`), and
//! per-credential rate limits. See `docs/mcp.md`.
//!
//! Add a tool by creating a module under `tools/` that returns a `Vec<Tool>`
//! and listing it in [`tools::registry`].

mod protocol;
mod public;
pub mod tools;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Extension, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;

use crate::api::{AppState, AuthUser, cookie_auth_middleware};

/// Route path of the MCP endpoint.
pub const MCP_PATH: &str = "/mcp";

/// The `/mcp` route with its authentication and request guards. Merged into the
/// API router, so the global rate limiter, body limit and security headers apply.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            MCP_PATH,
            post(handle_post)
                .get(method_not_allowed)
                .delete(method_not_allowed),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_or_public_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            bearer_api_key_middleware,
        ))
        .layer(middleware::from_fn_with_state(state, guard_middleware))
}

/// Username of the anonymous principal of a public endpoint (`mcp.public`).
/// It has the `viewer` role, so the REST handlers it reaches hide what a viewer
/// may not see (device addresses, host names).
pub const PUBLIC_USERNAME: &str = "public";

/// Largest request body a public (anonymous) caller may send.
const PUBLIC_MAX_BODY: usize = 16 * 1024;

/// Most messages in one batch from a public caller.
const PUBLIC_MAX_BATCH: usize = 4;

/// Marks a request served anonymously by `mcp.public`, with the client address
/// its calls are counted against.
#[derive(Clone, Debug)]
pub struct PublicCaller {
    pub client_ip: String,
}

/// Whether the request carries any credential the server would check: an API
/// key (header or query), an `Authorization` header or a session cookie.
fn has_credentials(req: &Request) -> bool {
    let headers = req.headers();
    if headers.contains_key("x-api-key") || headers.contains_key(header::AUTHORIZATION) {
        return true;
    }
    if req
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|p| p.starts_with("api_key=")))
    {
        return true;
    }
    axum_extra::extract::CookieJar::from_headers(headers)
        .get("voltrus_token")
        .is_some_and(|c| !c.value().is_empty())
}

/// With `mcp.public.enabled`, a request with no credentials at all is served
/// as the anonymous viewer [`PUBLIC_USERNAME`]; one with credentials is
/// authenticated as everywhere else, so a wrong key is still refused.
async fn auth_or_public_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    if state.mcp_guard.config().public.enabled && !has_credentials(&req) {
        let client_ip = crate::security::client_ip(&req);
        req.extensions_mut().insert(AuthUser {
            username: PUBLIC_USERNAME.to_string(),
            role: "viewer".to_string(),
        });
        req.extensions_mut().insert(PublicCaller { client_ip });
        return next.run(req).await;
    }
    cookie_auth_middleware(State(state), req, next)
        .await
        .into_response()
}

async fn handle_post(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    public: Option<Extension<PublicCaller>>,
    body: Bytes,
) -> Response {
    let public = public.map(|Extension(p)| p);
    if public.is_some() && body.len() > PUBLIC_MAX_BODY {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(protocol::error_response(
                serde_json::Value::Null,
                protocol::INVALID_REQUEST,
                format!("request too large for the public endpoint (max {PUBLIC_MAX_BODY} bytes)"),
            )),
        )
            .into_response();
    }
    let message: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(protocol::error_response(
                    serde_json::Value::Null,
                    protocol::PARSE_ERROR,
                    format!("parse error: {e}"),
                )),
            )
                .into_response();
        }
    };
    if public.is_some()
        && let serde_json::Value::Array(items) = &message
        && items.len() > PUBLIC_MAX_BATCH
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(protocol::error_response(
                serde_json::Value::Null,
                protocol::INVALID_REQUEST,
                format!("the public endpoint takes at most {PUBLIC_MAX_BATCH} messages per batch"),
            )),
        )
            .into_response();
    }
    match protocol::handle_message(&state, &user, public.as_ref(), message).await {
        Some(reply) => Json(reply).into_response(),
        // Notifications and client responses need no body.
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// The server offers no SSE stream and keeps no sessions.
async fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        Json(json!({"error": "this MCP endpoint is stateless: use POST with a JSON-RPC message"})),
    )
        .into_response()
}

/// Rejects cross-origin browser requests (DNS-rebinding and cookie-riding
/// protection the MCP transport requires), insists on a JSON body, and tells a
/// client with no credentials which scheme to use. Non-browser MCP clients send
/// no `Origin` header and are unaffected.
async fn guard_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if let Some(origin) = req.headers().get(header::ORIGIN) {
        let host = req.headers().get(header::HOST);
        if !origin_allowed(origin, host, state.cors_origin.as_deref()) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"error": "origin not allowed"})),
            )
                .into_response();
        }
    }
    if req.method() == axum::http::Method::POST {
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_ascii_lowercase())
            .is_some_and(|v| v == "application/json" || v.starts_with("application/json;"));
        if !is_json {
            return (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                Json(json!({"error": "Content-Type must be application/json"})),
            )
                .into_response();
        }
    }
    let mut resp = next.run(req).await;
    if resp.status() == StatusCode::UNAUTHORIZED {
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"voltrus\""),
        );
    }
    resp
}

/// An `Origin` is allowed when it names the host the request was sent to, or is
/// one of the configured `cors_origin` entries.
fn origin_allowed(
    origin: &HeaderValue,
    host: Option<&HeaderValue>,
    cors_origin: Option<&str>,
) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let origin = origin.trim_end_matches('/');
    if let Some(configured) = cors_origin
        && configured
            .split(',')
            .any(|o| o.trim().trim_end_matches('/').eq_ignore_ascii_case(origin))
    {
        return true;
    }
    let authority = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin);
    host.and_then(|h| h.to_str().ok())
        .is_some_and(|h| h.eq_ignore_ascii_case(authority))
}

/// MCP clients send credentials as `Authorization: Bearer <token>`. When the
/// token is a valid API key and no `X-API-Key` header is present, hand it to
/// the shared authentication middleware as one, so a key authenticates the same
/// way here as on the REST routes. Any other bearer token is left alone for an
/// add-on edition's identity provider.
async fn bearer_api_key_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    if !req.headers().contains_key("x-api-key")
        && let Some(token) = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|t| t.trim().to_string())
        && !token.is_empty()
        && matches!(state.storage.validate_api_key(&token).await, Ok(Some(_)))
        && let Ok(value) = HeaderValue::from_str(&token)
    {
        req.headers_mut().insert("x-api-key", value);
    }
    next.run(req).await
}
