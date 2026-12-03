//! SCADA-17 S1, S2: refusals and missing records answered 500.

use super::*;
use http::StatusCode;
use serde_json::json;

async fn demo_app() -> (Router, String) {
    let state = seeded_admin_app_state().await;
    let hash = crate::api::auth::hash_password("pw");
    state
        .storage
        .create_user("ops", &hash, "", "demo")
        .await
        .unwrap();
    let app = create_router(state);
    let cookie = format!("voltrus_token={}", login_cookie(&app, "ops", "pw").await);
    (app, cookie)
}

/// S1: the OPC UA, S7, EtherNet/IP, DNP3, BACnet and Voltrus-PLC handlers
/// check for the admin role themselves; a demo user passes the router and the
/// refusal was a 500 `anyhow` error instead of a 403.
#[tokio::test]
async fn test_protocol_handlers_answer_403_to_a_non_admin() {
    let (app, demo) = demo_app().await;

    for path in [
        "/api/v1/opcua/devices",
        "/api/v1/s7/devices",
        "/api/v1/enip/devices",
        "/api/v1/dnp3/devices",
        "/api/v1/bacnet/devices",
        "/api/v1/voltrus-plc/devices",
    ] {
        let (status, body) = send_request(&app, "GET", path, None, Some(&demo), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "GET {path}: {body}");
        assert_eq!(body["error"], "Admin access required", "GET {path}");
    }

    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/bacnet/discover",
        None,
        Some(&demo),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "POST bacnet/discover: {body}"
    );
}

/// S2: a command id that does not exist answered 500 "Command not found".
/// Cancelling a command that was already sent keeps its 400.
#[tokio::test]
async fn test_unknown_command_answers_404() {
    let app = test_app_with_seeded_admin().await;
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);

    let (status, body) = send_request(
        &app,
        "GET",
        "/api/v1/commands/no-such-command",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "Command not found");

    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/commands/no-such-command/cancel",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "Command not found");
}

/// IEC 62443 CR 3.7: a 500 answered the whole error chain (SQL, file paths).
/// It now answers a generic message and an ID that is also in the log.
#[tokio::test]
async fn test_internal_error_hides_the_chain() {
    let state = seeded_admin_app_state().await;
    state
        .storage
        .with_conn(|c| Ok(c.execute_batch("ALTER TABLE devices RENAME TO devices_gone")?))
        .await
        .unwrap();
    let app = create_router(state);
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);

    let (status, body) =
        send_request(&app, "GET", "/api/v1/screens", None, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error"], "Internal server error");
    let id = body["error_id"].as_str().unwrap();
    assert_eq!(id.len(), 12);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!body.to_string().contains("devices"), "{body}");

    // Two failures get two IDs.
    let (_, again) = send_request(&app, "GET", "/api/v1/screens", None, Some(&cookie), None).await;
    assert_ne!(again["error_id"], body["error_id"]);
}

/// Refusals written for the user keep their message and status.
#[tokio::test]
async fn test_refusals_keep_their_message() {
    use axum::response::IntoResponse;
    let resp = crate::api::AppError(anyhow::anyhow!(
        "no such table: secrets at /var/lib/voltrus.db"
    ))
    .into_response();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["error"], "Internal server error");
    assert!(!json.to_string().contains("voltrus.db"));

    for (err, status, message) in [
        (
            crate::api::AppError::bad_request("Device name is required"),
            StatusCode::BAD_REQUEST,
            "Device name is required",
        ),
        (
            crate::api::AppError::not_found("Device not found"),
            StatusCode::NOT_FOUND,
            "Device not found",
        ),
        (
            crate::api::AppError::forbidden("needs a licence"),
            StatusCode::FORBIDDEN,
            "needs a licence",
        ),
        (
            crate::api::AppError::bad_gateway("BACnet browse failed: timeout"),
            StatusCode::BAD_GATEWAY,
            "BACnet browse failed: timeout",
        ),
    ] {
        let resp = err.into_response();
        assert_eq!(resp.status(), status);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"], message);
        assert!(json.get("error_id").is_none());
    }
}

/// Validation messages that used to be 500s are now 400/404 and keep their text.
#[tokio::test]
async fn test_validation_messages_are_client_errors() {
    let app = test_app_with_seeded_admin().await;
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);

    let (status, body) = send_request(
        &app,
        "POST",
        "/api/v1/assets",
        None,
        Some(&cookie),
        Some(json!({"name": " ", "type": "plc"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "Asset name is required");

    let (status, body) = send_request(
        &app,
        "GET",
        "/api/v1/assets/999999",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "Asset not found");
}

/// MCP tool errors follow the same rule as REST answers.
#[cfg(feature = "mcp")]
#[test]
fn test_mcp_tool_error_hides_internal_text() {
    use crate::mcp::tools::ToolError;
    let internal = ToolError::from(anyhow::anyhow!("disk I/O error at /data/voltrus.db"));
    assert!(
        internal.0.starts_with("Internal server error (error ID "),
        "{}",
        internal.0
    );
    assert!(!internal.0.contains("voltrus.db"));
    let refusal = ToolError::from(crate::api::AppError::bad_request("Tag name is required"));
    assert_eq!(refusal.0, "Tag name is required");
}
