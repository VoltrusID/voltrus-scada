//! Custom web pages and the JSON live endpoint they use (docs/custom-web-ui.md).
//!
//! A customer or system integrator drops a folder of HTML, CSS and JS into the
//! custom folder (`custom_ui.dir`); it is served at `/custom/<page>/` on the
//! server's own port. The page asks `POST /api/v1/live/token` for a short-lived
//! page token (the signed-in session or an API key pays for it; admin roles get
//! none) and opens `GET /api/v1/live/ws`, a WebSocket that speaks small JSON
//! messages: subscribe to tags (a snapshot, then only the tags that changed),
//! subscribe to alarms, write a tag through the same policy and audit as every
//! other write. `voltrus-live.js` (served at `/custom/voltrus-live.js`) is the
//! browser client: one ES module, no bundler.

mod pages;
pub mod protocol;
mod socket;
pub mod token;

use std::path::PathBuf;
use std::sync::OnceLock;

use axum::Router;
use axum::routing::{get, post};

use super::AppState;

pub use socket::live_handler;
pub use token::issue_token;

/// The `custom_ui` settings the server started with.
#[derive(Debug, Clone)]
pub struct Settings {
    pub enabled: bool,
    pub dir: PathBuf,
    pub allowed_origins: Vec<String>,
    pub token_ttl_secs: u64,
    pub max_connections: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self::from_config(&crate::models::CustomUiConfig::default(), None)
    }
}

impl Settings {
    /// The settings of a config file. `project_dir` is the Studio project the
    /// runtime serves, whose `custom/` folder is the default.
    pub fn from_config(cfg: &crate::models::CustomUiConfig, project_dir: Option<&str>) -> Self {
        let dir = match (&cfg.dir, project_dir) {
            (Some(dir), _) => PathBuf::from(dir),
            (None, Some(project)) => PathBuf::from(project).join("custom"),
            (None, None) => PathBuf::from("custom"),
        };
        Self {
            enabled: cfg.enabled,
            dir,
            allowed_origins: cfg
                .allowed_origins
                .iter()
                .map(|o| o.trim().trim_end_matches('/').to_ascii_lowercase())
                .filter(|o| !o.is_empty())
                .collect(),
            token_ttl_secs: cfg.token_ttl_secs.clamp(30, 3600),
            max_connections: cfg.max_connections.max(1),
        }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Set the settings once at start; later calls are ignored.
pub fn configure(settings: Settings) {
    if settings.enabled {
        tracing::info!(
            "Custom web pages: {} served at /custom/ (live endpoint /api/v1/live/ws)",
            settings.dir.display()
        );
    }
    let _ = SETTINGS.set(settings);
}

/// The settings in force (defaults when `configure` was never called, as in tests).
pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(Settings::default)
}

/// Routes that need a signed-in user or an API key.
pub fn protected_routes() -> Router<AppState> {
    Router::new().route("/api/v1/live/token", post(issue_token))
}

/// Routes that authenticate on their own (the WebSocket takes a page token).
pub fn public_routes() -> Router<AppState> {
    Router::new().route("/api/v1/live/ws", get(live_handler))
}

/// The pages and the client library, outside the API (no CORS layer).
pub fn page_routes() -> Router<AppState> {
    Router::new()
        .route("/custom/voltrus-live.js", get(pages::client_library))
        .route("/custom/voltrus-components.js", get(pages::components))
        .route("/custom", get(pages::index_redirect))
        .route("/custom/", get(pages::page))
        .route("/custom/{*path}", get(pages::page))
}
