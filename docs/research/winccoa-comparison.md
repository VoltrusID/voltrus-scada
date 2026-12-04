# Voltrus SCADA vs Siemens WinCC OA 3.21: what to improve

Status: research note, 2026-11-24. Not a product commitment.

## Sources and ground rules

- **WinCC OA**: the hands-on lab in `~/winccoa-eval/lab` (`docs/LEARNINGS.md`,
  `docs/ARCHITECTURE.md`, `docs/evidence/*.txt`) and the offline 3.21 help as plain
  text in `~/winccoa-eval/docs/help/`. Help citations below are file names in that
  directory. WinCC OA was used under its evaluation EULA. This note uses only
  documented concepts and behaviour we observed. It proposes our own designs in
  our own words, and no Siemens code, panel files, symbol art, doc text or
  confusable names (no "CTRL", "PVSS", "PARA", "datapoint", "AES", "master DP").
- **Voltrus**: the code was read, not just the docs. Core paths are relative to
  `voltrus-scada/`; Enterprise paths start with `enterprise/` (repo
  `voltrus-scada-enterprise`).
- **Effort**: S is up to 1 week, M is 2–4 weeks and L is more than a month, for our
  team, including tests and docs.
- **Value**: what it means for our buyers (small and mid-size plants and
  integrators in Indonesia/SEA), on a scale of high, medium or low.

---

## 1. Executive summary

### Fixed first: S7, OPC UA and EtherNet/IP tags were not connected to live values

Confirmed and fixed on branch `fix/alarms-all-protocols` (commit 61641e8,
2026-11-24, not merged). Tags added to those devices stored the numeric device
id and the key `[s7_]<device>:<tag>`, while the pollers fill the cache under
`<protocol>_<id>`; the S7 poller also filed values under `<area>_<offset>`. So
the live API showed generated values with good quality, history was generated,
threshold alarms never ran and queued writes saw the device as offline. Now one
lookup (`alarm_eval::cache_location`) serves data, history, alarms, stream,
writes, flows and deadband rules. Verified end to end against `s7-sim`: live
value, 12 history points from telemetry and a warning alarm on an S7 tag.

Follow-ups seen during the check: a new S7 device's poller only started after
a server restart (check whether creating a device should start its poller), and
Voltrus PLC tags (`source_type` `voltrus-plc`, device id = device name) were not
covered by this fix.

### Top 10 improvements, ranked by customer value ÷ effort

| # | Improvement | Why it matters to customers | Effort | Value |
|---|---|---|:-:|:-:|
| 1 | **Communication-lost alarms and driver health tags.** Every device gets a built-in alarm and read-only system tags: state, last error, response time, error count and last good read. | Today a dead PLC never raises an alarm; its values only go `bad_comm_failure`. A lost device is the commonest call-out at a small plant. | S | High |
| 2 | **Alarms evaluated on every value change, not in the 5 s history loop.** | Alarm checks run inside the persistence loop (`src/app.rs` ~l.320–520), so they lag by up to 5 s and miss any excursion shorter than the loop. | M | High |
| 3 | **Change-based history capture.** Keep every change between persistence passes, with the source timestamp. | The historian samples the cache every `persist_interval_secs` (`docs/historian.md`), so a 2 s pump trip on a 1 s poll can be missing from history. | M | High |
| 4 | **Digital (state) alarms and HH/H/L/LL limits, with classes and priorities separate from severity.** | Bool tags cannot raise alarms (`Thresholds::of`, `src/alarm_eval.rs`), and priority is just a copy of severity (`src/storage/alarm_crud.rs`). Motor trips, E-stops and door switches are half the alarms in a plant. | M | High |
| 5 | **Alarm roll-up by area, built on the tag `path`.** Area badges in navigation and on symbols, plus an "N or more active → show one summary" filter. | Operators see where the problem is from the overview. This is cheap because the UNS tag tree already exists (`src/api/tag_tree.rs`). | S–M | High |
| 6 | **Equipment types with live-linked instances.** A type holds member tags, limits, history settings and a faceplate; editing the type updates every instance. | This is the biggest gain for integrators' engineering time. Today templates are copied once at creation (`docs/device-templates.md`, `src/vertical_templates/instantiator.rs`). | L | High |
| 7 | **OPC UA server (northbound).** Expose the tag tree, with quality and timestamps, to MES, ERP and other SCADA systems. | It is on every integrator's checklist, and Ignition and WinCC OA both have one. We only have a client (`src/opcua.rs`). | M | High |
| 8 | **MQTT publisher with store-and-forward.** Plain UNS JSON first, Sparkplug B later, to an external broker. | It is the standard IIoT uplink and how we get to cloud dashboards. Today we have only an embedded broker and per-write MQTT commands (`src/mqtt_broker/`, `src/command_queue/executor.rs`). | M | Medium-high |
| 9 | **Enforce custom roles and scope them by area.** | Custom roles are "labels only" (`src/api/rbac.rs` `LABEL_NOTE`). Plants with contractors and several lines ask for "operator of line 2 only". | M | Medium-high |
| 10 | **Parameterised symbols and faceplates bound to a type instance**, plus user-defined composite symbols. | You draw a pump once and drop it 40 times, choosing only the instance. This builds on the existing symbol library and `Faceplate.tsx`. | M (after #6) | High |

Close behind: a server-side flood detector with consequential-alarm suppression
(S), a spreadsheet round trip for tags (S), a diagnostics page with all health
checks and an in-app log viewer (S–M), an official Docker image (S),
"return to normal, unacknowledged" and out-of-service alarm states (S–M), the
hub upgrade to site-qualified tags with alarm aggregation (L) and HA arbitration
by error score (M, Enterprise).

### Five places where Voltrus is already ahead (use them in positioning)

1. **Footprint and install.** Voltrus is one Rust binary with SQLite inside, and
   runs on a Raspberry Pi (README "Run a prebuilt binary"). The lab's WinCC OA
   system runs 14 manager processes (`lab/docs/LEARNINGS.md`, "Manager
   architecture"). The project needs a database tool run before first start
   (`Datenbank__db_wccoatool_createdb.txt`), and its NGA archive is a bundled
   PostgreSQL that is about 65 MB per system before any data.
2. **Licensing.** Voltrus Core is free and AGPL, with no tag, device or client
   limits (README "No limits and no licence key"). Enterprise is sold per site and a
   lapsed key never limits Core. WinCC OA needs a CodeMeter licence. In demo mode
   the event manager and drivers stop after 2 h, and redundancy refuses to start
   without a licence ("License does not cover redundant systems",
   `lab/docs/evidence/redundancy-demo-mode.txt`, `Redundancy__Redundancy-02.txt`).
   That is also why our hot standby demo is easier to show than theirs.
3. **Web-native, one tool.** Engineering and runtime are the same browser app,
   responsive and installable as a PWA (`client/src/sw-register.ts`). WinCC OA
   spreads the same job over a desktop engineering tool, a Qt desktop UI and
   several separate web stacks: ULC UX, WebUI Runtime and Dashboard
   (`Desktop_UI__desktop_ui_basics.txt`, `ULC_UX__ulc_ux_basics.txt`,
   `WebUIRuntime__topics__webui_runtime_introduction.txt`,
   `Dashboard__topics__Dashboard_Basics.txt`).
4. **Open API and AI.** Voltrus has REST with OpenAPI, WebSocket with MessagePack
   and an SSE fallback, a built-in MCP server, an optional copilot, TS and Python
   SDKs and Prometheus `/metrics` (README "API", "AI agents"). In the WinCC OA help
   we found no general REST API, only an HTTP server, `webserver.js` and a REST
   reporting API (`HTTP_Server__http1.txt`, `webserver_js__webserver_js_overview.txt`).
5. **Configuration as code that is easy to handle.** Voltrus exports YAML in one
   file or a directory, keyed by natural keys, with `voltrus project
   export|import|validate` (`docs/project-format.md`). The WinCC OA equivalent is
   tab-separated `.dpl` files with section headers and numeric type codes. The lab
   hit several traps with them (`lab/docs/LEARNINGS.md`, "ASCII manager"):
   - import takes a list file, not a `.dpl`;
   - address configs are dropped when the driver is not running;
   - a changed alarm config fails on a running project.

   Related to this, every write goes through one command queue with read-back
   checks, per-tag write policies and a hash-chained audit log (README
   "Security", "Project status"). That makes a good story on safe writes.

---

## 2. Detailed comparison by area

Each item has the same parts: **OA** (what WinCC OA does, with sources), **Voltrus
today** (with paths), **Gap**, **Proposal**, then effort and value. Items where we
are ahead say so.

### 2.1 Object and type model

**OA.** A type is a tree of typed elements; an instance of the type is the unit an
engineer works with, and behaviour hangs off each leaf as attachable configs
(address, smoothing, range check, alarm handling, archiving, ...)
(`Notes__dpconfigs.txt`). A per-type template instance carries default configs for
every instance of that type (`GettingStarted__GettingStarted-33.txt`,
`Massenparametrierung__Massenpara-03.txt`). Types can embed other types
(`ControlA_D__dpTypeRefName.txt`). Scripts find instances by type and so scale to
any count. In the lab, one 25-element power-meter type serves two Modbus meters and
one S7 meter with the same faceplate and KPI script (`lab/docs/ARCHITECTURE.md`
"Data model").

**Voltrus today.**
- A tag is a flat `data_sources` row: one value, warn and crit limits, unit, range,
  `path`, plus a JSON `source_config` (`src/storage/schema/tables.rs`,
  `DataSource` in `src/models/mod.rs`).
- Addresses live in per-protocol tables (`modbus_registers`, `opcua_nodes`,
  `s7_tags`, ...).
- The device is the only grouping, plus the `path` UNS tree (`src/api/tag_tree.rs`).
- Device templates (`src/device_templates/`), vertical templates
  (`src/vertical_templates/`) and `equipment_templates` (tags, alarms, dashboard,
  flow) all **copy** at creation. "Devices already made from it are not touched"
  (`docs/device-templates.md`).
- Calculated tags (`source_config.expression`) can only use metrics of the same
  device (`evaluate_expression` in `src/alarm_eval.rs`).

**Gap.**
- There is no type that instances stay linked to. Changing one alarm limit across
  30 pumps means 30 edits or a YAML search-and-replace.
- No struct members beyond the device.
- No "all instances of type X" query for scripts and screens.

**Proposal: equipment types.**
- An **equipment type** has member tags. Each member has a role name (`run_fb`,
  `speed`, `fault`), data type, unit, range, alarm settings, history settings and
  write policy. A type can also carry a faceplate and an optional calculation.
- An **instance** binds each member to an address on any device and protocol. One
  "Pump" type then works for Modbus and S7 pumps, as in the lab.
- **Inheritance:** a member setting is either *inherited* (shown greyed) or
  *overridden* (shown bold). Editing the type updates every inherited value, and
  overrides survive. This is what makes the template approach scale.
- **Storage:** new tables `equipment_types`, `equipment_type_members`,
  `equipment_instances` and `instance_bindings`. Tags stay rows in `data_sources`
  with `equipment_instance_id` and `member` columns. The alarm, history and API
  code therefore keeps working unchanged; the type layer only writes the resolved
  settings into the tag rows. That fits SQLite and the current code, and needs no
  new runtime object model.
- **Project YAML:** `types/<name>.yaml` and `instances/<area>.yaml`, so a 40-pump
  station is about 40 short lines.
- **Migration:** turn the existing `equipment_templates` into types, and convert
  the vertical-template instantiator to create instances.
- **Calculations across devices:** allow expressions to reference
  `instance.member` or any tag `ref` (`device/key`), not only same-device metrics.

**Effort:** L, plus S for cross-device expressions. **Value:** high. It is the
main time saver for integrators, and Ignition sells UDTs on exactly this.

### 2.2 Value quality and propagation

**OA.** Every value carries a 64-bit status word with invalid flags, an
invalid-source-time flag, a "default bad" flag and user bits. OPC quality can be
mapped into the user bits (`Notes__dpconfig_online.txt`,
`Treiber_OPC__opc_c_quality.txt`). Drivers set "invalid" on connection loss but
not when the connection is switched off on purpose
(`Treiber_ComDrv__conn_handling.txt`). In the lab, a meter without an
active-power register shows "invalid" on the faceplate and
`BadWaitingForInitialData` over OPC UA (`LEARNINGS.md` "Drivers").

**Voltrus today (already strong).**
- `Quality` has 7 values after the OPC UA Good, Uncertain and Bad families:
  `good`, `uncertain`, `uncertain_stale`, `bad`, `bad_comm_failure`,
  `bad_device_error` and `bad_config_error` (`src/quality.rs`).
- A value goes stale after 3 poll intervals (minimum 5 s).
- Expressions take the worst quality of their inputs (`src/alarm_eval.rs`).
- Alarms act on good values only.
- History drops bad and stale samples.
- Values carry a millisecond timestamp.

**Gap.** Several states are missing:
- substituted or manual value (operator override);
- out of service (maintenance);
- the cause behind "initial or never read";
- limit flags (value clamped at range);
- "disabled on purpose" as distinct from "comm failure".

**Proposal.**
- Add `uncertain_substituted`, `bad_out_of_service`, `bad_not_connected` (device
  disabled by the user) and `bad_waiting_for_initial_data`.
- Add a manual-override action on a tag: role-checked, audited, and shown in a
  distinct colour everywhere. While it is on, the driver value is shadowed and the
  quality becomes `uncertain_substituted`.
- Keep the string encoding, so clients that test a prefix keep working.

**Effort:** S–M. **Value:** medium. It is needed for commissioning and loop
checks, and the out-of-service state feeds §2.4.

### 2.3 Driver architecture and diagnostics

**OA.** Drivers are separate processes, one per driver number, supervised by the
process monitor (`Pmon_Consolepanel__Pmon_Consolepanel-01.txt`). Polling is
organised in **poll groups**, shared interval objects that many items use, and
items can be told to forward only changed values (`Treiber_ComDrv__pollgroups.txt`,
`Notes__dpconfig_address.txt`). Driver-side smoothing drops small changes before
they cost anything downstream (`Referenz_PARA__Referenz_PARA-16.txt`; in the lab
`_smooth` 0.5 V on voltages). Every driver publishes **health as ordinary
values**: connection state as a common enum, plus counters
(`Internal_datapoint_types__DriverCommon.txt`,
`drv_common_conn_state__topic__enum_commonconnstate.txt`). Health can then be
alarmed, archived and drawn like any process value. The lab mirrors the
connection state into `Comm.Ok`, which raises "Communication lost"
(`LEARNINGS.md` "Alarms").

**Voltrus today.**
- One tokio task per device (`src/poller_manager.rs`) with one `interval_ms` per
  device (`src/models/protocol_device_types.rs`).
- Modbus reads are batched; OPC UA uses subscriptions (README "Project status").
- `PollerStatus` is `{device_id, running, status}` only.
- Prometheus has `voltrus_device_up` (`src/integration/prometheus.rs`).
- `DeviceSnapshot` has status, per-metric quality and timestamps (`src/models/mod.rs`).
- There are no per-device counters (requests, errors, timeouts, latency) and **no
  alarm when a device goes offline**: nothing in `src/app.rs` or
  `src/notification/` reacts to a device going offline.
- The health watchdog runs but registers only a storage check
  (`src/app.rs` ~l.827, `src/health/watchdog.rs`).

**Gap.** Health is not data: you cannot alarm, trend or draw it. All tags of a
device share one rate, so a slow energy counter is polled as fast as a pressure.

**Proposal.**
1. **System tags per device**, created automatically under
   `$system/devices/<id>/…`:
   - `connected` (bool), `state` (enum), `last_error` (string);
   - `response_ms`, `reads_ok`, `reads_failed` and `timeouts` (per minute);
   - `last_good_ts`.

   They are ordinary tags with quality, history and alarms. Feed them from the
   pollers' existing error paths. That makes a "Comm health" dashboard tile a
   two-click job.
2. **A built-in comm-lost alarm** per device, on by default with a 10 s on-delay,
   priority from settings. It is the same alarm row as any other, so ack,
   shelving and notification come for free.
3. **Rate groups**: a device gets named rates (`fast` 1 s, `normal` 5 s, `slow`
   60 s) and each tag picks one. The poller batches per rate. This is our own
   take on shared poll groups and keeps one task per device.
4. **Isolation.** Keep the single process; it is the footprint advantage. A
   driver task that panics or hangs is restarted by the poller manager with
   backoff (today a task is stopped and started by hand). Its counters say so.
   Do **not** copy the multi-process model.

**Effort:** 1–2 S, 3 M, 4 S. **Value:** high for 1–2, medium for 3.

### 2.4 Alarm model

**OA.**
- **Alarm classes** set priority, colours and acknowledge behaviour
  (`Referenz_PARA__Referenz_PARA-18.txt`).
- Analog alarms have any number of ranges with hysteresis
  (`Referenz_PARA__Referenz_PARA-31.txt`). In the lab, 5 ranges and 1 V
  hysteresis stopped a CAME/WENT chatter every few seconds.
- Binary alarms have their own texts. Delayed alarms are covered in
  `DelayedAlarms__topics__delalarms_basics.txt`.
- The state machine includes "went, still unacknowledged"
  (`lab/docs/evidence/alarm-lifecycle.txt`).
- **Sum alarms** aggregate members and can nest (`Referenz_PARA__Referenz_PARA-30.txt`).
  The screen-hierarchy group alarm shows the worst state per screen
  (`Paneltopologie_Summenmeldung__Paneltopologie_Summenmeldung-07.txt`).
- A **threshold filter** shows only the summary when N members are active
  (`Alert_Event_Panel__Alarm_reduction.txt`).
- **Shelving**, **suppression by design** and **out-of-service** are separate
  mechanisms after IEC 62682 / ISA-18.2
  (`alarmshelving__topics__alarm_shelving_overview.txt`). Out-of-service swaps in
  maintenance classes that do not count in KPIs.
- The alarm and event screen has filters, comments and acknowledgement
  (`Alert_Event_Panel__Alert_Event_Panel-01.txt`).
- We found no dedicated flood-detection page in the help.
- Lab gotcha: at start-up every alarmed element is 0, so a burst of come-and-go
  alarms appears (`LEARNINGS.md`). Their answer is range checks and start-up
  suppression.

**Voltrus today.**
- Per tag: high and low, warn and crit (4 limits), deadband as hysteresis, on and
  off delay (`src/alarm_eval.rs`, `src/alarm_delay.rs`).
- States `active`, `acknowledged`, `shelved` and `resolved`, with shelving by
  reason and expiry, journal, audit, analytics, summary, flood banner and audio
  (`src/storage/alarm_management.rs`, `client/src/AlarmPanel.tsx`,
  `client/src/alarmFlood.ts`, `client/src/useAlarmAudio.ts`).
- Alarms act only on good values. This is better than the start-up burst the lab
  saw: our bad or missing values neither raise nor clear.
- Limitations:
  1. Evaluation runs in the **5 s persistence loop** (`src/app.rs` ~l.407 onward)
     against the latest cache value. Spikes between passes are lost, and latency
     is up to `persist_interval_secs`.
  2. **There are no digital or state alarms.** Thresholds are numeric only.
  3. `priority` is set to the severity (`src/storage/alarm_crud.rs` l.46).
  4. The alarm clears when the value returns, **whether or not it was
     acknowledged** ("Resolves regardless of acknowledgment status",
     `alarm_management.rs` l.31). An unacknowledged return to normal is never
     shown to the operator.
  5. There is no area grouping, out-of-service or suppression by design.
  6. Flood detection runs only in the browser (10 raises in 300 s).
  7. Rate-of-change and deviation alarms are absent.

**Proposal.**
1. **Event-driven evaluation.**
   - Run alarm evaluation on each cache update. The cache already sees every
     snapshot, so subscribe the evaluator to it with a tokio broadcast channel or
     the same hook the WebSocket uses.
   - Keep per-tag state in memory, as `alarm_delay` does, and write only
     transitions to SQLite.
   - Expected result: latency of one poll, and no missed excursions longer than
     one poll.
2. **Alarm conditions as a list per tag** instead of 4 fixed columns:
   - `{kind: hi|lo|hihi|lolo|state|roc|deviation, limit, hysteresis, on_delay,
     off_delay, class, message}`;
   - `state` covers bool and enum tags: alarm when true, false or equal to N;
   - `roc` covers rate of change.

   Keep the current columns as a compatibility view, so old projects import
   unchanged.
3. **Alarm classes** as a small table with name, priority 1–4, colours, sound,
   whether the alarm needs ack, and whether ack is required after it clears. Ship 4
   classes (Critical, High, Medium, Low) plus a "Diagnostic" class for comm-lost.
   Add the state *returned, unacknowledged* to the state machine.
4. **Suppression and maintenance.**
   - *Out of service* per tag or instance: alarms still record, but are drawn
     grey and kept out of KPIs.
   - *Suppression by design*: an alarm's condition can depend on another tag, for
     example the "pump stopped" alarm counts only while `run_cmd` is true.
   - *Consequential suppression*: comm-lost on a device suppresses that device's
     process alarms. This is the biggest single flood reducer for small plants.
5. **Area roll-up from `path`.** Every tree node has live counts by class, and
   unacknowledged counts, computed in memory. Screens and navigation entries can
   be linked to a path and show a badge. Symbols bound to an instance show the
   worst state of its members. An area may set "with N or more active, show one
   summary row", which expands on click.
6. **Flood handling on the server.** Count raises per area per 10 min (the ISA
   guidance is about 10 per operator per 10 min). Record flood start and end as
   events, keep a first-out marker per area, and report flood time in the alarm
   analytics.

**Effort:** 1 M; 2–3 M; 4 S–M; 5 S–M; 6 S. **Value:** high. Alarm handling is
what plant managers judge a SCADA on, and ISA-18.2 wording sells to regulated
customers.

### 2.5 Archiving

**OA.**
- The NextGen archiver writes through backend plugins to PostgreSQL, InfluxDB or
  MS SQL (`NGA__topics__nga_basics.txt`), organised in archive groups
  (`NGA__topics__nga_cfg_arch_gr_agroups.txt`).
- Storage settings set segment size and online retention
  (`NGA__topics__nga_cfg_arch_group_str_sett.txt`).
- Smoothing before archiving (`NGA__topics__nga_cfg_event_alert_arch_smooth.txt`)
  and compression (`Archivierung_Verdichtung__archive_compression_basics.txt`).
- Every change is archived with its source timestamp.
- Reads go through a period query or an SQL-like query (`ControlA_D__dpGetPeriod.txt`,
  `SQL__Query.txt`). The archive is a plain SQL schema you can query from BI tools
  (`lab/docs/evidence/archive-trend-query.txt`).

**Voltrus today.**
- Recent rows, then packed blocks per tag and hour (delta-of-delta timestamps,
  XOR floats, run-length digitals), hourly and daily rollups, per-tier retention,
  per-tag history deadband with a max-interval heartbeat, CSV archive
  (`docs/historian.md`, `src/compression/`, `src/storage/historian.rs`,
  `src/retention.rs`).
- Bucketed reads with `agg=sampling|avg|minmax` (`src/api/data/handlers.rs`),
  CSV and Excel export, BI and egress jobs (`src/integration/`).
- Weakness: **sampling, not recording**. The persistence loop stores the
  *current* cache value every 5 s (`src/app.rs` ~l.355). Changes between passes
  are lost, and the timestamp is the snapshot's.
- Alarm and event history lives in `alarms` and `alarm_journal`, with 2-year
  retention (`docs/retention.md`).

**Gap.** Transient events (pulses, trips, short spikes) can be missing from
history. Other tools cannot query the packed blocks with SQL (the tables are
SQLite, but the blocks are binary).

**Proposal.**
1. **Change capture.** Each tag gets a small in-memory ring buffer in the cache.
   Pollers append `(ts_ms, value, quality)` when the value changed beyond the
   history deadband, or always for bool and enum tags. The persistence pass drains
   the buffers instead of sampling. The write volume is the same order as today
   with deadbands on, and the source timestamps are exact. Bound the buffer (for
   example 600 entries per tag) and count overflows into a system tag.
2. **A SQL-friendly view.** Expose `GET /api/v1/history` results as an
   attachable read-only SQLite database or view, or extend egress to Parquet and
   CSV, so BI tools get a "plain SQL" story without decoding blocks. Optional
   later: an external PostgreSQL/Timescale sink for history only, as an
   Integrator feature, while SQLite stays the default.
3. **Event archive query**: one endpoint for alarms, writes, logins and flow runs
   in a time range. That is an alarm-and-event history for reports, since the
   audit and alarm tables exist already.

**Effort:** 1 M, 2 S (view) to M (sink), 3 S. **Value:** high for 1, medium for 2–3.
**Ahead:** our compression and tiering run inside one file on a Pi, with no
database server to manage.

### 2.6 Scripting and logic

**OA.**
- A C-like scripting language with libraries (`#uses`,
  `Control_Grundlagen__Control_Grundlagen-17.txt`).
- Change callbacks on any set of values (`ControlA_D__dpConnect.txt`) and
  callbacks on the result of a query (`ControlA_D__dpQueryConnectSingle.txt`).
- An SQL-like query language over the whole configuration and values, with
  system, element, type and alias keywords (`SQL__Query.txt`).
- A Node.js manager with the same API (`NodeJS__topics__nodejs_basics.txt`).
- In the lab, one script finds all meters by type and computes KPIs for each
  (`LEARNINGS.md` "CTRL").

**Voltrus today.**
- Flows are graphs with triggers (tag change, alarm, cron, webhook, device poll,
  MQTT, manual), branching, delay, rate limit, notify, `write_out`, dry run and
  trace (`docs/flows.md`, `src/flow_engine/`).
- Script nodes run sandboxed QuickJS with CPU and memory limits. A script is a
  **pure function of its input JSON**: no tag read or write API and no `import`
  (`src/script_engine.rs`).
- There is a DSL (`src/expression/dsl.rs`) and same-device calculated tags.

**Gap.**
- A script cannot read other tags or write.
- There is no shared library code and no "for each instance of type X".
- There is no query over tags by path, type or attribute.

**Proposal.**
1. A **tag API inside scripts**:
   - `tags.get(ref)` and `tags.find({path: 'line2/**', type: 'Pump'})`, both read
     only from the cache snapshot;
   - `tags.write(ref, value)`, which queues through the command queue, so write
     policy, audit and read-back still apply.
2. **Script modules**: named shared scripts that others can `use("utils")`,
   resolved by us without file or network access, so the sandbox stays.
3. **Per-type logic**: a calculation attached to an equipment type (§2.1) runs per
   instance on member change. This is what the lab's KPI script did by hand.
4. A **tag query** for API, MCP and scripts over path, type, member, quality,
   alarm state and value: `GET /api/v1/tags?path=site/line2/**&type=Pump&quality=bad`.

**Effort:** 1 M, 2 S, 3 M (after §2.1), 4 S. **Value:** medium-high.
**Ahead:** visual flows with dry run and trace, and a sandboxed language
integrators already know, are friendlier than a proprietary language for our
market.

### 2.7 HMI

**OA.**
- **Reference panels** take `$`-parameters, and each instance can override
  properties (`Stdlib__StdLib-27.txt`, `Native_GEDI__Referenz_Native_GEDI-26.txt`).
  The lab used one meter faceplate three times on an overview (`LEARNINGS.md`
  "Panels").
- A standard library pattern for symbol plus faceplate (`Stdlib__StdLib-15.txt`).
- Panel topology for navigation and group alarms
  (`Paneltopologie_Summenmeldung__Paneltopologie_Summenmeldung-01.txt`).
- Several runtimes: desktop, ULC UX, mobile app, WebUI and Dashboard (see §1).

**Voltrus today.**
- Responsive grid, free canvas, 3D twin and a 2D SCADA editor
  (`client/src/scada2/`).
- A built-in symbol library with an automatic faceplate (`hmi/symbols.tsx`,
  `hmi/Faceplate.tsx`, `widgets/SymbolWidget.tsx`).
- About 28 widgets, including a PID faceplate and an annunciator
  (`client/src/scada2/widgets/`).
- One web app for desktop and mobile, with a PWA.
- Not available: user-defined composite symbols, parameterised instances and
  screen navigation tied to areas.

**Gap.** Each pump on a mimic is bound tag by tag. There is no "my company's pump
symbol" library to reuse across projects.

**Proposal.**
1. **Composite symbols.** Group widgets on the canvas → "Save as symbol". The
   symbol declares **parameters**: an instance (of an equipment type, §2.1) or
   individual tags, texts and colours. Bindings inside refer to `param.member`.
   Each placement on a screen stores only the symbol id and parameter values, and
   editing the symbol updates every placement.
2. **Faceplates per type.** An equipment type names its faceplate, so clicking any
   instance opens it. Extend the existing `Faceplate.tsx` from one tag to the
   type's members.
3. **Screen tree linked to the area tree.** A screen has an optional `path`, and
   navigation shows alarm badges per §2.4 item 5.
4. **Library export**: symbols and types export as one `library.yaml` that can be
   imported into other projects (see §2.10).

**Effort:** 1 M, 2 S–M, 3 S, 4 S. **Value:** high. Integrators reuse their own
symbol sets, and this is a common reason they pick Ignition.
**Ahead:** one web engineering and runtime for desktop, tablet and phone, with no
separate runtime products to buy and learn.

### 2.8 Redundancy

**OA.**
- Two hosts run one project. A redundancy manager exchanges alive and **error
  state**.
- The error state is a **weighted score** from managers, connections, selected
  values, memory and disk (0 = best), and it decides switchover
  (`Redundancy__Redundancy-04.txt`).
- After a split, the partners compare scores and the worse one restarts.
- **Split mode** lets the two run separately for testing changes
  (`Redundancy__Redundancy-07.txt`).
- A disaster recovery setup pairs redundancy with distributed links
  (`Disaster_Recovery_System__topics__drs_basics_system_architect.txt`).
- In the lab, the pair found each other and then stopped for lack of a licence
  (`lab/docs/evidence/redundancy-demo-mode.txt`).

**Voltrus today (Enterprise).**
- Active/standby with primary, standby and fenced roles (`enterprise/src/ha/node.rs`).
- Row-level SQLite replication by triggers (`ha/store.rs`).
- A TLS 1.3 link with HMAC (`ha/link.rs`).
- Failover after N missed heartbeats. Persisted epochs and lowest-id tie break
  prevent split brain. An optional witness or lease (`ha/witness.rs`).
- Boot-time arbitration (`ha/boot.rs`) and manual switchover and resync
  (`ha/ha_api.rs`).
- The core gate makes the passive side read-only (`src/node_role.rs`).
- Failover is triggered by **liveness only**: an active node that is alive but
  has lost all its PLCs (for example a dead NIC on the field network) stays
  active.

**Gap.** There is no health-based switchover and no supported split or test mode.

**Proposal.**
1. A **health score** per node from the §2.3 system tags (devices connected out of
   configured, storage OK, disk free, memory), sent with each heartbeat. The
   standby takes over when its score beats the active node's by a set margin for
   T seconds, and switchover takes the same path as a forced failover. The rules
   are configurable but simple: weight per device group plus disk and storage.
2. **Test mode**: an admin detaches the standby, which stops replication and lets
   it run as an isolated read-write node with polling off or on a simulated
   device. You try a project import on it, then either *discard* (resync from
   the active node) or *promote* the tested config. Here it can be done safely
   with config snapshots (`config_snapshots` table) instead of a second live
   process image.

**Effort:** 1 M, 2 M. **Value:** medium. Few small plants buy HA, but the ones
that do compare this list.
**Ahead:** HA fits in the per-site licence and can be shown on two Pis; WinCC
OA needs a redundancy licence just to start the pair.

### 2.9 Distributed systems and multi-site

**OA.**
- Each system has a number and name. Remote values are addressed as
  `System:Name` and behave like local ones in reads, subscriptions and searches.
  They go invalid on link loss, and nothing is copied
  (`Distributed_systems__Distributed_systems-03.txt`, `-09.txt`).
- Connections are set up centrally (`Dist_Management__dist_management_basics.txt`),
  and a one-way variant exists (`Distributed_systems__Distributed_systems-10.txt`).
- In the lab, system 2 summed system 1's meters (`lab/docs/evidence/distributed-system.txt`).

**Voltrus today.**
- Integrator hub: outbound WebSocket to each site's `/api/v1/ws` with an API key.
  It mirrors values as `site/key` and can import a site's tag list
  (`enterprise/src/hub/connector.rs`, `hub/handlers.rs`; core storage
  `src/storage/hub.rs`).
- Missing: write-back, alarm aggregation, history and store-and-forward.

**Proposal: site-qualified tags.**
1. **Addressing.** Any tag ref may carry a site prefix: `site:<site-name>/<path>`,
   our own syntax. Flows, expressions, symbols and the API all resolve it through
   the hub link.
2. **Values.** Remote values carry their quality, and become
   `bad_comm_failure` on link loss.
3. **Alarms.** The hub shows the union of site alarms with site badges. Ack goes
   back to the site, signed with the hub user's identity and audited at both ends.
4. **History backfill.** When the link returns, the hub pulls missing ranges from
   the site's `/api/v1/history`, so site history is the source of truth and the
   hub's copy is a cache.
5. **Writes.** Off by default. Allowed per site and role, and always through the
   site's command queue.
6. **Layering.** The site-qualified syntax is Core, so tags stay portable. The
   hub features stay Integrator.

**Effort:** L, in pieces of M each: 1–2, 3, 4, 5. **Value:** medium-high for
integrators with several small sites (water utilities, estates, telecom shelters).

### 2.10 Users, roles and server-side authorisation

**OA.**
- Permissions are bits per user group: view, operate, advanced operate,
  configure and acknowledge, plus workstation rights (`UserAdmin__UserAdmin-03.txt`).
- Login can be checked server-side
  (`Authentication__Serverside_auth__topics__serversideauth_basics.txt`).
- OS and AD users (`UserAdmin__OSAuth__os_auth_basics.txt`), Kerberos and OIDC.
- A plug-in interface for custom access checks (`AccessControlInterface__aci_basics.txt`).

**Voltrus today.**
- Server-side sessions, Argon2, 4 built-in roles, API keys that only narrow,
  per-tag write policies, rate limiting and a hash-chained audit (README
  "Security").
- Enterprise adds OIDC, SAML, LDAP/AD with group mapping, password policy,
  session limits and Part 11 signatures (`enterprise/src/sso/`,
  `enterprise/src/compliance/`).
- **Custom roles are not enforced** (`src/api/rbac.rs` `LABEL_NOTE`), and nothing
  is scoped per area.

**Proposal.**
1. Enforce custom roles with **permission sets** in place of role strings:
   `view`, `operate`, `ack`, `shelve`, `configure.devices`, `configure.screens`,
   `configure.flows`, `admin`. Built-in roles become presets. One middleware
   check uses the existing route permission groups (`src/edition.rs`).
2. **Area scope** per role: a list of `path` globs. Operate, ack and write
   checks test the tag's path. Alarm lists, the tree and screens filter by scope.
3. Optional **station binding**: some actions are allowed only from listed IPs
   or console devices ("ack only from the control room").

**Effort:** 1 M, 2 S–M, 3 S. **Value:** medium-high. Enforced roles are probably
Core (it is a correctness gap); area scope can be Enterprise.

### 2.11 Engineering workflow

**OA.**
- An export/import tool for types, instances and configs (`Manager_ASCII__ascii_manager_basics.txt`).
- Bulk configuration with Excel tools (`Massenparametrierung__Massenpara-01.txt`, `-13.txt`).
- Git and SVN in the engineering project view, and panels as XML
  (`Native_GEDI__git_functionality_functions.txt`, `XML_panel_format__XML_panel_format-01.txt`).
- **Subprojects**: layered directories, with the installation as base, then add-ons,
  then the project (`Installation__Installation-33.txt`).
- The lab generated panels from Python and imported config files (`lab/tools/`).

**Voltrus today (strong).**
- Whole-config YAML in one file or a directory, keyed by natural keys, with
  secrets handled and `export|import|validate` (`docs/project-format.md`,
  `src/project_yaml/`).
- Config snapshots, backup and restore.
- Device templates and a catalog.
- The AI copilot drafts register maps, alarms and flows.
- Bulk editing in the UI is limited to history deadband (`client/src/components/HistoryDeadbandBulk.tsx`).
- `DataImportWizard.tsx` imports *history* data, not tag configuration.

**Proposal.**
1. A **spreadsheet round trip** for tags and instances: export the tag list
   (address, scaling, limits, class, history, write policy) to XLSX or CSV,
   edit it in Excel, import it with a diff preview. Reuse the project import
   validation. Integrators in our market live in Excel.
2. **`voltrus project diff` and import dry run**: show what an import would
   create, change or delete before applying it, as a CLI command and in the UI.
3. **Libraries as layers**: a project can reference `libraries:` (types, symbols,
   scripts, device templates) from a folder or git URL with a pinned version.
   The project overrides; the library stays read-only. This is our version of
   layered subprojects, and it lets an integrator ship "their" standard across
   sites.
4. **Git-friendly by default**: stable key order and one entity per file (already
   true); add a `.gitattributes` hint and an example CI `validate` step to the docs.

**Effort:** 1 S–M, 2 S, 3 M, 4 S. **Value:** medium-high.
**Ahead:** YAML with natural keys is easier to read, diff and generate than
tab-separated files with numeric type codes.

### 2.12 Diagnostics

**OA.**
- A process monitor with a console, a log viewer and a diagnostic tool
  (`Pmon_Consolepanel__Pmon_Consolepanel-01.txt`, `-26.txt`, `-29.txt`).
- A system overview of managers and connections, also for redundant and
  distributed systems (`System_overview__system_overview_basics.txt`).
- Internal values for connections and message throughput
  (`Internal_datapoint_types__Connections.txt`, `Internal_datapoint_types___Stat_event_0.txt`)
  and a system dashboard (`system_dashboard__topics__sysdash_overview.txt`).

**Voltrus today.**
- `/api/v1/health`, `/api/v1/system` and `/api/v1/system/memory`.
- A watchdog registered with a storage check only (`src/app.rs` ~l.827).
- Prometheus metrics, a health-check panel, a system panel, compression stats
  (`client/src/components/HealthCheckPanel.tsx`, `SystemPanel.tsx`).
- Logs go to tracing and stdout. There is no in-app log view.

**Proposal.**
1. Register health checks for every subsystem: each driver, the persistence
   loop's last run and duration, the command queue depth, flow engine backlog,
   the MQTT broker, HA link and hub links. Publish them as `$system/...` tags
   (§2.3), so they are alarmable.
2. Add an **in-app log viewer**: an in-memory ring buffer layer on
   `tracing-subscriber` with level and module filters, for admins only. It is a
   big help for remote support over a VPN.
3. Add throughput counters: values per second in, history rows per second,
   WebSocket clients, API requests per second.
4. Add a **"support bundle"** download: config export without secrets, the last
   10 k log lines, health, versions and hardware. It shortens support tickets.

**Effort:** S–M overall. **Value:** medium, high for our own support cost.

### 2.13 Deployment

**OA.** Official Docker support, with licensing in containers through CodeMeter or
a licence server (`docker__docker_support.txt`,
`docker_container__topics__docker_container_config_winccoa_docker_container.txt`).
It also covers Linux installs, Industrial Edge and VM platforms
(`Installation__Installation-08.txt`, `edge__edge.txt`). In the lab, every system
needed its own container, project registration and per-container settings
(`LEARNINGS.md` "Docker notes").

**Voltrus today.** Prebuilt binaries for Linux x86_64 and aarch64, Windows and
macOS, a systemd unit (`deploy/voltrus.service`) and "local station / run as a
service" (README). No official Docker image: only an SSO test compose file in
Enterprise (`scripts/sso-live/docker-compose.yml`).

**Proposal.** An official multi-arch image (`ghcr.io/voltrusid/voltrus`,
distroless, around 30 MB) with a `/data` volume, a health check against
`/api/v1/health` and a compose example with the simulators. The Enterprise key
binds to the machine fingerprint (`enterprise/src/licensing/`), so document how
the fingerprint behaves in containers. Consider a fingerprint from a volume-held
ID plus a host ID.

**Effort:** S. **Value:** medium. IT-run sites and edge boxes (Advantech,
Moxa, Siemens IPC) expect a container.
**Ahead:** one binary with no licence server.

### 2.14 Northbound interfaces

**OA.**
- An OPC UA server publishes a configured group of values
  (`OPC_UA__opc_ua_s_configuration.txt`; in the lab, NodeIds follow the type and
  name, `lab/docs/evidence/opcua-client-read.txt`).
- An MQTT publisher sends JSON value plus time per element to an external broker
  (`mqtt_publisher__topics__mp_basics.txt`, `lab/docs/evidence/mqtt-subscriber.txt`).
- A northbound manager does **Sparkplug B** from groups or the plant model
  (`northbound_interface__topics__northbound_interface_overview.txt`).
- A cloud connector (`MindSphere__mindsphere_basics.txt`).
- Lab gotchas: the publisher needs a restart after its group changes; a
  keep-alive of 0 drops the connection.

**Voltrus today.**
- REST, WebSocket, SSE, MCP and Prometheus (ahead).
- An embedded MQTT broker; MQTT as a flow trigger and as a command target.
- Egress jobs (scheduled file exports) and outbound webhooks.
- **No OPC UA server** (only `src/bin/opcua-sim.rs` uses a server builder) and
  **no continuous tag publisher**. Sparkplug appears nowhere in either repo.

**Proposal.**
1. **OPC UA server.** `async-opcua` is already a dependency, behind the `opcua`
   feature.
   - Address space = the `path` tree (later, equipment instances as objects).
   - Values carry our quality, mapped to OPC UA status codes; `src/quality.rs`
     already follows that model, so the mapping is 1:1.
   - Writes are optional and go through the command queue.
   - Exposure is opt-in per path glob, as in their published group.
   - Security: None for the lab, `Basic256Sha256` with the existing `pki/` for
     production.
2. **MQTT publisher.**
   - Publish tags matching path globs to the embedded or an external broker, with
     topic `<prefix>/<path>` and payload `{v, q, ts}`. Retained, with
     report-by-exception plus a heartbeat.
   - **Store-and-forward**: a bounded SQLite queue while the broker is down,
     replayed in order.
   - Config changes apply live, so there is no restart trap.
3. **Sparkplug B** as a second payload mode of the same publisher (NBIRTH/DBIRTH
   from equipment types). It is a natural partner for the hub.

**Effort:** 1 M, 2 M, 3 M. **Value:** high for 1, medium-high for 2, medium for 3.
**Ahead:** REST plus OpenAPI plus MCP. WinCC OA's HTTP options are scripting
building blocks, not a ready, documented data API.

---

## 3. Suggested roadmap

### Milestone 1: "Alarms you can trust" (about 6–8 weeks, Core)

Goal: close the correctness gaps a plant notices in its first month.

- System tags for device health, plus a default communication-lost alarm
  (§2.3 items 1–2).
- Alarm evaluation on every value change (§2.4 item 1).
- Change capture into history (§2.5 item 1).
- Digital and state alarms, a list of conditions per tag, alarm classes and the
  "returned, unacknowledged" state (§2.4 items 2–3).
- Consequential suppression on comm loss, plus server-side flood stats (§2.4
  items 4 (partly) and 6).
- Diagnostics: all subsystems registered, in-app log viewer, support bundle
  (§2.12).
- Official Docker image (§2.13).
- Update README "Project status": the alarm row can then say ISA-18.2 states.

### Milestone 2: "Engineer once, reuse everywhere" (about 10–12 weeks, Core and Integrator)

Goal: integrators deliver the second site in a fraction of the first site's time.

- Equipment types with live-linked instances, and cross-device expressions
  (§2.1).
- Composite symbols with parameters, faceplates per type and screens linked to
  areas (§2.7).
- Area roll-up badges and the summary filter (§2.4 item 5).
- Enforced custom roles in Core; area scope as an Enterprise option (§2.10).
- Spreadsheet round trip, `project diff` and libraries as layers (§2.11).
- Tag API and per-type logic in scripts, plus the tag query endpoint (§2.6).
- Quality additions and manual override, and out of service (§2.2, §2.4 item 4).

### Milestone 3: "Connected plant" (about 10–14 weeks, Core, Integrator and Enterprise)

Goal: Voltrus sits in the middle of a site's IT and OT and across sites.

- OPC UA server (Core) and MQTT publisher with store-and-forward (Core). Then
  Sparkplug B, probably Integrator (§2.14).
- Hub upgrade: site-qualified tags, alarm aggregation with ack back to the
  site, history backfill, controlled writes (Integrator, §2.9).
- HA health-score arbitration and test mode (Enterprise, §2.8).
- Rate groups per device (§2.3 item 3) and an optional external history sink
  (§2.5 item 2).

### Positioning notes for voltrus.id/compare

- Against WinCC OA: one binary versus 14 processes plus a database, no dongle or
  demo timeout, web-native engineering, and an open API with MCP. Be honest that
  WinCC OA leads on type and instance engineering, alarm depth and
  distributed systems. Milestones 1–2 close most of that for small and mid-size
  plants.
- Against Ignition, the same milestones answer UDTs (types), parameterised
  templates (symbols) and the OPC UA server. Those are the three features
  integrators usually name.
- Against FUXA, milestone 1 alone (comm-loss alarms, event-driven alarms, change
  capture, alarm classes) is a clear "production-grade" step up.

## 4. AI engineering track

WinCC OA has no agent interface; Voltrus already has project-as-code with a
dry-run plan, a 33-tool MCP server and an in-app copilot that works through
proposals. Making "an agent engineers the whole plant from the I/O list, tests
it against a simulator and hands over a plan to approve" a first-class workflow
is the clearest way to be ahead of WinCC OA, Ignition and AVEVA on engineering
cost. Details, gaps and milestones: [ai-engineering.md](ai-engineering.md).

How it fits the roadmap above:
- Milestone 1 adds the AI-ready core (full MCP coverage, `project diff`,
  plan/apply as the default for AI keys, the packaged engineering method).
- Milestone 2's equipment types with live-linked instances (#6) are also the
  unit an agent engineers in; build the I/O list, TIA Portal and L5X importers
  alongside them.
- Milestone 3 adds screens generated from the process graph, `voltrus project
  test` with screen rendering, offline MCP over stdio, and the published
  WinCC OA vs Voltrus benchmark on the water treatment plant.
