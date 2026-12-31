mod ai_copilot;
pub(crate) mod alarms;
mod analytics;
mod annotations;
mod api_keys;
mod asset_import;
mod assets;
mod audit_log;
pub mod auth;
mod auth_middleware;
#[cfg(feature = "bacnet")]
mod bacnet_devices;
pub(crate) mod collab;
pub(crate) mod commands;
mod compression;
mod config_snapshots;
mod csv_import;
pub(crate) mod data;
pub(crate) mod data_sources;
pub(crate) mod design_history;
pub(crate) mod device_templates;
#[cfg(feature = "dnp3")]
mod dnp3_devices;
mod edr_compat;
#[cfg(feature = "ethernet-ip")]
mod enip_devices;
pub(crate) mod equipment_types;
mod events;
mod excel_import;
mod faceplates;
mod firmware_catalog;
pub(crate) mod flows;
mod generators;
pub(crate) mod hardware_cert;
#[cfg(feature = "iec104")]
mod iec104_devices;
mod import_intouch;
mod import_nodered;
mod integration;
mod layouts;
mod license;
pub mod live;
mod maintenance;
mod mobile;
#[cfg(feature = "modbus")]
pub(crate) mod modbus_devices;
#[cfg(feature = "mqtt-broker")]
mod mqtt_broker;
mod naming_convention;
mod nis2_export;
mod notifications;
mod oee;
#[cfg(feature = "opcua")]
mod opcua_devices;
#[cfg(feature = "openapi")]
pub(crate) mod openapi;
pub(crate) mod project;
mod project_templates;
/// A project import as `POST /api/v1/project/import` runs it (rollback
/// snapshot, live design sessions, audit), for editions' own importers.
pub use project::{ImportError, ImportOptions, run_import};
mod rbac;
mod recipes;
#[cfg(feature = "s7")]
mod s7_devices;
pub(crate) mod screen_parts;
pub(crate) mod screens;
#[cfg(feature = "scripts")]
mod scripts;
pub(crate) mod settings;
pub(crate) mod shared_accounts;
mod shift_handover;
mod shortcuts;
pub mod signature;
mod simulation;
mod smtp_settings;
#[cfg(feature = "snmp_scan")]
mod snmp_scan;
mod sse;
pub(crate) mod stream;
pub(crate) mod strict;
mod system;
mod system_docs;
mod system_sampler;
mod tag_tree;
mod telemetry_delete;
#[cfg(feature = "modbus")]
pub(crate) mod template_links;
#[cfg(feature = "modbus")]
pub(crate) mod traffic;
pub(crate) mod ui;
mod user_notifications;
mod vertical_templates;
mod voltrus_plc_devices;
mod websocket;
pub(crate) mod wizard;

use axum::extract::DefaultBodyLimit;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{
        HeaderValue, Method, StatusCode,
        header::{self, CONTENT_TYPE, HeaderName},
    },
    middleware::{self, Next},
    response::IntoResponse,
    routing::{delete, get, patch, post, put},
};
use serde_json::json;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::cache::DeviceCache;
use crate::poller_manager::PollerManager;
use crate::storage::Storage;
use std::sync::Arc;

pub(crate) use data::{NEVER_READ, synthetic_value, tag_data};

/// The cache metric of a synthetic tag.
pub(crate) fn metric_name<'a>(key: &'a str, device_id: &str) -> &'a str {
    data::metric_name(key, device_id)
}

/// Every tag evaluated against the live cache (`crate::tag_api`).
pub(crate) fn evaluate_tags(
    sources: &[crate::models::DataSource],
    devices: &[crate::models::DeviceSnapshot],
    now: f64,
) -> Vec<crate::models::DataSourceData> {
    data::evaluate_data_sources(sources, devices, now)
}

#[derive(Clone)]
pub struct AppState {
    pub cache: DeviceCache,
    pub storage: Storage,
    pub poller_manager: PollerManager,
    pub started_at: std::time::Instant,
    pub auth_secret: String,
    pub cors_origin: Option<String>,
    pub cookie_secure: crate::models::CookieSecure,
    /// `shared_accounts` and `login_hint` (public demo sign-in).
    pub public_demo: Arc<shared_accounts::PublicDemo>,
    pub retention_config: crate::models::RetentionConfig,
    pub flow_engine: Option<Arc<crate::flow_engine::engine::FlowEngine>>,
    pub login_rate_limiter: crate::security::LoginRateLimiter,
    pub global_rate_limiter: crate::security::GlobalRateLimiter,
    pub audit_logger: crate::security::AuditLogger,
    /// MCP rate limits and pending write confirmations.
    pub mcp_guard: Arc<crate::security::McpGuard>,
    /// Point budget, slots and role limits of history queries (`history:`).
    pub history_guard: Arc<crate::security::HistoryGuard>,
    pub intrusion_detector: crate::security::IntrusionDetector,
    pub license_status: Arc<std::sync::RwLock<crate::license::LicenseStatus>>,
    /// Add-on edition hooks. [`crate::edition::Community`] in the open core.
    pub ext: Arc<dyn crate::edition::Extension>,
    pub smtp_config: Arc<tokio::sync::RwLock<Option<crate::models::SmtpConfig>>>,
    pub config_path: String,
    pub ws_manager: Arc<crate::ws_manager::WsManager>,
    /// Live collaboration sessions of the Designer (docs/collaboration.md).
    pub collab: Arc<crate::collab::CollabManager>,
    #[cfg(feature = "mqtt-broker")]
    pub mqtt_broker_state: Option<crate::mqtt_broker::MqttBrokerState>,
    #[cfg(not(feature = "mqtt-broker"))]
    pub mqtt_broker_state: Option<()>,
    pub network_manager: crate::network::NetworkManager,
    pub health_monitor: Arc<crate::health::watchdog::HealthMonitor>,
    pub widget_registry: crate::widget_sdk::WidgetRegistry,
    #[cfg(feature = "modbus")]
    pub modbus_pool: std::sync::Arc<crate::modbus::ModbusPool>,
}

#[derive(Debug)]
pub struct AppError(pub anyhow::Error);

/// Marker error for a request the server understood but refuses (answered with 403).
/// Add-on editions use it for entitlement checks.
#[derive(Debug)]
pub struct Forbidden(pub String);

impl std::fmt::Display for Forbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Forbidden {}

/// Marker error answered with its status and message as is: a client error
/// other than 403 (see [`AppError::bad_request`], [`AppError::not_found`]), or
/// a 5xx whose message was written for the user. Any other error is answered
/// 500 with a generic message.
#[derive(Debug)]
pub struct Rejected(pub StatusCode, pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for Rejected {}

/// Marker error answered with the given status and JSON body as is (for
/// refusals that carry more than a message, like the node a flow error is about).
#[derive(Debug)]
pub struct RejectedJson(pub StatusCode, pub serde_json::Value);

impl std::fmt::Display for RejectedJson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.1)
    }
}

impl std::error::Error for RejectedJson {}

impl AppError {
    /// An error answered with 403 and `{"error": message}`.
    pub fn forbidden(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Forbidden(message.into())))
    }

    /// An error answered with 400 and `{"error": message}`.
    pub fn bad_request(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Rejected(
            StatusCode::BAD_REQUEST,
            message.into(),
        )))
    }

    /// An error answered with 404 and `{"error": message}`.
    pub fn not_found(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Rejected(
            StatusCode::NOT_FOUND,
            message.into(),
        )))
    }

    /// An error answered with 409 and `{"error": message}`.
    pub fn conflict(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Rejected(
            StatusCode::CONFLICT,
            message.into(),
        )))
    }

    /// An error answered with 502 and `{"error": message}`: a device or
    /// server this one talks to failed, and the message says how.
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Rejected(
            StatusCode::BAD_GATEWAY,
            message.into(),
        )))
    }

    /// An error answered with 429 and `{"error": message}`.
    pub fn too_many_requests(message: impl Into<String>) -> Self {
        AppError(anyhow::Error::new(Rejected(
            StatusCode::TOO_MANY_REQUESTS,
            message.into(),
        )))
    }
}

/// A device poll interval must be 1 ms to one hour; 0 would spin the poller.
pub fn check_poll_interval(interval_ms: u64) -> Result<(), AppError> {
    let max = crate::device_templates::MAX_INTERVAL_MS;
    if interval_ms == 0 || interval_ms > max {
        return Err(AppError::bad_request(format!(
            "interval_ms must be 1-{max}"
        )));
    }
    Ok(())
}

/// Refuse a device name that would give its tags the same data source key
/// as another device's tags: S7 tags are keyed `s7_<device>:<tag>`, OPC UA and
/// EtherNet/IP tags both `<device>:<tag>`, Voltrus PLC tags
/// `voltrus_plc_<device>:<variable>`. Alarm state and notifications are
/// keyed by that key, so two such devices would share them. `own` is the
/// protocol and id of the device being renamed.
#[allow(unused_variables, unused_mut)]
pub(crate) async fn check_device_name_free(
    storage: &crate::storage::Storage,
    protocol: &str,
    name: &str,
    own: Option<i64>,
) -> Result<(), AppError> {
    let mut taken: Vec<(&str, i64, String)> = Vec::new();
    #[cfg(feature = "s7")]
    if protocol == "s7" {
        for d in storage.list_s7_devices().await? {
            taken.push(("s7", d.id, d.name));
        }
    }
    #[cfg(feature = "opcua")]
    if protocol == "opcua" || protocol == "enip" {
        for d in storage.list_opcua_devices().await? {
            taken.push(("opcua", d.id, d.name));
        }
    }
    #[cfg(feature = "ethernet-ip")]
    if protocol == "opcua" || protocol == "enip" {
        for d in storage.list_enip_devices().await? {
            taken.push(("enip", d.id, d.name));
        }
    }
    if protocol == "voltrus-plc" {
        for d in storage.list_voltrus_plc_devices().await? {
            taken.push(("voltrus-plc", d.id, d.name));
        }
    }
    let clash = taken
        .iter()
        .find(|(p, id, n)| n == name && !(*p == protocol && Some(*id) == own));
    match clash {
        Some((p, _, _)) => Err(AppError::bad_request(format!(
            "A {} device is already called '{name}'; device names must be unique so their tags \
             keep separate values and alarms",
            match *p {
                "s7" => "S7",
                "opcua" => "OPC UA",
                "voltrus-plc" => "Voltrus PLC",
                _ => "EtherNet/IP",
            }
        ))),
        None => Ok(()),
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        if let Some(RejectedJson(status, body)) = self.0.downcast_ref::<RejectedJson>() {
            return (*status, Json(body.clone())).into_response();
        }
        // AI provider failures keep their own status (bad key, rate limit, ...).
        let err = match self.0.downcast::<crate::ai_copilot::error::AiError>() {
            Ok(ai) => return ai.into_response(),
            Err(err) => AppError(err),
        };
        err.plain_response()
    }
}

impl AppError {
    fn plain_response(self) -> axum::response::Response {
        let status = if self.0.downcast_ref::<Forbidden>().is_some() {
            StatusCode::FORBIDDEN
        } else if let Some(Rejected(status, _)) = self.0.downcast_ref::<Rejected>() {
            *status
        } else {
            let error_id = log_internal_error(&self.0);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "Internal server error", "error_id": error_id})),
            )
                .into_response();
        };
        (status, Json(json!({"error": format!("{:#}", self.0)}))).into_response()
    }
}

/// Log an unexpected error under a fresh ID and return the ID, for the client
/// to quote. The error chain can hold SQL, file paths and other internals, so
/// it goes to the log only.
pub(crate) fn log_internal_error(err: &anyhow::Error) -> String {
    let error_id = hex::encode(rand::random::<[u8; 6]>());
    tracing::error!(error_id = %error_id, "request failed: {err:#}");
    error_id
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(err: E) -> Self {
        AppError(err.into())
    }
}

impl AppState {
    /// The tier currently unlocked by the licence, read live so an activation
    /// or renewal takes effect without a restart. Always Community in the core.
    pub fn tier(&self) -> crate::license::LicenseTier {
        self.license_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .tier()
    }

    /// Whether white-label branding is unlocked (tier, or an add-on edition's
    /// logo-only grant). Read live like [`AppState::tier`].
    pub fn white_label(&self) -> bool {
        self.license_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .white_label()
    }
}

/// Reports the active tier in an `x-license-tier` response header.
async fn edition_header_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> impl IntoResponse {
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        HeaderName::from_static("x-license-tier"),
        HeaderValue::from_static(state.tier().as_str()),
    );
    if let Ok(v) = HeaderValue::from_str(crate::health::probes::build_version()) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-voltrus-version"), v);
    }
    resp
}

/// The passive node of a redundant pair serves reads and the paths an add-on
/// exempts (sign-in, the pair's own control endpoints) and refuses every other
/// write, so its configuration cannot diverge from the active node's. Answers
/// carry `x-voltrus-node-role: standby` so clients can tell which node spoke.
async fn node_role_middleware(req: Request, next: Next) -> axum::response::Response {
    const ROLE_HEADER: HeaderName = HeaderName::from_static("x-voltrus-node-role");
    if !crate::node_role::request_allowed(req.method(), req.uri().path()) {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "This node is the standby of a redundant pair and is read-only. Make changes on the active node.",
                "code": "standby_read_only",
            })),
        )
            .into_response();
        resp.headers_mut()
            .insert(ROLE_HEADER, HeaderValue::from_static("standby"));
        return resp;
    }
    let passive = !crate::node_role::is_active();
    let mut resp = next.run(req).await;
    if passive {
        resp.headers_mut()
            .insert(ROLE_HEADER, HeaderValue::from_static("standby"));
    }
    resp
}

// --- Protocol route helper functions (cfg-gated) ---

/// Protocol traffic (docs/traffic.md). It can carry setpoints and other plant
/// data, so it is for the roles that operate the plant: operators read it when
/// troubleshooting a device; viewers and read-only `api` keys may not.
fn operator_traffic_routes() -> Router<AppState> {
    let r = Router::new();
    #[cfg(feature = "modbus")]
    let r = r.route(
        "/api/v1/devices/{id}/traffic",
        get(traffic::get_device_traffic),
    );
    r
}

#[cfg(feature = "modbus")]
fn modbus_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/modbus-devices",
            get(modbus_devices::list_modbus_devices),
        )
        .route(
            "/api/v1/modbus-devices/status",
            get(modbus_devices::get_poller_statuses),
        )
        .route(
            "/api/v1/modbus-devices/{id}",
            get(modbus_devices::get_modbus_device),
        )
        .route(
            "/api/v1/device-templates/{id}/linked-devices",
            get(template_links::list_linked_devices),
        )
}

#[cfg(feature = "modbus")]
fn modbus_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/modbus-devices",
            post(modbus_devices::create_modbus_device),
        )
        .route(
            "/api/v1/modbus-devices/scan",
            post(modbus_devices::scan_modbus_registers),
        )
        .route(
            "/api/v1/modbus-devices/scan-network",
            post(modbus_devices::scan_network),
        )
        .route(
            "/api/v1/modbus-devices/{id}",
            put(modbus_devices::update_modbus_device).delete(modbus_devices::delete_modbus_device),
        )
        .route(
            "/api/v1/modbus-devices/{id}/registers",
            put(modbus_devices::replace_registers),
        )
        .route(
            "/api/v1/modbus-devices/{id}/restart",
            post(modbus_devices::restart_poller),
        )
        .route(
            "/api/v1/modbus-devices/{id}/template",
            put(template_links::link_device).delete(template_links::unlink_device),
        )
        .route(
            "/api/v1/device-templates/{id}",
            put(template_links::update_template),
        )
}

#[cfg(feature = "opcua")]
fn opcua_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/opcua/devices",
            get(opcua_devices::list_devices).post(opcua_devices::create_device),
        )
        .route(
            "/api/v1/opcua/devices/{id}",
            put(opcua_devices::update_device).delete(opcua_devices::delete_device),
        )
        .route(
            "/api/v1/opcua/devices/{id}/nodes",
            get(opcua_devices::list_nodes).post(opcua_devices::add_node),
        )
        .route(
            "/api/v1/opcua/devices/{id}/nodes/{node_id}",
            delete(opcua_devices::remove_node),
        )
        .route(
            "/api/v1/opcua/devices/{id}/browse",
            post(opcua_devices::browse_device),
        )
        .route(
            "/api/v1/opcua/devices/{id}/start",
            post(opcua_devices::start_device),
        )
        .route(
            "/api/v1/opcua/devices/{id}/stop",
            post(opcua_devices::stop_device),
        )
}

#[cfg(feature = "s7")]
fn s7_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/s7/devices",
            get(s7_devices::list_devices).post(s7_devices::create_device),
        )
        .route(
            "/api/v1/s7/devices/{id}",
            put(s7_devices::update_device).delete(s7_devices::delete_device),
        )
        .route(
            "/api/v1/s7/devices/{id}/tags",
            get(s7_devices::list_tags).post(s7_devices::add_tag),
        )
        .route(
            "/api/v1/s7/devices/{id}/tags/{tag_id}",
            delete(s7_devices::remove_tag),
        )
        .route(
            "/api/v1/s7/devices/{id}/browse",
            post(s7_devices::browse_device),
        )
        .route(
            "/api/v1/s7/devices/{id}/start",
            post(s7_devices::start_device),
        )
        .route(
            "/api/v1/s7/devices/{id}/stop",
            post(s7_devices::stop_device),
        )
}

#[cfg(feature = "ethernet-ip")]
fn enip_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/enip/devices",
            get(enip_devices::list_devices).post(enip_devices::create_device),
        )
        .route(
            "/api/v1/enip/devices/{id}",
            put(enip_devices::update_device).delete(enip_devices::delete_device),
        )
        .route(
            "/api/v1/enip/devices/{id}/tags",
            get(enip_devices::list_tags).post(enip_devices::add_tag),
        )
        .route(
            "/api/v1/enip/devices/{id}/tags/{tag_id}",
            delete(enip_devices::remove_tag),
        )
        .route(
            "/api/v1/enip/devices/{id}/browse",
            post(enip_devices::browse_device),
        )
        .route(
            "/api/v1/enip/devices/{id}/start",
            post(enip_devices::start_device),
        )
        .route(
            "/api/v1/enip/devices/{id}/stop",
            post(enip_devices::stop_device),
        )
}

fn voltrus_plc_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/voltrus-plc/devices",
            get(voltrus_plc_devices::list_devices),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}",
            get(voltrus_plc_devices::get_device),
        )
}

fn voltrus_plc_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/voltrus-plc/devices",
            post(voltrus_plc_devices::create_device),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}",
            put(voltrus_plc_devices::update_device).delete(voltrus_plc_devices::delete_device),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/tags",
            get(voltrus_plc_devices::list_tags).post(voltrus_plc_devices::create_tag),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/tags/{tag_id}",
            delete(voltrus_plc_devices::delete_tag),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/start",
            post(voltrus_plc_devices::start_device),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/stop",
            post(voltrus_plc_devices::stop_device),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/restart",
            post(voltrus_plc_devices::restart_device),
        )
        .route(
            "/api/v1/voltrus-plc/devices/{id}/write",
            post(voltrus_plc_devices::write_variable),
        )
}

#[cfg(feature = "dnp3")]
fn dnp3_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/dnp3/devices",
            get(dnp3_devices::list_devices).post(dnp3_devices::create_device),
        )
        .route(
            "/api/v1/dnp3/devices/{id}",
            get(dnp3_devices::get_device)
                .put(dnp3_devices::update_device)
                .delete(dnp3_devices::delete_device),
        )
        .route(
            "/api/v1/dnp3/devices/{id}/points",
            post(dnp3_devices::add_point),
        )
        .route(
            "/api/v1/dnp3/devices/{id}/points/{point_id}",
            delete(dnp3_devices::remove_point),
        )
        .route("/api/v1/dnp3/scan", post(dnp3_devices::scan_network))
        .route(
            "/api/v1/dnp3/devices/{id}/start",
            post(dnp3_devices::start_device),
        )
        .route(
            "/api/v1/dnp3/devices/{id}/stop",
            post(dnp3_devices::stop_device),
        )
        .route(
            "/api/v1/dnp3/devices/{id}/integrity",
            post(dnp3_devices::trigger_integrity),
        )
        .route(
            "/api/v1/dnp3/devices/{id}/freeze",
            post(dnp3_devices::trigger_freeze),
        )
        .route(
            "/api/v1/dnp3/group-variations",
            get(dnp3_devices::list_group_variations),
        )
}

#[cfg(feature = "iec104")]
fn iec104_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/iec104/devices",
            get(iec104_devices::list_devices).post(iec104_devices::create_device),
        )
        .route(
            "/api/v1/iec104/devices/{id}",
            get(iec104_devices::get_device)
                .put(iec104_devices::update_device)
                .delete(iec104_devices::delete_device),
        )
        .route(
            "/api/v1/iec104/devices/{id}/tags",
            post(iec104_devices::create_tags),
        )
}

#[cfg(feature = "bacnet")]
fn bacnet_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/bacnet/devices",
            get(bacnet_devices::list_devices).post(bacnet_devices::create_device),
        )
        .route(
            "/api/v1/bacnet/devices/{id}",
            put(bacnet_devices::update_device).delete(bacnet_devices::delete_device),
        )
        .route(
            "/api/v1/bacnet/devices/{id}/objects",
            get(bacnet_devices::list_objects).post(bacnet_devices::add_object),
        )
        .route(
            "/api/v1/bacnet/devices/{id}/objects/{object_id}",
            delete(bacnet_devices::remove_object),
        )
        .route(
            "/api/v1/bacnet/devices/{id}/browse",
            post(bacnet_devices::browse_device),
        )
        .route(
            "/api/v1/bacnet/devices/{id}/start",
            post(bacnet_devices::start_device),
        )
        .route(
            "/api/v1/bacnet/devices/{id}/stop",
            post(bacnet_devices::stop_device),
        )
        .route(
            "/api/v1/bacnet/discover",
            post(bacnet_devices::discover_network),
        )
}

#[cfg(feature = "mqtt-broker")]
fn mqtt_broker_routes() -> Router<AppState> {
    Router::new().route("/api/v1/mqtt-broker/status", get(mqtt_broker::get_status))
}

/// Broker configuration (user passwords included), start and stop: admin only.
#[cfg(feature = "mqtt-broker")]
fn mqtt_broker_control_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/mqtt-broker/config",
            put(mqtt_broker::update_config).delete(mqtt_broker::clear_config),
        )
        .route("/api/v1/mqtt-broker/start", post(mqtt_broker::start_broker))
        .route("/api/v1/mqtt-broker/stop", post(mqtt_broker::stop_broker))
}

#[cfg(feature = "mqtt-broker")]
fn mqtt_broker_admin_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/mqtt-broker/topics", get(mqtt_broker::get_topics))
        .route(
            "/api/v1/mqtt-broker/topics/{topic}/messages",
            get(mqtt_broker::get_topic_messages),
        )
        .route(
            "/api/v1/mqtt-broker/messages",
            get(mqtt_broker::get_messages),
        )
}

/// Audited in the handler, with the topic.
#[cfg(feature = "mqtt-broker")]
fn mqtt_broker_publish_route() -> Router<AppState> {
    Router::new().route(
        "/api/v1/mqtt-broker/publish",
        post(mqtt_broker::publish_message),
    )
}

#[cfg(feature = "snmp_scan")]
fn snmp_scan_admin_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/snmp/scan", post(snmp_scan::start_scan))
        .route("/api/v1/snmp/scan/status", get(snmp_scan::get_scan_status))
        .route(
            "/api/v1/snmp/scan/results",
            get(snmp_scan::list_scan_results),
        )
        .route(
            "/api/v1/snmp/scan/{ip}/import",
            post(snmp_scan::import_scanned_device),
        )
}

#[cfg(feature = "scripts")]
fn scripts_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/scripts",
            get(scripts::list_scripts).post(scripts::create_script),
        )
        .route(
            "/api/v1/scripts/{id}",
            put(scripts::update_script).delete(scripts::delete_script),
        )
        .route("/api/v1/scripts/{id}/test", post(scripts::test_script))
        .route("/api/v1/scripts/services", get(scripts::list_services))
        .route(
            "/api/v1/scripts/{id}/executions",
            get(scripts::list_executions),
        )
}

pub fn create_router(state: AppState) -> Router {
    // Build CORS layer only for API routes — static assets should not have CORS headers
    let cors = match &state.cors_origin {
        Some(origin) => {
            let origins: Vec<HeaderValue> = origin
                .split(',')
                .map(|o| o.trim().parse().expect("Invalid cors_origin value"))
                .collect();
            CorsLayer::new()
                .allow_origin(origins)
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PUT,
                    Method::PATCH,
                    Method::DELETE,
                ])
                .allow_headers([
                    CONTENT_TYPE,
                    header::ACCEPT,
                    header::AUTHORIZATION,
                    HeaderName::from_static("x-api-key"),
                ])
                .allow_credentials(true)
        }
        None => {
            // In production, cors_origin MUST be configured. This default only allows
            // local development origins and does NOT allow credentials.
            CorsLayer::new()
                .allow_origin([
                    "http://localhost:5173".parse().unwrap(),
                    "http://localhost:5174".parse().unwrap(),
                    "http://127.0.0.1:5173".parse().unwrap(),
                    "http://127.0.0.1:5174".parse().unwrap(),
                ])
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PUT,
                    Method::PATCH,
                    Method::DELETE,
                ])
                .allow_headers([
                    CONTENT_TYPE,
                    header::ACCEPT,
                    header::AUTHORIZATION,
                    HeaderName::from_static("x-api-key"),
                ])
            // NOTE: allow_credentials is intentionally FALSE when no explicit origin is set
            // to prevent credential leakage to arbitrary origins.
        }
    };

    // Routes contributed by the add-on edition (none in the open core).
    let ext_routes = state.ext.routes(&state);

    // Public routes (no auth required)
    let public = Router::new()
        .route("/api/v1/health", get(system::get_health))
        .route("/api/v1/health/detailed", get(crate::health::health_check))
        .route("/api/v1/health/live", get(crate::health::probes::live))
        .route("/api/v1/health/ready", get(crate::health::probes::ready))
        .route(
            "/api/v1/auth/login",
            post(auth::login).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                crate::security::login_ip_rate_limit_middleware,
            )),
        )
        // A phone trades a pairing QR code for a device token. Failed codes
        // count against the address like failed sign-ins.
        .route(
            "/api/v1/mobile/pair",
            post(mobile::pair_with_code).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                crate::security::login_ip_rate_limit_middleware,
            )),
        )
        .route("/api/v1/auth/refresh", post(auth::refresh_token))
        // User activity for the idle timeout; finds the session by its
        // refresh cookie, like refresh.
        .route("/api/v1/auth/activity", post(auth::record_activity))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/me", get(auth::auth_me))
        .route("/api/v1/auth/providers", get(auth::list_auth_providers))
        .route(
            "/api/v1/settings/alarm-cooldown",
            get(settings::get_alarm_cooldown),
        )
        .route(
            "/api/v1/settings/naming-convention",
            get(naming_convention::get_naming_convention),
        )
        .route("/api/license/status", get(license::get_license_status))
        .route("/api/v1/system/features", get(system::get_active_features))
        // A flow's webhook trigger: its own token (X-Flow-Token) instead of a session.
        .route("/api/v1/flows/{id}/webhook", post(flows::flow_webhook))
        .route("/api/v1/ws", get(websocket::websocket_handler));
    let public = public.merge(ext_routes.public).merge(live::public_routes());

    // Protected routes (any authenticated user — read-only for non-admins)
    let protected = Router::new()
        // Prometheus metrics carry every live tag value, so a scraper signs in
        // with an API key (`X-API-Key` header or `?api_key=`).
        .route("/metrics", get(integration::prometheus_metrics))
        .route("/api/v1/live", get(system::get_live))
        // Flows are readable by every signed-in user; changing or running them
        // is operator tier (below).
        .route("/api/v1/flows/node-types", get(flows::node_types))
        .route("/api/v1/flows", get(flows::list_flows))
        .route("/api/v1/flows/{id}", get(flows::get_flow))
        .route("/api/v1/flows/{id}/runs", get(flows::list_flow_runs))
        // Live data as server-sent events: the fallback for networks that block WebSocket
        .route("/api/v1/stream", get(sse::sse_handler))
        .route(
            "/api/v1/widgets",
            get(crate::widget_sdk::widget_api::list_widgets),
        )
        .route(
            "/api/v1/widgets/{id}",
            get(crate::widget_sdk::widget_api::get_widget),
        )
        .route(
            "/api/v1/widgets/{id}/asset/{filename}",
            get(crate::widget_sdk::widget_api::get_widget_asset),
        )
        .route("/api/v1/system", get(system::get_system))
        .route("/api/v1/system/memory", get(compression::get_system_memory))
        .route(
            "/api/v1/compression/stats",
            get(compression::get_compression_stats),
        )
        .route(
            "/api/v1/compression/config",
            get(compression::get_compression_config),
        )
        .route(
            "/api/v1/compression/deadband",
            get(compression::get_compression_deadband),
        )
        .route("/api/v1/version", get(system::get_version))
        .route("/api/v1/docs/topology", get(system_docs::get_topology))
        .route("/api/v1/docs/tag-xref", get(system_docs::get_tag_xref))
        .route(
            "/api/v1/docs/automation",
            get(system_docs::get_automation_docs),
        )
        .route("/api/v1/docs/export", get(system_docs::export_docs))
        .route("/api/v1/auth/change-password", post(auth::change_password))
        .route("/api/v1/auth/two-step", get(auth::two_step_status))
        .route("/api/v1/auth/two-step/start", post(auth::two_step_start))
        .route(
            "/api/v1/auth/two-step/confirm",
            post(auth::two_step_confirm),
        )
        .route("/api/v1/auth/two-step/off", post(auth::two_step_off))
        .route("/api/v1/data", get(data::get_data))
        .route("/api/v1/data/export", get(data::export_data))
        .route("/api/v1/history", get(data::get_history))
        .route("/api/v1/export/csv", get(data::export_csv))
        .route("/api/v1/screens", get(screens::list_screens))
        .route("/api/v1/faceplates", get(faceplates::list_faceplates))
        .route("/api/v1/faceplates/{id}", get(faceplates::get_faceplate))
        .route("/api/v1/images", get(screen_parts::list_images))
        .route("/api/v1/images/{id}", get(screen_parts::get_image))
        .route("/api/v1/equipment-types", get(equipment_types::list_types))
        .route(
            "/api/v1/equipment-types/library",
            get(equipment_types::get_library),
        )
        .route(
            "/api/v1/equipment-types/{id}",
            get(equipment_types::get_type),
        )
        .route(
            "/api/v1/equipment-instances",
            get(equipment_types::list_instances),
        )
        .route(
            "/api/v1/equipment-instances/{name}",
            get(equipment_types::get_instance),
        )
        .route(
            "/api/v1/screens/{id}/data-sources",
            get(screens::list_screen_sensors),
        )
        .route("/api/v1/screens/{id}/layouts", get(layouts::get_layouts))
        .route(
            "/api/v1/screens/{id}/twin-layouts",
            get(layouts::get_twin_layouts),
        )
        .route(
            "/api/v1/screens/{id}/twin-connections",
            get(layouts::get_twin_connections),
        )
        .route(
            "/api/v1/screens/{id}/canvas-layouts",
            get(layouts::get_canvas_layouts),
        )
        .route(
            "/api/v1/screens/{id}/scada-equipment",
            get(layouts::get_scada_equipment),
        )
        .route(
            "/api/v1/screens/{id}/scada-connections",
            get(layouts::get_scada_connections),
        )
        .route(
            "/api/v1/screens/{id}/scada-layout",
            get(layouts::get_scada_layout),
        )
        .route("/api/v1/data-sources", get(data_sources::list_data_sources))
        .route(
            "/api/v1/data-sources/{id}/alarm-suggestion",
            get(data_sources::alarm_suggestion),
        )
        .route("/api/v1/tags/tree", get(tag_tree::get_tag_tree))
        .route("/api/v1/shortcuts", get(shortcuts::get_shortcuts))
        .route("/api/v1/nav-shortcuts", get(shortcuts::get_nav_shortcuts))
        .route("/api/v1/alarms", get(alarms::list_alarms))
        // The phone app (api/mobile.rs): pairing, the paired phones, and the
        // phone's site screen.
        .route("/api/v1/mobile/pairings", post(mobile::create_pairing))
        .route(
            "/api/v1/mobile/devices",
            get(mobile::list_devices).post(mobile::create_device),
        )
        .route("/api/v1/mobile/devices/{id}", delete(mobile::delete_device))
        .route(
            "/api/v1/mobile/device",
            get(mobile::get_this_device)
                .patch(mobile::update_this_device)
                .delete(mobile::delete_this_device),
        )
        .route("/api/v1/mobile/summary", get(mobile::summary))
        // The web app manifest with the site's name and branding (phase 5 PWA).
        .route(
            "/api/v1/site/manifest.webmanifest",
            get(mobile::site_manifest),
        )
        .route(
            "/api/v1/alarms/active/count",
            get(alarms::active_alarm_count),
        )
        // Alarm reads: the summary badges, analytics, audit trail and journal
        // are what a viewer watches; handling alarms is operator tier.
        .route("/api/v1/alarms/summary", get(alarms::get_alarm_summary))
        .route(
            "/api/v1/alarms/analytics",
            get(alarms::list_alarm_analytics),
        )
        .route("/api/v1/alarms/audit", get(alarms::list_alarm_audit))
        .route(
            "/api/v1/alarms/{id}/journal",
            get(alarms::get_alarm_journal),
        )
        // Annotations are read by any signed-in user; writing them is configuration.
        .route("/api/v1/annotations", get(annotations::list_annotations))
        .route("/api/v1/annotations/{id}", get(annotations::get_annotation))
        .route(
            "/api/v1/notifications/settings",
            get(notifications::list_notification_settings),
        )
        // User notifications (any authenticated user sees their own)
        .route(
            "/api/v1/user-notifications",
            get(user_notifications::list_notifications),
        )
        .route(
            "/api/v1/user-notifications/{id}/read",
            put(user_notifications::mark_read),
        )
        .route(
            "/api/v1/user-notifications/{id}",
            delete(user_notifications::dismiss_notification),
        )
        // Sequence of events (authenticated users)
        .route("/api/v1/events", get(events::list_events))
        // Command read endpoints (authenticated users)
        .route("/api/v1/commands", get(commands::list_commands))
        .route(
            "/api/v1/commands/{command_id}",
            get(commands::get_command_status),
        )
        .route(
            "/api/v1/commands/{command_id}/audit",
            get(commands::get_command_audit),
        )
        .route("/api/v1/oee/metrics", get(oee::get_oee_metrics))
        .route("/api/v1/oee/downtime", get(oee::list_downtime))
        .route("/api/v1/oee/shifts", get(oee::list_shifts))
        .route("/api/v1/analytics/aggregate", get(analytics::get_aggregate))
        .route("/api/v1/analytics/compare", get(analytics::get_compare))
        .route("/api/v1/analytics/spc", get(analytics::get_spc))
        .route("/api/v1/analytics/histogram", get(analytics::get_histogram))
        .route("/api/v1/analytics/run-chart", get(analytics::get_run_chart))
        .route(
            "/api/v1/analytics/custom-metrics",
            get(analytics::list_custom_metrics),
        )
        .route(
            "/api/v1/analytics/custom-metrics/evaluate",
            get(analytics::evaluate_all_custom_metrics),
        )
        .route("/api/v1/settings/ui-theme", get(settings::get_ui_theme))
        .route("/api/v1/settings/ui-lang", get(settings::get_ui_lang))
        // Per-user preferences: a shared demo account keeps its own for everyone.
        .merge(
            Router::new()
                .route("/api/v1/shortcuts", put(shortcuts::save_shortcuts))
                .route("/api/v1/nav-shortcuts", put(shortcuts::save_nav_shortcuts))
                .route("/api/v1/settings/ui-theme", put(settings::update_ui_theme))
                .route("/api/v1/settings/ui-lang", put(settings::update_ui_lang))
                .route_layer(middleware::from_fn_with_state(
                    state.clone(),
                    shared_accounts::deny_shared_accounts_middleware,
                )),
        )
        // EDR compatibility routes (any authenticated user can view)
        .route("/api/v1/edr/report", get(edr_compat::get_edr_report))
        .route(
            "/api/v1/edr/exclusions",
            get(edr_compat::get_edr_exclusions),
        )
        .route("/api/v1/edr/io-status", get(edr_compat::get_io_status))
        .route("/api/v1/edr/gpo-guide", get(edr_compat::get_gpo_guide))
        // Integration routes (authenticated users)
        .route("/api/v1/integration/bi/query", get(integration::bi_query))
        .route(
            "/api/v1/integration/grafana/query",
            get(integration::grafana_query),
        )
        .route(
            "/api/v1/integration/grafana/search",
            get(integration::grafana_search),
        )
        .route(
            "/api/v1/integration/webhooks/outbound",
            get(integration::list_outbound_webhooks),
        )
        // Hardware certification routes (any authenticated user can view)
        .route("/api/v1/hw/report", get(hardware_cert::get_hw_report))
        .route(
            "/api/v1/hw/compatibility-matrix",
            get(hardware_cert::get_compatibility_matrix),
        )
        .route(
            "/api/v1/hw/edge-deploy",
            get(hardware_cert::get_edge_deploy_guide),
        )
        .route(
            "/api/v1/hw/edge-deploy/rpi-quickstart",
            get(hardware_cert::get_rpi_quickstart),
        )
        // AI Copilot routes (any authenticated user)
        .route("/api/v1/ai/settings", get(ai_copilot::get_ai_settings))
        .route("/api/v1/ai/proposals", get(ai_copilot::list_proposals))
        .route("/api/v1/ai/proposals/{id}", get(ai_copilot::get_proposal))
        .route("/api/v1/ai/templates", get(ai_copilot::list_templates))
        .route("/api/v1/templates", get(vertical_templates::list_templates))
        .route(
            "/api/v1/device-templates",
            get(device_templates::list_templates),
        )
        .route(
            "/api/v1/device-templates/catalog",
            get(device_templates::get_catalog),
        )
        .route(
            "/api/v1/device-templates/{id}",
            get(device_templates::get_template),
        )
        .route(
            "/api/v1/device-templates/{id}/export",
            get(device_templates::export_template),
        )
        .route(
            "/api/v1/wizard/health-check",
            get(wizard::wizard_health_check),
        )
        .route(
            "/api/v1/wizard/feed-templates",
            get(wizard::list_feed_templates),
        )
        .route(
            "/api/v1/wizard/feed-templates/{id}",
            get(wizard::get_feed_template_handler),
        );
    // Merge protocol-specific protected routes
    #[cfg(feature = "modbus")]
    let protected = protected.merge(modbus_routes());
    #[cfg(feature = "mqtt-broker")]
    let protected = protected.merge(mqtt_broker_routes());
    let protected = protected.merge(voltrus_plc_routes());
    let protected = protected
        .merge(ext_routes.protected)
        .merge(live::protected_routes());
    // The API reference lists every endpoint, so it needs a session or an API key like
    // the endpoints it describes (and gets the same rate limit and security headers).
    #[cfg(feature = "openapi")]
    let protected = protected
        .route("/api/v1/openapi.json", get(openapi::openapi_spec))
        .route("/api/docs", get(openapi::scalar_docs));

    let protected = protected.layer(middleware::from_fn_with_state(
        state.clone(),
        cookie_auth_middleware,
    ));

    // Operator routes: running the plant, not configuring it. The operator
    // role and every role that may configure (admin, demo, integration keys);
    // viewers and read-only API keys are refused. Actions an add-on edition
    // may want signed answer 428 until the request carries a signature.
    let operator_protected = Router::new()
        .route("/api/v1/tags/{id}/write", post(commands::write_tag))
        // A part's click action that runs a script (docs/screen-format.md#actions).
        .route(
            "/api/v1/screens/{id}/actions/run",
            post(screen_parts::run_action),
        )
        // The write dialog reads the policy (range, reason) before it opens.
        .route(
            "/api/v1/data-sources/{id}/write-policy",
            get(commands::get_write_policy),
        )
        .route(
            "/api/v1/commands/{command_id}/cancel",
            post(commands::cancel_command),
        )
        // Acknowledging (ISA-18.2: the operator at the screen acknowledges)
        .route("/api/v1/alarms", post(alarms::acknowledge_all))
        .route(
            "/api/v1/alarms/{id}/acknowledge",
            post(alarms::acknowledge_alarm),
        )
        // Shelving (the alarm reads are open to any signed-in user, above)
        .route("/api/v1/alarms/{id}/shelf", post(alarms::shelf_alarm))
        .route("/api/v1/alarms/{id}/unshelf", post(alarms::unshelf_alarm))
        // Recipes: an operator loads them; editing them is configuration.
        .route("/api/v1/recipes", get(recipes::list_recipes))
        .route("/api/v1/recipes/{id}", get(recipes::get_recipe))
        .route("/api/v1/recipes/{id}/load", post(recipes::load_recipe))
        // Flows: an operator starts, stops and runs them (reading them is
        // open to any user); editing and dry runs are configuration.
        .route("/api/v1/flows/{id}/start", post(flows::start_flow))
        .route("/api/v1/flows/{id}/stop", post(flows::stop_flow))
        .route("/api/v1/flows/{id}/run", post(flows::run_flow))
        // Shift handover and downtime logging
        .route(
            "/api/v1/shift-handover",
            get(shift_handover::list_shift_handovers).post(shift_handover::create_shift_handover),
        )
        .route(
            "/api/v1/shift-handover/auto-report",
            get(shift_handover::auto_shift_report),
        )
        .route(
            "/api/v1/shift-handover/{id}",
            get(shift_handover::get_shift_handover),
        )
        .route("/api/v1/oee/downtime", post(oee::create_downtime))
        .route("/api/v1/oee/downtime/{id}/close", put(oee::close_downtime))
        .merge(ext_routes.operate)
        .merge(operator_traffic_routes())
        .layer(middleware::from_fn(operator_allowed_middleware))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cookie_auth_middleware,
        ));

    // Demo-allowed routes (authenticated + admin or demo role required)
    // These are configuration routes that demo users should be able to use.
    let demo_protected = Router::new()
        // The server's network interfaces and addresses (device forms, the
        // network scan): configuration roles only.
        .route(
            "/api/v1/networks",
            get(crate::network::handle_list_networks),
        )
        // Changing a custom metric changes what operators see: operator tier.
        .route(
            "/api/v1/analytics/custom-metrics",
            post(analytics::create_custom_metric),
        )
        .route(
            "/api/v1/analytics/custom-metrics/{id}",
            put(analytics::update_custom_metric).delete(analytics::delete_custom_metric),
        )
        .route(
            "/api/v1/mobile/settings",
            get(mobile::get_settings).put(mobile::put_settings),
        )
        .route(
            "/api/v1/settings/alarm-cooldown",
            put(settings::update_alarm_cooldown),
        )
        .route(
            "/api/v1/settings/naming-convention",
            put(naming_convention::update_naming_convention),
        )
        .route("/api/v1/screens", post(screens::create_screen))
        .route("/api/v1/faceplates", post(faceplates::create_faceplate))
        .route("/api/v1/images/{id}", delete(screen_parts::delete_image))
        .route(
            "/api/v1/equipment-types",
            post(equipment_types::create_type),
        )
        .route(
            "/api/v1/equipment-types/library/install",
            post(equipment_types::install_library),
        )
        .route(
            "/api/v1/equipment-types/{id}",
            put(equipment_types::update_type).delete(equipment_types::delete_type),
        )
        .route(
            "/api/v1/equipment-instances",
            post(equipment_types::create_instance),
        )
        .route(
            "/api/v1/equipment-instances/{name}",
            put(equipment_types::update_instance).delete(equipment_types::delete_instance),
        )
        .route(
            "/api/v1/faceplates/{id}",
            put(faceplates::update_faceplate).delete(faceplates::delete_faceplate),
        )
        .route(
            "/api/v1/screens/{id}",
            put(screens::update_screen).delete(screens::delete_screen),
        )
        .route(
            "/api/v1/screens/{id}/data-sources",
            post(screens::add_screen_sensor),
        )
        .route(
            "/api/v1/screens/{id}/data-sources/{data_source_id}",
            put(screens::update_screen_sensor).delete(screens::remove_screen_sensor),
        )
        .route("/api/v1/flows", post(flows::create_flow))
        .route(
            "/api/v1/flows/{id}",
            put(flows::update_flow).delete(flows::delete_flow),
        )
        .route("/api/v1/flows/{id}/test", post(flows::test_flow))
        .route("/api/v1/flows/test", post(flows::test_flow_definition))
        .route(
            "/api/v1/notifications/settings",
            post(notifications::create_notification_setting),
        )
        .route(
            "/api/v1/notifications/settings/{id}",
            put(notifications::update_notification_setting)
                .delete(notifications::delete_notification_setting),
        )
        .route(
            "/api/v1/notifications/test",
            post(notifications::test_notification),
        )
        .route(
            "/api/v1/edr/exclusions/ps1",
            get(edr_compat::get_defender_ps1),
        )
        // Hardware certification admin routes (benchmark is admin-only, writes to DB)
        .route(
            "/api/v1/hw/benchmark",
            post(hardware_cert::run_hw_benchmark),
        )
        .route("/api/v1/oee/shifts", post(oee::create_shift))
        .route("/api/v1/oee/shifts/{id}", delete(oee::delete_shift))
        .route("/api/v1/recipes", post(recipes::create_recipe))
        .route(
            "/api/v1/recipes/{id}",
            put(recipes::update_recipe).delete(recipes::delete_recipe),
        )
        // OT Asset Inventory routes
        .route(
            "/api/v1/assets",
            get(assets::list_assets).post(assets::create_asset),
        )
        .route("/api/v1/assets/ip-conflicts", get(assets::get_ip_conflicts))
        .route(
            "/api/v1/assets/{id}",
            get(assets::get_asset)
                .patch(assets::update_asset)
                .delete(assets::delete_asset),
        )
        .route(
            "/api/v1/assets/{id}/maintenance",
            get(maintenance::list_maintenance).post(maintenance::create_maintenance),
        )
        .route("/api/v1/assets/import", post(asset_import::upload_import))
        .route(
            "/api/v1/assets/import/confirm",
            post(asset_import::confirm_import),
        )
        .route("/api/v1/assets/nis2-export", get(nis2_export::nis2_export))
        .route(
            "/api/v1/firmware-catalog",
            get(firmware_catalog::list_firmware_catalog)
                .post(firmware_catalog::create_firmware_catalog),
        )
        .route(
            "/api/v1/firmware-catalog/{id}",
            patch(firmware_catalog::update_firmware_catalog)
                .delete(firmware_catalog::delete_firmware_catalog),
        )
        // Annotation routes
        .route("/api/v1/annotations", post(annotations::create_annotation))
        .route(
            "/api/v1/annotations/{id}",
            put(annotations::update_annotation).delete(annotations::delete_annotation),
        )
        .route("/api/v1/tags/{id}/path", put(tag_tree::update_tag_path))
        .route(
            "/api/v1/data-sources/{id}/write-policy",
            patch(commands::update_write_policy),
        )
        // Node-RED import
        .route(
            "/api/v1/import/node-red",
            post(import_nodered::import_node_red),
        )
        // AI Copilot: these call the configured LLM and spend its credit.
        .route(
            "/api/v1/ai/generate/register-map",
            post(ai_copilot::generate_register_map),
        )
        .route(
            "/api/v1/ai/generate/dashboard-layout",
            post(ai_copilot::generate_dashboard_layout),
        )
        .route(
            "/api/v1/ai/generate/alarm-thresholds",
            post(ai_copilot::generate_alarm_thresholds),
        )
        .route(
            "/api/v1/ai/generate/tag-rename",
            post(ai_copilot::generate_tag_rename),
        )
        .route(
            "/api/v1/ai/generate/flow-rule",
            post(ai_copilot::generate_flow_rule),
        )
        .route(
            "/api/v1/ai/generate/from-template",
            post(ai_copilot::generate_from_template),
        )
        .route(
            "/api/v1/ai/proposals/{id}/approve",
            post(ai_copilot::approve_proposal),
        )
        .route(
            "/api/v1/ai/proposals/{id}/reject",
            post(ai_copilot::reject_proposal),
        )
        .route(
            "/api/v1/ai/proposals/{id}/apply",
            post(ai_copilot::apply_proposal),
        )
        .route(
            "/api/v1/templates/{id}",
            get(vertical_templates::get_template),
        )
        .route(
            "/api/v1/device-templates",
            post(device_templates::create_template),
        )
        .route(
            "/api/v1/device-templates/from-device/{device_id}",
            post(device_templates::template_from_device),
        )
        .route(
            "/api/v1/device-templates/{id}",
            delete(device_templates::delete_template),
        )
        .route(
            "/api/v1/device-templates/{id}/instantiate",
            post(device_templates::instantiate_template),
        )
        .route(
            "/api/v1/templates/{id}/instantiate",
            post(vertical_templates::instantiate_template),
        )
        // Preview expands the template like instantiate does, so it sits in the
        // same configuration tier.
        .route(
            "/api/v1/templates/preview",
            post(vertical_templates::preview_template),
        );
    // Operator routes whose handlers write no audit entry of their own: the
    // middleware records who changed what (see audit_writes_middleware).
    let audited = middleware::from_fn_with_state(state.clone(), audit_log::audit_writes_middleware);
    let demo_protected = demo_protected.merge(
        Router::new()
            .route("/api/v1/screens/{id}/layouts", put(layouts::save_layouts))
            .route(
                "/api/v1/screens/{id}/twin-layouts",
                put(layouts::save_twin_layouts),
            )
            .route(
                "/api/v1/screens/{id}/twin-connections",
                put(layouts::save_twin_connections),
            )
            .route(
                "/api/v1/screens/{id}/twin-camera",
                put(layouts::save_twin_camera),
            )
            .route(
                "/api/v1/screens/{id}/canvas-layouts",
                put(layouts::save_canvas_layouts),
            )
            .route(
                "/api/v1/screens/{id}/scada-equipment",
                put(layouts::save_scada_equipment),
            )
            .route(
                "/api/v1/screens/{id}/scada-connections",
                put(layouts::save_scada_connections),
            )
            .route(
                "/api/v1/screens/{id}/scada-layout",
                put(layouts::save_scada_layout),
            )
            // Version history (docs/version-history.md): reads and writes are
            // for the roles that configure screens.
            .route(
                "/api/v1/screens/{id}/history",
                get(design_history::screen_history),
            )
            .route(
                "/api/v1/screens/{id}/blame",
                get(design_history::screen_blame),
            )
            .route(
                "/api/v1/screens/{id}/design-status",
                get(design_history::screen_status),
            )
            .route(
                "/api/v1/screens/{id}/versions",
                get(design_history::list_versions).post(design_history::post_version),
            )
            .route(
                "/api/v1/screens/{id}/versions/{v}",
                get(design_history::get_version),
            )
            .route(
                "/api/v1/screens/{id}/versions/{v}/approve",
                post(design_history::post_approve),
            )
            .route(
                "/api/v1/screens/{id}/versions/{v}/reject",
                post(design_history::post_reject),
            )
            .route("/api/v1/screens/{id}/state", get(design_history::get_state))
            .route("/api/v1/screens/{id}/diff", get(design_history::get_diff))
            .route(
                "/api/v1/screens/{id}/revert",
                post(design_history::post_revert),
            )
            .route(
                "/api/v1/screens/{id}/publish",
                post(design_history::post_publish),
            )
            .route(
                "/api/v1/design/history",
                get(design_history::project_history),
            )
            // Live collaboration (docs/collaboration.md): sessions and comments.
            .route("/api/v1/design/sessions", get(collab::list_sessions))
            .route(
                "/api/v1/screens/{id}/comments",
                get(collab::list_comments).post(collab::post_comment),
            )
            .route(
                "/api/v1/screens/{id}/comments/{cid}",
                patch(collab::patch_comment).delete(collab::delete_comment),
            )
            .route(
                "/api/v1/design/revert",
                post(design_history::post_project_revert),
            )
            .route(
                "/api/v1/settings/design-history",
                get(design_history::get_settings),
            )
            .route(
                "/api/v1/data-sources",
                post(data_sources::create_data_source),
            )
            .route(
                "/api/v1/data-sources/reorder",
                patch(data_sources::reorder_data_sources),
            )
            .route(
                "/api/v1/data-sources/{id}",
                put(data_sources::update_data_source).delete(data_sources::delete_data_source),
            )
            // Simulation routes
            .route(
                "/api/v1/sim-profiles",
                get(simulation::list_sim_profiles).post(simulation::create_sim_profile),
            )
            .route(
                "/api/v1/sim-profiles/{id}",
                put(simulation::update_sim_profile).delete(simulation::delete_sim_profile),
            )
            .route(
                "/api/v1/devices/{id}/simulate",
                get(simulation::get_simulation).post(simulation::toggle_simulation),
            )
            .route(
                "/api/v1/devices/{id}/go-live",
                get(simulation::get_go_live_status).post(simulation::go_live),
            )
            .route(
                "/api/v1/devices/{id}/go-live/rollback",
                post(simulation::rollback_go_live),
            )
            .route(
                "/api/v1/settings/go-live",
                get(simulation::get_go_live_settings).put(simulation::update_go_live_settings),
            )
            // The wizard creates devices and tags in one go.
            .route("/api/v1/wizard/create", post(wizard::wizard_create))
            // Config snapshot routes
            .route(
                "/api/v1/config/snapshots",
                get(config_snapshots::list_snapshots).post(config_snapshots::create_snapshot),
            )
            .route(
                "/api/v1/config/snapshots/{id}",
                get(config_snapshots::get_snapshot).delete(config_snapshots::delete_snapshot),
            )
            // Snapshots hold whole flows (http_out headers included), so the
            // diff of two is for roles that configure, like the snapshots.
            .route(
                "/api/v1/docs/config-diff",
                get(system_docs::get_config_diff),
            )
            .route(
                "/api/v1/config/snapshots/{from_id}/diff/{to_id}",
                get(config_snapshots::diff_snapshots),
            )
            .route(
                "/api/v1/config/snapshots/{id}/rollback",
                post(config_snapshots::rollback),
            )
            .route_layer(audited.clone()),
    );
    // Merge protocol-specific demo-allowed routes
    #[cfg(feature = "modbus")]
    let demo_protected = demo_protected.merge(modbus_admin_routes());
    #[cfg(feature = "opcua")]
    let demo_protected = demo_protected.merge(opcua_admin_routes());
    #[cfg(feature = "s7")]
    let demo_protected = demo_protected.merge(s7_admin_routes());
    #[cfg(feature = "ethernet-ip")]
    let demo_protected = demo_protected.merge(enip_admin_routes());
    #[cfg(feature = "dnp3")]
    let demo_protected = demo_protected.merge(dnp3_admin_routes());
    #[cfg(feature = "iec104")]
    let demo_protected = demo_protected.merge(iec104_admin_routes());
    #[cfg(feature = "bacnet")]
    let demo_protected = demo_protected.merge(bacnet_admin_routes());
    #[cfg(feature = "mqtt-broker")]
    let demo_protected = demo_protected
        .merge(mqtt_broker_admin_routes().route_layer(audited.clone()))
        .merge(mqtt_broker_publish_route());
    #[cfg(feature = "snmp_scan")]
    let demo_protected = demo_protected.merge(snmp_scan_admin_routes());
    #[cfg(feature = "scripts")]
    let demo_protected = demo_protected.merge(scripts_admin_routes().route_layer(audited.clone()));
    let demo_protected = demo_protected.merge(voltrus_plc_admin_routes());
    let demo_protected = demo_protected.merge(ext_routes.operator);

    let demo_protected = demo_protected
        .layer(middleware::from_fn(demo_allowed_middleware))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cookie_auth_middleware,
        ));

    // Strictly admin-only routes (users, roles, API keys, security, compliance,
    // and settings that hold secrets or reach outside the plant network).
    // Demo users CANNOT access these.
    let admin_protected = Router::new()
        // The server's own addresses and the URLs to connect BI tools with.
        .route(
            "/api/v1/integration/connection-info",
            get(integration::connection_info),
        )
        .route("/api/v1/audit", get(audit_log::list_audit_logs))
        .route("/api/v1/audit/export", get(audit_log::export_audit_csv))
        .route("/api/v1/audit/verify", get(audit_log::verify_audit_chain))
        // Settings that hold a secret (SMTP password, AI provider key), and
        // the test calls that use it.
        .route(
            "/api/v1/settings/smtp",
            get(smtp_settings::get_smtp_config).put(smtp_settings::update_smtp_config),
        )
        .route(
            "/api/v1/settings/smtp/test",
            post(smtp_settings::test_smtp_connection),
        )
        .route("/api/v1/ai/settings", put(ai_copilot::update_ai_settings))
        .route(
            "/api/v1/ai/settings/test",
            post(ai_copilot::test_ai_settings),
        )
        // Egress jobs write files at any path and upload to S3; outbound
        // webhooks carry header secrets.
        .route(
            "/api/v1/egress/jobs",
            get(integration::list_egress_jobs).post(integration::create_egress_job),
        )
        .route(
            "/api/v1/egress/jobs/{id}",
            get(integration::get_egress_job)
                .put(integration::update_egress_job)
                .delete(integration::delete_egress_job),
        )
        .route(
            "/api/v1/egress/jobs/{id}/run",
            post(integration::run_egress_job),
        )
        .route(
            "/api/v1/integration/webhooks/outbound",
            post(integration::create_outbound_webhook),
        )
        .route(
            "/api/v1/integration/webhooks/outbound/{id}",
            delete(integration::delete_outbound_webhook),
        )
        .route(
            "/api/v1/integration/webhooks/outbound/{id}/test",
            post(integration::test_outbound_webhook),
        )
        .route(
            "/api/v1/settings/mcp",
            get(settings::get_mcp_settings).put(settings::update_mcp_settings),
        )
        .route("/api/v1/seed", post(auth::seed))
        .route(
            "/api/v1/settings/design-history",
            put(design_history::put_settings),
        )
        .route(
            "/api/v1/settings/design-history/approve",
            post(design_history::post_settings_approve),
        )
        .route(
            "/api/v1/settings/design-history/reject",
            post(design_history::post_settings_reject),
        )
        .route(
            "/api/v1/design/git",
            get(design_history::get_git).put(design_history::put_git),
        )
        .route(
            "/api/v1/design/git/sync",
            post(design_history::post_git_sync),
        )
        .route("/api/v1/project/export", get(project::export_project))
        .route(
            "/api/v1/telemetry",
            delete(telemetry_delete::delete_telemetry),
        )
        .route(
            "/api/v1/users",
            get(auth::list_users).post(auth::create_user_handler),
        )
        .route(
            "/api/v1/users/{id}",
            put(auth::update_user_handler).delete(auth::delete_user_handler),
        )
        .route(
            "/api/v1/users/{id}/two-step",
            axum::routing::delete(auth::two_step_reset),
        )
        // RBAC routes (admin-only, license-gated)
        .route(
            "/api/v1/roles",
            get(rbac::list_roles).post(rbac::create_role),
        )
        .route(
            "/api/v1/roles/{id}",
            put(rbac::update_role).delete(rbac::delete_role),
        )
        .route(
            "/api/v1/users/{id}/role",
            get(rbac::get_user_role).put(rbac::assign_user_role),
        )
        .route(
            "/api/v1/device-templates/catalog/import",
            post(device_templates::import_from_catalog),
        )
        // API keys (admin-only)
        .route(
            "/api/v1/api-keys",
            post(api_keys::create_api_key).get(api_keys::list_api_keys),
        )
        .route("/api/v1/api-keys/{id}", delete(api_keys::revoke_api_key))
        // A flow's webhook token lets anyone holding it run the flow.
        .route(
            "/api/v1/flows/{id}/webhook-token",
            post(flows::create_webhook_token),
        );

    let admin_protected = admin_protected
        .merge(
            Router::new()
                // Widgets run their JavaScript in every operator's session, so only an
                // admin may install or remove one.
                .route(
                    "/api/v1/widgets/{id}/install",
                    post(crate::widget_sdk::widget_api::install_widget),
                )
                .route(
                    "/api/v1/widgets/{id}/uninstall",
                    delete(crate::widget_sdk::widget_api::delete_widget),
                )
                .route_layer(audited.clone()),
        )
        .merge(ext_routes.admin);
    #[cfg(feature = "mqtt-broker")]
    let admin_protected =
        admin_protected.merge(mqtt_broker_control_routes().route_layer(audited.clone()));

    let admin_protected = admin_protected
        .layer(middleware::from_fn(admin_only_middleware))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cookie_auth_middleware,
        ));

    async fn api_not_found() -> impl IntoResponse {
        (StatusCode::NOT_FOUND, Json(json!({"error": "not found"})))
    }

    // Image uploads for screen parts: roles that configure screens, up to the
    // library's limit (docs/screen-format.md#images).
    let image_router = Router::new()
        .route("/api/v1/images", post(screen_parts::upload_image))
        .layer(DefaultBodyLimit::max(
            crate::screen_images::MAX_BYTES + 64 * 1024,
        ))
        .layer(middleware::from_fn(demo_allowed_middleware))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cookie_auth_middleware,
        ));

    // CSV/Excel import router with increased body limit (admin-only)
    let import_router = Router::new()
        .route("/api/v1/import/csv", post(csv_import::import_csv))
        .route("/api/v1/project/import", post(project::import_project))
        .route(
            "/api/v1/import/intouch",
            post(import_intouch::import_intouch),
        )
        .route("/api/v1/import/excel", post(excel_import::import_excel))
        .route(
            "/api/v1/project-templates",
            get(project_templates::list_templates),
        )
        .route(
            "/api/v1/project-templates/{id}/project.yaml",
            get(project_templates::template_yaml),
        )
        .route(
            "/api/v1/project-templates/{id}/apply",
            post(project_templates::apply_template),
        )
        .layer(DefaultBodyLimit::max(50 * 1024 * 1024)) // 50MB for file upload
        .layer(middleware::from_fn(admin_only_middleware))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cookie_auth_middleware,
        ));

    // MCP endpoint (Streamable HTTP, JSON-RPC): same authentication as the REST
    // API, authorisation per tool inside the endpoint.
    #[cfg(feature = "mcp")]
    let mcp_router = crate::mcp::router(state.clone());

    // API router with CORS, rate limiting, security headers, body limit
    let api_router = Router::new()
        .merge(public)
        .merge(protected)
        .merge(operator_protected)
        .merge(demo_protected)
        .merge(admin_protected)
        .merge(image_router)
        .merge(import_router);
    #[cfg(feature = "mcp")]
    let api_router = api_router.merge(mcp_router);
    let api_router = api_router
        .route("/api/v1/{*path}", get(api_not_found))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            edition_header_middleware,
        ))
        .layer(middleware::from_fn(node_role_middleware))
        .layer(cors)
        .layer(DefaultBodyLimit::max(1024 * 1024)) // 1MB body limit
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::security::global_rate_limit_middleware,
        ))
        .layer(middleware::from_fn(crate::security::request_id_middleware))
        .layer(middleware::from_fn(
            crate::security::security_headers_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::strip_forwarded_host_middleware,
        ));

    // Static file serving WITHOUT CORS headers
    // The UI built into the binary answers first; a ./static/index.html on disk, or a
    // build with nothing embedded, passes the request on to ServeDir (see ui.rs).
    let static_router = Router::new()
        .fallback_service(ServeDir::new("static").fallback(ServeFile::new("static/index.html")))
        .layer(middleware::from_fn(ui::embedded_ui_middleware))
        .layer(middleware::from_fn(
            crate::security::block_source_maps_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::limit_range_requests_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::strip_accept_ranges_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::security_headers_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::strip_forwarded_host_middleware,
        ));

    // Custom web pages (live::pages): served from the custom folder, outside
    // the embedded UI, with the same security headers as the UI.
    let custom_router = live::page_routes()
        .layer(middleware::from_fn(
            crate::security::limit_range_requests_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::security_headers_middleware,
        ))
        .layer(middleware::from_fn(
            crate::security::strip_forwarded_host_middleware,
        ));

    Router::new()
        .merge(api_router)
        .merge(custom_router)
        .merge(static_router)
        .with_state(state)
}

// Middleware types re-exported from middleware module
pub use auth_middleware::{
    ApiKeyAuth, AuthCredential, AuthUser, MobileDeviceAuth, admin_only_middleware,
    cookie_auth_middleware, demo_allowed_middleware, effective_key_role,
    operator_allowed_middleware, role_allows_configuration, role_allows_operation,
    role_allows_operational_writes,
};

#[cfg(test)]
mod tests;
