//! `mcp.public`: anonymous, read-only tool calls for a public demo.
//!
//! A request with no credentials is served as the viewer [`super::PUBLIC_USERNAME`]
//! (see `auth_or_public_middleware`). On top of what a viewer may do, a public
//! call is limited to the tools of `mcp.public.tools` that only read, counted
//! per client address, run in a fixed number of slots, has its history window,
//! tag count and list length capped, and its answer is cut off at
//! `mcp.public.max_response_bytes`. Fields that tell how the server reaches the
//! plant or who did what (addresses, ports, host names, URLs, usernames) are
//! removed from every answer, whatever the tool.

use serde_json::{Value, json};

use super::PublicCaller;
use super::protocol::{
    FORBIDDEN, INVALID_PARAMS, error_response, execute, public_allows, result_response, tool_error,
};
use super::tools;
use crate::api::{AppState, AuthUser};
use crate::models::McpPublicConfig;

/// Keys removed from public answers, at any depth.
const PRIVATE_KEYS: &[&str] = &[
    "ip",
    "port",
    "host",
    "hostname",
    "endpoint",
    "endpoint_url",
    "url",
    "broker",
    "acknowledged_by",
    "shelved_by",
    "created_by",
    "updated_by",
];

pub(super) async fn tools_call(
    state: &AppState,
    user: &AuthUser,
    caller: &PublicCaller,
    id: Value,
    params: Value,
) -> Value {
    let config = &state.mcp_guard.config().public;
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(id, INVALID_PARAMS, "params.name (tool name) is required");
    };
    let mut arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(args @ Value::Object(_)) => args.clone(),
        Some(_) => return error_response(id, INVALID_PARAMS, "params.arguments must be an object"),
    };
    let Some(tool) = tools::find(name).filter(|t| public_allows(state, t)) else {
        return error_response(
            id,
            FORBIDDEN,
            format!(
                "tool '{name}' is not available on this public read-only endpoint. It offers \
                 only reading tools ({}); nothing can be written, acknowledged or changed.",
                config.tools.join(", ")
            ),
        );
    };
    if let Err(wait) = state.mcp_guard.check_public_rate(&caller.client_ip) {
        return tool_error(
            id,
            format!(
                "rate limit reached on the public endpoint ({} tool calls per minute per client \
                 address); retry in {wait} s.",
                config.calls_per_minute
            ),
        );
    }
    if let Err(message) = clamp_arguments(tool.name, &mut arguments, config) {
        return tool_error(id, message);
    }
    let Some(_slot) = state.mcp_guard.public_slot().await else {
        return tool_error(
            id,
            "the public endpoint is busy with other callers; retry in a few seconds.",
        );
    };
    let reply = execute(state, user, id.clone(), tool, arguments).await;
    finish(id, reply, config.max_response_bytes)
}

/// Bound what one call may ask for. `Err` is a message for the model.
fn clamp_arguments(tool: &str, args: &mut Value, config: &McpPublicConfig) -> Result<(), String> {
    let max_hours = i64::from(config.max_history_hours);
    let Some(obj) = args.as_object_mut() else {
        return Ok(());
    };
    match tool {
        "read_history" => {
            let keys = obj
                .get("keys")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if keys > config.max_history_keys {
                return Err(format!(
                    "the public endpoint reads at most {} tags per read_history call; you asked \
                     for {keys}. Split the call.",
                    config.max_history_keys
                ));
            }
            let span_hours = match (
                obj.get("from").and_then(Value::as_i64),
                obj.get("to").and_then(Value::as_i64),
            ) {
                (Some(from), Some(to)) => {
                    let span = to.saturating_sub(from);
                    // Whole hours, rounded up: 25 h is over a 24 h limit.
                    span.saturating_add(3599) / 3600
                }
                _ => match obj.get("range").and_then(Value::as_str).unwrap_or("1h") {
                    "30m" | "1h" => 1,
                    "6h" => 6,
                    "24h" => 24,
                    "7d" => 24 * 7,
                    "30d" => 24 * 30,
                    _ => 0,
                },
            };
            if span_hours > max_hours {
                return Err(format!(
                    "the public endpoint reads at most {max_hours} h of history per call; ask \
                     for a shorter range or a from/to window within {max_hours} h."
                ));
            }
        }
        "explain_stop" => {
            let hours = obj.get("hours").and_then(Value::as_i64).unwrap_or(6);
            if hours > max_hours {
                obj.insert("hours".into(), json!(max_hours));
            }
        }
        "list_tags" | "list_alarms" => {
            let max = i64::from(config.max_list_rows);
            let default = if tool == "list_tags" { 200 } else { 50 };
            let limit = obj.get("limit").and_then(Value::as_i64).unwrap_or(default);
            obj.insert("limit".into(), json!(limit.clamp(1, max)));
        }
        _ => {}
    }
    Ok(())
}

/// Remove [`PRIVATE_KEYS`] at any depth.
fn strip_private(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|k, _| !PRIVATE_KEYS.contains(&k.as_str()));
            map.values_mut().for_each(strip_private);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_private),
        _ => {}
    }
}

/// Strip private fields from a tool result and refuse one over the size limit.
fn finish(id: Value, mut reply: Value, max_bytes: usize) -> Value {
    let Some(result) = reply.get_mut("result") else {
        return reply;
    };
    if result.get("isError") == Some(&Value::Bool(true)) {
        return reply;
    }
    let Some(mut content) = result.get("structuredContent").cloned() else {
        return reply;
    };
    strip_private(&mut content);
    let text = serde_json::to_string(&content).unwrap_or_else(|_| "null".to_string());
    if text.len() > max_bytes {
        return tool_error(
            id,
            format!(
                "the answer is {} KB, over the public endpoint's {} KB limit. Narrow it: fewer \
                 tags (keys), one screen, a lower limit or a shorter window.",
                text.len() / 1024,
                max_bytes / 1024
            ),
        );
    }
    result_response(
        id,
        json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": content,
            "isError": false,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> McpPublicConfig {
        McpPublicConfig {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn history_windows_and_tag_counts_are_bounded() {
        let c = config();
        let mut ok = json!({"keys": ["a"], "range": "24h"});
        assert!(clamp_arguments("read_history", &mut ok, &c).is_ok());
        let mut week = json!({"keys": ["a"], "range": "7d"});
        assert!(clamp_arguments("read_history", &mut week, &c).is_err());
        let mut window = json!({"keys": ["a"], "from": 1_000, "to": 1_000 + 25 * 3600});
        assert!(clamp_arguments("read_history", &mut window, &c).is_err());
        let mut many = json!({"keys": ["a","b","c","d","e","f","g","h","i"]});
        assert!(clamp_arguments("read_history", &mut many, &c).is_err());
    }

    #[test]
    fn list_limits_are_capped() {
        let c = config();
        let mut big = json!({"limit": 2000});
        clamp_arguments("list_tags", &mut big, &c).unwrap();
        assert_eq!(big["limit"], 100);
        let mut none = json!({});
        clamp_arguments("list_alarms", &mut none, &c).unwrap();
        assert_eq!(none["limit"], 50);
        let mut hours = json!({"hours": 200});
        clamp_arguments("explain_stop", &mut hours, &c).unwrap();
        assert_eq!(hours["hours"], 24);
    }

    #[test]
    fn private_fields_go_and_big_answers_are_refused() {
        let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {
            "content": [], "isError": false,
            "structuredContent": {"devices": [{"id": "d", "ip": "10.0.0.5", "port": 502,
                "nested": {"hostname": "plc-7"}}],
                "alarms": [{"acknowledged_by": "jane"}]}
        }});
        let out = finish(json!(1), reply.clone(), 4096);
        let text = out.to_string();
        assert!(!text.contains("10.0.0.5") && !text.contains("plc-7") && !text.contains("jane"));
        assert_eq!(out["result"]["structuredContent"]["devices"][0]["id"], "d");
        let small = finish(json!(1), reply, 10);
        assert_eq!(small["result"]["isError"], true);
    }
}
