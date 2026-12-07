# Voltrus SCADA Studio

Status: design note, 2026-12-06. Phases 1 and 1b and Spec → SCADA are built, released in v0.55.0 (see [Phases](#phases) and
[README-native.md#studio](../native/README-native.md#studio)).

**Studio is the engineering workstation for Voltrus SCADA.** An engineer
downloads one native app (`voltrus-native`, GPUI), opens or creates a
project folder and builds the whole SCADA project on their own computer:
devices, tags, alarms, screens, flows. They test it against simulated
devices, then push it to the real server with a reviewed diff. There is no
server to install, as with AVEVA InTouch WindowMaker, WinCC (TIA Portal) or
Ignition Designer.

Studio adds no new format, no new endpoint and no new editor. It is the
existing pieces put in the right order:

| Piece | Already built | What Studio adds |
|---|---|---|
| Native console and Designer | `native/` ([README-native.md](../native/README-native.md), [native-designer.md](native-designer.md)): Data Manager (devices of all protocols, tags, recipes, users), mimic editor with the ISA-101 library, dashboards, trends, alarms | A start screen with *New project* and *Open project*, a project bar, *Save to files*, *Deploy* |
| Local runtime | Local station mode: `voltrus station init`, `voltrus service run --dir` | The same server run as a child process of the app, per project folder, only while the project is open |
| Project as text | `voltrus-project/1` ([project-format.md](project-format.md)): directory layout, natural keys, stable ordering, secrets as `${ENV}` refs, validate, dry-run plan, merge/replace | The project folder *is* the export; the runtime database is a cache of it |
| Deploy | `POST /api/v1/project/import?dry_run=…` on every server, snapshot before a real import | The plan shown in the app, a pre-deploy snapshot of the target kept in the project, one-click rollback (Pro) |
| Simulation | Device simulation mode in the poller, protocol simulators in `src/bin/` and in Voltrus Tools | A *Simulate devices* run mode that never leaks into the project files |
| AI | Copilot proposals (`src/ai_copilot/`), MCP tools ([mcp.md](mcp.md)), Connect AI register mapping (console `/api/connect/ai`, Tools Pro) | Engineering prompts that produce a project plan, reviewed like any other import |

## Run modes

One download, one app. The app ships with the server binary inside it
(`Contents/MacOS/voltrus` in the macOS bundle, `voltrus.exe` beside the
console on Windows), which the station setup already relies on.

1. **Studio (default for engineering): managed runtime, on demand.** Opening
   a project folder starts `voltrus service run --dir <project>/.voltrus` as a
   child process on a free loopback port. Closing the project or quitting the
   app saves the files (at most 90 s) and stops it (at most a 5 s grace,
   then killed); while a close runs the sign-in card shows the step and the
   seconds, and offers *Force close* after 5 s. Nothing is installed, no service is registered, no admin
   rights are needed, and two projects can be open in two windows on two
   ports. The runtime account is an admin of that runtime only (the folder is
   private to the engineer's OS account), so the Designer and every
   Data Manager section are available without a sign-in.
2. **Station (chosen explicitly): permanent local service.** What exists
   today: `station init`, `service install`, `service start`, for a PC that is
   itself the plant's HMI. Studio can promote a project to the station
   (deploy to `127.0.0.1` with the same diff flow).
3. **Client: sign in to a remote server.** The existing sign-in card. Studio's
   *Deploy* uses the same client code to talk to the target server.

Embedding the server as a library inside the GPUI process was considered and
rejected for now: it doubles the console's build graph, ties a GPU driver
crash to the runtime, and the child process is already how the station works.
The child is cheap (one Rust binary, SQLite inside, starts in well under a
second).

## The project as files

```
my-plant/
  project.yaml               manifest: format voltrus-project/1
  devices/modbus/<id>.yaml   one entity per file (all protocols)
  tags/<device>.yaml
  screens/<id>.yaml   flows/<id>.yaml   scripts/<name>.yaml   ...
  .gitignore                 ".voltrus/"
  .voltrus/                  runtime cache, never committed
    config.yaml  data.db  logs/  station.toml  runtime.pid
    files.fingerprint        fingerprint of the files last loaded or saved
    backups/<time>.yaml      what the runtime held before changed files were loaded
    deploys/<host>/<time>.yaml   the target's project before each deploy
```

* **Files are the source of truth; the database is a cache.** On open, Studio
  fingerprints the project files. If they changed since the runtime last
  loaded or wrote them (a `git pull`, a hand edit, a teammate's branch), the
  runtime's current state is first exported to `.voltrus/backup-<time>.yaml`
  and the files are imported with `--mode replace`. Otherwise the runtime
  starts as it was, history included.
* **Save to files** runs `voltrus project export <project>` against the
  runtime: the directory layout, one entity per file, keys sorted, so a change
  to one tag is a one-line diff. Studio also saves on close.
* Git is the engineer's: branches, pull requests, blame and review all work on
  plain YAML, and the JSON Schema gives editor completion. Secrets never reach
  the files (`${VOLTRUS_…}` references, [project-format.md#secrets](project-format.md#secrets)).
* Runtime state never reaches the files: telemetry, alarms, audit, users and
  the simulation switch below.

## Offline commissioning

The point is to test screens, alarms, trends, flows and write policies with
no plant.

* **Phase 1, built in:** *Simulate devices* restarts the runtime with
  `simulate_devices: true` in `.voltrus/config.yaml`. Every Modbus device is
  then fed by the poller's simulator instead of the network, one waveform per
  register (phase and period differ per register, coils toggle), scaled into
  the tag's range where it has one. The setting lives in the runtime config,
  not the project, so it can never be deployed by mistake.
* **Phase 2, protocol level:** the Voltrus Tools simulator crates
  (`voltrus-explorers/apps/voltrus-tools`, GPL-3.0, compatible with the
  AGPL core) for Modbus, OPC UA, MQTT, S7, BACnet and the rest, started by
  Studio from the project's own device definitions on loopback ports. The
  runtime polls them through the real drivers, so addressing, byte order,
  scaling and quality are tested too. Scenario scripts (ramp, trip, comms
  loss) drive alarms. Studio shows the sim next to the plant.
* **Phase 3, test loop:** `tests.yaml` in the project (a tag reads in range
  within N s, forcing a fault raises alarm X, an interlock blocks command Y),
  run by Studio or CI, with a FAT-style report (gap 4 of
  [research/ai-engineering.md](research/ai-engineering.md)).

## Inspections: the playbooks, enforced

Voltrus makes best practice the easy path for system integrators: the
engineering playbooks (Modbus addressing, alarm philosophy, tag naming, FAT/SAT,
OT segmentation; discussed on https://forum.voltrus.id) are defaults in a new
project and checks in Studio, the way an IDE inspects code.

**One implementation:** `voltrus project inspect <PATH> [--config CONFIG]
[--json] [--strict]` (`src/project_yaml/inspect.rs`). Studio runs it on open, after
every save and on demand; CI can run it with `--strict` to fail on errors. Each
finding has a rule, a severity (error, warning, info), where it is
(`tags[tank/level]`), what is wrong and, where one is safe, a **quick fix**: the
entity with the fix applied, imported into the runtime in merge mode and saved
to the files, so a fix is a normal, reviewable change. **Suppression only with a
reason**, kept in the project (`playbook/inspections.yaml`, reviewed in git like
code); a suppression without one is itself an error.

| Rule | Severity | Checks | Quick fix | Phase |
|---|---|---|---|---|
| `alarm-deadband-zero` | warning | analog alarm (span not 0..1) with no deadband | deadband = philosophy % of span | 1 |
| `alarm-chatter-no-on-delay` | warning | alarm chattered (`alarm_chatter::CHATTER_PER_HOUR` in an hour, last 24 h) with no on-delay | on-delay from the philosophy | 1 (runtime) |
| `alarm-critical-share` | warning | more than N % of the alarm limits are critical | (AI, Pro) | 1 |
| `alarm-standing` | warning | an alarm active for more than 24 h | | 1 (runtime) |
| `alarm-shelved-no-expiry` | error | shelved with no expiry | | 1 (runtime) |
| `modbus-word-order` | warning | 32/64-bit points read with the default word order, not confirmed (suppress with the reason once checked) | | 1 |
| `modbus-modicon-address` | error / warning | a Modicon number (≥ 30001 / 40001) in a 0-based offset field (error), or as a legacy reference (warning) | 0-based offset and area | 1 |
| `service-all-interfaces` | warning | the server listens on 0.0.0.0 | | 1 (runtime) |
| `tag-naming` | info | a tag key (or name: `applies_to`) outside `tag-naming.yaml`'s pattern | the rename wizard (web and native) proposes names to that rule | 1 check, 2 wizard |
| `alarm-no-action-text` | warning | alarm with no operator action (`alarm.action`, shown first in the alarm sheet) | (AI, Pro) | 2 |
| `modbus-register-overlap` | error | two registers of one area overlap (a wrong width or a 1-based address) | | 2 |
| `modbus-scale-unit` | warning | the tag's unit carries a scale (`0.1 A`, `x10 kWh`) while the register's scale is 1 | scale on the register, the unit without it (two entities, one import) | 2 |
| `service-default-credentials` | error | an account still on its generated password, or with its name as password, on a server other computers reach | | 2 (runtime) |
| `protocol-no-tls` | warning / error | an OPC UA session with security none; the built-in MQTT broker (no TLS; error without authentication); the HA link without TLS | | 2 |

Runtime rules need the project's runtime (Studio passes `--config`); the others
read only the files. A poll request never spans a gap between registers (the
Modbus poller only merges registers that touch), so the playbook's "poll group
across a gap" check is the overlap check here.

**Project templates.** A new project starts with `playbook/`:
`alarm-philosophy.yaml` (default deadband %, chatter on-delay, most critical %,
standing hours) and `tag-naming.yaml` (a pattern and its description), both
commented, plus an empty `inspections.yaml`. The import leaves `playbook/` alone
(it is the project folder's, not the server's), and editing it does not reload
the runtime. Phase 2: the TagRenameWizard (web and native) takes
`tag-naming.yaml` as its target, more templates (water, power, building) carry
their own philosophy, and the FAT list export reads the philosophy.

**The rename wizard.** A Studio runtime knows its project folder
(`project_dir` in `.voltrus/config.yaml`, a runtime setting) and serves the
playbook's naming rule with the naming convention
(`GET /api/v1/settings/naming-convention` → `playbook`). The web client's
TagRenameWizard presets its custom pattern to it and selects the tags that break
it; Studio's Inspections card offers the same wizard natively (the runtime's
copilot proposes, the engineer reviews, then the proposal is approved and
applied). It renames display names, so it serves `applies_to: name` rules; tag
keys are references other entities use and are renamed in the files.

**Free and Pro.** The checks and their safe fixes are free: an honest small
project is never blocked. Pro, on the Tools Pro / Team entitlement checked by the
console (`GET /api/connect/ai/status`: the AI on for the account, a paid seat;
`AI_ALLOWLIST` while it is limited), adds:

* **AI-suggested fixes:** *Suggest a fix (AI)* on every finding without a safe
  fix asks the console's assistant (`POST /api/connect/ai/ask`) with the finding
  and the entity; the answer is advice the engineer applies, nothing is written.
* **The alarm report:** alarms in the last 24 hours, per hour against ISA-18.2's
  benchmark (about 6 per operator hour), the busiest hour, and the top 10 bad
  actors (with chattering ones marked), from the runtime's alarm analytics.

Studio signs in to Voltrus Connect like Voltrus Tools (OAuth code + PKCE, client
`voltrus-scada`, redirect `voltrus-voltrus-scada://connect`, registered in the
macOS bundle's Info.plist; the refresh token is kept in the console's config
folder, private to the account). The console lists `voltrus-scada` in its Connect clients
(voltrus-console#46, deployed 2026-12-06). On Linux and Windows the OS starts
`voltrus-native <url>` for the redirect, which hands it to the waiting console
over loopback; the scheme is registered by the Linux desktop entry, the Windows
installer, or by the console itself at sign-in. Note that `AI_ALLOWLIST` turns the
AI on for an account but the console still requires a licence (`entitled`) to
answer, so an allowlisted account without one stays Community.

**Help.** The Help menu and the palette open https://forum.voltrus.id (the
playbooks and the community).

## AI where it helps

Every AI feature produces a **project plan** (a `voltrus-project/1`
fragment and its dry-run diff) that the engineer accepts or rejects, never a
direct write. It goes through the existing console AI rails (Connect sign-in,
Workers AI behind the AI Gateway, quotas, no prompt storage) and is Pro-gated
like Tools' AI register mapping.

1. **Tags from a datasheet or register map:** PDF, photo or CSV of a register
   table → a device with registers and tags (units, ranges, scaling). Reuses
   the console's `register-map` task, which Tools already calls.
2. **Screens from a P&ID or description:** a process graph (equipment and
   lines) → a 2D mimic laid out from the ISA-101 library and bound to the
   equipment instances' tags (gap 3 of the AI research note).
3. **Alarm rationalisation:** limits, priorities, delays and deadbands per
   ISA-18.2 for the whole tag list, with the reason for each, plus the
   existing analytics (chattering, floods) once the project has run against
   the simulator.
4. **Script and flow help:** explain, write and fix scripts and flow nodes
   against the project's real tag names.

Endpoint shape in the console (to be agreed under the console exception, kept
small): `POST /api/connect/ai/scada/{tags|screen|alarms|script}`, same gate,
quota and redaction as the existing AI routes, returning a project fragment.

### Spec → SCADA

Built (native console 0.3.0): the **From manuals** page of an open project,
and **New project from manuals…** on the start card (a new project that opens
on that page). A power meter's manual and the engineer's needs become a
whole project: a device template, one Modbus device per meter, tags with
ISA-18.2 alarm limits, equipment instances, an overview screen and one screen
per meter.

1. **Manual.** Upload PDFs (up to 24 MB each) to the Voltrus knowledge
   library, or pick a manual already there (team or personal library). The
   knowledge service (voltrus-ai, `https://ai.voltrus.id`, reached through the
   console's `/api/connect/ai/kb/*` with the Connect token) reads it page by
   page and checks every register against its page; the page polls until it
   is ready and shows the registers found.
2. **Needs.** Site name; meters (name, IP or host, port, unit id: these only
   ever come from the engineer); values (energy: kW, kvar, kVA, kWh; power
   quality: voltage, current, PF, frequency); alarms (voltage band around the
   nominal, lowest PF, highest current); trends; notes. Checked in Studio as
   the service checks it.
3. **Generate** (`POST /v1/scada/generate`): `site.yaml` (`voltrus-project/1`)
   and `generation.json`, shape-checked by the service against
   `project-schema.json`.
4. **Review.** Every register with its manual page, the quoted line and the
   reason; confidence High (found on its page, chosen by the AI), Medium
   (found on its page, chosen by a name rule) or Low (a scanned page, not
   checked against a text layer; only with *Also use registers from scanned
   pages*). Values the manual lacks, the alarm limits with their reason, the
   plan's notes, and the devices, tags and screens the project holds. The
   project YAML can be edited before import.
5. **Dry run, then import**, against the project's runtime: `POST
   /api/v1/project/import?dry_run=true&mode=merge` (the check `voltrus
   project import site.yaml --dry-run` makes), then the import, *Save to
   files*, and `generation.json` kept as `ai/<time>-generation.json` in the
   project folder (the project import reads YAML only, so it is not project
   data).

One manual (one meter model) per generation; run it again for another model,
the imports merge.

**Who may use it** (the console decides, `GET /api/connect/ai/status`):
Voltrus AI Plus (or a Tools Pro subscriber grandfathered at the AI Plus
switch): no limit, uploads go to the team library. Everyone else has the
account's 3 free AI imports: an upload to the personal library and a
generation use one each (voltrus-ai `docs/api.md`), so Studio offers an
upload only while two are left. With none left the page explains AI Plus
and links to where it is sold (voltrus.id/voltrus-tools/#ai-plus); the dry run and import of a project
already generated stay free.

## Deploy

1. **Connect** to the target: URL, admin user, password (the password is never
   stored). Remote or NAT'd servers are reached through Voltrus Connect sync
   (phase 3) instead of a direct URL.
2. **Diff:** Studio exports the runtime as one YAML document and posts it to
   the target's `POST /api/v1/project/import?dry_run=true&mode=merge|replace`.
   The plan (creates, updates with the fields that differ, deletes, warnings,
   equipment expansion) is shown grouped by section. Values are never in a
   plan, so secrets cannot leak through it.
3. **Review and apply:** before applying, Studio downloads the target's
   current project (`GET /api/v1/project/export`) into
   `.voltrus/deploys/<host>/<time>.yaml`. Then the same document is posted
   without `dry_run`. Screens arrive as drafts unless *Publish screens* is
   ticked (the server's publish rules, approvals and signatures apply).
4. **Rollback (Pro):** *Roll back last deploy* posts the saved snapshot with
   `mode=replace`, again behind a dry-run diff. The server's own config
   snapshot (`trigger: import`) is a second line of defence.

**Connect sync (phase 3, console exception, minimal):** a project
revision store per team, so a server that Studio cannot reach pulls the
project the engineer pushed, and shows the same diff to its own admin.

* `PUT /api/connect/scada/projects/{id}/revisions` (Studio pushes a YAML
  revision, checked size, no secrets by construction)
* `GET /api/connect/scada/projects/{id}/revisions?after=` (the server polls)
* `POST /api/connect/scada/projects/{id}/revisions/{rev}/result` (the server
  reports the plan it applied or refused)

The server applies a pulled revision only after its admin approves the plan
in the web client or console; Connect never writes to a plant by itself.

## Licence fit

Studio is free to download and use. The best engineering experience is
**Pro**, on the entitlement that already exists: **Voltrus Tools Pro / Team**
(the console's Connect licence and team seats). One subscription covers
Tools and Studio; there is no new product to buy.

| Free (Community) | Pro (Tools Pro / Team) |
|---|---|
| Build a full project locally, no tag or device limits | **AI assistance:** tags from datasheets and register maps, screens from a P&ID or description, alarm rationalisation, script and flow help |
| Local runtime, native Designer, every Data Manager section | **Deploy history:** every pre-deploy snapshot kept and browsable, one-click rollback with a diff |
| *Simulate devices* (built-in simulation, then the basic protocol simulators) | **Connect sync** to remote or NAT'd servers |
| `voltrus-project/1` files, git, export and import | **Team collaboration:** shared projects, review and approval before deploy |
| Deploy to a server with the dry-run diff, apply; the last pre-deploy snapshot is saved in the project | **Advanced simulation:** fault injection (comms loss, bad quality, stuck values), scenario scripts, replay of a recorded plant |
| | **Productivity:** project-wide find and replace with a diff, bulk tag edit from a spreadsheet, screen and equipment-type libraries shared across projects, a commissioning (FAT) report from the test loop |

Rules:

* **Nobody hits a wall on an honest small project.** Building, testing and
  deploying with a reviewed diff are free; Pro saves time and adds safety
  nets, it never holds a project hostage. A free user's last pre-deploy
  snapshot is still in `.voltrus/deploys/` and can be applied by hand with
  `voltrus project import --mode replace`.
* **Visible but locked**, as in Tools: Pro features appear in menus and the
  palette with a *Pro* badge; choosing one explains what it does and how to
  get it, it never hides.
* **The entitlement is checked in the console**, as for Tools Pro (signed
  entitlement after Connect sign-in, cached offline for its validity). Studio
  without a sign-in is Community.
* **Runtime add-ons stay per site** (yearly with a perpetual fallback, built
  alongside this note). That licence lives on the target server, not the
  engineer's laptop; a project that uses an add-on feature shows a warning
  in the diff when the target is not licensed for it. Studio reads the
  licence status the server exposes and touches no licence enforcement code.

## Compared with the incumbents

| | AVEVA InTouch (WindowMaker / System Platform IDE) | WinCC (TIA Portal) | Ignition Designer | WinCC OA (GEDI / PARA) | Voltrus Studio |
|---|---|---|---|---|---|
| Install for engineering | Large installer, licence server | TIA Portal, many GB, per-seat licence | Gateway must run; Designer launched from it | Project needs its managers running | One app, server inside, starts per project |
| Project storage | Binary galaxy/database | Binary project | Gateway-side, resources as files | Files plus `.dpl` ASCII exports | Plain YAML, one entity per file, git-native |
| Offline engineering | Yes, with local galaxy | Yes | Needs a gateway (local or remote) | Needs a local project running | Yes, with full runtime |
| Simulation | Separate products or scripts | PLCSIM (S7 only) | Simulator devices (basic) | Simulation driver | Built-in device simulation, then protocol-level sims for 7 protocols |
| Deploy | Deploy from IDE, galaxy only | Download to HMI device | Gateway backups or project import, no field-level diff | Copy project, ASCII import | Field-level diff, review, apply, rollback snapshot |
| AI | Little or none | Industrial Copilot (paid add-on) | None built in | None built in | Plans from datasheets, P&IDs, alarm rationalisation; review before apply |
| Engineering licence | Paid per seat | Paid per seat | Designer free with a gateway | Paid | Free (Community); Pro with Tools Pro / Team |

**The five things we do clearly better:**

1. **Project as reviewable text.** Every change is a line in git and a
   field-level diff before it reaches a plant. Nobody else ships a dry-run plan
   on every import as the deploy step.
2. **Zero-install engineering, free to start.** One download, no licence server, no
   gateway to set up, no admin rights; the full runtime runs inside the
   project while it is open.
3. **Commissioning without a plant.** Simulated devices drive the real
   runtime, so alarms, trends and screens are tested on the laptop; protocol
   simulators for seven protocols come from the same family of tools.
4. **AI that proposes, never writes.** Datasheet to tags, P&ID to screen,
   alarm rationalisation, each delivered as a plan with a diff and an undo.
5. **Safe, reversible deploys.** Snapshot of the target before every deploy,
   one-click rollback (Pro), screens as drafts until published, and the server's own
   audit and signature rules still apply.

## Phases

| Phase | What | Size |
|---|---|---|
| 1 | Studio core (Community): start screen, new/open project folder, managed runtime, files-as-truth load/save, *Simulate devices* (Modbus), Deploy with dry-run diff and apply, last snapshot saved; Pro items shown locked; macOS bundle carries the server | built (v0.55.0) |
| 1b | Connect sign-in in Studio and the Tools Pro / Team entitlement check | built (v0.55.0); deploy history and one-click rollback are not built yet (the button shows the Pro explainer) |
| 2 | Protocol-level simulators from Voltrus Tools (Modbus, OPC UA, MQTT, S7, BACnet, DNP3, EtherNet/IP) driven from the project's devices; scenario scripts | M (2–3 weeks) |
| 3 | Connect sync: three console endpoints above, server pull agent, approval in the web client and console | M (2 weeks; console part S, 2–3 days) |
| 4 | AI: datasheet → tags (reuse `register-map`), alarm rationalisation, script help; console routes under `/api/connect/ai/scada/*`, Pro-gated. **Spec → SCADA built** (power meters from their manual, [above](#spec--scada)) | M (2–3 weeks) |
| 5 | AI: P&ID or description → process graph → laid-out mimic | L (4–6 weeks) |
| 6 | Windows packaging: Studio in the existing Inno Setup installer as a per-user option (no service), MSIX | S–M (1 week) |
| 7 | Signed releases: Developer ID signed and notarised DMG; signed MSIX (needs the certificates the project does not have yet) | S (2–3 days once certificates exist) |
| 8 | Site page `voltrus.id/studio`: download, the five points, a short film of new project → simulate → deploy | S (2–3 days) |
| 9 | Test loop: `tests.yaml`, run in Studio and CI, FAT report | M (2–3 weeks) |
