# AI engineering track: build a whole plant with an agent

Goal: an AI agent (Claude Code, any MCP client, or the built-in copilot) engineers a complete Voltrus SCADA project from the documents a project starts with (I/O list, PLC tag export, P&ID description, datasheets), tests it against a simulator, and hands an engineer a reviewed plan to apply. Engineering hours are the main cost of a SCADA project in WinCC OA, Ignition and AVEVA; this is where Voltrus can be far ahead.

Companion to [winccoa-comparison.md](winccoa-comparison.md). Status as of 2026-11-24; file paths are evidence.

## What already exists

| Capability | Where | Notes |
|---|---|---|
| Whole project as text (`voltrus-project/1`) | `src/project_yaml/`, [project-format.md](../project-format.md) | Devices for all 7 protocols, tags with limits/alarms/ISA-18.2 delays/write policy, screens (grid, canvas, 3D, 2D mimic with equipment and connections), flows, scripts, recipes, notifications, reports, templates, equipment templates. Natural keys, so files diff and merge. |
| Plan / apply import | CLI `voltrus project export|import --dry-run|validate`; MCP `project_plan_import`, `project_apply_import`, `project_export_yaml` | The dry-run plan is the review step an AI workflow needs. |
| MCP server, 33 tools | `src/mcp/tools/*`, [mcp.md](../mcp.md) | Same handlers and write policy as REST; integration keys for writes; attributable per key. Device creation over MCP is Modbus only (`create_modbus_device`); other protocols go through project import. |
| In-app AI copilot with proposals | `src/ai_copilot/`, `src/api/ai_copilot/` | Datasheet text → register map; description → dashboard layout; alarm thresholds per device type; tag rename to the naming convention; description → flow rule. Proposals are listed, approved, rejected, applied. IPs are scrubbed from prompts. |
| Equipment templates | table `equipment_templates` (`src/storage/schema/tables.rs`) | Already carry `tag_template`, `alarm_template`, `dashboard_template`, `flow_template` per equipment type and industry. |
| Device templates and catalog | `src/device_templates/`, MCP `instantiate_device_template`, `import_catalog_template` | Reuse per device model. |
| Simulation | `sim_profiles`, `scenarios/*/plant-sim.py`, protocol simulators in `src/bin/` | Enough to run a test loop. |

So the base is a real advantage: WinCC OA has text project files and an ASCII import, but no plan/diff/apply review and no agent interface.

## Gaps, ranked (value ÷ effort)

1. **Importers for real project inputs (L, highest value).** I/O list (CSV/XLSX with tag, description, address, type, range, units, alarm limits), Siemens TIA Portal tag table export, Rockwell L5X tags, generic Modbus map tables. Each produces one `voltrus-project/1` plan, never direct writes. Deterministic parsers first; the AI only fills gaps (units, ranges, naming). Today `csv_import` and `asset_import` cover data and assets, not engineering.
2. **Equipment types as the unit of engineering (M).** Grow `equipment_templates` so one type carries tags (with address offsets), alarms, a faceplate, a mimic symbol and its flows/interlocks, and instances are one line: `P-101A: {type: Pump, device: wtp, base: 4}`. Add `equipment_instances` to the project format, expanded at plan time. This is the WinCC OA datapoint-type idea expressed our way, and it shrinks what an agent has to write by ~10×.
3. **Screens from a process graph (M).** The project describes the flow (`intake → coagulation → … → distribution`, with equipment on each edge); the server lays out the 2D mimic (layered left-to-right layout, symbol per equipment type, auto-routed lines). The agent edits the graph, not pixel positions. The 2D mimic model already stores equipment and connections, so this is a layout engine plus a generator.
4. **Test loop and commissioning report (M).** `voltrus project test <dir>`: start the project against simulators (or a live device in read-only mode) and run assertions from a `tests.yaml` (tag reads within N s and in range; writing a fault makes alarm X active; interlock blocks command Y; flow Z fires). Output JUnit/Markdown. Plus `render_screen` (MCP and CLI) returning a PNG of each screen so the agent can look at what it built. This turns AI engineering into an engineer–test–fix loop and gives customers a FAT/SAT-style report.
5. **Full MCP coverage (S–M).** Device creation for every protocol, alarm/historian/write-policy config, users/roles (admin-only), equipment instances, `project_diff` (current vs proposed), `project_rollback` to a config snapshot. Every write tool returns the plan it applied.
6. **Offline engineering (M).** `voltrus mcp --stdio --project ./site` and `voltrus project lint|diff|test` on a folder with no running server, so an agent can engineer at the desk and the result is deployed later with `import`. Same validation code as the server.
7. **Guardrails as the default for AI keys (S).** Keys with role `integration` and a new `ai` flag: writes only through proposals or plan/apply, never live process writes unless the write policy allows that tag; every change attributed in the audit trail with the prompt id; one-click rollback. Most pieces exist; make them the default path.
8. **Packaged method (S).** A "Voltrus engineering" skill/prompt pack shipped with the server (`/mcp` prompts or a docs page): I/O list → equipment types → devices → instances → alarms (ISA-18.2 rationalisation) → screens from graph → tests → plan review. Include the WTP scenario as the worked example.

## Benchmark to publish

Same plant, two tools: the WinCC OA water plant being built in `~/winccoa-eval/lab` (see its `docs/WTP.md` for the engineering effort observed) versus Voltrus engineered by an agent from the 46-tag I/O list of `scenarios/wtp-hmi`. Measure wall-clock time, number of human interventions, and test results. Publish only measured numbers, with the method, on voltrus.id/compare. Do not publish WinCC OA screenshots of Siemens sample content; our own WTP project screenshots and timing are fine to describe in words.

## Milestones

Durations are rough estimates for one developer with agents, not commitments.

1. **AI-ready core (2–3 weeks):** gaps 5, 7, 8 and `project diff`; agent can engineer WTP from YAML by hand-fed I/O list.
2. **Engineering from documents (4–6 weeks):** gap 1 (I/O list + TIA + L5X) and gap 2 (equipment types and instances).
3. **Closed loop (4 weeks):** gaps 3, 4, 6; publish the benchmark.
