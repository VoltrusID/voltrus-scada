//! IEC 104 stations: configuration CRUD and tag creation (docs/iec104.md). Admin only.

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::json;

use super::{AppError, AppState, AuthUser};
use crate::models::{Iec104Device, Iec104Station};

fn admin(user: &AuthUser) -> Result<(), AppError> {
    if user.role != "admin" {
        return Err(AppError::forbidden("Admin access required"));
    }
    Ok(())
}

fn check(station: &Iec104Station) -> Result<(), AppError> {
    let problems = station.problems();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(AppError::bad_request(problems.join("; ")))
    }
}

/// Start or stop the station's poller to match its configuration.
async fn apply(state: &AppState, device: &Iec104Device) {
    let key = device.cache_id();
    if device.station.enabled && !device.station.points.is_empty() {
        if crate::node_role::polls_devices() {
            state.poller_manager.start_iec104(device).await;
        }
    } else {
        state.poller_manager.stop(&key).await;
    }
}

/// GET /api/v1/iec104/devices
#[utoipa::path(
    get,
    operation_id = "iec104_list_devices",
    path = "/api/v1/iec104/devices",
    responses((status = 200, body = Vec<Iec104Device>), (status = 403)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_devices(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    Ok(Json(state.storage.list_iec104_devices().await?))
}

/// GET /api/v1/iec104/devices/{id}
#[utoipa::path(
    get,
    operation_id = "iec104_get_device",
    path = "/api/v1/iec104/devices/{id}",
    params(("id" = i64, Path, description = "Station ID")),
    responses((status = 200, body = Iec104Device), (status = 403), (status = 404)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_device(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    let device = state
        .storage
        .get_iec104_device(id)
        .await?
        .ok_or_else(|| AppError::not_found("Station not found"))?;
    Ok(Json(device))
}

/// POST /api/v1/iec104/devices
#[utoipa::path(
    post,
    operation_id = "iec104_create_device",
    path = "/api/v1/iec104/devices",
    request_body = Iec104Station,
    responses((status = 201, body = serde_json::Value), (status = 400), (status = 403)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn create_device(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(station): Json<Iec104Station>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    check(&station)?;
    let id = state.storage.create_iec104_device(&station).await?;
    if let Some(device) = state.storage.get_iec104_device(id).await? {
        apply(&state, &device).await;
    }
    state.audit_logger.log(crate::security::AuditEvent {
        action: "create_iec104_device".into(),
        username: user.username.clone(),
        resource: format!("iec104_device:{id}"),
        details: Some(format!(
            "name={}, endpoints={}",
            station.name,
            station.endpoints.join(",")
        )),
    });
    Ok((StatusCode::CREATED, Json(json!({ "ok": true, "id": id }))))
}

/// PUT /api/v1/iec104/devices/{id}: replace the station's configuration (and restart its poller).
#[utoipa::path(
    put,
    operation_id = "iec104_update_device",
    path = "/api/v1/iec104/devices/{id}",
    params(("id" = i64, Path, description = "Station ID")),
    request_body = Iec104Station,
    responses((status = 200, body = serde_json::Value), (status = 400), (status = 403), (status = 404)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn update_device(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(station): Json<Iec104Station>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    check(&station)?;
    if !state.storage.update_iec104_device(id, &station).await? {
        return Err(AppError::not_found("Station not found"));
    }
    if let Some(device) = state.storage.get_iec104_device(id).await? {
        apply(&state, &device).await;
    }
    state.audit_logger.log(crate::security::AuditEvent {
        action: "update_iec104_device".into(),
        username: user.username.clone(),
        resource: format!("iec104_device:{id}"),
        details: Some(format!("name={}", station.name)),
    });
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /api/v1/iec104/devices/{id}
#[utoipa::path(
    delete,
    operation_id = "iec104_delete_device",
    path = "/api/v1/iec104/devices/{id}",
    params(("id" = i64, Path, description = "Station ID")),
    responses((status = 200, body = serde_json::Value), (status = 403), (status = 404)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn delete_device(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    let key = format!("iec104_{id}");
    if !state.storage.delete_iec104_device(id).await? {
        return Err(AppError::not_found("Station not found"));
    }
    state.poller_manager.stop(&key).await;
    state.cache.remove(&key).await;
    state.audit_logger.log(crate::security::AuditEvent {
        action: "delete_iec104_device".into(),
        username: user.username.clone(),
        resource: format!("iec104_device:{id}"),
        details: None,
    });
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/v1/iec104/devices/{id}/tags: create a tag for every point of the station that has
/// none yet (key `<station>:<point>`, read from the cache under `iec104_<id>`). Commands are tags
/// too, but name a command object; create those with the generic data source API.
#[utoipa::path(
    post,
    operation_id = "iec104_create_tags",
    path = "/api/v1/iec104/devices/{id}/tags",
    params(("id" = i64, Path, description = "Station ID")),
    responses((status = 200, body = serde_json::Value), (status = 403), (status = 404)),
    tag = "IEC 104",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn create_tags(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, AppError> {
    admin(&user)?;
    let device = state
        .storage
        .get_iec104_device(id)
        .await?
        .ok_or_else(|| AppError::not_found("Station not found"))?;
    let existing = state.storage.list_data_sources(None).await?;
    let mut created = 0;
    for p in &device.station.points {
        let key = format!("{}:{}", device.station.name, p.name);
        if existing.iter().any(|d| d.key == key) {
            continue;
        }
        let name = if p.display_name.is_empty() {
            p.name.clone()
        } else {
            p.display_name.clone()
        };
        let config = json!({ "tag": p.name, "ca": p.ca, "ioa": p.ioa }).to_string();
        state
            .storage
            .create_data_source(
                &key,
                &name,
                "",
                "#3b82f6",
                0.0,
                100.0,
                0.0,
                0.0,
                0.0,
                0,
                2,
                "iec104",
                &config,
                &id.to_string(),
                None,
                "line",
            )
            .await?;
        created += 1;
    }
    Ok(Json(json!({ "ok": true, "created": created })))
}
