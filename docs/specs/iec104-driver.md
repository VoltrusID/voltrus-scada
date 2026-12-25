# IEC 104 master driver (and a later IEC 61850 client)

Status: draft spec, 2026-12-07. Nothing here is built yet; no code before the owner says go.

Related:
- the protocol and the shared crate: voltrus-explorers `docs/specs/iec104-explorer.md` (`crates/mt-iec104`);
- the data-path review that this driver depends on: `docs/research/grid-protocol-review.md`;
- HA findings: voltrus-scada-enterprise `docs/enterprise/hot-standby-grid-review.md`;
- infra HA work on branch `feat/robust-infra`: `docs/plans/robust-infra.md`.

## Summary

- **Goal:** Voltrus monitors and, with care, controls equipment that speaks IEC 60870-5-104 as a controlled
  station, including:
  - substation RTUs and gateways;
  - solar and battery plant controllers at the grid connection point;
  - factory incomers metered for the utility.

  This is modest scope: a 104 **master driver** into the existing tag model, not a grid SCADA/EMS.
- **Stack:** `mt-iec104` from voltrus-explorers. Depending on it as a git or path dependency is a build
  decision (open question 1). The driver is a thin layer: config, point mapping, events, commands,
  redundancy.
- **Four things the core needs first or alongside**, because 104 depends on them more than Modbus did
  (details in the review):
  1. an **event path** that keeps every time-tagged change instead of the 5 s cache sample;
  2. a **source time** distinct from receive time, kept in history;
  3. a **quality detail** richer than the 7-value enum;
  4. a **control path** with no automatic retries and no late delivery.
- **Redundancy:** only the active node of a pair holds a *started* 104 connection. With `standby_polling`,
  the passive node may hold a *stopped* connection in the same 104 redundancy group, supervised by TESTFR,
  and never sends STARTDT or I frames.
- **Effort:**
  - driver (monitor direction) + event path: about 5 developer-weeks;
  - commands: about 2;
  - redundancy groups and pair behaviour: about 2.

  This is on top of the `mt-iec104` crate.

---

## 1. Where it plugs in (today's architecture)

- There is no driver trait. Each protocol is a long-running async function started by a hand-written,
  cfg-gated `start_<proto>` in `PollerManager` (`src/poller_manager.rs:141-275`). The 104 driver follows
  the same pattern:
  - feature `iec104` in `Cargo.toml` (next to `dnp3 = []`, `Cargo.toml:59-67`);
  - `src/iec104/` holding `mod.rs` (the connection task), `mapping.rs` and `commands.rs`;
  - `start_iec104` and `stop` in `PollerManager`.
- The cache is filled through `DeviceCache::merge_readings` (`src/cache.rs:186-205`), the only call that
  carries a per-value source time. Only OPC UA uses it today (`src/opcua.rs:858`).
- Writes dispatch in `CommandQueue::execute_write` (`src/command_queue/executor.rs:20-44`). 104 adds an
  arm, with its own rules (section 4).
- Config storage follows DNP3:
  - tables `iec104_devices` and `iec104_points`;
  - a project-file section `iec104_devices` with `points` (`docs/project-format.md`);
  - `docs/project-schema.json`;
  - REST under `/api/v1/iec104/devices`.

## 2. Configuration

### 2.1 Device (one controlled station or gateway)

| Field | Default | Notes |
|---|---|---|
| `name`, `enabled` | – | |
| `endpoints` | – | list of `host:port` (2404). One entry is a plain connection; several form a **redundancy group** (section 5) |
| `common_addresses` | – | the CAs expected behind this connection (a gateway often carries several) |
| `originator_address` | 0 | |
| `k`, `w`, `t0`, `t1`, `t2`, `t3` | 12, 8, 30 s, 15 s, 10 s, 20 s | the standard's defaults, validated (w ≤ k, t2 < t1) |
| `gi_on_connect` | true | GI after STARTDT con and after M_EI_NA_1 |
| `gi_interval_secs` | 900 | periodic GI as a safety net for missed spontaneous data; 0 = off. Default to confirm with field practice |
| `counter_interrogation` | off | `{interval_secs, qcc}` for energy counters (M_IT) |
| `clock_sync` | `none` | `none` (station on NTP/GPS, the usual case), or `c_cs_na_1` with an interval |
| `station_time_zone` | `UTC` | how to read CP56Time2a; the SU bit is honoured |
| `max_clock_skew_secs` | 5 | see 3.3 |
| `strict` | true | protocol errors close the connection (`mt-iec104` strict mode) |
| `tls` | off | IEC 62351-3, when `mt-iec104` phase 2 lands |

### 2.2 Point

| Field | Notes |
|---|---|
| `name`, `display_name` | as DNP3 points (`src/project_yaml/spec.rs:374-396`) |
| `ca`, `ioa` | address |
| `kind` | `single`, `double`, `step`, `bitstring`, `measured`, `counter`, `protection` (type IDs with and without time map to the same kind; the driver accepts both) |
| `scale`, `offset` | defaults 1 and 0 (a REST-created point must not default `scale` to 0, which is a DNP3 bug, `src/models/dnp3_types.rs:154-155`) |
| `states` | for `double`: labels for 0–3 (default "intermediate", "open", "closed", "faulty") |
| `soe` | default true for `single`/`double`/`protection`: every change goes to the event path (3.4) |
| `history_deadband` | as the tag's history deadband today |

### 2.3 Control (in the tag's `source_config`, like DNP3's at `src/dnp3/commands.rs:84-158`)

| Field | Notes |
|---|---|
| `ca`, `ioa`, `type` | 45 C_SC, 46 C_DC, 47 C_RC, 48/49/50 C_SE, 51 C_BO; `time_tagged: true` uses 58–64 |
| `mode` | `sbo` (default for 45–47) or `direct` |
| `qu` | 0 default, 1 short pulse, 2 long pulse, 3 persistent |
| `select_timeout_ms` | the outstation's select timeout (default 10 000 ms, to match the device) |
| `actterm_timeout_ms` | default 30 000 ms |
| `feedback` | the monitored point that proves the result (for example the breaker's DP at another IOA), and the expected value per command value |
| `feedback_timeout_ms` | default 10 000 ms |

## 3. Monitor direction: values, quality, time

### 3.1 Tags

- The cache device is `iec104_<device id>`.
- The metric is the point name.
- `alarm_eval::protocol_prefix` gets `"iec104"` (`src/alarm_eval.rs:194-201`). DNP3 is missing there too,
  which is why a DNP3 tag must spell `device_id = "dnp3_<id>"` by hand (review, finding R5).
- Adding a point offers to create its tag; DNP3 doesn't (`src/api/dnp3_devices.rs:265-301`).

### 3.2 Quality

Today's `Quality` (`src/quality.rs:17-32`) has seven values. 104 carries four or five independent flags.
Mapping onto the enum, the most severe wins:

| 104 | `Quality` | Detail kept (new) |
|---|---|---|
| connection down, or not yet GI'd after (re)connect | `BadCommFailure` | – |
| IV (invalid) | `Bad` | `invalid` |
| NT (not topical) | `UncertainStale` | `not_topical` |
| OV (overflow) | `Uncertain` | `overflow` |
| SB (substituted) | `Uncertain` | `substituted` |
| BL (blocked) | `Uncertain` | `blocked` |
| DPI 0 or 3 (double point intermediate or faulty) | `Good` value with state label "intermediate" / "faulty" | – (it is the value, not the quality) |
| EI (elapsed time invalid, protection) | as above | `elapsed_invalid` |
| CP56Time2a IV bit | value kept | `time_invalid`; source time not used (3.3) |

**The detail column needs a core change.** Add a `quality_detail: u16` bitset per metric next to `quality`
in `DeviceSnapshot` (`src/models/mod.rs:38-62`), carried to the API, WebSocket and the event table. Then:

- operators can tell "substituted by the RTU" from "invalid";
- DNP3 can keep its OVER_RANGE, CHATTER and forced flags, which it loses today (`src/dnp3/objects.rs:25-34`).

The enum stays as the summary, so nothing else changes. This is finding R4 in the review.

### 3.3 Time

- A value with a CP56Time2a time tag (types 30–40) is cached through `merge_readings` with
  `source_ms = Some(t)`.
- Values without a time tag (1–21 and the GI answers, COT 20) carry `None` and get the receive time.
- **Order:** the driver caches through `merge_detailed`, which does not let a time-tagged value older than the
  current one replace it (buffered events sent after the GI answer). It still goes to the event table.
- **Clock-ahead rule:** `merge_readings` discards a source time more than 5 s ahead of the server's clock
  and uses the receive time (`src/cache.rs:12-14,198-200`). For 104 the driver applies its own
  `max_clock_skew_secs` first, and **logs** a station whose clock is off. When the skew is too large, the
  source time is still kept in the event table (3.4) with a `clock_suspect` flag. A substation RTU with a
  wrong clock is a finding the operator must see, not something to hide.
- **Receive time is always kept as well**, in the event table. The difference between source and receive
  time is the latency, and it reveals buffered events after a reconnect.

### 3.4 Event path (SOE), needed by 104 and by DNP3

Today a change between two 5 s persistence passes is lost (`src/app.rs:330-376`, `src/deadband.rs:197-229`).
Several events for one point in one DNP3 response collapse into one (`src/dnp3/mod.rs:66-69`).

For 104 that would throw away the whole point of spontaneous, time-tagged reporting. Example: a breaker
that trips and recloses within 2 s shows nothing in history.

The proposal:

- A new append-only table `events`:
  - `id`, `device_id`, `metric`;
  - `source_ts_ms` (nullable), `recv_ts_ms`;
  - `value REAL`, `quality INTEGER`, `quality_detail INTEGER`;
  - `cause TEXT` (104 COT name, or DNP3 "event", "static"…);
  - `flags` (clock_suspect, time_invalid).

  It is indexed by `(device_id, metric, source_ts_ms)` and by `recv_ts_ms`.
- Drivers publish **every** received change to it, through a bounded channel to a batch writer. Under
  overload it records "N events dropped" as an event of its own, never silently.
- Points with `soe: true` write there. Measured values write there only when spontaneous (COT 3) and the
  point opts in, so analogs don't flood it.
- History (`telemetry`) keeps working as today for trends; the event table is the SOE record.
- An **SOE view** lists events by source time with the receive time beside it. It can be filtered by
  station and bay, exported to CSV, and is the input for post-event analysis.
- Retention: its own setting, longer than raw telemetry by default (SOE is evidence).
- HA: the `events` table must be replicated like the others. The enterprise change log replicates by table
  triggers, so the table needs registering there (enterprise follow-up).

### 3.5 Staleness and connection supervision

- 104 has no poll interval. Not calling `register_poll_interval` (as DNP3 omits it,
  `src/poller_manager.rs:227-239`) leaves values never stale. Calling it with a guessed interval makes
  steady values stale for no reason.
- Rule instead: a value is fresh while the connection is started and supervised (t1/t3 with TESTFR keep
  proving the link). On connection loss every value goes `BadCommFailure`.
- After reconnect, values remain `BadCommFailure` until the GI answer for their CA arrives (actterm), so
  operators never see pre-outage values as current.
- NT (not topical) from the station maps to stale (3.2).

### 3.6 Alarms

- Alarms today are evaluated on the 5 s cache sample and stamped with detection time
  (`src/alarm_cycle.rs:226`, `src/storage/alarm_crud.rs:45,52-54`). Discrete and state alarms are not in
  the core yet (`docs/alarms.md:64`).
- For 104 the first need is **state alarms on double points** (breaker tripped, protection operated),
  evaluated from the event path, with the alarm's time = the event's source time. A second time field
  records detection.
- That is a core alarms feature, shared with DNP3; the review proposes it (R2). The 104 driver depends on
  it for useful alarms. Without it, 104 analog alarms still work through today's limits.

## 4. Control direction

**Grid rule:** a control must reach the station within seconds, exactly once, or not at all.

The command queue today:
- retries up to 3 times (`src/api/commands.rs:448`);
- holds a command for an offline device up to 30 minutes (`src/command_queue/types.rs:11`,
  `src/command_queue/processor.rs:122-149`).

Both are wrong for a breaker. For 104 (and, per the review, DNP3):

| Rule | Implementation |
|---|---|
| No automatic retry for controls | `max_retries = 0` when the tag's protocol is a telecontrol protocol (`iec104`, `dnp3`) and the control is not a set point. Set points may keep retries as an opt-in |
| Short expiry | per-tag `command_expiry_secs`; default 10 s for 104 controls, so a command for a station that is offline expires instead of landing later |
| Refused on passive node at the driver | the driver checks `node_role::is_active()` immediately before sending each I frame of a command, not only in the queue (DNP3 lacks this check, review R7) |
| One command in flight per station | already the queue's rule (`processor.rs:177-180`) |

**Sequence for `mode: sbo`** (one command, run by the driver on its own connection, like DNP3's
`operate_via_poller`, `src/dnp3/commands.rs:51-82`):

1. select (S/E = 1);
2. actcon positive within t1, else fail "select not confirmed". A negative (P/N) fails with "select
   refused by the station" (interlock, local mode, already selected);
3. execute (S/E = 0) within `select_timeout_ms` of the select confirmation;
4. actcon positive;
5. actterm within `actterm_timeout_ms`;
6. the feedback point reaches the expected value within `feedback_timeout_ms`.

Each step is a separate status in the command audit (`command_audit_log`,
`src/storage/schema/migrations.rs:203-212`): `selected`, `executed`, `terminated`, `confirmed`. The UI
can then say *where* a command stopped: "accepted but position did not change" is a different field
problem from "refused".

The existing read-back confirmation (`src/command_queue/readback.rs`) becomes the feedback step for 104.

**Operator-held select (phase 2):**
- The operator selects, sees "selected, execute within 10 s", then confirms execute.
- This is how control-room SBO works, and it needs a new API (`POST /commands/{id}/execute` and `/cancel`
  → deactivation COT 8).
- Phase 1 runs select and execute back-to-back, as DNP3 does today, behind a confirm dialog that names the
  station, the point and the action.

**Out of scope here:** interlocking logic in Voltrus (the station does its own), and operator tags ("do not
operate"). The review lists both as grid expectations (R9).

## 5. Redundancy

### 5.1 The two kinds

1. **104 redundancy group (IEC 60870-5-104 Ed.2):**
   - A controlled station accepts several connections in one group, and only one is *started* at a time.
   - The controlling side keeps the others connected and *stopped*, supervised with TESTFR.
   - It switches with STOPDT on one connection and STARTDT on another.
   - Configured in the station (which client IPs belong to which group); details and buffering rules
     vary by vendor (to confirm per device).
2. **Voltrus pair (enterprise hot standby):** two Voltrus nodes, one active (`node_role`,
   `src/node_role.rs:24-66`).

### 5.2 Rules

| Situation | Active node | Passive node, `standby_polling: false` (default) | Passive node, `standby_polling: true` |
|---|---|---|---|
| Connections | one started connection per device; others in `endpoints` connected and stopped (TESTFR) | none | connected to the station, **stopped**: TESTFR only, never STARTDT, never I frames |
| Data | values, events, history, alarms | none | none received (stopped connections carry no data). Optional: periodic read-only GI is **not** allowed, because a GI is an I frame |
| Commands | yes | refused (queue and driver) | refused (queue and driver) |
| On promotion | – | connect (t0), STARTDT, GI. Takeover time adds the connect plus the GI duration | STARTDT on the existing connection, then GI. Saves the TCP connect and the t0 risk |
| On demotion | **STOPDT act first** (wait for con up to t1), then release or keep the stopped connection | – | – |

Notes:

- With 104, warm standby gives *ready connections*, not live values. That is the protocol's design: one
  started connection per group. Live values on a standby would need the station to allow two started
  connections, which defeats the group, or a 104 slave interface from the active node (not proposed).
- **STOPDT on demotion** matters for split-brain. When a pair partitions and both nodes believe they are
  active (possible without a witness; see the enterprise review), each sends STARTDT on its own connection.
  A station that enforces "one started per group" stops the other connection. A station that does not
  enforce it accepts both, and both can command (the grid lab shows the same: its simulator accepts any
  number of started sessions). The driver can't fix that, but it limits the window:
  - STOPDT on every demotion;
  - commands re-check `is_active()` per I frame;
  - commands carry `originator_address` = node id, so the station's log shows which node sent what.
- `start_configured` on takeover only starts protocols other than Modbus and OPC UA if the old primary was
  running them (`src/poller_manager.rs:355-366`). 104 must be in the "always start" set: a takeover must
  never leave substations unmonitored.
- **Events during switchover:**
  - Spontaneous events the station sent on the old connection but never got acknowledged (unacknowledged
    I frames) may or may not be re-sent on the new connection. That depends on the station's buffering per
    redundancy group (to confirm per vendor).
  - GI restores *states* but not the *intermediate events*.
  - The SOE view marks the takeover interval so analysts know it may be incomplete.

## 6. Later: IEC 61850 client

When the voltrus-explorers 61850 work reaches phase 2 (`docs/specs/iec61850-explorer.md` there), a 61850
client driver can reuse the same core changes:

- report control blocks (buffered, with EntryID resync after reconnect) feed the event path;
- quality maps onto `quality_detail` (validity, detail quality, source = substituted, test, operatorBlocked);
- TimeQuality maps to the time flags;
- controls follow 3 steps like 104 SBO: `SBOw`, `Oper`, CommandTermination.

No work until the 61850 stack decision is made.

## 7. Phases

| Phase | Content | Weeks |
|---|---|---:|
| D0 | Core prerequisites shared with DNP3 (review R1–R4): `events` table and writer, `quality_detail`, source and receive time, SOE view (basic) | 2.5 |
| D1 | Driver monitor direction: config, REST, project file and schema, mapping, GI on connect and periodic, counter interrogation, staleness rule, tag creation, docs | 2.5 |
| D2 | Commands: queue rules (no retry, short expiry), SBO sequence with step statuses, feedback, `is_active` per frame, confirm dialog | 2 |
| D3 | Redundancy group connections, pair behaviour (stopped standby, STOPDT on demotion, always-start on takeover), takeover marker in SOE | 2 |
| D4 | Operator-held select (execute/cancel API and UI), state alarms from events (with R2) | 2 |

Prerequisite: `mt-iec104` phase 1 (voltrus-explorers spec, about 4 of its 8 weeks are the crate).

**Tests:**
- every mapping row of 3.2;
- time with and without IV, skew handling;
- GI-before-fresh rule;
- command sequences against the `mt-iec104` simulator, including:
  - refused select;
  - select timeout;
  - missing actterm;
  - feedback mismatch;
  - demotion during a command;
- redundancy group switch-over;
- a pair test in enterprise with two nodes and one simulated station enforcing one started connection.

## 8. Open questions

1. How to depend on `mt-iec104` across repos: git dependency on voltrus-explorers, publishing the crate,
   or vendoring. DNP3 today is duplicated, and the two copies have diverged (see voltrus-explorers
   `docs/specs/dnp3-gaps.md`, decision 1).
2. Default `gi_interval_secs` and command timeouts: confirm with someone who runs 104 in the field (PLN or a
   plant's electrical engineer).
3. Which tier: Core or an add-on? Protocols are Core today (`Cargo.toml:59`); SOE and state alarms might be
   tiered. Owner decision.
4. 104 *slave* interface (Voltrus as a controlled station toward a utility or a control centre, for a
   plant that must report to the grid operator): not in this spec. Is there demand?
