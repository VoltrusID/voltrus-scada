//! `mcp.public`: anonymous, read-only tool calls for a public demo.
//!
//! A request with no credentials is served as the viewer [`super::PUBLIC_USERNAME`]
//! (see `auth_or_public_middleware`). On top of what a viewer may do, a public
//! call is limited to the tools of `mcp.public.tools` that only read, counted
//! per client address, run in a fixed number of slots, has its history window,
//! tag count and list length capped, and its answer fits
//! `mcp.public.max_response_bytes`: `read_history` thins its series to fit, and
//! a list answer too long is cut, with a `truncated` note saying more are
//! available. Fields that tell how the server reaches the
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

/// Key of the note on a list answer cut to fit the size limit.
const CUT_KEY: &str = "cut_to_fit";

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
    let reply = execute(
        state,
        user,
        id.clone(),
        tool,
        arguments,
        Some(config.max_response_bytes),
    )
    .await;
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

/// Strip private fields from a tool result and fit it to the size limit: a
/// list answer too long is cut (see [`truncate_to_fit`]); one that cannot be
/// cut is refused.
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
    let mut text = serde_json::to_string(&content).unwrap_or_else(|_| "null".to_string());
    if text.len() > max_bytes {
        match truncate_to_fit(&mut content, max_bytes) {
            Some(cut) => text = cut,
            None => {
                return tool_error(
                    id,
                    format!(
                        "the answer is {} KB, over the public endpoint's {} KB limit. Narrow \
                         it: fewer tags (keys), one screen, a lower limit or a shorter window.",
                        text.len() / 1024,
                        max_bytes / 1024
                    ),
                );
            }
        }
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

/// Cut the longest top-level list of `content` (tags, alarms, values, ...) to
/// as many leading entries as fit `max_bytes`, and say so in [`CUT_KEY`]
/// (which list, how many shown of how many, how to see the rest). The JSON
/// text when it fits; `None` when the answer has no list to cut, or even one
/// entry is too large. History series are sized by `read_history` itself.
fn truncate_to_fit(content: &mut Value, max_bytes: usize) -> Option<String> {
    let obj = content.as_object_mut()?;
    let (field, total) = obj
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_array()?.len())))
        .filter(|(_, len)| *len > 1)
        .max_by_key(|(k, _)| obj[k].to_string().len())?;
    let full = obj.get(&field)?.as_array()?.clone();
    let render = |obj: &mut serde_json::Map<String, Value>, shown: usize| {
        obj.insert(field.clone(), Value::Array(full[..shown].to_vec()));
        obj.insert(
            CUT_KEY.into(),
            json!({
                "field": field,
                "shown": shown,
                "total": total,
                "note": format!(
                    "Only the first {shown} of {total} {field} fit the public endpoint's {} KB \
                     answer limit; more are available. Narrow the request (fewer keys, one \
                     screen, a lower limit or a shorter window) to see the rest.",
                    max_bytes / 1024
                ),
            }),
        );
        serde_json::to_string(&*obj).unwrap_or_default()
    };
    // The most leading entries that fit: fewer entries are never longer.
    let (mut lo, mut hi) = (0usize, total - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if render(obj, mid).len() <= max_bytes {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        obj.insert(field, Value::Array(full));
        obj.remove(CUT_KEY);
        return None;
    }
    // A count next to the list would now disagree with it: say what is shown.
    if obj.get("count").and_then(Value::as_u64) == Some(total as u64) {
        obj.insert("count".into(), json!(lo));
    }
    // `list_tags` says itself whether it left tags out.
    if obj.get("truncated").is_some_and(Value::is_boolean) {
        obj.insert("truncated".into(), json!(true));
    }
    let text = render(obj, lo);
    (text.len() <= max_bytes).then_some(text)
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

    #[test]
    fn long_lists_are_cut_to_fit_with_a_note() {
        let rows: Vec<Value> = (0..200)
            .map(|i| json!({"id": i, "message": format!("alarm number {i} with some words")}))
            .collect();
        let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {
            "content": [], "isError": false,
            "structuredContent": {"alarms": rows, "count": 200, "tiny": [1, 2]}
        }});
        let out = finish(json!(1), reply, 4096);
        assert_eq!(out["result"]["isError"], false, "{out}");
        let text = out["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.len() <= 4096, "{}", text.len());
        let content = &out["result"]["structuredContent"];
        let shown = content["cut_to_fit"]["shown"].as_u64().unwrap();
        assert!(shown > 10 && shown < 200, "{shown}");
        assert_eq!(content["cut_to_fit"]["field"], "alarms");
        assert_eq!(content["cut_to_fit"]["total"], 200);
        assert_eq!(content["count"].as_u64(), Some(shown));
        assert_eq!(content["alarms"][0]["id"], 0);
        // Not one more would have fit.
        let mut more = content.clone();
        more["alarms"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": shown, "message": format!("alarm number {shown} with some words")}));
        assert!(serde_json::to_string(&more).unwrap().len() > 4096);
    }
}
