//! Page tokens: `POST /api/v1/live/token`.
//!
//! A page token opens one live connection. It is short-lived, signed with the
//! server's secret under its own prefix (so it is never accepted as a session
//! token, and a session token is never accepted as one), and carries the
//! rights of the user or key it was issued to: read, and write when the role
//! may operate and the page did not ask for read only. Admin roles get no page
//! token: a custom page is not a place to hold configuration rights.

use axum::Json;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::cookie::CookieJar;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::super::auth_middleware::{ApiKeyAuth, AuthCredential, AuthUser};
use super::super::websocket::{SessionTie, WsPrincipal};
use super::AppState;

/// The prefix of a page token.
const PREFIX: &str = "vlt1";
/// Signed together with the payload, so no other token signed with the same
/// secret verifies as a page token.
const DOMAIN: &str = "voltrus-live-token:";

/// What a page token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageClaims {
    /// The user name, or `api_key:<id>`.
    pub sub: String,
    /// The API key id when issued to a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<i64>,
    /// The role at issue; the connection closes when it changes.
    pub role: String,
    /// Whether the page may write.
    pub write: bool,
    /// Valid until, Unix ms.
    pub exp: u64,
    /// The sign-in session (refresh-token chain) it came from: the
    /// connection ends with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<i64>,
    /// Without a session: the expiry of the access token it came from, Unix ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_exp: Option<u64>,
}

impl PageClaims {
    /// Who is on the other end, for the role checks of the WebSocket.
    pub(in crate::api) fn principal(&self) -> WsPrincipal {
        match self.key {
            Some(id) => WsPrincipal::ApiKey(id),
            None => WsPrincipal::User(self.sub.clone()),
        }
    }

    /// How the connection is tied to the sign-in it came from.
    pub(in crate::api) fn tie(&self) -> SessionTie {
        match (self.key, self.session, self.access_exp) {
            (Some(_), _, _) => SessionTie::None,
            (None, Some(started_at), _) => SessionTie::Refresh { started_at },
            (None, None, Some(exp_ms)) => SessionTie::Expires { exp_ms },
            (None, None, None) => SessionTie::None,
        }
    }
}

/// Sign `claims` into a page token.
pub fn sign(claims: &PageClaims, secret: &str) -> String {
    let payload = serde_json::to_string(claims).expect("claims serialize");
    let sig = crate::api::auth::hmac_sign(&format!("{DOMAIN}{payload}"), secret);
    format!(
        "{PREFIX}.{}.{sig}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload)
    )
}

/// The claims of a valid, unexpired page token.
pub fn verify(token: &str, secret: &str, now_ms: u64) -> Option<PageClaims> {
    let mut parts = token.splitn(3, '.');
    if parts.next()? != PREFIX {
        return None;
    }
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(parts.next()?)
        .ok()?;
    let payload = String::from_utf8(payload).ok()?;
    let sig = parts.next()?;
    let expected = crate::api::auth::hmac_sign(&format!("{DOMAIN}{payload}"), secret);
    if !crate::api::auth::constant_time_equal(sig, &expected) {
        return None;
    }
    let claims: PageClaims = serde_json::from_str(&payload).ok()?;
    (claims.exp > now_ms).then_some(claims)
}

/// Roles that never get a page token.
pub fn role_refused(role: &str) -> bool {
    role == "admin"
}

#[derive(Debug, Default, Deserialize)]
pub struct TokenQuery {
    /// `true`: a token without write rights even when the role may write.
    #[serde(default)]
    pub read_only: bool,
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error": message, "code": code}))).into_response()
}

/// `POST /api/v1/live/token[?read_only=true]`: a page token for the signed-in
/// user (session cookie) or the API key of the request.
pub async fn issue_token(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Extension(credential): Extension<AuthCredential>,
    key: Option<Extension<ApiKeyAuth>>,
    jar: CookieJar,
    Query(query): Query<TokenQuery>,
) -> Response {
    let settings = super::settings();
    if !settings.enabled {
        return refuse(
            StatusCode::NOT_FOUND,
            "disabled",
            "Custom web pages are switched off (custom_ui.enabled)",
        );
    }
    let read_only = query.read_only;
    if role_refused(&auth.role) {
        return refuse(
            StatusCode::FORBIDDEN,
            "admin_refused",
            "Admin accounts get no page token. Sign in to custom pages with an operator or viewer account.",
        );
    }
    let now = crate::timeutil::now_millis() as u64;
    let exp = now + settings.token_ttl_secs * 1000;
    let write = !read_only && super::super::role_allows_operation(&auth.role);
    let claims = match credential {
        AuthCredential::ApiKey => {
            let Some(Extension(key)) = key else {
                return refuse(StatusCode::UNAUTHORIZED, "unauthorized", "No API key");
            };
            PageClaims {
                sub: format!("api_key:{}", key.id),
                key: Some(key.id),
                role: auth.role.clone(),
                write,
                exp,
                session: None,
                access_exp: None,
            }
        }
        AuthCredential::Session => {
            let access = jar.get("voltrus_token").map(|c| c.value().to_string());
            let Some((session_claims, _)) = (match access {
                Some(t) => crate::api::auth_middleware::verify_session_user(&state, &t).await,
                None => None,
            }) else {
                return refuse(StatusCode::UNAUTHORIZED, "unauthorized", "Not signed in");
            };
            let refresh = jar.get("voltrus_refresh").map(|c| c.value().to_string());
            let tie = SessionTie::of(&state, &session_claims, refresh.as_deref()).await;
            let (session, access_exp) = match tie {
                SessionTie::Refresh { started_at } => (Some(started_at), None),
                SessionTie::Expires { exp_ms } => (None, Some(exp_ms)),
                SessionTie::None => (None, None),
            };
            PageClaims {
                sub: auth.username.clone(),
                key: None,
                role: auth.role.clone(),
                write,
                exp,
                session,
                access_exp,
            }
        }
        _ => {
            return refuse(
                StatusCode::FORBIDDEN,
                "credential_refused",
                "Page tokens are issued to a signed-in session or an API key",
            );
        }
    };
    let token = sign(&claims, &state.auth_secret);
    let mut res = Json(json!({
        "token": token,
        "expires_in": settings.token_ttl_secs,
        "user": claims.sub,
        "role": claims.role,
        "can_write": claims.write,
        "url": "/api/v1/live/ws",
        "protocol": super::protocol::PROTOCOL_VERSION,
    }))
    .into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims() -> PageClaims {
        PageClaims {
            sub: "op".into(),
            key: None,
            role: "operator".into(),
            write: true,
            exp: 10_000,
            session: Some(5),
            access_exp: None,
        }
    }

    #[test]
    fn round_trip() {
        let t = sign(&claims(), "secret-secret-secret");
        assert!(t.starts_with("vlt1."));
        assert_eq!(verify(&t, "secret-secret-secret", 9_999), Some(claims()));
    }

    #[test]
    fn expired_or_foreign_tokens_fail() {
        let t = sign(&claims(), "secret-secret-secret");
        assert_eq!(verify(&t, "secret-secret-secret", 10_000), None);
        assert_eq!(verify(&t, "another-secret-xyz", 1), None);
        // A session token signed with the same secret is not a page token.
        let session = crate::api::auth::create_token("op", "operator", "secret-secret-secret");
        assert_eq!(verify(&session, "secret-secret-secret", 1), None);
        // And a page token is not a session token.
        assert!(crate::api::auth::verify_token(&t, "secret-secret-secret").is_none());
    }

    #[test]
    fn tampered_rights_fail() {
        let mut c = claims();
        c.write = false;
        let t = sign(&c, "secret-secret-secret");
        let mut parts: Vec<&str> = t.split('.').collect();
        let forged = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_string(&claims()).unwrap());
        parts[1] = &forged;
        assert_eq!(verify(&parts.join("."), "secret-secret-secret", 1), None);
    }

    #[test]
    fn admin_is_refused() {
        assert!(role_refused("admin"));
        assert!(!role_refused("operator"));
        assert!(!role_refused("viewer"));
    }

    #[test]
    fn ties() {
        assert_eq!(claims().tie(), SessionTie::Refresh { started_at: 5 });
        let mut c = claims();
        c.session = None;
        c.access_exp = Some(77);
        assert_eq!(c.tie(), SessionTie::Expires { exp_ms: 77 });
        c.key = Some(3);
        assert_eq!(c.tie(), SessionTie::None);
    }
}
