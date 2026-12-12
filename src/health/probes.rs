//! Liveness and readiness probes for orchestrators and load balancers.
//!
//! * `GET /api/v1/health/live`: the process answers. It never touches the
//!   database, so a database hiccup does not get the process restarted.
//! * `GET /api/v1/health/ready`: whether this node should receive traffic. It
//!   answers 503 while draining (a stop was requested), and when the database
//!   does not answer within [`READY_DB_TIMEOUT`]. With `?role=active` it also
//!   answers 503 on the passive node of a redundant pair, so one probe can route
//!   writes to the active node.
//!
//! Neither needs sign-in, and neither reveals tag values.

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::AppState;

/// How long the readiness probe waits for the database.
pub const READY_DB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The version every response reports (`x-voltrus-version`): the edition's
/// version, plus `+<id>` when the process runs with `VOLTRUS_BUILD_ID` set (the
/// image build sets it, so two builds of one version can be told apart).
pub fn build_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        let base = crate::edition::installed().version();
        match std::env::var("VOLTRUS_BUILD_ID") {
            Ok(id) if !id.trim().is_empty() => format!("{base}+{}", id.trim()),
            _ => base.to_string(),
        }
    })
}

/// GET /api/v1/health/live
pub async fn live() -> impl IntoResponse {
    Json(json!({ "status": "live", "version": build_version() }))
}

#[derive(Debug, Default, Deserialize)]
pub struct ReadyQuery {
    /// `active`: also require this node to be the active node of a pair.
    #[serde(default)]
    pub role: Option<String>,
}

/// The facts the readiness decision is made from (separate from I/O so it can
/// be tested).
#[derive(Debug, Clone, Copy)]
pub struct ReadyInputs {
    pub draining: bool,
    pub db_ok: bool,
    pub active: bool,
    pub require_active: bool,
}

/// Ready, or the reason it is not.
pub fn decide(inputs: ReadyInputs) -> Result<(), &'static str> {
    if inputs.draining {
        return Err("draining");
    }
    if !inputs.db_ok {
        return Err("database");
    }
    if inputs.require_active && !inputs.active {
        return Err("standby");
    }
    Ok(())
}

/// GET /api/v1/health/ready
pub async fn ready(
    State(state): State<AppState>,
    Query(query): Query<ReadyQuery>,
) -> impl IntoResponse {
    let draining = crate::lifecycle::is_draining();
    let storage = state.storage.clone();
    let db_ok = !draining
        && matches!(
            tokio::time::timeout(
                READY_DB_TIMEOUT,
                tokio::task::spawn_blocking(move || storage.conn_health()),
            )
            .await,
            Ok(Ok(true))
        );
    let active = crate::node_role::is_active();
    let inputs = ReadyInputs {
        draining,
        db_ok,
        active,
        require_active: query.role.as_deref() == Some("active"),
    };
    let history = crate::history_buffer::stats();
    let schema = crate::storage::schema_state();
    let (code, status, reason) = match decide(inputs) {
        Ok(()) => (StatusCode::OK, "ready", None),
        Err(reason) => (StatusCode::SERVICE_UNAVAILABLE, "not_ready", Some(reason)),
    };
    (
        code,
        Json(json!({
            "status": status,
            "reason": reason,
            "version": build_version(),
            "active": active,
            "draining": draining,
            "database": db_ok,
            "schema": schema,
            "history_buffer": {
                "queued_rows": history.queued_rows,
                "dropped_rows": history.dropped_rows,
                "restored_rows": history.restored_rows,
            },
            "mqtt_publisher": crate::mqtt_publisher::status(),
            "driver_processes": {
                "running": crate::driver_host::processes().iter().map(|(p, pid)| json!({"protocol": p, "pid": pid})).collect::<Vec<_>>(),
                "restarts": crate::driver_host::restarts(),
            },
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> ReadyInputs {
        ReadyInputs {
            draining: false,
            db_ok: true,
            active: true,
            require_active: false,
        }
    }

    #[test]
    fn ready_when_healthy() {
        assert_eq!(decide(inputs()), Ok(()));
    }

    #[test]
    fn draining_wins_over_everything() {
        let i = ReadyInputs {
            draining: true,
            db_ok: false,
            ..inputs()
        };
        assert_eq!(decide(i), Err("draining"));
    }

    #[test]
    fn database_down_is_not_ready() {
        let i = ReadyInputs {
            db_ok: false,
            ..inputs()
        };
        assert_eq!(decide(i), Err("database"));
    }

    #[test]
    fn standby_is_ready_for_reads_but_not_for_role_active() {
        let standby = ReadyInputs {
            active: false,
            ..inputs()
        };
        assert_eq!(decide(standby), Ok(()));
        let routed = ReadyInputs {
            require_active: true,
            ..standby
        };
        assert_eq!(decide(routed), Err("standby"));
    }

    #[test]
    fn build_version_starts_with_package_version() {
        assert!(build_version().starts_with(env!("CARGO_PKG_VERSION")));
    }
}
