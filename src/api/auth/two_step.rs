//! Two-step sign-in with an authenticator app (docs/two-step.md): a user turns
//! it on and off for their own account; an admin can take it off someone who
//! lost their phone and recovery codes.

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::cookie::CookieJar;
use serde_json::json;

use super::super::auth_middleware::ApiKeyAuth;
use super::*;
use crate::api::signature::{SessionPassword, check_session_password};
use crate::models::User;
use crate::security::totp;
use crate::storage::{CodeCheck, TwoStepStatus};

#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct TwoStepPassword {
    pub password: String,
}

#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct TwoStepCode {
    pub code: String,
}

#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct TwoStepOff {
    pub password: String,
    /// A code of the app or a recovery code.
    pub code: String,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct TwoStepStart {
    /// For typing into the app when the QR code cannot be scanned.
    pub secret: String,
    /// The `otpauth://` address the QR code holds.
    pub url: String,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct TwoStepOn {
    pub recovery_codes: Vec<String>,
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error": message}))).into_response()
}

pub(super) const LOCKED: &str = "Too many wrong codes. Try again in 15 minutes.";
const WRONG: &str = "That code is not right. Check the clock of your phone and try the next one.";

/// The signed-in person's own account. API keys and shared demo accounts have
/// no phone; an account that signs in elsewhere (SSO) has no row here.
async fn own_account(
    state: &AppState,
    auth: &super::super::AuthUser,
    key: Option<&Extension<ApiKeyAuth>>,
) -> Result<Result<User, Response>, AppError> {
    if key.is_some() || state.public_demo.is_shared(&auth.username, &auth.role) {
        return Ok(Err(refuse(
            StatusCode::FORBIDDEN,
            "Two-step sign-in belongs to a person's own account",
        )));
    }
    Ok(state
        .storage
        .get_user_by_username(&auth.username)
        .await?
        .ok_or_else(|| {
            refuse(
                StatusCode::NOT_FOUND,
                "This account signs in with another service: turn two-step sign-in on there",
            )
        }))
}

async fn password_ok(
    state: &AppState,
    user: &User,
    password: &str,
) -> Result<Result<(), Response>, AppError> {
    Ok(
        match check_session_password(state, &user.username, password, &user.password_hash).await? {
            SessionPassword::Right => Ok(()),
            SessionPassword::Wrong { locked: false, .. } => {
                Err(refuse(StatusCode::FORBIDDEN, "Password is incorrect"))
            }
            SessionPassword::Wrong { locked: true, .. } | SessionPassword::Locked => Err(refuse(
                StatusCode::FORBIDDEN,
                "Too many wrong passwords. Try again later.",
            )),
        },
    )
}

fn audit(state: &AppState, by: &str, of: &str, action: &str) {
    state.audit_logger.log(crate::security::AuditEvent {
        action: action.to_string(),
        username: by.to_string(),
        resource: format!("user:{of}"),
        details: None,
    });
}

#[utoipa::path(get, path = "/api/v1/auth/two-step", tag = "Auth",
    responses((status = 200, body = TwoStepStatus)), security(("cookie_auth" = [])))]
pub async fn two_step_status(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
) -> Result<Json<TwoStepStatus>, AppError> {
    Ok(Json(state.storage.two_step_status(&auth.username).await?))
}

#[utoipa::path(post, path = "/api/v1/auth/two-step/start", tag = "Auth",
    request_body = TwoStepPassword,
    responses((status = 200, body = TwoStepStart), (status = 403), (status = 409)),
    security(("cookie_auth" = [])))]
pub async fn two_step_start(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    key: Option<Extension<ApiKeyAuth>>,
    Json(body): Json<TwoStepPassword>,
) -> Result<Response, AppError> {
    let user = match own_account(&state, &auth, key.as_ref()).await? {
        Ok(user) => user,
        Err(refused) => return Ok(refused),
    };
    if let Err(refused) = password_ok(&state, &user, &body.password).await? {
        return Ok(refused);
    }
    let secret = totp::new_secret()?;
    if !state
        .storage
        .begin_two_step(&user.username, &state.auth_secret, &secret)
        .await?
    {
        return Ok(refuse(
            StatusCode::CONFLICT,
            "Two-step sign-in is already on. Turn it off first.",
        ));
    }
    let url = totp::enrolment_url("Voltrus SCADA", &user.username, &secret);
    Ok(Json(TwoStepStart { secret, url }).into_response())
}

#[utoipa::path(post, path = "/api/v1/auth/two-step/confirm", tag = "Auth",
    request_body = TwoStepCode,
    responses((status = 200, body = TwoStepOn), (status = 400), (status = 409)),
    security(("cookie_auth" = [])))]
pub async fn two_step_confirm(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    key: Option<Extension<ApiKeyAuth>>,
    jar: CookieJar,
    Json(body): Json<TwoStepCode>,
) -> Result<Response, AppError> {
    let user = match own_account(&state, &auth, key.as_ref()).await? {
        Ok(user) => user,
        Err(refused) => return Ok(refused),
    };
    let recovery_codes = totp::new_recovery_codes()?;
    let outcome = state
        .storage
        .confirm_two_step(
            &user.username,
            &state.auth_secret,
            &body.code,
            &recovery_codes,
            crate::timeutil::now_secs(),
        )
        .await?;
    match outcome {
        Some(CodeCheck::Right) => {}
        Some(CodeCheck::Locked) => return Ok(refuse(StatusCode::TOO_MANY_REQUESTS, LOCKED)),
        Some(_) => return Ok(refuse(StatusCode::BAD_REQUEST, WRONG)),
        None => {
            return Ok(refuse(
                StatusCode::CONFLICT,
                "Start again: there is no two-step sign-in waiting for a code",
            ));
        }
    }
    // Sessions opened with the password alone end; this one stays.
    let own = jar
        .get("voltrus_refresh")
        .map(|c| hash_refresh_token(c.value()));
    state
        .storage
        .revoke_other_user_refresh_tokens(&user.username, own.as_deref())
        .await?;
    audit(&state, &user.username, &user.username, "two_step_on");
    Ok(Json(TwoStepOn { recovery_codes }).into_response())
}

#[utoipa::path(post, path = "/api/v1/auth/two-step/off", tag = "Auth",
    request_body = TwoStepOff,
    responses((status = 200, body = OkResponse), (status = 400), (status = 403)),
    security(("cookie_auth" = [])))]
pub async fn two_step_off(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    key: Option<Extension<ApiKeyAuth>>,
    Json(body): Json<TwoStepOff>,
) -> Result<Response, AppError> {
    let user = match own_account(&state, &auth, key.as_ref()).await? {
        Ok(user) => user,
        Err(refused) => return Ok(refused),
    };
    if let Err(refused) = password_ok(&state, &user, &body.password).await? {
        return Ok(refused);
    }
    let outcome = state
        .storage
        .check_two_step(
            &user.username,
            &state.auth_secret,
            &body.code,
            crate::timeutil::now_secs(),
        )
        .await?;
    match outcome {
        Some(CodeCheck::Locked) => return Ok(refuse(StatusCode::TOO_MANY_REQUESTS, LOCKED)),
        Some(CodeCheck::Wrong) => return Ok(refuse(StatusCode::BAD_REQUEST, WRONG)),
        Some(CodeCheck::Right | CodeCheck::Recovery { .. }) | None => {}
    }
    state.storage.remove_two_step(&user.username).await?;
    audit(&state, &user.username, &user.username, "two_step_off");
    Ok(Json(OkResponse { ok: true }).into_response())
}

/// Admin: take two-step sign-in off an account whose owner lost the phone and
/// the recovery codes. Their password still guards it, and their sessions end.
#[utoipa::path(delete, path = "/api/v1/users/{id}/two-step", tag = "Auth",
    params(("id" = i64, Path,)),
    responses((status = 200, body = OkResponse), (status = 404)),
    security(("api_key" = []), ("cookie_auth" = [])))]
pub async fn two_step_reset(
    State(state): State<AppState>,
    Extension(auth): Extension<super::super::AuthUser>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let user = state
        .storage
        .get_user_by_id(id)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    if !state.storage.remove_two_step(&user.username).await? {
        return Ok(refuse(
            StatusCode::NOT_FOUND,
            "This user has no two-step sign-in",
        ));
    }
    state
        .storage
        .revoke_all_user_refresh_tokens(&user.username)
        .await?;
    audit(&state, &auth.username, &user.username, "two_step_reset");
    Ok(Json(OkResponse { ok: true }).into_response())
}
