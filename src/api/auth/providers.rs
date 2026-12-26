use std::net::SocketAddr;
use std::path::Path;

use axum::Json;
use axum::extract::{ConnectInfo, Extension, State};
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use serde_json::json;

use super::{AppError, AppState};

/// GET /api/v1/auth/providers -- lists the enabled sign-in providers.
///
/// The open core only has local accounts. An add-on edition can contribute
/// additional providers (SSO) through [`crate::edition::Extension::auth_providers`].
///
/// `first_sign_in` is only set for a browser on the server's own computer, see
/// [`first_sign_in`].
#[utoipa::path(
    get,
    path = "/api/v1/auth/providers",
    responses(
        (status = 200, body = serde_json::Value),
    ),
    tag = "Auth",
)]
pub async fn list_auth_providers(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AppError> {
    let mut providers = vec![json!({
        "provider": "local",
        "enabled": true,
        "label": "Local Authentication",
    })];
    providers.extend(state.ext.auth_providers());
    let peer = peer.map(|Extension(ConnectInfo(peer))| peer);
    Ok(Json(json!({
        "providers": providers,
        // Plain text for the sign-in page, e.g. the public demo's credentials.
        "login_hint": state.public_demo.login_hint,
        "first_sign_in": first_sign_in(&state, peer, &headers).await,
    })))
}

/// Which help the sign-in page gives a new customer who has not used the
/// generated admin password yet, or `None`: where `initial-admin-password` is,
/// as a word the page has a text for. Never the password, nor a path of this
/// computer.
///
/// That the password is unused is told only to a request from this computer
/// ([`from_this_computer`]), so a server on the network does not announce it.
/// A site with its own sign-in text (`login_hint`) or a public demo
/// (`shared_accounts`) shows no first-use help.
async fn first_sign_in(
    state: &AppState,
    peer: Option<SocketAddr>,
    headers: &HeaderMap,
) -> Option<&'static str> {
    if state.public_demo.login_hint.is_some()
        || !state.public_demo.shared_accounts.is_empty()
        || !from_this_computer(peer, headers)
    {
        return None;
    }
    match state.storage.initial_admin_password_waiting().await {
        Ok(true) => Some(password_place(state.storage.db_path())),
        Ok(false) => None,
        Err(e) => {
            tracing::warn!("Could not check for an unused admin password: {e:#}");
            None
        }
    }
}

/// Whether a browser on this computer asked, by a loopback address: the TCP
/// peer is loopback, the request names a loopback host (so not a public name
/// in front of a tunnel, nor a DNS name rebound to 127.0.0.1) and nothing says
/// a proxy passed it on. `trusted_proxy` is not used: it says which address to
/// log, and with `header: none` a proxy's visitors all look local.
fn from_this_computer(peer: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    peer.is_some_and(|p| p.ip().to_canonical().is_loopback())
        && headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .is_some_and(is_loopback_host)
        && !headers.keys().any(|name| {
            let name = name.as_str();
            name.starts_with("x-forwarded")
                || name.starts_with("cf-")
                || matches!(
                    name,
                    "forwarded" | "via" | "x-real-ip" | "x-client-ip" | "true-client-ip"
                )
        })
}

/// Whether a `Host` header (with or without a port) is `localhost` or a
/// loopback address.
fn is_loopback_host(host: &str) -> bool {
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    let name = authority.host();
    name.eq_ignore_ascii_case("localhost")
        || name
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Where the password file is: the station folder the documentation names for
/// this system, or else the folder of the database.
fn password_place(db_path: &str) -> &'static str {
    let folder = Path::new(db_path)
        .parent()
        .and_then(|dir| dir.canonicalize().ok());
    let station = crate::station::default_station_dir().canonicalize().ok();
    if folder.is_none() || folder != station {
        "data_folder"
    } else if cfg!(windows) {
        "windows_station"
    } else if cfg!(target_os = "macos") {
        "macos_station"
    } else {
        "data_folder"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_hosts() {
        for host in [
            "localhost",
            "LOCALHOST:3000",
            "127.0.0.1:3000",
            "127.8.8.8",
            "[::1]:3000",
        ] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "",
            "scada.example.com",
            "localhost.example.com:3000",
            "192.168.1.20:3000",
            "[2001:db8::1]:3000",
            "0.0.0.0:3000",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }
}
