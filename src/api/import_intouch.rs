use axum::Json;
use axum::extract::{Multipart, State};
use axum::response::IntoResponse;
use serde_json::json;

use crate::api::{AppError, AppState};
use crate::import_intouch::{Options, convert, dbdump::decode_text};

/// POST /api/v1/import/intouch -- convert an InTouch tag database (admin)
///
/// Multipart fields: `dbdump` (the DBDump CSV), optional `dde_cfg` (access
/// names) and optional `options` (JSON: `critical_max_priority`,
/// `keep_write_access`, `include_memory_tags`, `screen_max_tags`, `devices`
/// as `{"<access name>": {"host", "port", "rack", "slot", "unit_id"}}`).
/// Answers the project YAML, the migration report (JSON and Markdown) and the dry-run plan of
/// importing it (merge); nothing is written. Apply the YAML with
/// `POST /api/v1/project/import`.
#[utoipa::path(
    post,
    path = "/api/v1/import/intouch",
    request_body(content = String, content_type = "multipart/form-data", description = "dbdump (CSV file), dde_cfg (optional file), options (optional JSON)"),
    responses(
        (status = 200, description = "{project_yaml, report, plan}", body = serde_json::Value),
        (status = 400, description = "Missing or unreadable file, or invalid options"),
        (status = 403),
    ),
    tag = "Project",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn import_intouch(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    let mut dbdump = None;
    let mut dde_cfg = None;
    let mut opts = Options::default();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad_request(format!("Multipart error: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| AppError::bad_request(format!("Failed to read '{name}': {e}")))?;
        match name.as_str() {
            "dbdump" | "file" => dbdump = Some(decode_text(&bytes)),
            "dde_cfg" if !bytes.is_empty() => dde_cfg = Some(decode_text(&bytes)),
            "options" if !bytes.is_empty() => {
                opts = serde_json::from_slice(&bytes)
                    .map_err(|e| AppError::bad_request(format!("Invalid options: {e}")))?;
            }
            _ => {}
        }
    }
    let dbdump = dbdump.ok_or_else(|| {
        AppError::bad_request("No 'dbdump' field: send the DBDump CSV as multipart field 'dbdump'.")
    })?;
    let conversion = convert(&dbdump, dde_cfg.as_deref(), &opts)
        .map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    let plan = crate::project_yaml::plan_import(
        &state.storage,
        &conversion.doc,
        crate::project_yaml::Mode::Merge,
    )
    .await
    .map_err(AppError)?;
    Ok(Json(json!({
        "project_yaml": conversion.yaml,
        "report": conversion.report.to_json(),
        "report_markdown": conversion.report.to_markdown(),
        "plan": plan,
    })))
}
