//! Industry templates over HTTP (docs/templates.md): list them, read one's
//! project file, and apply it as a merge import (admin, like
//! `POST /api/v1/project/import`).

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::project::{ImportOptions, ImportQuery, run_import, truthy_flag};
use super::{AppError, AppState, AuthUser};
use crate::project_templates::{self, ProjectTemplate};

fn summary(t: &ProjectTemplate) -> serde_json::Value {
    json!({
        "id": t.id,
        "name": t.name,
        "industry": t.industry,
        "description": t.description,
        "highlights": t.highlights,
        "start_screen": t.start_screen,
        "counts": t.counts(),
    })
}

fn find(id: &str) -> Result<&'static ProjectTemplate, AppError> {
    project_templates::get(id).ok_or_else(|| AppError::not_found(format!("No template '{id}'")))
}

/// GET /api/v1/project-templates -- the built-in industry templates
#[utoipa::path(
    get,
    path = "/api/v1/project-templates",
    responses((status = 200, description = "{templates: [{id, name, industry, description, highlights, start_screen, counts}]}", body = serde_json::Value)),
    tag = "Project",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_templates() -> Json<serde_json::Value> {
    Json(json!({
        "templates": project_templates::all().iter().map(summary).collect::<Vec<_>>(),
    }))
}

/// GET /api/v1/project-templates/{id}/project.yaml -- the template's project file
#[utoipa::path(
    get,
    path = "/api/v1/project-templates/{id}/project.yaml",
    params(("id" = String, Path, description = "Template id")),
    responses((status = 200, description = "Project YAML (voltrus-project/1)"), (status = 404)),
    tag = "Project",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn template_yaml(Path(id): Path<String>) -> Result<Response, AppError> {
    let t = find(&id)?;
    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/yaml; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}.yaml\"", t.id),
            ),
        ],
        t.yaml,
    )
        .into_response())
}

/// POST /api/v1/project-templates/{id}/apply?dry_run=true&publish=true
#[utoipa::path(
    post,
    path = "/api/v1/project-templates/{id}/apply",
    params(
        ("id" = String, Path, description = "Template id"),
        ("dry_run" = Option<String>, Query, description = "true: return the plan, write nothing"),
        ("publish" = Option<String>, Query, description = "true: publish the template's screens (the rules of a publish apply)"),
    ),
    responses(
        (status = 200, description = "{template, plan}: the plan (dry run) or result of the merge import", body = serde_json::Value),
        (status = 400, description = "The template does not fit this server (validation issues)"),
        (status = 404),
    ),
    tag = "Project",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn apply_template(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    api_key: Option<Extension<super::ApiKeyAuth>>,
    Path(id): Path<String>,
    Query(q): Query<ImportQuery>,
) -> Result<Response, AppError> {
    let t = find(&id)?;
    let opts = ImportOptions {
        origin: super::signature::origin_of(&auth, api_key.is_some()),
        publish: truthy_flag(&q.publish),
        signature: None,
    };
    let dry_run = truthy_flag(&q.dry_run);
    Ok(
        match run_import(
            &state,
            &auth,
            t.yaml,
            crate::project_yaml::Mode::Merge,
            dry_run,
            opts,
        )
        .await
        {
            Ok(plan) => {
                if !dry_run {
                    if let Err(e) = project_templates::seed_internal_values(
                        &state.storage,
                        &state.cache,
                        t.yaml,
                    )
                    .await
                    {
                        tracing::warn!(
                            "Template {}: setting internal tag start values failed: {e:#}",
                            t.id
                        );
                    }
                    state.audit_logger.log(crate::security::AuditEvent {
                        action: "project_template_apply".to_string(),
                        username: auth.username.clone(),
                        resource: format!("project_template:{}", t.id),
                        details: Some(format!(
                            "create={} update={}",
                            plan.totals.create, plan.totals.update
                        )),
                    });
                }
                Json(json!({"template": summary(t), "plan": plan})).into_response()
            }
            Err(e) => e.into_response(),
        },
    )
}
