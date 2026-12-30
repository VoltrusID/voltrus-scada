# MCP server

The Voltrus server speaks the [Model Context Protocol](https://modelcontextprotocol.io)
at `POST /mcp`, so an AI client (Claude Desktop, Claude Code, any MCP client) can
inspect and configure the SCADA through tools. It is part of the server process,
not a separate binary, and is on by default (Cargo feature `mcp`; build with
`--no-default-features` and pick the protocols you want to leave it out).

- Transport: MCP Streamable HTTP, stateless. Every JSON-RPC request is answered
  in the HTTP response as `application/json`. There are no sessions and no
  server-initiated stream, so `GET /mcp` and `DELETE /mcp` answer 405.
- Protocol revisions: `2025-06-18` (preferred), `2025-03-26`, `2024-11-05`.
- Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Resources and prompts
  are not offered.
- The tools call the same handlers as the REST routes, so validation (naming
  convention, register parsing), write policy and side effects (poller start,
  asset sync, flow reload, WebSocket pushes) are identical to the web client.

## Connect

### 1. Create an API key

A read-only key is enough for dashboards and Q&A. To let the agent change things
create an **integration** key (as an admin, in the web UI's API keys page or over REST):

```bash
curl -s -X POST http://localhost:3000/api/v1/api-keys \
  -H "Content-Type: application/json" -b "voltrus_token=<admin session>" \
  -d '{"name": "claude", "role": "integration"}'
# {"ok":true,"id":3,"name":"claude","key":"3f9c...","warning":"Save this key now"...}
```

The key is shown once. Roles: `api` is read-only, `integration` may also call
write tools. A key's `permissions` can narrow it further: an integration key
created with `"permissions": "[\"read\"]"` stays read-only; leave it empty
(`[]`) or include `"write"` for an agent that changes things. Admin and demo logins work too (cookie), but an agent should hold a
key of its own so its actions are attributable and revocable.

### 2. Add the server to the client

**Claude Code**

```bash
claude mcp add --transport http voltrus http://localhost:3000/mcp \
  --header "X-API-Key: <key>"
# or, with a bearer token:
claude mcp add --transport http voltrus http://localhost:3000/mcp \
  --header "Authorization: Bearer <key>"
claude mcp list
```

**Claude Desktop** (`claude_desktop_config.json`; Desktop reaches remote HTTP
servers through the `mcp-remote` bridge):

```json
{
  "mcpServers": {
    "voltrus": {
      "command": "npx",
      "args": [
        "-y", "mcp-remote", "http://localhost:3000/mcp",
        "--header", "X-API-Key:${VOLTRUS_API_KEY}"
      ],
      "env": { "VOLTRUS_API_KEY": "<key>" }
    }
  }
}
```

Newer Claude Desktop versions can also add it as a custom connector from
Settings, using the URL and an `Authorization: Bearer <key>` header.

**Other clients**: point them at `http://host:3000/mcp` and send the key as
`X-API-Key: <key>` or `Authorization: Bearer <key>`.

**Try it by hand**

```bash
KEY=<key>
curl -s http://localhost:3000/mcp -H "X-API-Key: $KEY" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
curl -s http://localhost:3000/mcp -H "X-API-Key: $KEY" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_live_values","arguments":{}}}'
```

Behind a reverse proxy use the public `https://` URL, and terminate TLS there:
the key travels in a header.

## Tools

Read tools work with any authenticated principal. Operate tools need the
`operator`, `admin`, `demo` or `integration` role (the REST operator routes'
rule); write tools need the `admin`, `demo` or `integration` role (the rule
the REST configuration routes use); for a read-only key they fail with
JSON-RPC error `-32003`. When an add-on edition wants an action signed
electronically, MCP calls of it are refused: an agent cannot sign (see
[edition-hooks.md](edition-hooks.md#electronic-signatures)). Tools marked
**admin** are for a signed-in admin session only, the rule the REST routes behind
the admin guard use: API keys and integration keys get `-32003` and a message
saying so.

| Tool | Access | What it does |
| --- | --- | --- |
| `server_info` | read | Version, uptime, licence tier, who you are, headline counts. |
| `list_devices` | read | Devices with live status; `id` returns one Modbus device with its registers. |
| `create_modbus_device` | write | Add a Modbus TCP device with its register map and start polling. |
| `delete_device` | write | Delete a Modbus device and stop its poller. |
| `get_device_traffic` | read (operate roles) | A Modbus device's recent requests and responses, decoded with Wireshark field names, paired with latency, errors explained, mapped to tags; filters by function, errors, address range. The first call starts a 10-minute capture. See [traffic.md](traffic.md). |
| `list_tags` | read | Tags with limits and source config; filter by screen, device, type, text. |
| `create_tag` | write | Create a tag (limits, source type and config, device, path, alarm delays). |
| `update_tag` | write | Change any tag field, for example limits. |
| `delete_tag` | write | Delete a tag. |
| `read_live_values` | read | Current values from the live cache with status against limits. |
| `read_history` | read | Trend data by key and preset range or `from`/`to`, `avg`/`minmax`/`sampling`. |
| `list_alarms` | read | Alarms by status and priority. |
| `acknowledge_alarm` | operate | Acknowledge an alarm, attributed to the caller. |
| `alarm_summary` | read | Active counts by severity, shelved, last 24 h, mean acknowledge time. |
| `explain_stop` | read | Why a machine stopped: its stops in the last `hours` (running tag 1 → 0), each with duration, the device's stop code / fault / state tags before and during, the other machines already stopped at that moment (with their codes) and the alarms around it; plus a run log (stops, downtime, running share). `query` names the machine, or `tag` gives its running tag. |
| `list_screens` | read | Screens (dashboards). |
| `create_screen` | write | Create an empty screen. |
| `add_tag_to_screen` | write | Place a tag on a screen. |
| `list_flows` | read | Automation flows (nodes as the v2 graph). |
| `flow_node_types` | read | The node and trigger catalogue: fields, output ports, side effects. |
| `create_flow` | write | Create a flow (trigger plus a node pipeline or a v2 graph of nodes and edges); validated first, disabled by default. See [flows.md](flows.md). |
| `test_flow` | write | Dry-run a flow definition on a sample payload: per-node trace, nothing written or sent. |
| `start_flow` / `stop_flow` | operate | Enable or disable a flow. |
| `write_tag` | operate | Queue a setpoint write through the tag's write policy. The command records `origin: mcp`, so the command panel shows it as sent through MCP. |
| `get_command_status` | read | Outcome of a queued write. |
| `confirm_action` | write | Carry out a call another tool proposed, given its confirmation token. |
| `list_device_templates` | read | Search the device template library (`q`, `manufacturer`, `protocol`, `source`). |
| `get_device_template` | read | One template in full: defaults, registers or objects, quirks. |
| `instantiate_device_template` | write | Create a device from a template (name, ip, optional overrides) and start polling it; `linked: true` makes a Modbus device follow the template ([device-templates.md](device-templates.md#linked-devices)). BACnet needs an admin login, as on the BACnet routes. |
| `save_device_as_template` | write | Save an existing device and its registers or objects as a local template. |
| `list_template_catalog` | read | List the public template catalog the server is configured to use. Takes no URL. |
| `list_equipment_types` | read | Equipment types (tag roles and key patterns, limits, alarms, faceplate, symbol, bindings) with `instance_count`; `library: true` lists the starter types. See [equipment-types.md](equipment-types.md). |
| `create_equipment_type` | write | Define a type (`type`), or install a starter one (`from_library`, with its faceplate). |
| `update_equipment_type` | write | Change a type; every instance follows. Dry run by default: lists each affected instance with the tags created or updated (and which fields), registers, flows and widgets; `dry_run: false` saves. |
| `instantiate_equipment` | write (destructive) | One line per piece of equipment: `{name, type, device}` binds existing tags by key pattern; `base` on a Modbus device creates the missing registers and tags; `overrides` per role. A dry run unless `dry_run: false`: it can change existing tags (limits, alarms, write policy) and flows, and `changes` lists each attribute before and after. |
| `list_equipment_instances` | read | Instances with the tag of every role (`resolved.roles`: key, ref, tag id, status). |
| `list_changes` | read (configure roles) | The change log of a screen (or of the project objects with `screen_id: ""`): who (user, key, MCP, import…), when, what, batch; filter by object, type, user; `include_rows` for before/after. See [version-history.md](version-history.md). |
| `list_versions` | read (configure roles) | A screen's named versions (status, current) and its publish status: head seq, published version, changes since. |
| `create_version` | write | Record the screen's draft as a named version with a message. Changes nothing operators see. |
| `diff_versions` | read (configure roles) | Compare two states (`draft`, `published`, `seq:<n>`, a version): added, removed, changed fields per object, and both as project YAML. Default: published → draft. |
| `revert_screen` | write (destructive) | Put a screen or some objects back to an earlier state (`to`, `to_seq`, `object`, `objects`), written as new changes; a removed widget takes its connections along, a connection whose widget is gone is refused unless that widget is restored too. Draft only. |
| `publish_screen` | **admin** | Make the draft (or a version) what operators see. Propose first (the diff, whether approval is needed, and the `base_seq` it was read at), then `apply: true` with that `base_seq` (refused when the draft changed since); with approval required it files a request an administrator approves in the Designer (not from an API key). An edition that wants publishing signed refuses MCP. |
| `import_catalog_template` | **admin** | Download a catalog template, check its sha256 and store it. Takes no URL. |
| `project_export_yaml` | **admin** | The whole configuration as one `voltrus-project/1` YAML document (secrets as `${ENV}` references); `published: true` writes each screen's published rows. |
| `project_plan_import` | **admin** | Dry run of a project import: what would be created, updated and deleted. Writes nothing. |
| `project_apply_import` | **admin** | Import a project (`mode` merge or replace) in one transaction, after a rollback snapshot. Screens change as drafts; `publish: true` also publishes the screens it touched (refused while publishing is off; publish requests when approval is required; refused where the edition wants it signed). Logged in the design history as source `mcp`. |

`write_tag`, `delete_device`, `delete_tag` and `project_apply_import` ask for
confirmation first (see [Guardrails](#guardrails)), and `confirm_action` carries
out what they proposed.

Every tool publishes a JSON Schema (`inputSchema`) with `additionalProperties:
false`, and returns structured JSON (`structuredContent`, mirrored as text).
Mistakes in the arguments or refusals by the server (write policy, naming
convention, unknown ids) come back as a result with `isError: true` and a message
the model can act on; they are not HTTP failures.

Device templates are known hardware: an agent finds one with
`list_device_templates`, creates the device with `instantiate_device_template`
and then tags its registers with `create_tag`. See
[device-templates.md](device-templates.md). The catalog tools only ever use the
catalog URL configured on the server; the model cannot supply one.

The project tools work on [the YAML project format](project-format.md). Export
and import cover every device, tag, screen and flow, so they are admin-only even
though `project_export_yaml` only reads. The intended order is
`project_export_yaml`, edit, `project_plan_import`, review the plan with the
user, `project_apply_import`; `replace` mode deletes whatever the document does
not list.

A Modbus register becomes a tag only through `create_tag` with
`source_type: "modbus"`, `device_id` = the device id and `key` = the register
name, exactly as in the web UI.

### Example session

> "Add the PLTS meter at 10.0.0.21, register voltage at 40001 (float32), show it
> on a new screen with a warning at 240 V."

The agent calls `create_modbus_device`, `create_tag` (`warn_val: 240`),
`create_screen`, `add_tag_to_screen`, then `read_live_values` to confirm the
value arrives.

## Guardrails

Set in the `mcp:` section of `config.yaml`; every setting is optional.

```yaml
mcp:
  read_only: false               # true: hide and refuse every write tool
  require_confirmation: true     # true (default): write_tag + destructive tools; "all"; false
  confirmation_ttl_secs: 300
  calls_per_minute: 60           # per credential; 0 = unlimited
  writes_per_minute: 10
```

**Read-only mode.** With `read_only: true`, `tools/list` offers only the read
tools and any write or admin-write call (and `confirm_action`) is refused with
JSON-RPC error `-32003`. An admin can also switch it at runtime without a
restart:

```bash
curl -s -X PUT http://localhost:3000/api/v1/settings/mcp -b "voltrus_token=<admin session>" \
  -H "Content-Type: application/json" -d '{"read_only": true}'
curl -s http://localhost:3000/api/v1/settings/mcp -b "voltrus_token=<admin session>"
```

When the config file sets it, the runtime switch cannot turn it off (409).

**Two-step confirmation.** By default `write_tag` and the tools that delete or
overwrite configuration (`delete_device`, `delete_tag`, `project_apply_import`)
do nothing on the first call. They return a normal result (`isError: false`)
whose `structuredContent` is a proposal:

```json
{
  "status": "confirmation_required",
  "tool": "write_tag",
  "arguments": {"tag_id": 12, "value": 42},
  "summary": "Write value to a tag: tag_id = 12, value = 42 (tag \"Valve 1\", key valve)",
  "confirmation_token": "Q3n...",
  "expires_in_secs": 300
}
```

The agent shows the summary to the user and, once they agree, calls
`confirm_action` with `{"token": "..."}`, or repeats the identical call with
`confirmation_token` added (the schemas of these tools list that property).
Tokens are single use, expire after `confirmation_ttl_secs`, and only the
credential that received one can redeem it; the role is checked again when it
is redeemed. `require_confirmation: "all"` extends this to every write tool;
`false` turns it off. Proposals are audit-logged as `mcp:<tool>:proposed`.

**Rate limits.** Each credential (API key or user) has a token bucket of
`calls_per_minute` tool calls, and of those at most `writes_per_minute` calls
that change something (a proposal counts as a call, its confirmation as a
write). Over the limit, the call returns `isError: true` with
"rate limit reached ... retry in N s". Refused calls do not use up the budget.
These limits are on top of the server's global per-IP rate limiter.

## Plant notes

`mcp.instructions` is free text about the plant for the AI client: what the
areas are, what a stop code or a state number means, which tags matter. It is
added to the `initialize` instructions and returned by `server_info` (and
`explain_stop`) as `plant_notes`, so a model can turn "stop code 31" into
"jam". At most 4000 characters.

```yaml
mcp:
  instructions: |
    Line 2 is a PET bottle line: M1 filler, M2 capper, M3 labeller, M4 case packer.
    Stop codes: 0 running, 10 starved, 20 blocked by the next machine, 31 jam, 32 out of material.
```

## Public read-only endpoint

For a public demo, `mcp.public` lets anyone use `/mcp` without signing up:

```yaml
mcp:
  public:
    enabled: true
    calls_per_minute: 20      # per client IP address
    max_concurrent: 4         # public calls running at once, all clients together
    max_response_bytes: 98304 # answers are sized or cut to fit (see Limits)
    max_history_hours: 24     # longest read_history / explain_stop window
    max_history_keys: 8       # tags per read_history call
    max_list_rows: 100        # list_tags / list_alarms limit
    # tools: [...]            # default: server_info, list_screens, list_devices, list_tags,
                              # read_live_values, read_history, list_alarms, alarm_summary, explain_stop
```

- **Who.** A request with no credentials at all (no `X-API-Key`, no
  `Authorization` header, no session cookie) is served as the anonymous user
  `public` with the `viewer` role. A request with credentials is authenticated
  as before, so a wrong key is still 401 and a real key keeps its own tools.
- **What.** Only the tools in `tools` that read are offered and callable; a
  write tool is never public, even when listed. Everything else, and
  `confirm_action`, is refused with `-32003`. Viewer rules apply on top, so
  device addresses and host names are hidden, and every public answer also has
  its `ip`, `port`, `host`, `hostname`, `endpoint`, `url`, `broker` and
  `*_by` (usernames) fields removed.
- **Limits.** Tool calls per client address (`calls_per_minute`, a token
  bucket; the client address follows `trusted_proxy`), calls running at once
  (`max_concurrent`, a caller waits up to 3 s for a slot), history windows and
  tag counts, list lengths, answer size, a 16 KB request body and batches of at
  most 4 messages. Answers fit `max_response_bytes` (the JSON of the result):
  `read_history` thins its series until they fit (`downsampled`, `bucket_ms`
  and a `note` say so), and a list answer that is too long (tags, alarms, live
  values) keeps as many leading entries as fit, with `cut_to_fit` (`field`,
  `shown`, `total`, a note that more are available). Only an answer that
  cannot be thinned or cut is refused with a hint to narrow the call. The server's global per-IP limiter applies as well, and
  so do the history limits of the `viewer` role (`history.roles.viewer`,
  [historian.md](historian.md#query-limits)): `read_history` shares the
  role's slots and point budget with signed-in viewers.
- **Clients.** It works as a remote connector with no authentication: Claude
  (Settings → Connectors → Add custom connector, URL only), ChatGPT (developer
  mode connector, no authentication), `claude mcp add --transport http demo
  https://host/mcp`, Cursor (`"url": "https://host/mcp"`).

Leave it off on a real plant: anyone who can reach the URL can read every tag
in the list. Use it on a demo or a public read-only showcase only.

## Security

- **Same authentication as REST.** `X-API-Key`, `Authorization: Bearer <api key>`
  or a session cookie. A wrong key is 401 (and counts toward intrusion
  detection); no credentials is 401 with `WWW-Authenticate: Bearer`. The global
  rate limiter, 1 MB body limit and security headers apply to `/mcp`.
- **Least privilege.** Admin-only operations (users, roles, API keys, licence,
  security settings, backups) have no tool. The exceptions are the whole-project
  tools and `import_catalog_template`, which are callable only with an admin
  session: an `integration` key is refused with `-32003` even though it may write.
  An `integration` key can do what the
  operational REST routes allow: change devices, tags, screens, flows, and write
  setpoints. Treat it like an operator login; give read-only agents an `api` key.
  Revoke it from the API keys page when the agent is done.
- **Writes to the plant are policy-gated.** `write_tag` runs the tag's write
  policy: tags are not writable until an operator enables it, and range,
  deadband, rate limit and reason requirements are enforced. Tool descriptions
  tell the model to write only on explicit instruction, but the policy is the
  control, not the prompt.
- **Audit.** Every write tool call, and every call of an admin tool (including
  `project_export_yaml` and the dry run), is logged to the audit log with the
  principal (`api_key:<id>` or the username), the tool, the argument names and
  the outcome; refused calls are logged as `mcp:<tool>:denied`. The underlying
  handlers add their own entries as for REST. Argument values are not logged.
- **Prompt injection.** Tag names, alarm messages and device names are data an
  attacker with write access could shape. An agent that can write should be
  supervised: keep `require_confirmation` on so setpoint writes and deletions
  need the user's agreement, prefer clients that also ask per tool call, and use
  a read-only key or `read_only: true` for unattended analysis.
- **Browsers.** A request with an `Origin` header must come from the server's own
  host or a configured `cors_origin`, otherwise 403 (DNS-rebinding protection the
  MCP transport requires), and POST bodies must be `Content-Type:
  application/json`. Non-browser MCP clients send no `Origin` and are unaffected.

## Extending

Tools live in `src/mcp/tools/*.rs`. A module returns a `Vec<Tool>` (name,
description, input schema, access level `Read`, `Write`, `AdminRead` or
`AdminWrite`, async function) and is listed in
`mcp::tools::registry()`. Call the existing axum handler through
`from_handler(...)` so a new tool inherits the REST route's validation and
behaviour instead of copying it.
