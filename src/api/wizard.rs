use axum::Json;
use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use serde_json::json;

use crate::api::{AppError, AppState, AuthUser};
use crate::wizard::feed::feed_summaries;
use crate::wizard::feed::get_feed_template;
use crate::wizard::health::run_health_check;
use crate::wizard::{WizardConfig, WizardDeviceConfig};

/// POST /api/v1/wizard/create — Run the project creation wizard
pub async fn wizard_create(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Json(config): Json<WizardConfig>,
) -> Result<impl IntoResponse, AppError> {
    // The scan can take a while: it runs before the sessions are held up.
    let found = crate::wizard::discover(&state.storage, &config).await?;
    // The wizard writes screen rows (FEED templates): live Designer
    // sessions are written first and take its rows in after
    // (docs/collaboration.md).
    state.collab.flush_all(&state).await;
    let result = crate::wizard::execute_wizard(&state, &auth, config, found).await;
    state.collab.absorb_all(&state).await;
    Ok(Json(result?))
}

/// GET /api/v1/wizard/health-check — Run a health check on the current project
pub async fn wizard_health_check(
    State(state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
) -> Result<impl IntoResponse, AppError> {
    let report = run_health_check(&state.storage).await?;
    Ok(Json(report))
}

/// GET /api/v1/wizard/feed-templates — List all FEED templates
pub async fn list_feed_templates(
    State(_state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(json!({
        "templates": feed_summaries()
    })))
}

/// GET /api/v1/wizard/feed-templates/:id — Get a single FEED template
pub async fn get_feed_template_handler(
    State(_state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<impl IntoResponse, AppError> {
    match get_feed_template(&id) {
        Some(template) => Ok(Json(template)),
        None => Err(AppError::not_found(format!(
            "FEED template '{}' not found",
            id
        ))),
    }
}

/// A device the wizard saved for a protocol other than Modbus.
pub(crate) struct ProtocolDevice {
    /// The id its tags are cached under, `<protocol>_<n>`.
    pub id: String,
    pub protocol: &'static str,
    /// Why it cannot be reached at the moment.
    pub problem: Option<String>,
}

/// Save the wizard's device through its protocol's own create route, and see
/// whether its port answers. It is saved either way: the device may not be
/// installed yet.
pub(crate) async fn add_protocol_device(
    state: &AppState,
    user: &AuthUser,
    name: &str,
    device: &WizardDeviceConfig,
) -> Result<ProtocolDevice, AppError> {
    let address = device.address.trim();
    if address.is_empty() {
        return Err(AppError::bad_request("Enter the device's address"));
    }
    let port = device.port;
    let (protocol, prefix, body) = match device.protocol.as_str() {
        "opcua" => (
            "OPC UA",
            "opcua",
            json!({"name": name, "url": format!("opc.tcp://{address}:{port}")}),
        ),
        "s7" => (
            "S7",
            "s7",
            json!({"name": name, "url": format!("{address}:{port}"), "slot": device.station.unwrap_or(1)}),
        ),
        "ethernet_ip" => (
            "EtherNet/IP",
            "enip",
            json!({"name": name, "url": format!("{address}:{port}")}),
        ),
        "dnp3" => (
            "DNP3",
            "dnp3",
            json!({"name": name, "ip": address, "port": port, "outstation_address": device.station.unwrap_or(10)}),
        ),
        "bacnet" => {
            let instance = device.station.ok_or_else(|| {
                AppError::bad_request("Enter the BACnet device instance (the Data Manager can search the network for it)")
            })?;
            (
                "BACnet",
                "bacnet",
                json!({"name": name, "ip": address, "port": port, "device_instance": instance}),
            )
        }
        other => {
            return Err(AppError::bad_request(format!(
                "The wizard cannot connect '{other}' devices"
            )));
        }
    };
    // BACnet runs over UDP: there is no connection to try.
    let problem = if prefix == "bacnet" {
        None
    } else {
        let connect = tokio::net::TcpStream::connect((address, port));
        match tokio::time::timeout(std::time::Duration::from_secs(5), connect).await {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some("no answer within 5 seconds".to_string()),
        }
        .map(|e| {
            format!(
                "Nothing answers at {address}:{port} ({e}). The device is saved; check its address, port and power."
            )
        })
    };
    let id = create_protocol_device(state, user, prefix, body).await?;
    Ok(ProtocolDevice {
        id: format!("{prefix}_{id}"),
        protocol,
        problem,
    })
}

/// `body` as the protocol's create request; the new device's row id.
#[allow(unused)]
async fn create_protocol_device(
    state: &AppState,
    user: &AuthUser,
    protocol: &str,
    body: serde_json::Value,
) -> Result<i64, AppError> {
    fn request<T: serde::de::DeserializeOwned>(
        body: serde_json::Value,
    ) -> Result<Json<T>, AppError> {
        serde_json::from_value(body)
            .map(Json)
            .map_err(|e| AppError::bad_request(e.to_string()))
    }
    let (state, user) = (State(state.clone()), Extension(user.clone()));
    let response: axum::response::Response = match protocol {
        #[cfg(feature = "opcua")]
        "opcua" => super::opcua_devices::create_device(state, user, request(body)?)
            .await?
            .into_response(),
        #[cfg(feature = "s7")]
        "s7" => super::s7_devices::create_device(state, user, request(body)?)
            .await?
            .into_response(),
        #[cfg(feature = "ethernet-ip")]
        "enip" => super::enip_devices::create_device(state, user, request(body)?)
            .await?
            .into_response(),
        #[cfg(feature = "dnp3")]
        "dnp3" => super::dnp3_devices::create_device(state, user, request(body)?)
            .await?
            .into_response(),
        #[cfg(feature = "bacnet")]
        "bacnet" => super::bacnet_devices::create_device(state, user, request(body)?)
            .await?
            .into_response(),
        _ => {
            return Err(AppError::bad_request(format!(
                "This server was built without {protocol}"
            )));
        }
    };
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await?;
    let made: serde_json::Value = serde_json::from_slice(&bytes)?;
    made["id"]
        .as_i64()
        .ok_or_else(|| anyhow::anyhow!("the new device has no id: {made}").into())
}
