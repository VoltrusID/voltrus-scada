//! MCP endpoint (`POST /mcp`), driven in-process through the router.

use super::*;
use axum::body::Body;
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

const WRITE_TOOLS: &[&str] = &[
    "create_modbus_device",
    "delete_device",
    "create_tag",
    "update_tag",
    "delete_tag",
    "acknowledge_alarm",
    "create_screen",
    "add_tag_to_screen",
    "create_flow",
    "test_flow",
    "start_flow",
    "stop_flow",
    "write_tag",
    "instantiate_device_template",
    "save_device_as_template",
    "create_equipment_type",
    "update_equipment_type",
    "instantiate_equipment",
    "create_version",
    "revert_screen",
];

const READ_TOOLS: &[&str] = &[
    "server_info",
    "list_devices",
    "list_tags",
    "read_live_values",
    "read_history",
    "list_alarms",
    "alarm_summary",
    "explain_stop",
    "list_screens",
    "list_flows",
    "flow_node_types",
    "get_command_status",
    "list_device_templates",
    "get_device_template",
    "list_template_catalog",
    "list_equipment_types",
    "list_equipment_instances",
    "list_changes",
    "list_versions",
    "diff_versions",
    "get_device_traffic",
];

/// Admin sessions only; API and integration keys are refused.
const ADMIN_TOOLS: &[&str] = &[
    "import_catalog_template",
    "project_export_yaml",
    "project_plan_import",
    "project_apply_import",
    "publish_screen",
];

/// Admin-only tools that change state (the others only read).
const ADMIN_WRITE_TOOLS: &[&str] = &[
    "import_catalog_template",
    "project_apply_import",
    "publish_screen",
];

#[derive(Clone, Copy)]
enum Auth<'a> {
    None,
    XApiKey(&'a str),
    Bearer(&'a str),
    Cookie(&'a str),
}

async fn post_raw(
    app: &Router,
    auth: Auth<'_>,
    extra: &[(&str, &str)],
    content_type: Option<&str>,
    body: String,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut builder = Request::builder().method("POST").uri("/mcp");
    if let Some(ct) = content_type {
        builder = builder.header("content-type", ct);
    }
    builder = builder.header("accept", "application/json, text/event-stream");
    match auth {
        Auth::None => {}
        Auth::XApiKey(k) => builder = builder.header("X-API-Key", k),
        Auth::Bearer(k) => builder = builder.header("Authorization", format!("Bearer {k}")),
        Auth::Cookie(c) => builder = builder.header("cookie", c),
    }
    for (k, v) in extra {
        builder = builder.header(*k, *v);
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

/// One JSON-RPC request; returns the HTTP status and the JSON-RPC response.
async fn rpc(app: &Router, auth: Auth<'_>, method: &str, params: Value) -> (StatusCode, Value) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let (status, _, json) =
        post_raw(app, auth, &[], Some("application/json"), body.to_string()).await;
    (status, json)
}

/// Call a tool once and return the JSON-RPC response (a proposal, for the
/// tools that ask for confirmation).
async fn call_once(app: &Router, auth: Auth<'_>, tool: &str, args: Value) -> Value {
    let (status, resp) = rpc(
        app,
        auth,
        "tools/call",
        json!({"name": tool, "arguments": args}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    resp
}

/// Call a tool and return the JSON-RPC response, confirming a proposal as a
/// user would (the confirmation flow has its own tests).
async fn call(app: &Router, auth: Auth<'_>, tool: &str, args: Value) -> Value {
    let resp = call_once(app, auth, tool, args).await;
    if resp["result"]["structuredContent"]["status"] == "confirmation_required" {
        let token = resp["result"]["structuredContent"]["confirmation_token"]
            .as_str()
            .unwrap()
            .to_string();
        return call_once(app, auth, "confirm_action", json!({"token": token})).await;
    }
    resp
}

/// A successful tool call's structured content.
async fn ok(app: &Router, auth: Auth<'_>, tool: &str, args: Value) -> Value {
    let resp = call(app, auth, tool, args).await;
    assert!(resp["error"].is_null(), "{tool}: {resp}");
    assert_eq!(resp["result"]["isError"], false, "{tool}: {resp}");
    resp["result"]["structuredContent"].clone()
}

/// A tool call that ran and failed; returns the error text.
async fn tool_err(app: &Router, auth: Auth<'_>, tool: &str, args: Value) -> String {
    let resp = call(app, auth, tool, args).await;
    assert_eq!(resp["result"]["isError"], true, "{tool}: {resp}");
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn make_key(app: &Router, cookie: &str, role: &str) -> (i64, String) {
    let (status, json) = send_request(
        app,
        "POST",
        "/api/v1/api-keys",
        None,
        Some(&format!("voltrus_token={cookie}")),
        Some(json!({"name": format!("mcp-{role}"), "role": role})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    (
        json["id"].as_i64().unwrap(),
        json["key"].as_str().unwrap().to_string(),
    )
}

struct Fixture {
    app: Router,
    storage: Storage,
    api_key: String,
    integration_key: String,
    cookie: String,
}

impl Fixture {
    /// Cookie header value of the admin session.
    fn admin_cookie(&self) -> String {
        format!("voltrus_token={}", self.cookie)
    }
}

async fn fixture() -> Fixture {
    let mut state = seeded_admin_app_state().await;
    // The functional tests make many calls; rate limits have their own test.
    state.mcp_guard = Arc::new(crate::security::McpGuard::new(crate::models::McpConfig {
        calls_per_minute: 0,
        writes_per_minute: 0,
        ..Default::default()
    }));
    let storage = state.storage.clone();
    let app = create_router(state);
    let cookie = admin_cookie(&app).await;
    let (_, api_key) = make_key(&app, &cookie, "api").await;
    let (_, integration_key) = make_key(&app, &cookie, "integration").await;
    Fixture {
        app,
        storage,
        api_key,
        integration_key,
        cookie,
    }
}

#[tokio::test]
async fn mcp_unauthenticated_is_401() {
    let app = test_app_with_seeded_admin().await;
    let (status, headers, _) = post_raw(
        &app,
        Auth::None,
        &[],
        Some("application/json"),
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get("www-authenticate").is_some());

    let (status, _) = rpc(&app, Auth::XApiKey("not-a-key"), "ping", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = rpc(&app, Auth::Bearer("not-a-key"), "ping", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mcp_initialize_handshake() {
    let f = fixture().await;
    let (status, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.api_key),
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], 1);
    assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(resp["result"]["serverInfo"]["name"], "voltrus-scada");
    assert!(resp["result"]["capabilities"]["tools"].is_object());
    assert!(
        resp["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Voltrus")
    );

    // An older supported revision is echoed, an unknown one answered with the newest.
    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.api_key),
        "initialize",
        json!({"protocolVersion": "2024-11-05"}),
    )
    .await;
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.api_key),
        "initialize",
        json!({"protocolVersion": "1999-01-01"}),
    )
    .await;
    assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");

    // The initialized notification carries no id and gets no body.
    let (status, _, body) = post_raw(
        &f.app,
        Auth::Bearer(&f.api_key),
        &[],
        Some("application/json"),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(body.is_null());

    let (_, resp) = rpc(&f.app, Auth::Bearer(&f.api_key), "ping", json!({})).await;
    assert_eq!(resp["result"], json!({}));
}

#[tokio::test]
async fn mcp_protocol_errors() {
    let f = fixture().await;
    let key = Auth::Bearer(&f.api_key);

    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.api_key),
        "no/such/method",
        json!({}),
    )
    .await;
    assert_eq!(resp["error"]["code"], -32601);

    let (status, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.api_key),
        "tools/call",
        json!({"name": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["error"]["code"], -32602);

    let (status, _, resp) = post_raw(
        &f.app,
        key,
        &[],
        Some("application/json"),
        "{not json".into(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(resp["error"]["code"], -32700);

    let (status, _, _) = post_raw(
        &f.app,
        Auth::Bearer(&f.api_key),
        &[],
        Some("text/plain"),
        "{}".into(),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // Browser origins that are not the server's own are refused.
    let (status, _, _) = post_raw(
        &f.app,
        Auth::Bearer(&f.api_key),
        &[
            ("origin", "https://evil.example"),
            ("host", "scada.local:3000"),
        ],
        Some("application/json"),
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = post_raw(
        &f.app,
        Auth::Bearer(&f.api_key),
        &[
            ("origin", "http://scada.local:3000"),
            ("host", "scada.local:3000"),
        ],
        Some("application/json"),
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // No SSE stream: GET answers 405.
    let resp = f
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mcp")
                .header("X-API-Key", &f.api_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    // Batch (revision 2025-03-26): one reply per request, none for notifications.
    let batch = json!([
        {"jsonrpc": "2.0", "id": "a", "method": "ping"},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": "b", "method": "ping"}
    ]);
    let (status, _, resp) = post_raw(
        &f.app,
        Auth::Bearer(&f.api_key),
        &[],
        Some("application/json"),
        batch.to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn mcp_tools_list_has_every_tool_with_a_schema() {
    let f = fixture().await;
    let (_, resp) = rpc(&f.app, Auth::Bearer(&f.api_key), "tools/list", json!({})).await;
    let tools = resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in READ_TOOLS.iter().chain(WRITE_TOOLS).chain(ADMIN_TOOLS) {
        assert!(
            names.contains(expected),
            "missing tool {expected}: {names:?}"
        );
    }
    assert!(names.contains(&"confirm_action"), "{names:?}");
    assert_eq!(
        names.len(),
        READ_TOOLS.len() + WRITE_TOOLS.len() + ADMIN_TOOLS.len() + 1,
        "{names:?}"
    );
    // Users, roles, API keys, licence and security have no tool; the admin tools
    // are the project and catalog ones listed above.
    for name in &names {
        for forbidden in ["user", "role", "api_key", "license", "password"] {
            assert!(!name.contains(forbidden), "{name} must not be exposed");
        }
    }
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        assert!(tool["inputSchema"]["properties"].is_object(), "{name}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        assert!(tool["description"].as_str().unwrap().len() > 40, "{name}");
        let writes = WRITE_TOOLS.contains(&name)
            || ADMIN_WRITE_TOOLS.contains(&name)
            || name == "confirm_action";
        assert_eq!(tool["annotations"]["readOnlyHint"], !writes, "{name}");
    }
    // required[] names only declared properties.
    for tool in tools {
        let props = tool["inputSchema"]["properties"].as_object().unwrap();
        for r in tool["inputSchema"]["required"]
            .as_array()
            .into_iter()
            .flatten()
        {
            assert!(
                props.contains_key(r.as_str().unwrap()),
                "{}: {r}",
                tool["name"]
            );
        }
    }
}

#[tokio::test]
async fn mcp_read_tools_work_with_an_api_role_key() {
    let f = fixture().await;
    let info = ok(&f.app, Auth::Bearer(&f.api_key), "server_info", json!({})).await;
    assert_eq!(info["caller"]["role"], "api");
    assert_eq!(info["caller"]["can_write"], false);
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));

    // Same key through X-API-Key.
    let tags = ok(&f.app, Auth::XApiKey(&f.api_key), "list_tags", json!({})).await;
    assert_eq!(tags["tags"], json!([]));
    ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_alarms",
        json!({"status": "active"}),
    )
    .await;
    ok(&f.app, Auth::Bearer(&f.api_key), "alarm_summary", json!({})).await;
    ok(&f.app, Auth::Bearer(&f.api_key), "list_screens", json!({})).await;
    ok(&f.app, Auth::Bearer(&f.api_key), "list_flows", json!({})).await;
    ok(&f.app, Auth::Bearer(&f.api_key), "list_devices", json!({})).await;
}

#[tokio::test]
async fn mcp_write_tool_refused_for_api_key_allowed_for_integration_key() {
    let f = fixture().await;
    let args = json!({"key": "mcp_tag", "name": "mcp_tag"});

    let resp = call(&f.app, Auth::Bearer(&f.api_key), "create_tag", args.clone()).await;
    assert_eq!(resp["error"]["code"], -32003, "{resp}");
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("integration")
    );
    // Nothing was created.
    let tags = ok(&f.app, Auth::Bearer(&f.api_key), "list_tags", json!({})).await;
    assert_eq!(tags["count"], 0);

    let created = ok(&f.app, Auth::Bearer(&f.integration_key), "create_tag", args).await;
    assert_eq!(created["tag"]["key"], "mcp_tag");
    let tags = ok(&f.app, Auth::Bearer(&f.api_key), "list_tags", json!({})).await;
    assert_eq!(tags["count"], 1);

    // Session cookies keep their role: admin may write.
    let cookie = format!("voltrus_token={}", f.cookie);
    let info = ok(&f.app, Auth::Cookie(&cookie), "server_info", json!({})).await;
    assert_eq!(info["caller"]["role"], "admin");
    ok(
        &f.app,
        Auth::Cookie(&cookie),
        "create_screen",
        json!({"name": "Cookie screen"}),
    )
    .await;
}

#[tokio::test]
async fn mcp_write_calls_are_audit_logged() {
    let mut state = seeded_admin_app_state().await;
    let (logger, mut rx) = crate::security::AuditLogger::new();
    state.audit_logger = logger;
    let app = create_router(state);
    let cookie = admin_cookie(&app).await;
    let (key_id, api_key) = make_key(&app, &cookie, "api").await;
    let (int_id, int_key) = make_key(&app, &cookie, "integration").await;

    ok(
        &app,
        Auth::Bearer(&int_key),
        "create_screen",
        json!({"name": "Audited"}),
    )
    .await;
    let denied = call(
        &app,
        Auth::Bearer(&api_key),
        "create_screen",
        json!({"name": "Nope"}),
    )
    .await;
    assert_eq!(denied["error"]["code"], -32003);
    ok(&app, Auth::Bearer(&int_key), "list_screens", json!({})).await;

    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    let write = events
        .iter()
        .find(|e| e.action == "mcp:create_screen")
        .unwrap_or_else(|| panic!("no mcp audit event in {events:?}"));
    assert_eq!(write.username, format!("api_key:{int_id}"));
    assert!(write.details.as_deref().unwrap().contains("outcome=ok"));
    let refused = events
        .iter()
        .find(|e| e.action == "mcp:create_screen:denied")
        .expect("denied call is logged");
    assert_eq!(refused.username, format!("api_key:{key_id}"));
    // Read tools are not audited.
    assert!(!events.iter().any(|e| e.action == "mcp:list_screens"));
}

#[cfg(feature = "modbus")]
#[tokio::test]
async fn mcp_create_modbus_device_then_list_devices() {
    let f = fixture().await;
    let key = &f.integration_key;
    let created = ok(
        &f.app,
        Auth::Bearer(key),
        "create_modbus_device",
        json!({
            "id": "plts_mcp",
            "name": "PLTS via MCP",
            "ip": "127.0.0.1",
            "port": 1502,
            "unit_id": 3,
            "interval_ms": 2000,
            "registers": [
                {"name": "voltage", "address": 40001, "register_type": "float32"},
                {"name": "state", "offset": 12, "register_type": "uint16", "register_area": "coil"}
            ]
        }),
    )
    .await;
    assert_eq!(created["id"], "plts_mcp");
    assert_eq!(created["registers"], 2);

    let listed = ok(&f.app, Auth::Bearer(&f.api_key), "list_devices", json!({})).await;
    let device = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "plts_mcp")
        .unwrap_or_else(|| panic!("device not listed: {listed}"));
    assert_eq!(device["ip"], "127.0.0.1");
    assert_eq!(device["port"], 1502);
    assert_eq!(device["unit_id"], 3);
    assert_eq!(device["register_count"], 2);
    assert_eq!(device["protocol"], "modbus");

    // One device with its register map.
    let one = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_devices",
        json!({"id": "plts_mcp"}),
    )
    .await;
    assert_eq!(one["registers"].as_array().unwrap().len(), 2);

    // Mistakes are tool errors, not HTTP failures.
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_modbus_device",
        json!({"id": "plts_mcp", "ip": "127.0.0.1"}),
    )
    .await;
    assert!(e.contains("already exists"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_modbus_device",
        json!({"id": "x", "ip": "h", "unit_id": 300}),
    )
    .await;
    assert!(e.contains("invalid arguments"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_modbus_device",
        json!({"id": "x", "ip": "h", "registers": [{"name": "r"}]}),
    )
    .await;
    assert!(e.contains("address or offset"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_modbus_device",
        json!({"id": "x", "ip": "h", "bogus": 1}),
    )
    .await;
    assert!(e.contains("unknown field"), "{e}");

    ok(
        &f.app,
        Auth::Bearer(key),
        "delete_device",
        json!({"id": "plts_mcp"}),
    )
    .await;
    let listed = ok(&f.app, Auth::Bearer(&f.api_key), "list_devices", json!({})).await;
    assert!(
        listed["devices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["id"] != "plts_mcp")
    );
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "delete_device",
        json!({"id": "plts_mcp"}),
    )
    .await;
    assert!(e.contains("not found"), "{e}");
}

#[tokio::test]
async fn mcp_tag_lifecycle_live_values_and_history() {
    let f = fixture().await;
    let key = &f.integration_key;
    let created = ok(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({
            "key": "boiler_temp", "name": "Boiler temp", "unit": "degC",
            "min_val": 0, "max_val": 200, "warn_val": 150, "crit_val": 180, "base_val": 90,
            "source_type": "constant", "source_config": {"low_warn": 20},
            "path": "plant/boiler", "on_delay_secs": 5
        }),
    )
    .await;
    let id = created["tag"]["id"].as_i64().unwrap();
    assert_eq!(created["tag"]["crit_val"], 180.0);
    assert_eq!(created["tag"]["path"], "plant/boiler");
    assert_eq!(created["tag"]["on_delay_secs"], 5);
    let config: Value =
        serde_json::from_str(created["tag"]["source_config"].as_str().unwrap()).unwrap();
    assert_eq!(config["low_warn"], 20);

    let listed = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_tags",
        json!({"query": "BOILER"}),
    )
    .await;
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["tags"][0]["key"], "boiler_temp");
    let none = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_tags",
        json!({"query": "zzz"}),
    )
    .await;
    assert_eq!(none["count"], 0);

    // Live values: the constant tag reports its base value, normal status.
    let live = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_live_values",
        json!({"keys": ["boiler_temp", "ghost"]}),
    )
    .await;
    assert_eq!(live["count"], 1);
    assert_eq!(live["values"][0]["value"], 90.0);
    assert_eq!(live["values"][0]["status"], "normal");
    assert_eq!(live["unknown_keys"], json!(["ghost"]));

    // Limits updated, status follows.
    let updated = ok(
        &f.app,
        Auth::Bearer(key),
        "update_tag",
        json!({"id": id, "warn_val": 80, "unit": "C"}),
    )
    .await;
    assert_eq!(updated["tag"]["warn_val"], 80.0);
    assert_eq!(updated["tag"]["unit"], "C");
    let live = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_live_values",
        json!({}),
    )
    .await;
    assert_eq!(live["values"][0]["status"], "warning");

    // History: preset and absolute windows, all three aggregations.
    for agg in ["avg", "minmax", "sampling"] {
        let h = ok(
            &f.app,
            Auth::Bearer(&f.api_key),
            "read_history",
            json!({"keys": ["boiler_temp"], "range": "1h", "agg": agg}),
        )
        .await;
        assert_eq!(
            h["data"]["boiler_temp"]["count"].as_i64().unwrap() > 0,
            true,
            "{agg}: {h}"
        );
    }
    let now = crate::timeutil::now_secs();
    let h = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_history",
        json!({"keys": ["boiler_temp", "ghost"], "from": now - 600, "to": now}),
    )
    .await;
    assert!(
        h["data"]["boiler_temp"]["count"].as_i64().unwrap() > 0,
        "{h}"
    );
    assert_eq!(h["unknown_keys"], json!(["ghost"]));
    let e = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_history",
        json!({"keys": ["boiler_temp"], "from": now}),
    )
    .await;
    assert!(e.contains("from and to"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_history",
        json!({"keys": ["boiler_temp"], "range": "5y"}),
    )
    .await;
    assert!(e.contains("range must be"), "{e}");

    // Validation.
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "bad", "source_config": "not json"}),
    )
    .await;
    assert!(e.contains("source_config"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "bad", "min_val": 5, "max_val": 1}),
    )
    .await;
    assert!(e.contains("min_val"), "{e}");
    let e = tool_err(&f.app, Auth::Bearer(key), "update_tag", json!({"id": id})).await;
    assert!(e.contains("nothing to update"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "update_tag",
        json!({"id": 9999, "unit": "x"}),
    )
    .await;
    assert!(e.contains("not found"), "{e}");

    ok(&f.app, Auth::Bearer(key), "delete_tag", json!({"id": id})).await;
    let listed = ok(&f.app, Auth::Bearer(&f.api_key), "list_tags", json!({})).await;
    assert_eq!(listed["count"], 0);
    let e = tool_err(&f.app, Auth::Bearer(key), "delete_tag", json!({"id": id})).await;
    assert!(e.contains("not found"), "{e}");
}

#[tokio::test]
async fn mcp_create_tag_honours_the_naming_convention() {
    let f = fixture().await;
    let (status, _) = send_request(
        &f.app,
        "PUT",
        "/api/v1/settings/naming-convention",
        None,
        Some(&format!("voltrus_token={}", f.cookie)),
        Some(json!({"template": "custom", "custom_regex": "^[A-Z]{2}[0-9]{3}$"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let e = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_tag",
        json!({"key": "k", "name": "bad name"}),
    )
    .await;
    assert!(e.contains("HTTP 400"), "{e}");
    ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_tag",
        json!({"key": "k", "name": "TT101"}),
    )
    .await;
}

#[tokio::test]
async fn mcp_write_tag_respects_write_policy() {
    let f = fixture().await;
    let key = &f.integration_key;
    let created = ok(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "valve", "source_type": "modbus", "device_id": "plc_1"}),
    )
    .await;
    let id = created["tag"]["id"].as_i64().unwrap();

    // Not writable by default.
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 1}),
    )
    .await;
    assert!(e.contains("not writable") && e.contains("403"), "{e}");

    // The operator makes it writable, with a range and a reason requirement.
    let (status, _) = send_request(
        &f.app,
        "PATCH",
        &format!("/api/v1/data-sources/{id}/write-policy"),
        None,
        Some(&format!("voltrus_token={}", f.cookie)),
        Some(json!({"writable": true, "write_min": 0, "write_max": 100, "write_requires_reason": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 10}),
    )
    .await;
    assert!(e.contains("Reason is required"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 101, "reason": "test"}),
    )
    .await;
    assert!(e.contains("above maximum"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": "ten", "reason": "test"}),
    )
    .await;
    assert!(e.contains("invalid arguments"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": 9999, "value": 1}),
    )
    .await;
    assert!(e.contains("not found"), "{e}");

    // Read-only keys cannot write at all.
    let resp = call(
        &f.app,
        Auth::Bearer(&f.api_key),
        "write_tag",
        json!({"tag_id": id, "value": 10, "reason": "test"}),
    )
    .await;
    assert_eq!(resp["error"]["code"], -32003);

    let queued = ok(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 42.5, "reason": "commissioning"}),
    )
    .await;
    assert_eq!(queued["status"], "pending");
    assert_eq!(queued["value"], 42.5);
    let command_id = queued["command_id"].as_str().unwrap();

    let status = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_command_status",
        json!({"command_id": command_id}),
    )
    .await;
    assert_eq!(status["command"]["data_source_id"], id);
    assert_eq!(status["command"]["value"], "42.5");
    assert!(
        status["command"]["created_by"]
            .as_str()
            .unwrap()
            .starts_with("api_key:")
    );
    // The command remembers that MCP sent it, with the key's name.
    assert_eq!(status["command"]["origin"], "mcp");
    assert_eq!(status["command"]["source"]["kind"], "mcp");
    let label = status["command"]["source"]["label"].as_str().unwrap();
    assert!(label.starts_with("MCP (API key "), "{label}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_command_status",
        json!({"command_id": "nope"}),
    )
    .await;
    assert!(e.contains("404"), "{e}");
}

#[tokio::test]
async fn mcp_alarms_screens_and_flows() {
    let f = fixture().await;
    let key = &f.integration_key;

    // Screens
    let screen = ok(
        &f.app,
        Auth::Bearer(key),
        "create_screen",
        json!({"name": "Boiler house"}),
    )
    .await;
    assert_eq!(screen["screen"]["id"], "boiler_house");
    let tag = ok(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "p1"}),
    )
    .await;
    let tag_id = tag["tag"]["id"].as_i64().unwrap();
    let added = ok(
        &f.app,
        Auth::Bearer(key),
        "add_tag_to_screen",
        json!({"screen_id": "boiler_house", "tag_id": tag_id}),
    )
    .await;
    assert_eq!(added["already_present"], false);
    let again = ok(
        &f.app,
        Auth::Bearer(key),
        "add_tag_to_screen",
        json!({"screen_id": "boiler_house", "tag_id": tag_id}),
    )
    .await;
    assert_eq!(again["already_present"], true);
    let on_screen = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_tags",
        json!({"screen": "boiler_house"}),
    )
    .await;
    assert_eq!(on_screen["count"], 1);
    let screens = ok(&f.app, Auth::Bearer(&f.api_key), "list_screens", json!({})).await;
    assert!(
        screens["screens"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "boiler_house")
    );
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "add_tag_to_screen",
        json!({"screen_id": "nope", "tag_id": tag_id}),
    )
    .await;
    assert!(e.contains("screen 'nope' not found"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "add_tag_to_screen",
        json!({"screen_id": "boiler_house", "tag_id": 9999}),
    )
    .await;
    assert!(e.contains("tag 9999 not found"), "{e}");

    // Flows
    let flow = ok(
        &f.app,
        Auth::Bearer(key),
        "create_flow",
        json!({
            "name": "High temp",
            "trigger": {"type": "modbus", "device_id": "*"},
            "nodes": [
                {"type": "threshold", "id": "t1", "field": "temp", "rules": [{"gt": 80, "set": {"hot": true}}]},
                {"type": "alarm_out", "id": "a1", "severity": "warning", "source_key": "temp", "message": "hot"}
            ]
        }),
    )
    .await;
    assert_eq!(flow["id"], "high_temp");
    assert_eq!(flow["enabled"], false);
    let flows = ok(&f.app, Auth::Bearer(&f.api_key), "list_flows", json!({})).await;
    assert_eq!(flows["count"], 1);
    assert_eq!(flows["flows"][0]["enabled"], false);

    let started = ok(
        &f.app,
        Auth::Bearer(key),
        "start_flow",
        json!({"id": "high_temp"}),
    )
    .await;
    assert_eq!(started["enabled"], true);
    let flows = ok(&f.app, Auth::Bearer(&f.api_key), "list_flows", json!({})).await;
    assert_eq!(flows["flows"][0]["enabled"], true);
    ok(
        &f.app,
        Auth::Bearer(key),
        "stop_flow",
        json!({"id": "high_temp"}),
    )
    .await;
    let flows = ok(&f.app, Auth::Bearer(&f.api_key), "list_flows", json!({})).await;
    assert_eq!(flows["flows"][0]["enabled"], false);
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "start_flow",
        json!({"id": "ghost"}),
    )
    .await;
    assert!(e.contains("not found"), "{e}");

    // A flow that would not run is refused before it is stored.
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_flow",
        json!({"name": "bad", "trigger": {"type": "nope"}, "nodes": []}),
    )
    .await;
    assert!(e.contains("invalid trigger"), "{e}");
    let e = tool_err(&f.app, Auth::Bearer(key), "create_flow", json!({"name": "bad", "trigger": {"type": "timer", "interval_ms": 1000}, "nodes": [{"type": "filter", "id": "x"}]})).await;
    assert!(e.contains("invalid nodes"), "{e}");
    let e = tool_err(&f.app, Auth::Bearer(key), "create_flow", json!({"name": "dup", "trigger": {"type": "timer", "interval_ms": 1000}, "nodes": [{"type": "dsl", "id": "x"}, {"type": "dsl", "id": "x"}]})).await;
    assert!(e.contains("unique"), "{e}");
    let flows = ok(&f.app, Auth::Bearer(&f.api_key), "list_flows", json!({})).await;
    assert_eq!(flows["count"], 1);

    // Graphs (v2), the catalogue and dry runs.
    let graph = json!({"version": 2,
    "nodes": [
        {"id": "f", "type": "filter", "condition": "temp > 50", "x": 10, "y": 10},
        {"id": "hot", "type": "debug"},
        {"id": "cool", "type": "debug"}
    ],
    "edges": [
        {"from": "trigger", "to": "f"},
        {"from": "f", "port": 0, "to": "hot"},
        {"from": "f", "port": 1, "to": "cool"}
    ]});
    let created = ok(
        &f.app,
        Auth::Bearer(key),
        "create_flow",
        json!({"name": "Graph", "trigger": {"type": "manual"}, "nodes": graph}),
    )
    .await;
    assert_eq!(created["edges"], 3);
    let types = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "flow_node_types",
        json!({}),
    )
    .await;
    assert!(
        types["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "switch")
    );
    let run = ok(
        &f.app,
        Auth::Bearer(key),
        "test_flow",
        json!({"trigger": {"type": "manual"}, "nodes": graph, "payload": {"temp": 10}}),
    )
    .await;
    assert_eq!(run["outputs_reached"], json!(["cool"]));
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "test_flow",
        json!({"trigger": {"type": "manual"}, "nodes": {"version": 2, "nodes": [], "edges": [{"from": "trigger", "to": "x"}]}}),
    )
    .await;
    assert!(e.contains("unknown node 'x'"), "{e}");
}

#[tokio::test]
async fn mcp_alarms_list_and_acknowledge() {
    let state = seeded_admin_app_state().await;
    let storage = state.storage.clone();
    let app = create_router(state);
    let cookie = admin_cookie(&app).await;
    let (_, api_key) = make_key(&app, &cookie, "api").await;
    let (int_id, int_key) = make_key(&app, &cookie, "integration").await;

    let id = storage
        .create_alarm(
            "boiler_temp",
            "critical",
            185.0,
            180.0,
            "Boiler too hot",
            0.0,
        )
        .await
        .unwrap();

    let active = ok(
        &app,
        Auth::Bearer(&api_key),
        "list_alarms",
        json!({"status": "active"}),
    )
    .await;
    assert_eq!(active["count"], 1);
    assert_eq!(active["alarms"][0]["id"], id);
    assert_eq!(active["alarms"][0]["message"], "Boiler too hot");
    let summary = ok(&app, Auth::Bearer(&api_key), "alarm_summary", json!({})).await;
    assert_eq!(summary["summary"]["active_critical"], 1);

    let resp = call(
        &app,
        Auth::Bearer(&api_key),
        "acknowledge_alarm",
        json!({"id": id}),
    )
    .await;
    assert_eq!(resp["error"]["code"], -32003);
    let e = tool_err(
        &app,
        Auth::Bearer(&int_key),
        "acknowledge_alarm",
        json!({"id": 424242}),
    )
    .await;
    assert!(e.contains("not found"), "{e}");

    ok(
        &app,
        Auth::Bearer(&int_key),
        "acknowledge_alarm",
        json!({"id": id}),
    )
    .await;
    let active = ok(
        &app,
        Auth::Bearer(&api_key),
        "list_alarms",
        json!({"status": "active"}),
    )
    .await;
    assert_eq!(active["count"], 0);
    let acked = ok(
        &app,
        Auth::Bearer(&api_key),
        "list_alarms",
        json!({"status": "acknowledged", "priority": "critical"}),
    )
    .await;
    assert_eq!(acked["count"], 1);
    assert_eq!(
        acked["alarms"][0]["acknowledged_by"],
        format!("api_key:{int_id}")
    );
}

// ── Device templates ──

const BUILTIN_PM5560: &str = "schneider-electric-pm5560";

#[tokio::test]
async fn mcp_template_search_and_get_work_with_an_api_key() {
    let f = fixture().await;
    let key = Auth::Bearer(&f.api_key);

    let all = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_device_templates",
        json!({}),
    )
    .await;
    assert!(all["count"].as_u64().unwrap() >= 1, "{all}");
    let found = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_device_templates",
        json!({"q": "pm5560", "protocol": "modbus", "source": "builtin"}),
    )
    .await;
    let row = found["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["template_id"] == BUILTIN_PM5560)
        .unwrap_or_else(|| panic!("pm5560 not listed: {found}"));
    assert_eq!(row["source"], "builtin");
    let none = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_device_templates",
        json!({"manufacturer": "No Such Maker"}),
    )
    .await;
    assert_eq!(none["count"], 0);

    let t = ok(
        &f.app,
        key,
        "get_device_template",
        json!({"template_id": BUILTIN_PM5560}),
    )
    .await;
    assert_eq!(t["template_id"], BUILTIN_PM5560);
    assert_eq!(t["read_only"], true);
    assert!(!t["registers"].as_array().unwrap().is_empty());

    let missing = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_device_template",
        json!({"template_id": "no-such-template"}),
    )
    .await;
    assert!(missing.contains("No device template"), "{missing}");
    let bad = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_device_templates",
        json!({"colour": "red"}),
    )
    .await;
    assert!(bad.contains("invalid arguments"), "{bad}");
}

#[cfg(feature = "modbus")]
#[tokio::test]
async fn mcp_instantiate_template_with_an_integration_key_and_save_it_back() {
    let f = fixture().await;
    let args = json!({
        "template_id": BUILTIN_PM5560, "name": "Grid meter", "ip": "127.0.0.1", "port": 1, "unit_id": 3
    });

    // A read-only key may look, not create.
    let refused = call(
        &f.app,
        Auth::Bearer(&f.api_key),
        "instantiate_device_template",
        args.clone(),
    )
    .await;
    assert_eq!(refused["error"]["code"], -32003, "{refused}");
    assert_eq!(f.storage.list_modbus_devices().await.unwrap().len(), 0);

    let template = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_device_template",
        json!({"template_id": BUILTIN_PM5560}),
    )
    .await;
    let registers = template["registers"].as_array().unwrap().len();

    let made = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "instantiate_device_template",
        args.clone(),
    )
    .await;
    assert_eq!(made["id"], "grid-meter", "{made}");
    assert_eq!(made["protocol"], "modbus");
    assert_eq!(made["item_count"], registers);

    // It is a real device with the template's registers and the overrides.
    let device = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_devices",
        json!({"id": "grid-meter"}),
    )
    .await;
    assert_eq!(device["registers"].as_array().unwrap().len(), registers);
    assert_eq!(device["device"]["unit_id"], 3);
    assert_eq!(
        device["registers"][0]["name"],
        template["registers"][0]["name"]
    );

    // The same id again is the route's conflict, reported as a tool error.
    let again = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "instantiate_device_template",
        args,
    )
    .await;
    assert!(
        again.contains("already exists") && again.contains("409"),
        "{again}"
    );
    let unknown = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "instantiate_device_template",
        json!({"template_id": "no-such-template", "name": "X", "ip": "127.0.0.1"}),
    )
    .await;
    assert!(unknown.contains("No device template"), "{unknown}");

    // Save the configured device as a local template, then find it.
    let save = json!({
        "device_id": "grid-meter", "manufacturer": "Schneider Electric", "model": "PM5560 on site",
        "version": "1.0.1", "verified": true, "quirks": ["Port 1 is a test port"]
    });
    let refused = call(
        &f.app,
        Auth::Bearer(&f.api_key),
        "save_device_as_template",
        save.clone(),
    )
    .await;
    assert_eq!(refused["error"]["code"], -32003, "{refused}");
    let saved = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "save_device_as_template",
        save.clone(),
    )
    .await;
    assert_eq!(saved["source"], "local");
    assert_eq!(saved["version"], "1.0.1");
    let id = saved["template_id"].as_str().unwrap().to_string();

    let listed = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_device_templates",
        json!({"source": "local"}),
    )
    .await;
    assert_eq!(listed["count"], 1, "{listed}");
    let t = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_device_template",
        json!({"template_id": id, "source": "local"}),
    )
    .await;
    assert_eq!(t["registers"].as_array().unwrap().len(), registers);
    assert_eq!(t["verified"], true);
    assert_eq!(t["read_only"], false);
    let dup = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "save_device_as_template",
        save,
    )
    .await;
    assert!(dup.contains("already exists"), "{dup}");
}

#[cfg(feature = "bacnet")]
#[tokio::test]
async fn mcp_bacnet_templates_keep_the_admin_rule_of_the_bacnet_routes() {
    let f = fixture().await;
    let (status, body) = send_request(
        &f.app,
        "POST",
        "/api/v1/device-templates",
        None,
        Some(&f.admin_cookie()),
        Some(json!({
            "format": "voltrus-device-template/1", "template_id": "ahu-1", "manufacturer": "Globex",
            "model": "AHU", "protocol": "bacnet", "version": "1.0.0",
            "objects": [{"object_type": "analogInput", "object_instance": 1, "name": "sat"}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let args = json!({"template_id": "ahu-1", "name": "AHU 1", "ip": "10.0.0.5"});
    let refused = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "instantiate_device_template",
        args.clone(),
    )
    .await;
    assert!(
        refused.contains("Admin access required") && refused.contains("403"),
        "{refused}"
    );
    assert_eq!(f.storage.list_bacnet_devices().await.unwrap().len(), 0);

    let made = ok(
        &f.app,
        Auth::Cookie(&f.admin_cookie()),
        "instantiate_device_template",
        args,
    )
    .await;
    assert_eq!(made["protocol"], "bacnet", "{made}");
    assert_eq!(made["item_count"], 1);
}

#[tokio::test]
async fn mcp_catalog_import_is_refused_for_keys_and_works_for_an_admin() {
    use super::device_templates::{entry, modbus_template, serve};
    use crate::device_templates::catalog::{SETTING_CATALOG_URL, sha256_hex};

    let f = fixture().await;
    let template = modbus_template("acme-cat", "1.0.0");
    let bytes = serde_json::to_vec_pretty(&template).unwrap();
    let index = json!({
        "format": "voltrus-template-catalog/1",
        "templates": [entry(&template, "templates/acme-cat.json", &sha256_hex(&bytes))]
    });
    let base = serve(std::collections::HashMap::from([
        (
            "/cat/index.json".to_string(),
            serde_json::to_vec(&index).unwrap(),
        ),
        ("/cat/templates/acme-cat.json".to_string(), bytes),
    ]))
    .await;
    let url = format!("{base}/cat/index.json");
    f.storage
        .upsert_setting(SETTING_CATALOG_URL, &url)
        .await
        .unwrap();

    // The tool takes no URL: it is not in the schema, and passing one is an error.
    let (_, listed) = rpc(&f.app, Auth::Bearer(&f.api_key), "tools/list", json!({})).await;
    for name in ["list_template_catalog", "import_catalog_template"] {
        let tool = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        assert!(
            tool["inputSchema"]["properties"].get("url").is_none(),
            "{name}"
        );
    }
    let smuggled = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_template_catalog",
        json!({"url": "http://127.0.0.1:1/evil.json"}),
    )
    .await;
    assert!(smuggled.contains("invalid arguments"), "{smuggled}");

    // Reading the configured catalog needs no more than an API key.
    let cat = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_template_catalog",
        json!({}),
    )
    .await;
    assert_eq!(cat["url"], url.as_str());
    assert_eq!(cat["templates"][0]["template_id"], "acme-cat");
    assert_eq!(cat["templates"][0]["installed"], false);

    // Importing is for an admin session.
    let args = json!({"template_id": "acme-cat"});
    for key in [&f.api_key, &f.integration_key] {
        let refused = call(
            &f.app,
            Auth::Bearer(key),
            "import_catalog_template",
            args.clone(),
        )
        .await;
        assert_eq!(refused["error"]["code"], -32003, "{refused}");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("admin") && message.contains("integration keys"),
            "{message}"
        );
    }
    assert!(f.storage.list_device_templates().await.unwrap().is_empty());

    let imported = ok(
        &f.app,
        Auth::Cookie(&f.admin_cookie()),
        "import_catalog_template",
        args.clone(),
    )
    .await;
    assert_eq!(imported["template_id"], "acme-cat", "{imported}");
    assert_eq!(imported["source"], format!("catalog:{url}"));
    let stored = f.storage.list_device_templates().await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].source, format!("catalog:{url}"));

    let cat = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_template_catalog",
        json!({}),
    )
    .await;
    assert_eq!(cat["templates"][0]["installed"], true);
    let again = tool_err(
        &f.app,
        Auth::Cookie(&f.admin_cookie()),
        "import_catalog_template",
        args,
    )
    .await;
    assert!(again.contains("already exists"), "{again}");
}

// ── Project ──

const PROJECT_YAML: &str = r#"
format: voltrus-project/1
device_templates:
- template_id: mcp-meter
  version: 1.0.0
  source: local
  manufacturer: Acme
  model: M1
  protocol: modbus
  registers:
  - {name: voltage, offset: 0}
tags:
- {key: mcp_v, name: MCP V, min: 0, max: 10, base: 5}
"#;

#[tokio::test]
async fn mcp_project_export_is_admin_only() {
    let f = fixture().await;
    ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_tag",
        json!({"key": "exported_tag", "name": "Exported tag"}),
    )
    .await;

    for key in [&f.api_key, &f.integration_key] {
        let refused = call(&f.app, Auth::Bearer(key), "project_export_yaml", json!({})).await;
        assert_eq!(refused["error"]["code"], -32003, "{refused}");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("admin"), "{message}");
    }

    let cookie = f.admin_cookie();
    let out = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_export_yaml",
        json!({}),
    )
    .await;
    assert_eq!(out["format"], "voltrus-project/1");
    let yaml = out["yaml"].as_str().unwrap();
    assert!(yaml.starts_with("format: voltrus-project/1\n"), "{yaml}");
    assert!(yaml.contains("exported_tag"));
    assert_eq!(out["bytes"], yaml.len());
    // What the HTTP route exports is what the tool returns, and it parses back.
    let (status, _, body) = {
        let resp = f
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/project/export")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
    };
    assert_eq!(status, StatusCode::OK);
    let strip = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("generated_at"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&body), strip(yaml));
    crate::project_yaml::parse_project_yaml(yaml).unwrap();
}

#[tokio::test]
async fn mcp_project_import_tools_refuse_keys_and_plan_writes_nothing() {
    let f = fixture().await;
    let cookie = f.admin_cookie();
    let args = json!({"yaml": PROJECT_YAML});

    for tool in ["project_plan_import", "project_apply_import"] {
        for key in [&f.api_key, &f.integration_key] {
            let refused = call(&f.app, Auth::Bearer(key), tool, args.clone()).await;
            assert_eq!(refused["error"]["code"], -32003, "{tool}: {refused}");
        }
    }
    assert!(f.storage.list_device_templates().await.unwrap().is_empty());
    assert_eq!(f.storage.list_data_sources(None).await.unwrap().len(), 0);

    // The dry run reports the plan and writes nothing: no rows, no snapshot.
    let snapshots_before = f.storage.list_config_snapshots(1000).await.unwrap().len();
    let plan = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        args.clone(),
    )
    .await;
    assert_eq!(plan["dry_run"], true, "{plan}");
    assert_eq!(plan["mode"], "merge");
    assert_eq!(plan["totals"]["create"], 2);
    assert_eq!(plan["sections"]["device_templates"]["create"], 1);
    assert!(
        plan["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["section"] == "device_templates"
                && c["key"] == "mcp-meter/1.0.0/local"
                && c["action"] == "create")
    );
    assert!(f.storage.list_device_templates().await.unwrap().is_empty());
    assert_eq!(f.storage.list_data_sources(None).await.unwrap().len(), 0);
    assert_eq!(
        f.storage.list_config_snapshots(1000).await.unwrap().len(),
        snapshots_before
    );

    // Mistakes come back as tool errors with the location, and still write nothing.
    let invalid = tool_err(
        &f.app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        json!({"yaml": PROJECT_YAML.replace("protocol: modbus", "protocol: modbus\n  colour: red")}),
    )
    .await;
    assert!(
        invalid.contains("device_templates[0]") && invalid.contains("colour"),
        "{invalid}"
    );
    let bad_mode = tool_err(
        &f.app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        json!({"yaml": PROJECT_YAML, "mode": "wipe"}),
    )
    .await;
    assert!(bad_mode.contains("unknown import mode"), "{bad_mode}");
    let not_yaml = tool_err(
        &f.app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        json!({"yaml": "- [unclosed"}),
    )
    .await;
    assert!(!not_yaml.is_empty());
    assert!(f.storage.list_device_templates().await.unwrap().is_empty());
}

#[tokio::test]
async fn mcp_project_apply_import_writes_and_replace_deletes() {
    let f = fixture().await;
    let cookie = f.admin_cookie();

    let snapshots_before = f.storage.list_config_snapshots(1000).await.unwrap().len();
    let applied = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_apply_import",
        json!({"yaml": PROJECT_YAML}),
    )
    .await;
    assert_eq!(applied["dry_run"], false, "{applied}");
    assert_eq!(applied["totals"]["create"], 2);
    let templates = f.storage.list_device_templates().await.unwrap();
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0].template_id, "mcp-meter");
    assert_eq!(templates[0].port, Some(502));
    assert_eq!(f.storage.list_data_sources(None).await.unwrap().len(), 1);
    // Same pre-import snapshot as the HTTP route.
    assert_eq!(
        f.storage.list_config_snapshots(1000).await.unwrap().len(),
        snapshots_before + 1
    );

    // The tool and the template tools see the imported template.
    let t = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_device_template",
        json!({"template_id": "mcp-meter"}),
    )
    .await;
    assert_eq!(t["registers"][0]["name"], "voltage");

    // Nothing left to do on a second plan, in either mode.
    for mode in ["merge", "replace"] {
        let plan = ok(
            &f.app,
            Auth::Cookie(&cookie),
            "project_plan_import",
            json!({"yaml": PROJECT_YAML, "mode": mode}),
        )
        .await;
        assert_eq!(plan["totals"]["create"], 0, "{mode}: {plan}");
        assert_eq!(plan["totals"]["update"], 0, "{mode}: {plan}");
        assert_eq!(plan["totals"]["delete"], 0, "{mode}: {plan}");
    }

    // Replace with a project that lists neither removes both.
    let replaced = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_apply_import",
        json!({"yaml": "format: voltrus-project/1\n", "mode": "replace"}),
    )
    .await;
    assert_eq!(replaced["mode"], "replace");
    assert_eq!(replaced["totals"]["delete"], 2, "{replaced}");
    assert!(f.storage.list_device_templates().await.unwrap().is_empty());
    assert_eq!(f.storage.list_data_sources(None).await.unwrap().len(), 0);
}

#[tokio::test]
async fn mcp_admin_tool_calls_are_audit_logged() {
    let mut state = seeded_admin_app_state().await;
    let (logger, mut rx) = crate::security::AuditLogger::new();
    state.audit_logger = logger;
    let app = create_router(state);
    let cookie = admin_cookie(&app).await;
    let (int_id, int_key) = make_key(&app, &cookie, "integration").await;
    let cookie = format!("voltrus_token={cookie}");

    let refused = call(
        &app,
        Auth::Bearer(&int_key),
        "project_export_yaml",
        json!({}),
    )
    .await;
    assert_eq!(refused["error"]["code"], -32003);
    ok(
        &app,
        Auth::Cookie(&cookie),
        "project_export_yaml",
        json!({}),
    )
    .await;
    ok(
        &app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        json!({"yaml": PROJECT_YAML}),
    )
    .await;

    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    let denied = events
        .iter()
        .find(|e| e.action == "mcp:project_export_yaml:denied")
        .unwrap_or_else(|| panic!("no denied event in {events:?}"));
    assert_eq!(denied.username, format!("api_key:{int_id}"));
    assert!(
        denied
            .details
            .as_deref()
            .unwrap()
            .contains("role=integration")
    );
    for tool in ["project_export_yaml", "project_plan_import"] {
        let e = events
            .iter()
            .find(|e| e.action == format!("mcp:{tool}"))
            .unwrap_or_else(|| panic!("no {tool} event in {events:?}"));
        assert_eq!(e.username, "admin");
        assert!(e.details.as_deref().unwrap().contains("outcome=ok"));
    }
    // A dry run is not an import.
    assert!(!events.iter().any(|e| e.action == "project_import"));
}

// ── Guardrails: read-only mode, confirmation, rate limits ──

async fn guarded_fixture(config: crate::models::McpConfig) -> Fixture {
    let mut state = seeded_admin_app_state().await;
    state.mcp_guard = Arc::new(crate::security::McpGuard::new(config));
    let storage = state.storage.clone();
    let app = create_router(state);
    let cookie = admin_cookie(&app).await;
    let (_, api_key) = make_key(&app, &cookie, "api").await;
    let (_, integration_key) = make_key(&app, &cookie, "integration").await;
    Fixture {
        app,
        storage,
        api_key,
        integration_key,
        cookie,
    }
}

fn unlimited() -> crate::models::McpConfig {
    crate::models::McpConfig {
        calls_per_minute: 0,
        writes_per_minute: 0,
        ..Default::default()
    }
}

async fn tool_names(f: &Fixture) -> Vec<String> {
    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "tools/list",
        json!({}),
    )
    .await;
    resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

async fn set_mcp_read_only(f: &Fixture, read_only: bool) -> StatusCode {
    send_request(
        &f.app,
        "PUT",
        "/api/v1/settings/mcp",
        None,
        Some(&f.admin_cookie()),
        Some(json!({"read_only": read_only})),
    )
    .await
    .0
}

#[tokio::test]
async fn mcp_read_only_mode_hides_and_refuses_writes() {
    let f = guarded_fixture(crate::models::McpConfig {
        read_only: true,
        ..unlimited()
    })
    .await;
    let names = tool_names(&f).await;
    for w in WRITE_TOOLS.iter().chain(ADMIN_WRITE_TOOLS) {
        assert!(
            !names.iter().any(|n| n == w),
            "{w} offered in read-only mode"
        );
    }
    assert!(!names.iter().any(|n| n == "confirm_action"));
    assert!(names.iter().any(|n| n == "list_tags"));

    for (tool, args) in [
        (
            "create_tag",
            json!({"key": "k", "source_type": "modbus", "device_id": "d"}),
        ),
        ("write_tag", json!({"tag_id": 1, "value": 1})),
    ] {
        let (_, resp) = rpc(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "tools/call",
            json!({"name": tool, "arguments": args}),
        )
        .await;
        assert_eq!(resp["error"]["code"], -32003, "{tool}: {resp}");
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap()
                .contains("read-only")
        );
    }
    ok(&f.app, Auth::Bearer(&f.api_key), "list_tags", json!({})).await;

    // The config wins over the admin switch.
    assert_eq!(set_mcp_read_only(&f, false).await, StatusCode::CONFLICT);
}

#[tokio::test]
async fn mcp_read_only_switch_is_admin_runtime_setting() {
    let f = guarded_fixture(unlimited()).await;
    let create = json!({"key": "k1", "source_type": "modbus", "device_id": "d"});
    assert_eq!(set_mcp_read_only(&f, true).await, StatusCode::OK);
    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "tools/call",
        json!({"name": "create_tag", "arguments": create.clone()}),
    )
    .await;
    assert_eq!(resp["error"]["code"], -32003, "{resp}");
    assert!(!tool_names(&f).await.iter().any(|n| n == "create_tag"));

    assert_eq!(set_mcp_read_only(&f, false).await, StatusCode::OK);
    ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_tag",
        create,
    )
    .await;

    // Only an admin may flip it.
    let (status, _) = send_request(
        &f.app,
        "PUT",
        "/api/v1/settings/mcp",
        Some(&f.integration_key),
        None,
        Some(json!({"read_only": false})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn mcp_write_tag_needs_confirmation() {
    let f = guarded_fixture(unlimited()).await;
    let key = &f.integration_key;
    let created = ok(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "valve", "name": "Valve 1", "source_type": "modbus", "device_id": "plc_1"}),
    )
    .await;
    let id = created["tag"]["id"].as_i64().unwrap();
    let (status, _) = send_request(
        &f.app,
        "PATCH",
        &format!("/api/v1/data-sources/{id}/write-policy"),
        None,
        Some(&f.admin_cookie()),
        Some(json!({"writable": true, "write_min": 0, "write_max": 100})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let args = json!({"tag_id": id, "value": 42});
    let proposal = call_once(&f.app, Auth::Bearer(key), "write_tag", args.clone()).await;
    let content = &proposal["result"]["structuredContent"];
    assert_eq!(content["status"], "confirmation_required", "{proposal}");
    assert_eq!(proposal["result"]["isError"], false);
    let summary = content["summary"].as_str().unwrap();
    assert!(
        summary.contains("value = 42") && summary.contains("Valve 1"),
        "{summary}"
    );
    let token = content["confirmation_token"].as_str().unwrap().to_string();
    let commands = f
        .storage
        .list_commands(&crate::models::CommandQuery::default())
        .await
        .unwrap();
    assert!(commands.is_empty(), "a proposal changes nothing");

    // Another credential cannot use the token.
    let (_, other_key) = make_key(&f.app, &f.cookie, "integration").await;
    let e = tool_err(
        &f.app,
        Auth::Bearer(&other_key),
        "confirm_action",
        json!({"token": token}),
    )
    .await;
    assert!(e.contains("another credential"), "{e}");

    // The owner confirms; the token is then spent.
    let done = ok(
        &f.app,
        Auth::Bearer(key),
        "confirm_action",
        json!({"token": token}),
    )
    .await;
    assert!(
        done["command_id"].is_string() || done.to_string().contains("pending"),
        "{done}"
    );
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "confirm_action",
        json!({"token": token}),
    )
    .await;
    assert!(e.contains("already used"), "{e}");

    // Repeating the call with the token also works, but only for the same call.
    let proposal = call_once(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 50}),
    )
    .await;
    let token = proposal["result"]["structuredContent"]["confirmation_token"]
        .as_str()
        .unwrap()
        .to_string();
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 99, "confirmation_token": token}),
    )
    .await;
    assert!(e.contains("different call"), "{e}");
    let proposal = call_once(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 50}),
    )
    .await;
    let token = proposal["result"]["structuredContent"]["confirmation_token"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &f.app,
        Auth::Bearer(key),
        "write_tag",
        json!({"tag_id": id, "value": 50, "confirmation_token": token}),
    )
    .await;
    let commands = f
        .storage
        .list_commands(&crate::models::CommandQuery::default())
        .await
        .unwrap();
    assert_eq!(commands.len(), 2);

    // Deletions ask too; creating does not (default mode).
    let proposal = call_once(&f.app, Auth::Bearer(key), "delete_tag", json!({"id": id})).await;
    assert_eq!(
        proposal["result"]["structuredContent"]["status"],
        "confirmation_required"
    );
    assert!(f.storage.get_data_source_by_id(id).await.unwrap().is_some());

    // The schema advertises the token so strict clients may send it.
    let (_, list) = rpc(&f.app, Auth::Bearer(key), "tools/list", json!({})).await;
    let write_tag = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "write_tag")
        .unwrap()
        .clone();
    assert!(write_tag["inputSchema"]["properties"]["confirmation_token"].is_object());
    assert_eq!(write_tag["annotations"]["destructiveHint"], false);
}

#[tokio::test]
async fn mcp_confirmation_can_be_switched_off() {
    let f = guarded_fixture(crate::models::McpConfig {
        require_confirmation: crate::models::ConfirmationMode::Off,
        ..unlimited()
    })
    .await;
    let created = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_tag",
        json!({"key": "k", "source_type": "modbus", "device_id": "d"}),
    )
    .await;
    let id = created["tag"]["id"].as_i64().unwrap();
    let resp = call_once(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "delete_tag",
        json!({"id": id}),
    )
    .await;
    assert_ne!(
        resp["result"]["structuredContent"]["status"],
        "confirmation_required"
    );
    assert!(f.storage.get_data_source_by_id(id).await.unwrap().is_none());
    assert!(!tool_names(&f).await.iter().any(|n| n == "confirm_action"));
}

#[tokio::test]
async fn mcp_calls_are_rate_limited_per_credential() {
    let f = guarded_fixture(crate::models::McpConfig {
        calls_per_minute: 4,
        writes_per_minute: 2,
        require_confirmation: crate::models::ConfirmationMode::Off,
        ..Default::default()
    })
    .await;
    let key = &f.integration_key;
    for n in 0..2 {
        ok(
            &f.app,
            Auth::Bearer(key),
            "create_tag",
            json!({"key": format!("k{n}"), "source_type": "modbus", "device_id": "d"}),
        )
        .await;
    }
    let e = tool_err(
        &f.app,
        Auth::Bearer(key),
        "create_tag",
        json!({"key": "k3", "source_type": "modbus", "device_id": "d"}),
    )
    .await;
    assert!(e.contains("rate limit") && e.contains("retry in"), "{e}");
    // Reads have the larger budget: two left of four.
    ok(&f.app, Auth::Bearer(key), "list_tags", json!({})).await;
    ok(&f.app, Auth::Bearer(key), "list_tags", json!({})).await;
    let e = tool_err(&f.app, Auth::Bearer(key), "list_tags", json!({})).await;
    assert!(e.contains("rate limit"), "{e}");
    // Another key has its own budget.
    ok(&f.app, Auth::Bearer(&f.api_key), "list_tags", json!({})).await;
}

const SCREEN_PROJECT: &str = r#"
format: voltrus-project/1
faceplates:
- id: pump
  name: Pump
  kind: pump
  roles:
  - {role: run, kind: state, required: true}
  - {role: cmd, kind: command}
tags:
- {key: p301a_run, device: plc_1, name: P-301A run}
- {key: p301a_cmd, device: plc_1, name: P-301A command}
screens:
- id: pumps
  name: Pumps
  scada:
    # In the export's order (by equipment_id), so the text can be compared.
    equipment:
    - equipment_id: w_label
      equipment_type: label
      config: {text: Pump station, z: 1}
    - equipment_id: w_pump
      equipment_type: symbol
      equipment_name: P-301A
      x: 120
      y: 80
      width: 80
      height: 80
      rotation: 90
      sensors: [plc_1/p301a_run]
      config: {symbol: pump, rotation: 90, z: 0, faceplate: pump, faceplateMap: {run: plc_1/p301a_run, cmd: plc_1/p301a_cmd}}
    connections:
    - {connection_id: c1, from_equipment: w_pump, to_equipment: w_label, connection_type: data, waypoints: [[1, 2]]}
"#;

/// A screen an agent builds through MCP (project_apply_import) is what the
/// editor loads over REST, saves back unchanged, and exports as it came in.
#[tokio::test]
async fn mcp_screen_from_a_project_import_round_trips() {
    let f = fixture().await;
    let cookie = f.admin_cookie();
    let applied = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_apply_import",
        json!({"yaml": SCREEN_PROJECT}),
    )
    .await;
    assert_eq!(applied["dry_run"], false, "{applied}");

    let get = |uri: &'static str| {
        let app = f.app.clone();
        let cookie = cookie.clone();
        async move {
            send_request(&app, "GET", uri, None, Some(&cookie), None)
                .await
                .1
        }
    };
    let eq1 = get("/api/v1/screens/pumps/scada-equipment").await;
    let cn1 = get("/api/v1/screens/pumps/scada-connections").await;
    let rows = super::screen_round_trip::canonical(&eq1["items"]);
    assert_eq!(rows.len(), 2, "{eq1}");
    let run_id = f
        .storage
        .list_data_sources(None)
        .await
        .unwrap()
        .iter()
        .find(|t| t.key == "p301a_run")
        .unwrap()
        .id;
    assert_eq!(rows[1]["sensor_bindings"], json!([run_id as f64]));
    assert_eq!(
        rows[1]["config"]["faceplateMap"]["run"],
        json!(run_id as f64)
    );
    assert_eq!(rows[1]["rotation"], json!(90.0));

    // The editor saves what it loaded.
    for (uri, items) in [
        ("/api/v1/screens/pumps/scada-equipment", &eq1["items"]),
        ("/api/v1/screens/pumps/scada-connections", &cn1["items"]),
    ] {
        let (status, body) = send_request(
            &f.app,
            "PUT",
            uri,
            None,
            Some(&cookie),
            Some(json!({"items": items})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let eq2 = get("/api/v1/screens/pumps/scada-equipment").await;
    let cn2 = get("/api/v1/screens/pumps/scada-connections").await;
    assert_eq!(
        super::screen_round_trip::canonical(&eq2["items"]),
        super::screen_round_trip::canonical(&eq1["items"])
    );
    assert_eq!(
        super::screen_round_trip::canonical(&cn2["items"]),
        super::screen_round_trip::canonical(&cn1["items"])
    );

    // MCP exports the screen as it was imported.
    let exported = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_export_yaml",
        json!({}),
    )
    .await;
    let out = crate::project_yaml::parse_project_yaml(exported["yaml"].as_str().unwrap()).unwrap();
    let inp = crate::project_yaml::parse_project_yaml(SCREEN_PROJECT).unwrap();
    for section in ["screens", "faceplates"] {
        assert_eq!(out.entities(section), inp.entities(section), "{section}");
    }
    let plan = ok(
        &f.app,
        Auth::Cookie(&cookie),
        "project_plan_import",
        json!({"yaml": SCREEN_PROJECT}),
    )
    .await;
    assert_eq!(plan["totals"]["update"], 0, "{plan}");
    assert_eq!(plan["totals"]["create"], 0, "{plan}");
}

#[tokio::test]
async fn mcp_equipment_types_from_library_to_instance() {
    let f = fixture().await;
    let key = Auth::Bearer(&f.integration_key);
    let lib = ok(
        &f.app,
        key,
        "list_equipment_types",
        json!({"library": true}),
    )
    .await;
    assert_eq!(lib["library"].as_array().unwrap().len(), 7, "{lib}");
    let made = ok(
        &f.app,
        key,
        "create_equipment_type",
        json!({"from_library": "pump"}),
    )
    .await;
    assert_eq!(made["installed"], json!(["pump"]), "{made}");
    let err = tool_err(&f.app, key, "create_equipment_type", json!({})).await;
    assert!(err.contains("exactly one"), "{err}");

    // A Modbus device with no registers: a base makes them.
    let (status, body) = send_request(
        &f.app,
        "POST",
        "/api/v1/modbus-devices",
        None,
        Some(&f.admin_cookie()),
        Some(json!({"id": "skid", "name": "Skid", "ip": "127.0.0.1", "port": 1, "registers": []})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let dry = ok(
        &f.app,
        key,
        "instantiate_equipment",
        json!({"name": "P-1", "type": "pump", "device": "skid", "base": 0, "dry_run": true}),
    )
    .await;
    assert_eq!(
        dry["changes"]["registers_added"].as_array().unwrap().len(),
        4,
        "{dry}"
    );
    let made = ok(
        &f.app,
        key,
        "instantiate_equipment",
        json!({"name": "P-1", "type": "pump", "device": "skid", "base": 0, "dry_run": false}),
    )
    .await;
    assert_eq!(made["resolved"]["roles"][0]["status"], "bound", "{made}");

    let list = ok(
        &f.app,
        key,
        "list_equipment_instances",
        json!({"type": "pump"}),
    )
    .await;
    assert_eq!(list["equipment_instances"].as_array().unwrap().len(), 1);

    let types = ok(&f.app, key, "list_equipment_types", json!({})).await;
    let mut pump = types["equipment_types"][0].clone();
    pump["tags"][3]["max"] = json!(60.0);
    let preview = ok(
        &f.app,
        key,
        "update_equipment_type",
        json!({"type": pump.clone()}),
    )
    .await;
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["affected"][0]["instance"], "P-1", "{preview}");
    let max = f
        .storage
        .with_conn(|c| {
            Ok(c.query_row(
                "SELECT max_val FROM data_sources WHERE key='p1_speed'",
                [],
                |r| r.get::<_, f64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(max, 50.0);
    ok(
        &f.app,
        key,
        "update_equipment_type",
        json!({"type": pump, "dry_run": false}),
    )
    .await;
    let max = f
        .storage
        .with_conn(|c| {
            Ok(c.query_row(
                "SELECT max_val FROM data_sources WHERE key='p1_speed'",
                [],
                |r| r.get::<_, f64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(max, 60.0);
}

/// instantiate_equipment previews by default and refuses an instance that
/// would take another one's prefix; operators and viewers (and read-only
/// keys) cannot call the equipment write tools at all.
#[tokio::test]
async fn mcp_equipment_writes_are_guarded() {
    let f = fixture().await;
    let key = Auth::Bearer(&f.integration_key);
    ok(
        &f.app,
        key,
        "create_equipment_type",
        json!({"from_library": "pump"}),
    )
    .await;
    let (status, body) = send_request(
        &f.app,
        "POST",
        "/api/v1/modbus-devices",
        None,
        Some(&f.admin_cookie()),
        Some(json!({"id": "skid", "name": "Skid", "ip": "127.0.0.1", "port": 1, "registers": []})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Without dry_run it is a preview: nothing is written.
    let preview = ok(
        &f.app,
        key,
        "instantiate_equipment",
        json!({"name": "P-101A", "type": "pump", "device": "skid", "base": 0}),
    )
    .await;
    assert_eq!(preview["dry_run"], true, "{preview}");
    assert_eq!(
        f.storage
            .list_equipment_instances(None)
            .await
            .unwrap()
            .len(),
        0
    );
    ok(
        &f.app,
        key,
        "instantiate_equipment",
        json!({"name": "P-101A", "type": "pump", "device": "skid", "base": 0, "dry_run": false}),
    )
    .await;
    for dry_run in [true, false] {
        let err = tool_err(
            &f.app,
            key,
            "instantiate_equipment",
            json!({"name": "P101A", "type": "pump", "device": "skid", "base": 100, "dry_run": dry_run}),
        )
        .await;
        assert!(
            err.contains("prefix 'p101a' is the prefix of equipment instance 'P-101A'"),
            "{err}"
        );
    }
    assert_eq!(
        f.storage
            .list_equipment_instances(None)
            .await
            .unwrap()
            .len(),
        1
    );

    // The tool is marked destructive.
    let (_, list) = rpc(&f.app, key, "tools/list", json!({})).await;
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "instantiate_equipment")
        .unwrap()
        .clone();
    assert_eq!(tool["annotations"]["destructiveHint"], true, "{tool}");

    // Operators, viewers and read-only keys are refused every write tool.
    for (name, role) in [("olivia", "operator"), ("victor", "viewer")] {
        let hash = crate::api::auth::hash_password("password-123");
        f.storage.create_user(name, &hash, "", role).await.unwrap();
    }
    let olivia = format!(
        "voltrus_token={}",
        login_cookie(&f.app, "olivia", "password-123").await
    );
    let victor = format!(
        "voltrus_token={}",
        login_cookie(&f.app, "victor", "password-123").await
    );
    let calls = [
        ("create_equipment_type", json!({"from_library": "valve"})),
        (
            "update_equipment_type",
            json!({"type": {"id": "pump", "name": "Pump", "symbol": "isa_pump"}, "dry_run": false}),
        ),
        (
            "instantiate_equipment",
            json!({"name": "P-9", "type": "pump", "device": "skid", "base": 50, "dry_run": false}),
        ),
    ];
    for auth in [
        Auth::Cookie(&olivia),
        Auth::Cookie(&victor),
        Auth::Bearer(&f.api_key),
    ] {
        for (tool, args) in &calls {
            let resp = call(&f.app, auth, tool, args.clone()).await;
            assert_eq!(resp["error"]["code"], -32003, "{tool}: {resp}");
        }
    }
    assert_eq!(
        f.storage
            .list_equipment_instances(None)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.storage.list_equipment_types().await.unwrap().len(), 1);
}

/// Version history through MCP: an agent lists changes, records a version,
/// diffs, reverts and publishes (propose, then apply); keys follow the
/// configure tier and publishing is for an admin session.
#[tokio::test]
async fn mcp_version_history_tools() {
    let f = fixture().await;
    let cookie = f.admin_cookie();
    let admin = Auth::Cookie(&cookie);
    ok(
        &f.app,
        admin,
        "project_apply_import",
        json!({"yaml": SCREEN_PROJECT}),
    )
    .await;

    let changes = ok(&f.app, admin, "list_changes", json!({"screen_id": "pumps"})).await;
    let rows = changes["changes"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{changes}");
    assert!(
        rows.iter()
            .all(|c| c["source"] == "mcp" && c["operation"] == "import")
    );
    assert!(rows[0].get("before").is_none(), "rows only on request");
    let first_seq = rows
        .iter()
        .map(|c| c["seq"].as_i64().unwrap())
        .max()
        .unwrap();

    let v = ok(
        &f.app,
        admin,
        "create_version",
        json!({"screen_id": "pumps", "message": "as imported"}),
    )
    .await;
    assert_eq!(v["version"]["name"], "v1");
    // An integration key edits the draft; a read-only key cannot read history.
    let (status, _) = send_request(
        &f.app,
        "PUT",
        "/api/v1/screens/pumps/scada-connections",
        Some(&f.integration_key),
        None,
        Some(json!({"items": []})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let e = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "list_changes",
        json!({"screen_id": "pumps"}),
    )
    .await;
    assert!(e.contains("configure"), "{e}");

    let d = ok(
        &f.app,
        admin,
        "diff_versions",
        json!({"screen_id": "pumps", "from": "v1", "to": "draft"}),
    )
    .await;
    assert_eq!(
        d["diff"]["connections"]["removed"][0]["connection_id"],
        "c1"
    );
    assert!(
        d["yaml"]["from"]
            .as_str()
            .unwrap()
            .contains("plc_1/p301a_run")
    );
    assert!(d.get("rows").is_none());

    let r = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "revert_screen",
        json!({"screen_id": "pumps", "object": "c1", "object_type": "connection", "to_seq": first_seq}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let changes = ok(
        &f.app,
        admin,
        "list_changes",
        json!({"screen_id": "pumps", "limit": 1}),
    )
    .await;
    assert_eq!(changes["changes"][0]["operation"], "revert");
    assert_eq!(changes["changes"][0]["source"], "mcp");

    // publish_screen: admin only; a proposal first.
    let resp = call(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "publish_screen",
        json!({"screen_id": "pumps"}),
    )
    .await;
    assert!(resp["error"]["code"].is_number(), "{resp}");
    let proposal = ok(
        &f.app,
        admin,
        "publish_screen",
        json!({"screen_id": "pumps"}),
    )
    .await;
    assert_eq!(proposal["proposal"], true);
    assert_eq!(proposal["needs_approval"], false);
    let (_, st) = send_request(
        &f.app,
        "GET",
        "/api/v1/screens/pumps/design-status",
        None,
        Some(&cookie),
        None,
    )
    .await;
    assert!(st["published"].is_null(), "a proposal publishes nothing");
    let done = ok(
        &f.app,
        admin,
        "publish_screen",
        json!({"screen_id": "pumps", "message": "via MCP", "apply": true}),
    )
    .await;
    assert_eq!(done["status"], "published", "{done}");
    let listed = ok(
        &f.app,
        admin,
        "list_versions",
        json!({"screen_id": "pumps"}),
    )
    .await;
    assert_eq!(listed["versions"][0]["current"], true);
    assert_eq!(
        listed["status"]["published"]["name"],
        done["version"]["name"]
    );
}

#[cfg(feature = "modbus")]
#[tokio::test]
async fn get_device_traffic_is_for_operating_roles() {
    let f = fixture().await;
    let (s, b) = send_request(
        &f.app,
        "POST",
        "/api/v1/modbus-devices",
        None,
        Some(&f.admin_cookie()),
        Some(json!({"id": "plc-9", "name": "PLC", "ip": "127.0.0.1", "port": 1, "registers": []})),
    )
    .await;
    assert!(s.is_success(), "{b}");
    let err = tool_err(
        &f.app,
        Auth::Bearer(&f.api_key),
        "get_device_traffic",
        json!({"device_id": "plc-9"}),
    )
    .await;
    assert!(err.contains("operate the plant"), "{err}");
    let out = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "get_device_traffic",
        json!({"device_id": "plc-9", "errors": true}),
    )
    .await;
    assert_eq!(out["capturing"], true);
    assert_eq!(out["protocol"], "modbus_tcp");
    assert!(out["note"].as_str().unwrap().contains("Capture started"));
    let err = tool_err(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "get_device_traffic",
        json!({"device_id": "nope"}),
    )
    .await;
    assert!(err.contains("no Modbus device"), "{err}");
}

// ── mcp.public: anonymous read-only access for a public demo ──

fn public_config() -> crate::models::McpConfig {
    crate::models::McpConfig {
        instructions: Some("Stop code 31 = jam, 20 = blocked by the next machine.".into()),
        public: crate::models::McpPublicConfig {
            enabled: true,
            ..Default::default()
        },
        ..unlimited()
    }
}

#[tokio::test]
async fn mcp_public_serves_anonymous_callers_with_read_tools_only() {
    let f = guarded_fixture(public_config()).await;

    let (status, resp) = rpc(
        &f.app,
        Auth::None,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    let instructions = resp["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("public read-only demo"),
        "{instructions}"
    );
    assert!(
        instructions.contains("Stop code 31 = jam"),
        "{instructions}"
    );

    let (_, resp) = rpc(&f.app, Auth::None, "tools/list", json!({})).await;
    let mut names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    let mut expected = crate::models::MCP_PUBLIC_DEFAULT_TOOLS.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected);
    for t in resp["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{t}");
    }

    let info = ok(&f.app, Auth::None, "server_info", json!({})).await;
    assert_eq!(info["caller"]["role"], "viewer");
    assert_eq!(info["caller"]["username"], "public");
    assert_eq!(info["caller"]["can_write"], false);
    assert!(info["plant_notes"].as_str().unwrap().contains("blocked"));

    // Every tool that changes something, the admin tools and confirm_action
    // are refused, as are read tools outside the list.
    for tool in WRITE_TOOLS.iter().chain(ADMIN_TOOLS).chain(&[
        "confirm_action",
        "list_flows",
        "get_device_traffic",
        "list_changes",
    ]) {
        let (status, resp) = rpc(
            &f.app,
            Auth::None,
            "tools/call",
            json!({"name": tool, "arguments": {}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["error"]["code"], -32003, "{tool}: {resp}");
    }

    // A credential that is wrong is still refused: public is for no credentials.
    let (status, _) = rpc(&f.app, Auth::Bearer("not-a-key"), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = rpc(&f.app, Auth::XApiKey("not-a-key"), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A real key keeps its own tools.
    let (_, resp) = rpc(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "tools/list",
        json!({}),
    )
    .await;
    assert!(resp["result"]["tools"].as_array().unwrap().len() > expected.len());

    // Bounds: a week of history and too many tags are refused.
    let e = tool_err(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": ["a"], "range": "7d"}),
    )
    .await;
    assert!(e.contains("at most 24 h"), "{e}");
    let e = tool_err(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": ["a", "b", "c", "d", "e", "f", "g", "h", "i"]}),
    )
    .await;
    assert!(e.contains("at most 8 tags"), "{e}");

    // Batches are short and bodies small.
    let batch: Vec<Value> = (0..5)
        .map(|i| json!({"jsonrpc": "2.0", "id": i, "method": "ping"}))
        .collect();
    let (status, _, _) = post_raw(
        &f.app,
        Auth::None,
        &[],
        Some("application/json"),
        Value::Array(batch).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let big =
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": {"pad": "x".repeat(20_000)}});
    let (status, _, _) = post_raw(
        &f.app,
        Auth::None,
        &[],
        Some("application/json"),
        big.to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn mcp_without_public_still_wants_credentials() {
    let f = guarded_fixture(unlimited()).await;
    let (status, _) = rpc(&f.app, Auth::None, "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mcp_public_calls_are_rate_limited_per_client() {
    let mut config = public_config();
    config.public.calls_per_minute = 2;
    let f = guarded_fixture(config).await;
    ok(&f.app, Auth::None, "alarm_summary", json!({})).await;
    ok(&f.app, Auth::None, "alarm_summary", json!({})).await;
    let e = tool_err(&f.app, Auth::None, "alarm_summary", json!({})).await;
    assert!(e.contains("rate limit"), "{e}");
}

#[tokio::test]
async fn mcp_public_cuts_long_lists_to_the_size_limit() {
    let mut config = public_config();
    config.public.max_response_bytes = 4096;
    let f = guarded_fixture(config).await;
    for i in 0..40 {
        ok(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "create_tag",
            json!({"key": format!("padding_tag_number_{i}"), "name": format!("A tag with a fairly long name {i}")}),
        )
        .await;
    }
    let resp = call(&f.app, Auth::None, "list_tags", json!({})).await;
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.len() <= 4096, "{}", text.len());
    let out = &resp["result"]["structuredContent"];
    let cut = &out["cut_to_fit"];
    assert_eq!(cut["field"], "tags", "{out}");
    assert_eq!(cut["total"], 40, "{out}");
    let shown = cut["shown"].as_u64().unwrap();
    assert!(shown > 0 && shown < 40, "{cut}");
    assert_eq!(out["tags"].as_array().unwrap().len() as u64, shown);
    assert_eq!(out["count"].as_u64().unwrap(), shown);
    assert!(cut["note"].as_str().unwrap().contains("more are available"));
    // An answer that fits is not touched.
    let small = ok(&f.app, Auth::None, "list_tags", json!({"limit": 2})).await;
    assert!(small.get("cut_to_fit").is_none(), "{small}");
    assert_eq!(out["truncated"], true);
}

#[tokio::test]
async fn mcp_public_refuses_an_answer_it_cannot_cut() {
    let mut config = public_config();
    config.public.max_response_bytes = 40;
    let f = guarded_fixture(config).await;
    let e = tool_err(&f.app, Auth::None, "alarm_summary", json!({})).await;
    assert!(e.contains("over the public endpoint"), "{e}");
}

/// A day of samples every ~5 s (jittered, so not evenly spaced) with full
/// precision values for `tags` tags of one device: what a busy plant stores.
async fn store_busy_day(f: &Fixture, tags: usize) -> Vec<String> {
    let mut keys = Vec::new();
    for i in 0..tags {
        let key = format!("line_2_machine_{i}_speed");
        ok(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "create_tag",
            json!({"key": key, "name": format!("Line 2 machine {i} speed"), "unit": "bpm",
                   "source_type": "modbus", "device_id": "line2"}),
        )
        .await;
        keys.push(key);
    }
    let now = crate::timeutil::now_secs();
    let mut rows = Vec::new();
    let mut t = now - 24 * 3600;
    let mut n = 0i64;
    while t < now {
        for (i, key) in keys.iter().enumerate() {
            let v = 280.0 + (n as f64 * 0.013 + i as f64).sin() * 17.123_456_789 + 1.0 / 3.0;
            rows.push(("line2".to_string(), t, key.clone(), v));
        }
        n += 1;
        t += 4 + n % 3;
    }
    f.storage.insert_batch(&rows).await.unwrap();
    keys
}

#[tokio::test]
async fn mcp_public_history_is_downsampled_to_fit_the_size_limit() {
    let mut config = public_config();
    config.public.max_response_bytes = 96 * 1024;
    config.public.max_history_keys = 10;
    let f = guarded_fixture(config).await;
    let keys = store_busy_day(&f, 10).await;

    let mut buckets = Vec::new();
    for n in [2usize, 10] {
        for agg in ["sampling", "avg", "minmax"] {
            let resp = call(
                &f.app,
                Auth::None,
                "read_history",
                json!({"keys": &keys[..n], "range": "24h", "agg": agg}),
            )
            .await;
            assert_eq!(resp["result"]["isError"], false, "{n} {agg}: {resp}");
            let text = resp["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.len() <= 96 * 1024, "{n} {agg}: {} bytes", text.len());
            let out = &resp["result"]["structuredContent"];
            for key in &keys[..n] {
                let count = out["data"][key]["count"].as_u64().unwrap();
                assert!(count >= 24, "{n} {agg} {key}: {count}");
            }
            if agg == "sampling" {
                // A day at ~5 s is far more than fits: thinned, and said so.
                assert_eq!(out["downsampled"], true, "{n} {agg}");
                assert!(out["bucket_ms"].as_u64().unwrap() > 1000, "{n} {agg}");
                let note = out["note"].as_str().unwrap();
                assert!(note.contains("96 KB answer limit"), "{note}");
            }
            if agg == "sampling" {
                buckets.push(out["bucket_ms"].as_u64().unwrap());
            }
        }
    }

    // More tags share the same bytes: sparser samples.
    assert!(buckets[1] > buckets[0], "{buckets:?}");

    // The default (avg, 8 min buckets) of 2 tags fits as it is.
    let out = ok(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": &keys[..2], "range": "24h"}),
    )
    .await;
    assert!(out.get("downsampled").is_none(), "{}", out["note"]);
    assert_eq!(out["bucket_ms"], 480_000);

    // A signed-in caller has the larger limit: more detail for the same call.
    let signed_in = ok(
        &f.app,
        Auth::Bearer(&f.api_key),
        "read_history",
        json!({"keys": &keys[..2], "range": "24h", "agg": "sampling"}),
    )
    .await;
    let public = ok(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": &keys[..2], "range": "24h", "agg": "sampling"}),
    )
    .await;
    let count = |o: &Value| o["data"][&keys[0]]["count"].as_u64().unwrap();
    assert!(
        count(&signed_in) > count(&public),
        "{} vs {}",
        count(&signed_in),
        count(&public)
    );
}

#[tokio::test]
async fn mcp_public_history_refuses_only_when_a_minimal_answer_cannot_fit() {
    let mut config = public_config();
    config.public.max_response_bytes = 4096;
    config.public.max_history_keys = 10;
    let f = guarded_fixture(config).await;
    let keys = store_busy_day(&f, 10).await;
    let e = tool_err(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": keys, "range": "24h", "agg": "minmax"}),
    )
    .await;
    assert!(
        e.contains("4 KB answer limit") && e.contains("fewer keys"),
        "{e}"
    );
    // One tag still fits, thinned.
    let out = ok(
        &f.app,
        Auth::None,
        "read_history",
        json!({"keys": &keys[..1], "range": "24h", "agg": "sampling"}),
    )
    .await;
    assert_eq!(out["downsampled"], true);
}

#[tokio::test]
async fn mcp_explain_stop_names_the_stop_its_code_and_the_machine_before_it() {
    let f = guarded_fixture(public_config()).await;
    for (key, name) in [
        ("m1_run", "M1 Filler Running"),
        ("m1_code", "M1 Filler Stop Code"),
        ("m1_speed", "M1 Filler Speed"),
    ] {
        ok(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "create_tag",
            json!({"key": key, "name": name, "source_type": "modbus", "device_id": "filler"}),
        )
        .await;
    }
    for (key, name) in [
        ("m2_run", "M2 Capper Running"),
        ("m2_code", "M2 Capper Stop Code"),
    ] {
        ok(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "create_tag",
            json!({"key": key, "name": name, "source_type": "modbus", "device_id": "capper"}),
        )
        .await;
    }
    // An unrelated pump in another area, with a trip tag, stopped at the same time.
    for (key, name) in [("p9_run", "Pump P-9 Running"), ("p8_trip", "Pump P-8 Trip")] {
        ok(
            &f.app,
            Auth::Bearer(&f.integration_key),
            "create_tag",
            json!({"key": key, "name": name, "source_type": "modbus", "device_id": "pumps"}),
        )
        .await;
    }
    // The line screen holds the two machines, not the pump.
    ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "create_screen",
        json!({"name": "Line"}),
    )
    .await;
    let tags = ok(
        &f.app,
        Auth::Bearer(&f.integration_key),
        "list_tags",
        json!({}),
    )
    .await;
    for t in tags["tags"].as_array().unwrap() {
        if t["key"].as_str().unwrap().starts_with('m') {
            ok(
                &f.app,
                Auth::Bearer(&f.integration_key),
                "add_tag_to_screen",
                json!({"screen_id": "line", "tag_id": t["id"]}),
            )
            .await;
        }
    }
    // Every 5 s for 10 min. The capper jams (code 31) at -300 s, the filler is
    // blocked (code 20) from -280 s; both restart at -200 s.
    let now = crate::timeutil::now_secs();
    let mut rows = Vec::new();
    for t in (now - 600..now).step_by(5) {
        let capper_down = (now - 300..now - 200).contains(&t);
        let filler_down = (now - 280..now - 200).contains(&t);
        let b = |x: bool| if x { 1.0 } else { 0.0 };
        rows.push((
            "capper".to_string(),
            t,
            "m2_run".to_string(),
            b(!capper_down),
        ));
        rows.push((
            "capper".to_string(),
            t,
            "m2_code".to_string(),
            if capper_down { 31.0 } else { 0.0 },
        ));
        rows.push((
            "filler".to_string(),
            t,
            "m1_run".to_string(),
            b(!filler_down),
        ));
        rows.push((
            "filler".to_string(),
            t,
            "m1_code".to_string(),
            if filler_down { 20.0 } else { 0.0 },
        ));
        rows.push((
            "pumps".to_string(),
            t,
            "p9_run".to_string(),
            b(!capper_down),
        ));
        rows.push(("pumps".to_string(), t, "p8_trip".to_string(), 1.0));
        rows.push((
            "filler".to_string(),
            t,
            "m1_speed".to_string(),
            if filler_down { 0.0 } else { 280.0 },
        ));
    }
    f.storage.insert_batch(&rows).await.unwrap();

    let out = ok(
        &f.app,
        Auth::None,
        "explain_stop",
        json!({"query": "filler", "hours": 1}),
    )
    .await;
    assert_eq!(out["machine"]["running_tag"], "m1_run", "{out}");
    assert_eq!(out["run_log"]["stops"], 1, "{out}");
    let stop = &out["stops"][0];
    assert_eq!(stop["duration_secs"], 80, "{stop}");
    assert_eq!(stop["ongoing"], false);
    let code = stop["reason_tags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "m1_code")
        .unwrap();
    assert_eq!(code["before"], 0.0);
    assert_eq!(code["during"], 20.0);
    let capper = &stop["other_machines_stopped"][0];
    assert_eq!(capper["name"], "M2 Capper", "{stop}");
    // Only the line's machines: the pump on no shared screen is left out.
    assert_eq!(
        stop["other_machines_stopped"].as_array().unwrap().len(),
        1,
        "{stop}"
    );
    assert_eq!(out["machine"]["name"], "M1 Filler");
    assert_eq!(capper["stopped_secs_before"], 25, "{stop}");
    assert_eq!(capper["code_at_stop"]["value"], 31.0, "{stop}");
    let summary = out["summary"].as_str().unwrap();
    assert!(
        summary.contains("M2 Capper") && summary.contains("code 31"),
        "{summary}"
    );
    assert!(out["plant_notes"].as_str().unwrap().contains("jam"));

    let e = tool_err(
        &f.app,
        Auth::None,
        "explain_stop",
        json!({"query": "nothing-like-this"}),
    )
    .await;
    assert!(e.contains("M1 Filler Running"), "{e}");
}
