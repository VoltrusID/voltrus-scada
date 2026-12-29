use anyhow::Context;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;

use crate::api::{AppError, AppState, AuthUser};
use crate::models::{Endianness, ModbusRegisterInput, ScanRegisterRequest};

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ScanNetworkRequest {
    pub range: String,
    #[serde(default = "default_scan_port")]
    pub port: u16,
}

fn default_scan_port() -> u16 {
    502
}

/// GET /api/v1/modbus-devices
#[utoipa::path(
    get,
    path = "/api/v1/modbus-devices",
    responses(
        (status = 200, body = Vec<serde_json::Value>),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_modbus_devices(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
) -> Result<impl IntoResponse, AppError> {
    let show_address = super::auth_middleware::role_sees_connection_details(&auth.role);
    let devices = state.storage.list_modbus_devices().await?;
    let links = state.storage.modbus_template_links().await?;
    let mut result = Vec::new();
    for device in &devices {
        let registers = state.storage.list_modbus_registers(&device.id).await?;
        result.push(json!({
            "id": device.id,
            "name": device.name,
            "ip": show_address.then_some(&device.ip),
            "port": show_address.then_some(device.port),
            "unit_id": device.unit_id,
            "interval_ms": device.interval_ms,
            "endianness": device.endianness,
            "enabled": device.enabled,
            "created_at": device.created_at,
            "updated_at": device.updated_at,
            "register_count": registers.len(),
            "template": links.get(&device.id),
        }));
    }
    Ok(Json(result))
}

/// GET /api/v1/modbus-devices/{id}
#[utoipa::path(
    get,
    path = "/api/v1/modbus-devices/{id}",
    tag = "Devices",
    params(("id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device with its registers", body = serde_json::Value),
        (status = 404, description = "Device not found"),
    ),
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_modbus_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let device = state.storage.get_modbus_device(&id).await?;
    let device = device.context("Device not found")?;
    let mut device = serde_json::to_value(&device).map_err(anyhow::Error::from)?;
    if !super::auth_middleware::role_sees_connection_details(&auth.role) {
        device["ip"] = serde_json::Value::Null;
        device["port"] = serde_json::Value::Null;
    }
    let registers = state.storage.list_modbus_registers(&id).await?;
    let template = state.storage.modbus_template_link(&id).await?;
    Ok(Json(json!({
        "device": device,
        "registers": registers,
        "template": template,
    })))
}

/// POST /api/v1/modbus-devices
#[utoipa::path(
    post,
    path = "/api/v1/modbus-devices",
    responses(
        (status = 201, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn create_modbus_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Json(body): Json<serde_json::Value>,
) -> Result<impl IntoResponse, AppError> {
    super::strict::check_modbus_device(&body)?;
    let id = body["id"].as_str().unwrap_or("").to_string();
    let name = body["name"].as_str().unwrap_or("").to_string();
    let ip = body["ip"].as_str().unwrap_or("").to_string();
    let port = body["port"].as_u64().unwrap_or(502) as u16;
    let unit_id = body["unit_id"].as_u64().unwrap_or(1) as u8;
    let interval_ms = match body.get("interval_ms") {
        None | Some(serde_json::Value::Null) => 1000,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| AppError::bad_request("interval_ms must be a whole number"))?,
    };
    super::check_poll_interval(interval_ms)?;
    let endianness = body["endianness"].as_str().unwrap_or("big").to_string();

    if id.is_empty() {
        return Err(AppError::bad_request("Device ID is required"));
    }
    if ip.is_empty() {
        return Err(AppError::bad_request("IP address is required"));
    }

    let registers = ModbusRegisterInput::parse_all(&body).map_err(AppError::bad_request)?;

    add_modbus_device(
        &state,
        &auth.username,
        &id,
        &name,
        &ip,
        port,
        unit_id,
        interval_ms,
        &endianness,
        &registers,
    )
    .await?;

    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({"ok": true, "id": id})),
    ))
}

/// Save a Modbus device, list it in the asset inventory and start polling it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn add_modbus_device(
    state: &AppState,
    username: &str,
    id: &str,
    name: &str,
    ip: &str,
    port: u16,
    unit_id: u8,
    interval_ms: u64,
    endianness: &str,
    registers: &[ModbusRegisterInput],
) -> anyhow::Result<()> {
    state
        .storage
        .create_modbus_device(
            id,
            name,
            ip,
            port,
            unit_id,
            interval_ms,
            endianness,
            registers,
        )
        .await?;

    // Sync to asset inventory
    crate::asset::sync::on_device_created(
        &state.storage.asset(),
        "modbus",
        id,
        name,
        Some(ip),
        "plc",
    )
    .await;

    // Start poller
    let config = state.storage.get_all_device_configs().await?;
    if let Some(dc) = config.iter().find(|c| c.id == id) {
        state.poller_manager.start(dc.clone()).await;
    }

    state.audit_logger.log(crate::security::AuditEvent {
        action: "create_modbus_device".to_string(),
        username: username.to_string(),
        resource: format!("modbus_device:{}", id),
        details: Some(format!("ip={}:{}", ip, port)),
    });

    Ok(())
}

/// PUT /api/v1/modbus-devices/{id}
#[utoipa::path(
    put,
    path = "/api/v1/modbus-devices/{id}",
    params(("id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn update_modbus_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<impl IntoResponse, AppError> {
    super::strict::check_modbus_device(&body)?;
    match body.get("interval_ms") {
        None | Some(serde_json::Value::Null) => {}
        Some(v) => super::check_poll_interval(
            v.as_u64()
                .ok_or_else(|| AppError::bad_request("interval_ms must be a whole number"))?,
        )?,
    }

    // `registers` absent or null leaves them alone; a linked device accepts
    // only its current registers (an editor sending the whole device back).
    let registers = match body.get("registers") {
        None | Some(serde_json::Value::Null) => None,
        Some(_) => Some(ModbusRegisterInput::parse_all(&body).map_err(AppError::bad_request)?),
    };
    let write_registers = match &registers {
        Some(regs) => super::template_links::registers_to_write(&state, &id, regs).await?,
        None => false,
    };
    state.storage.update_modbus_device(&id, &body).await?;
    if let (true, Some(registers)) = (write_registers, &registers) {
        state
            .storage
            .replace_modbus_registers(&id, registers)
            .await?;
    }

    // Restart poller with updated config
    let configs = state.storage.get_all_device_configs().await?;
    if let Some(dc) = configs.iter().find(|c| c.id == id) {
        state.poller_manager.restart(dc.clone()).await;
    }

    state.audit_logger.log(crate::security::AuditEvent {
        action: "update_modbus_device".to_string(),
        username: auth.username.clone(),
        resource: format!("modbus_device:{}", id),
        details: None,
    });

    Ok(Json(json!({"ok": true})))
}

/// DELETE /api/v1/modbus-devices/{id}
#[utoipa::path(
    delete,
    path = "/api/v1/modbus-devices/{id}",
    params(("id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn delete_modbus_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    state.storage.delete_modbus_device(&id).await?;
    state.poller_manager.stop(&id).await;
    state.cache.remove(&id).await;

    // Sync to asset inventory
    crate::asset::sync::on_device_deleted(&state.storage.asset(), "modbus", &id).await;

    state.audit_logger.log(crate::security::AuditEvent {
        action: "delete_modbus_device".to_string(),
        username: auth.username.clone(),
        resource: format!("modbus_device:{}", id),
        details: None,
    });

    Ok(Json(json!({"ok": true})))
}

/// PUT /api/v1/modbus-devices/{id}/registers
#[utoipa::path(
    put,
    path = "/api/v1/modbus-devices/{id}/registers",
    params(("id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn replace_registers(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<impl IntoResponse, AppError> {
    super::strict::check_items(&body, "registers", &super::strict::MODBUS_REGISTER)?;
    let registers = ModbusRegisterInput::parse_all(&body).map_err(AppError::bad_request)?;
    if !super::template_links::registers_to_write(&state, &id, &registers).await? {
        return Ok(Json(json!({"ok": true})));
    }

    state
        .storage
        .replace_modbus_registers(&id, &registers)
        .await?;

    // Restart poller with updated registers
    let configs = state.storage.get_all_device_configs().await?;
    if let Some(dc) = configs.iter().find(|c| c.id == id) {
        state.poller_manager.restart(dc.clone()).await;
    }

    Ok(Json(json!({"ok": true})))
}

/// POST /api/v1/modbus-devices/{id}/restart
#[utoipa::path(
    post,
    path = "/api/v1/modbus-devices/{id}/restart",
    params(("id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, body = serde_json::Value),
        (status = 404),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn restart_poller(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let configs = state.storage.get_all_device_configs().await?;
    let dc = match configs.iter().find(|c| c.id == id) {
        Some(c) => c,
        None => return Err(AppError::not_found("Device not found")),
    };
    state.poller_manager.restart(dc.clone()).await;
    Ok(Json(json!({"ok": true})))
}

/// GET /api/v1/modbus-devices/status
#[utoipa::path(
    get,
    path = "/api/v1/modbus-devices/status",
    responses(
        (status = 200, body = serde_json::Value),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_poller_statuses(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, AppError> {
    let statuses = state.poller_manager.get_statuses().await;
    Ok(Json(statuses))
}

/// POST /api/v1/modbus-devices/scan
#[utoipa::path(
    post,
    path = "/api/v1/modbus-devices/scan",
    request_body = ScanRegisterRequest,
    responses(
        (status = 200, body = Vec<serde_json::Value>),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn scan_modbus_registers(
    Json(body): Json<ScanRegisterRequest>,
) -> Result<impl IntoResponse, AppError> {
    let endianness = Endianness::from_name(&body.endianness);
    let results = crate::modbus::scan_registers(
        &body.ip,
        body.port,
        body.unit_id,
        body.start_addr,
        body.end_addr,
        &endianness,
        &body.register_area,
        body.scan_delay_ms,
    )
    .await?;
    Ok(Json(results))
}

/// POST /api/v1/modbus-devices/scan-network
/// Scan a subnet for Modbus TCP devices (no licence required; Core has no device limits).
#[utoipa::path(
    post,
    operation_id = "modbus_scan_network",
    path = "/api/v1/modbus-devices/scan-network",
    request_body = ScanNetworkRequest,
    responses(
        (status = 200, body = serde_json::Value),
        (status = 400),
        (status = 403),
    ),
    tag = "Devices",
    security(("api_key" = []), ("cookie_auth" = []))
)]

pub async fn scan_network(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Json(body): Json<ScanNetworkRequest>,
) -> Result<impl IntoResponse, AppError> {
    if body.range.trim().is_empty() {
        return Err(AppError::bad_request("Range (CIDR) is required"));
    }

    // A malformed or oversized range is the caller's mistake, not a server error.
    let addresses = crate::discovery::parse_cidr(body.range.trim())
        .map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    let devices = crate::discovery::scan_addresses(addresses, body.port, 500).await?;

    state.audit_logger.log(crate::security::AuditEvent {
        action: "scan_network".to_string(),
        username: auth.username.clone(),
        resource: format!("range:{}", body.range),
        details: Some(format!("found {} device(s)", devices.len())),
    });

    Ok(Json(json!({
        "devices": devices,
        "count": devices.len(),
    })))
}
