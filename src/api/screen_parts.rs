//! Routes behind the screen parts (docs/screen-format.md):
//!
//! * the image library: `GET /api/v1/images` (list), `GET /api/v1/images/{id}`
//!   (the bytes; any signed-in user, as screens are), `POST /api/v1/images`
//!   (upload, roles that configure), `DELETE /api/v1/images/{id}` (refused
//!   while a screen shows it);
//! * `POST /api/v1/screens/{id}/actions/run`: run the script of a part's
//!   click action as the operator. Only a script that a screen's part names
//!   can be run this way, and only the way the part says (text entry or not).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AppError, AppState, AuthUser};

fn audit(
    state: &AppState,
    auth: &AuthUser,
    action: &str,
    resource: String,
    details: Option<String>,
) {
    state.audit_logger.log(crate::security::AuditEvent {
        action: action.to_string(),
        username: auth.username.clone(),
        resource,
        details,
    });
}

fn valid_id(id: &str) -> Result<String, AppError> {
    if (8..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id.to_ascii_lowercase())
    } else {
        Err(AppError::not_found("No such image"))
    }
}

/// GET /api/v1/images
#[utoipa::path(
    get,
    path = "/api/v1/images",
    responses((status = 200, description = "`{items: [{id, name, mime, size, width, height}]}`")),
    tag = "Screens",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_images(State(state): State<AppState>) -> Result<impl IntoResponse, AppError> {
    let items = state
        .storage
        .with_conn(|c| crate::screen_images::list(c))
        .await?;
    Ok(Json(json!({ "items": items })))
}

/// GET /api/v1/images/{id}
#[utoipa::path(
    get,
    path = "/api/v1/images/{id}",
    params(("id" = String, Path, description = "Image id (SHA-256 of the bytes)")),
    responses((status = 200, description = "The image bytes"), (status = 404)),
    tag = "Screens",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_image(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let id = valid_id(&id)?;
    let lookup = id.clone();
    let Some((mime, bytes)) = state
        .storage
        .with_conn(move |c| crate::screen_images::get(c, &lookup))
        .await?
    else {
        return Err(AppError::not_found("No such image"));
    };
    let mut res = (StatusCode::OK, bytes).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    // The id is the content hash: the bytes never change.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("\"{id}\"")) {
        h.insert(header::ETAG, v);
    }
    Ok(res)
}

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    pub name: Option<String>,
}

/// POST /api/v1/images?name=… with the image bytes as the body (PNG, JPEG,
/// GIF, BMP or WebP, up to 8 MB). The type is read from the bytes. The same
/// bytes again return the stored image.
#[utoipa::path(
    post,
    path = "/api/v1/images",
    params(("name" = Option<String>, Query, description = "File name shown in the editor")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "The image bytes"),
    responses((status = 201, description = "`{id, name, mime, size, width, height}`"), (status = 400)),
    tag = "Screens",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn upload_image(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Result<impl IntoResponse, AppError> {
    if let Err(e) = crate::screen_images::check(&body) {
        return Err(AppError::bad_request(format!("{e:#}")));
    }
    let name = q.name.unwrap_or_default();
    let info = state
        .storage
        .with_conn(move |c| crate::screen_images::put(c, &body, &name))
        .await?;
    audit(
        &state,
        &auth,
        "upload_image",
        format!("image:{}", info.id),
        Some(format!("name={} size={}", info.name, info.size)),
    );
    Ok((StatusCode::CREATED, Json(info)))
}

/// DELETE /api/v1/images/{id}: refused (409) while a screen's draft or
/// published rows show it.
#[utoipa::path(
    delete,
    path = "/api/v1/images/{id}",
    params(("id" = String, Path, description = "Image id")),
    responses((status = 200), (status = 404), (status = 409, description = "Screens still show it: `used_by`")),
    tag = "Screens",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn delete_image(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let id = valid_id(&id)?;
    let key = id.clone();
    let (users, deleted) = state
        .storage
        .with_conn(move |c| {
            let users = crate::screen_images::users(c, &key)?;
            let deleted = users.is_empty() && crate::screen_images::delete(c, &key)?;
            Ok((users, deleted))
        })
        .await?;
    if !users.is_empty() {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({"error": "screens still show this image", "used_by": users})),
        )
            .into_response());
    }
    if !deleted {
        return Err(AppError::not_found("No such image"));
    }
    audit(&state, &auth, "delete_image", format!("image:{id}"), None);
    Ok(Json(json!({"ok": true})).into_response())
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAction {
    /// The part (`equipment_id`) whose action runs.
    pub widget: String,
    /// Index into the part's `config.actions`.
    pub action: usize,
    /// What the operator typed, for an action with a text prompt.
    pub text: Option<String>,
}

/// POST /api/v1/screens/{id}/actions/run
///
/// Runs the script that `actions[action]` of part `widget` on screen `id`
/// names, as the signed-in operator, with the input `{screen, widget, user,
/// text}`. The part is looked up in the screen operators see (the published
/// rows); scripts write through the command queue and each tag's write policy
/// like any script. Operator permission.
#[utoipa::path(
    post,
    path = "/api/v1/screens/{id}/actions/run",
    params(("id" = String, Path, description = "Screen id")),
    request_body = RunAction,
    responses(
        (status = 200, description = "`{success, output, error, duration_ms}` of the run"),
        (status = 400), (status = 404, description = "No such part or no script action at that index")
    ),
    tag = "Screens",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn run_action(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    Path(screen): Path<String>,
    Json(body): Json<RunAction>,
) -> Result<impl IntoResponse, AppError> {
    let view = state.storage.get_scada_layout_view(&screen, true).await?;
    let Some(row) = view
        .equipment
        .iter()
        .find(|e| e.equipment_id == body.widget)
    else {
        return Err(AppError::not_found("No such part on this screen"));
    };
    let config: Value = serde_json::from_str(&row.config).unwrap_or_default();
    let Some((name, max_len, prompt)) = crate::screen_parts::script_action(&config, body.action)
    else {
        return Err(AppError::not_found("That part has no script action there"));
    };
    let text = match (prompt, body.text) {
        (true, Some(t)) => {
            let max = max_len
                .unwrap_or(crate::screen_parts::MAX_TEXT_LENGTH)
                .min(crate::screen_parts::MAX_TEXT_LENGTH);
            if t.chars().count() as u64 > max {
                return Err(AppError::bad_request(format!(
                    "The text is longer than {max} characters"
                )));
            }
            Some(t)
        }
        (true, None) => return Err(AppError::bad_request("This action asks for a text")),
        (false, Some(_)) => return Err(AppError::bad_request("This action takes no text")),
        (false, None) => None,
    };
    let Some(script) = state
        .storage
        .list_scripts()
        .await?
        .into_iter()
        .find(|s| s.name == name)
    else {
        return Err(AppError::not_found(format!("No script named '{name}'")));
    };
    if !script.enabled {
        return Err(AppError::bad_request(format!(
            "Script '{name}' is disabled"
        )));
    }
    if let Some(err) = &script.syntax_error {
        return Ok(Json(json!({"success": false, "error": err})));
    }
    let host = std::sync::Arc::new(crate::tag_api::AppTagHost::new(
        state.storage.clone(),
        state.cache.clone(),
        Some(state.ws_manager.tag_receiver()),
        tokio::runtime::Handle::current(),
        script.name.clone(),
    ));
    let input =
        json!({"screen": screen, "widget": body.widget, "user": auth.username, "text": text});
    let result = crate::script_engine::run_script_with(
        script.source.clone(),
        input,
        script.cpu_limit_ms,
        script.memory_limit_bytes,
        Some(host),
    )
    .await;
    let _ = state
        .storage
        .create_script_execution(
            script.id,
            None,
            Some("screen"),
            result.duration_ms as i64,
            if result.success { "success" } else { "error" },
            result.error.as_deref(),
            result.output.as_deref(),
        )
        .await;
    audit(
        &state,
        &auth,
        "run_screen_action",
        format!("screen:{screen}"),
        Some(format!(
            "widget={} script={} success={}",
            body.widget, script.name, result.success
        )),
    );
    Ok(Json(json!({
        "success": result.success,
        "output": result.output,
        "error": result.error,
        "duration_ms": result.duration_ms,
    })))
}
