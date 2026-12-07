//! Sequence-of-events read API (`docs/specs/iec104-driver.md` 3.4).

use axum::Json;
use axum::extract::{Query, State};
use axum::response::IntoResponse;

use super::{AppError, AppState};
use crate::events::{EventQuery, StoredEvent};

/// GET /api/v1/events: stored events, newest first by the device's time stamp (receive time for
/// data without one).
#[utoipa::path(
    get,
    path = "/api/v1/events",
    params(EventQuery),
    responses(
        (status = 200, body = Vec<StoredEvent>),
    ),
    tag = "Events",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn list_events(
    State(state): State<AppState>,
    Query(query): Query<EventQuery>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.storage.query_events(&query).await?))
}
