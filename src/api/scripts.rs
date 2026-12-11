use crate::api::*;
use crate::models::*;
use crate::script_engine;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct ListExecutionsQuery {
    pub limit: Option<i64>,
}

pub async fn list_scripts(state: State<AppState>) -> Result<Json<Vec<Script>>, StatusCode> {
    state
        .storage
        .list_scripts()
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub async fn create_script(
    state: State<AppState>,
    Json(req): Json<CreateScriptRequest>,
) -> Result<(StatusCode, Json<Script>), StatusCode> {
    let (cpu_limit, mem_limit) = script_engine::clamp_limits(
        req.cpu_limit_ms.unwrap_or(1000),
        req.memory_limit_bytes.unwrap_or(1048576),
    );
    let syntax_error = script_engine::check_syntax(req.source.clone()).await;
    let id = state
        .storage
        .create_script(
            &req.name,
            &req.source,
            syntax_error.as_deref(),
            cpu_limit,
            mem_limit,
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let script = state
        .storage
        .get_script(id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    crate::script_service::scripts_changed();
    Ok((StatusCode::CREATED, Json(script)))
}

pub async fn update_script(
    state: State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateScriptRequest>,
) -> Result<Json<Script>, StatusCode> {
    // New source: re-validate and store the result, clearing the old error
    // when it now parses. No source: leave the stored error alone.
    let syntax_error = match &req.source {
        Some(source) => Some(script_engine::check_syntax(source.clone()).await),
        None => None,
    };
    // Limits are clamped to the engine's ranges (a negative one used to mean
    // "no limit" once cast to u64).
    let cpu_limit = req.cpu_limit_ms.map(|v| {
        v.clamp(
            *script_engine::CPU_LIMIT_MS.start(),
            *script_engine::CPU_LIMIT_MS.end(),
        )
    });
    let mem_limit = req.memory_limit_bytes.map(|v| {
        v.clamp(
            *script_engine::MEMORY_LIMIT_BYTES.start(),
            *script_engine::MEMORY_LIMIT_BYTES.end(),
        )
    });
    state
        .storage
        .update_script(
            id,
            req.name.as_deref(),
            req.source.as_deref(),
            syntax_error.as_ref().map(Option::as_deref),
            cpu_limit,
            mem_limit,
            req.enabled,
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    crate::script_service::scripts_changed();
    state
        .storage
        .get_script(id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

pub async fn delete_script(
    state: State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, StatusCode> {
    let deleted = state
        .storage
        .delete_script(id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if deleted {
        crate::script_service::scripts_changed();
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

pub async fn test_script(
    state: State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<TestScriptRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let script = state
        .storage
        .get_script(id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;

    if let Some(ref err) = script.syntax_error {
        return Ok(Json(serde_json::json!({
            "success": false,
            "error": err,
        })));
    }

    // The tag API as in a real run, except that writes are only checked
    // against the write policy, and subscriptions are listed, not started.
    let mut host = crate::tag_api::AppTagHost::new(
        state.storage.clone(),
        state.cache.clone(),
        Some(state.ws_manager.tag_receiver()),
        tokio::runtime::Handle::current(),
        script.name.clone(),
    );
    host.writes = crate::tag_api::host::WriteMode::DryRun;
    host.subscriptions = Some(std::sync::Mutex::new(Vec::new()));
    let host = std::sync::Arc::new(host);
    let result = script_engine::run_script_with(
        script.source.clone(),
        req.input,
        script.cpu_limit_ms,
        script.memory_limit_bytes,
        Some(host.clone()),
    )
    .await;
    let subscriptions: Vec<serde_json::Value> = host
        .subscriptions
        .as_ref()
        .map(|m| m.lock().unwrap().clone())
        .unwrap_or_default()
        .into_iter()
        .map(|s| serde_json::json!({"id": s.id, "keys": s.keys, "query": s.query.map(|q| format!("{q:?}"))}))
        .collect();

    let _ = state
        .storage
        .create_script_execution(
            id,
            None,
            Some("test"),
            result.duration_ms as i64,
            if result.success { "success" } else { "error" },
            result.error.as_deref(),
            result.output.as_deref(),
        )
        .await;

    Ok(Json(serde_json::json!({
        "success": result.success,
        "output": result.output,
        "error": result.error,
        "subscriptions": subscriptions,
        "duration_ms": result.duration_ms,
    })))
}

pub async fn list_executions(
    state: State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<ListExecutionsQuery>,
) -> Result<Json<Vec<ScriptExecution>>, StatusCode> {
    let limit = query.limit.unwrap_or(50);
    state
        .storage
        .list_script_executions(id, limit)
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// GET /api/v1/scripts/services: scripts running as services, their
/// subscriptions, counters and callback latency (docs/scripting.md).
pub async fn list_services() -> Json<Vec<crate::script_service::ServiceStatus>> {
    Json(crate::script_service::status())
}
