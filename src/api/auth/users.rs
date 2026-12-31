use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::json;

use super::*;

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct UserCreatedResponse {
    pub ok: bool,
    pub id: i64,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct OkResponse {
    pub ok: bool,
}

/// A user as the list shows it.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ListedUser {
    #[serde(flatten)]
    pub user: crate::models::User,
    /// Signs in with an authenticator app too.
    pub two_step: bool,
}

fn is_known_role(role: &str) -> bool {
    matches!(role, "admin" | "user" | "demo" | "operator" | "viewer")
}

fn last_admin_refused(action: &str) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": format!("cannot {action} the last enabled admin")})),
    )
        .into_response()
}

fn reserved_account() -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": "reserved account"})),
    )
        .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/users",
    responses(
        (status = 200, body = Vec<ListedUser>),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_users(State(state): State<AppState>) -> Result<impl IntoResponse, AppError> {
    let two_step = state.storage.two_step_users().await?;
    let users: Vec<ListedUser> = state
        .storage
        .list_users()
        .await?
        .into_iter()
        .map(|user| ListedUser {
            two_step: two_step.contains(&user.username),
            user,
        })
        .collect();
    Ok(Json(users))
}

#[utoipa::path(
    post,
    path = "/api/v1/users",
    request_body = crate::models::CreateUserRequest,
    responses(
        (status = 200, body = UserCreatedResponse),
        (status = 400),
        (status = 409),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn create_user_handler(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    Json(body): Json<CreateUserRequest>,
) -> Result<impl IntoResponse, AppError> {
    if body.username.is_empty() || body.password.is_empty() {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "username and password are required"})),
        )
            .into_response());
    }
    if body.username == crate::storage::DELETED_USER {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "username is reserved"})),
        )
            .into_response());
    }
    if body.role != "admin"
        && body.role != "user"
        && body.role != "demo"
        && body.role != "operator"
        && body.role != "viewer"
    {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "unknown role"})),
        )
            .into_response());
    }
    if state
        .storage
        .get_user_by_username(&body.username)
        .await?
        .is_some()
    {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({"error": "username already exists"})),
        )
            .into_response());
    }
    if let Err(message) = check_password_policy(
        &state,
        &body.username,
        &body.role,
        &body.password,
        crate::edition::PasswordChangeKind::AdminCreate,
    )
    .await
    {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response());
    }
    let password_hash = hash_password(&body.password);
    let id = state
        .storage
        .create_user(&body.username, &password_hash, "", &body.role)
        .await?;
    // The admin chose the password, so the user picks their own at first
    // sign-in. Shared demo accounts are exempt: their password cannot change.
    if !state.public_demo.is_shared(&body.username, &body.role) {
        state
            .storage
            .set_must_change_password(&body.username, true)
            .await?;
    }
    state
        .ext
        .password_changed(
            &body.username,
            &password_hash,
            crate::edition::PasswordChangeKind::AdminCreate,
        )
        .await;

    state.audit_logger.log(crate::security::AuditEvent {
        action: "create_user".to_string(),
        username: auth.username.clone(),
        resource: format!("user:{}", body.username),
        details: Some(format!("role={}", body.role)),
    });

    Ok(Json(json!({"ok": true, "id": id})).into_response())
}

#[utoipa::path(
    put,
    path = "/api/v1/users/{id}",
    params(
        ("id" = i64, Path, description = "User ID")
    ),
    request_body = crate::models::UpdateUserRequest,
    responses(
        (status = 200, body = OkResponse),
        (status = 400),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn update_user_handler(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    Path(id): Path<i64>,
    Json(body): Json<UpdateUserRequest>,
) -> Result<impl IntoResponse, AppError> {
    let user = state
        .storage
        .get_user_by_id(id)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    if user.username == crate::storage::DELETED_USER {
        return Ok(reserved_account());
    }
    if let Some(role) = &body.role
        && !is_known_role(role)
    {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "unknown role"})),
        )
            .into_response());
    }
    if body.password.as_deref() == Some("") {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "password cannot be empty"})),
        )
            .into_response());
    }
    if let Some(password) = body.password.as_deref() {
        let role = body.role.as_deref().unwrap_or(&user.role);
        if let Err(message) = check_password_policy(
            &state,
            &user.username,
            role,
            password,
            crate::edition::PasswordChangeKind::AdminReset,
        )
        .await
        {
            return Ok((StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response());
        }
    }
    // An enabled admin who is demoted or disabled stops being able to
    // administer: refuse when no other enabled admin is left, and refuse to
    // lock yourself out.
    let demotes = user.role == "admin" && body.role.as_deref().is_some_and(|r| r != "admin");
    let disables = body.disabled == Some(true) && !user.disabled;
    if disables && user.username == auth.username {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "cannot disable yourself"})),
        )
            .into_response());
    }
    if (demotes || (disables && user.role == "admin"))
        && !user.disabled
        && state.storage.count_other_active_admins(id).await? == 0
    {
        return Ok(last_admin_refused("demote or disable"));
    }

    let mut details = Vec::new();
    let new_role = body.role.clone();
    if let Some(role) = body.role {
        state.storage.update_user_role(id, &role).await?;
        details.push(format!("role={}", role));
    }
    if let Some(password) = body.password {
        let hash = hash_password(&password);
        state.storage.update_user_password(id, &hash).await?;
        // Reset by an admin: the user picks their own at next sign-in.
        let role = new_role.as_deref().unwrap_or(&user.role);
        if user.username != auth.username && !state.public_demo.is_shared(&user.username, role) {
            state
                .storage
                .set_must_change_password(&user.username, true)
                .await?;
        }
        if user.username == "admin" {
            crate::storage::remove_initial_admin_password(state.storage.db_path());
        }
        state
            .ext
            .password_changed(
                &user.username,
                &hash,
                crate::edition::PasswordChangeKind::AdminReset,
            )
            .await;
        details.push("password_changed".to_string());
    }
    if let Some(disabled) = body.disabled
        && disabled != user.disabled
    {
        state.storage.set_user_disabled(id, disabled).await?;
        details.push(format!("disabled={}", disabled));
    }
    if !details.is_empty() {
        // End the user's sessions: the middleware already reads the role and
        // the disabled flag from the database, and revoking refresh tokens
        // stops a changed password from being bypassed with an old session.
        state
            .storage
            .revoke_all_user_refresh_tokens(&user.username)
            .await?;
    }

    state.audit_logger.log(crate::security::AuditEvent {
        action: "update_user".to_string(),
        username: auth.username.clone(),
        resource: format!("user:{}", user.username),
        details: Some(details.join(",")),
    });

    Ok(Json(json!({"ok": true})).into_response())
}

#[utoipa::path(
    delete,
    path = "/api/v1/users/{id}",
    params(
        ("id" = i64, Path, description = "User ID")
    ),
    responses(
        (status = 200, body = OkResponse),
        (status = 400),
    ),
    tag = "Auth",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn delete_user_handler(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, AppError> {
    let user = state
        .storage
        .get_user_by_id(id)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    if user.username == crate::storage::DELETED_USER {
        return Ok(reserved_account());
    }
    if user.username == auth.username {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "cannot delete yourself"})),
        )
            .into_response());
    }
    if user.role == "admin"
        && !user.disabled
        && state.storage.count_other_active_admins(id).await? == 0
    {
        return Ok(last_admin_refused("delete"));
    }
    if let Err(e) = state.storage.delete_user(id).await {
        // Handovers, notifications and other rows that name the user have no
        // cascade: the user stays, and the caller is told why.
        if format!("{e:#}").contains("FOREIGN KEY") {
            return Err(AppError::conflict(
                "User cannot be deleted: shift handovers, notifications or other records still name them (FOREIGN KEY)",
            ));
        }
        return Err(e.into());
    }
    state
        .storage
        .revoke_all_user_refresh_tokens(&user.username)
        .await?;

    state.audit_logger.log(crate::security::AuditEvent {
        action: "delete_user".to_string(),
        username: auth.username.clone(),
        resource: format!("user:{}", user.username),
        details: None,
    });

    Ok(Json(json!({"ok": true})).into_response())
}
