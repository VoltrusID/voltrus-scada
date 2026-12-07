# Review: Voltrus SCADA's data path against grid expectations

Status: review, 2026-12-07, against `main` at 85e56ef. Findings and recommendations only; nothing is
changed. This review stays at the protocol and data-path level.

Not covered here:
- containers, probes, migrations, Helm and infra failover: branch `feat/robust-infra`,
  `docs/plans/robust-infra.md`;
- leader election, split-brain and lease timing of the hot-standby pair: voltrus-scada-enterprise
  `docs/enterprise/hot-standby-grid-review.md`.

Why now: an IEC 104 driver is proposed (`docs/specs/iec104-driver.md`). Grid telecontrol (104, DNP3, 61850)
assumes things a factory SCADA can skip:
- every time-tagged event is kept;
- quality flags are kept;
- controls are exactly-once and immediate;
- alarm floods are expected.

The reference is the grid course's lesson on grid vs factory SCADA and the control-centre lab's front end.

## Summary

| # | Finding | Severity for grid use | Effort |
|---|---|---|---|
| R1 | Time-tagged events are lost between driver and history: DNP3 event times are discarded, repeated events collapse, history samples the cache every 5 s at second resolution | **high** | M |
| R2 | Alarms use detection time on a 5 s loop; no state/discrete alarms | high | M |
| R3 | Controls retry up to 3 times and can be delivered up to 30 min late | **high** | S |
| R4 | Quality is a 7-value summary; protocol flags (substituted, blocked, overflow, forced) are lost; history stores no quality | medium | S–M |
| R5 | DNP3 driver: no staleness, REST `scale` defaults to 0, stub endpoints, tag prefix missing | medium | S |
| R6 | SBO is select and operate back-to-back; no operator-held select, no interlock hook | medium | M |
| R7 | DNP3 and MQTT writes are not refused by the driver on a passive node | medium | S |
| R8 | Alarm storms: no flood detection, suppression or grouping; email, webhook and chat notifications unthrottled | medium | M |
| R9 | No manual substitution (override) or operator tags ("do not operate") | low–medium | M |

S ≈ under a week, M ≈ 1–3 weeks.

---

## R1. Sequence-of-events (SOE) fidelity, end to end

Evidence, following one DNP3 binary that changes 5 times between two event polls:

1. **Driver.** The parser decodes each event's absolute or CTO-relative time into
   `Dnp3PointValue.time_ms` (`src/dnp3/objects.rs:46-47,397-401`). Then `points_to_readings` keeps only the
   last value per `(group, index)` in a `HashMap` and ignores `time_ms` (`src/dnp3/mod.rs:65-86`). Result:
   1 value instead of 5, and no time.
2. **Cache.** `publish` calls `update_with_quality` / `merge_with_quality` (`src/dnp3/mod.rs:106-124`),
   which stamp the arrival time. Only `merge_readings` takes a source time (`src/cache.rs:186-205`), and
   only OPC UA calls it (`src/opcua.rs:858`).
3. **History.**
   - The persistence loop samples the cache every `persist_interval_secs`, 5 s by default
     (`src/app.rs:330-376`).
   - `HistoryFilter::select` stores `snap.timestamp`, the device's last update in **whole seconds**
     (`src/deadband.rs:197-229`; `DeviceSnapshot.timestamp` "is the same in seconds",
     `src/models/mod.rs:52-53`). It does not store the per-metric `metric_ts_ms`.
   - A change and its reversal within one pass are both lost.
4. **Storage.** `telemetry(device_id, timestamp INTEGER, metric, value REAL)`: no quality, no milliseconds
   (`src/storage/schema/tables.rs:7-15`). Bad and stale samples are not stored at all
   (`src/deadband.rs:217-221`).
5. **SOE view:** none.

What survives: the last value of each pass, stamped to the second with the time the device's snapshot last
changed. For a breaker that trips and recloses within 2 s, the history can show no change at all.

**Recommendation** (designed in `docs/specs/iec104-driver.md` 3.4):
- an append-only `events` table with source time, receive time, value, quality and cause, fed by drivers
  for every received change;
- `points_to_readings` stops collapsing and forwards each event with its `time_ms`;
- `telemetry` keeps working for trends.

Also stamp history with `metric_ts_ms` (milliseconds) instead of the device-level second, so trends line
up with events. That is a schema change to the block store; check it against `docs/historian.md`'s block
format first.

## R2. Alarm time and discrete alarms

- Alarms are evaluated in the same 5 s loop on the cached snapshot. `triggered_at` is `now_secs()`, the
  detection time (`src/alarm_cycle.rs:226`, `src/storage/alarm_crud.rs:45,52-54`).
- On-delays round up to whole loop periods (`docs/alarms.md:58-60`).
- Only good values are evaluated (`src/alarm_eval.rs:401-404`).
- Discrete/state alarms are "not part of the core yet" (`docs/alarms.md:64`).

For grid use the most important alarms are state changes (breaker open, protection trip, earth switch),
and their time must be the device's.

**Recommendation:**
- state alarms on discrete points (per-state severity and message), evaluated from the event path of R1 as
  events arrive, not on the 5 s sample;
- `triggered_at` = source time, with a second column for detection time;
- the existing limit alarms keep their loop.

## R3. Controls: retries and late delivery

- Every queued write gets `max_retries: 3` (`src/api/commands.rs:448`), with backoff 2^n s
  (`src/command_queue/processor.rs:164-175`). That includes a DNP3 SBO that the outstation *refused*
  (interlock, local mode).
- A command for an offline device stays `pending` and is delivered when the device returns, up to
  `COMMAND_EXPIRY_SECS = 1800` later (`src/command_queue/types.rs:11`, `processor.rs:122-149`). The code
  comment's intent, "a setpoint must never land hours late", is right. For a breaker, though, 29 minutes
  late is just as wrong.
- Retrying a control whose outcome is *unknown* risks double operation: a timeout after the device acted.

**Recommendation:**
- telecontrol controls (`dnp3` CROB, `iec104` 45–47 and 58–60) get `max_retries = 0`;
- a per-tag `command_expiry_secs` defaulting to about 10 s for those protocols;
- the UI says "not delivered, station offline" instead of "queued";
- set points may keep retries as an explicit tag setting.

This is small and worth doing before the 104 driver, because it affects DNP3 today.

## R4. Quality detail

- `Quality` is an OPC-UA-like enum of 7 values (`src/quality.rs:17-32`).
- DNP3 flags are reduced to good, bad or comm failure (`src/dnp3/objects.rs:25-34`, `src/dnp3/mod.rs:88-96`).
  OVER_RANGE, CHATTER_FILTER, LOCAL_FORCED and REMOTE_FORCED are lost, and forced counts as good.
- History stores no quality (R1, step 4).

Grid operators need "substituted" and "blocked" visible: the course's flags table distinguishes IV, NT, SB
and operator-set flags. State estimation must know which values are substituted.

**Recommendation:**
- a `quality_detail` bitset per metric next to the enum, which stays as the summary
  (`docs/specs/iec104-driver.md` 3.2);
- DNP3 maps its flags into it;
- the events table stores both.

## R5. DNP3 driver loose ends

| Issue | Evidence | Effect |
|---|---|---|
| No `register_poll_interval` for DNP3 | `src/poller_manager.rs:227-239`, `src/quality.rs:113-125` | DNP3 values never become `UncertainStale` |
| `deadband` and `data_type` stored but dropped | `src/models/dnp3_types.rs:89-98` | configured deadbands do nothing |
| REST `scale` defaults to 0.0 | `src/models/dnp3_types.rs:154-155`, multiplied at `src/dnp3/mod.rs:79` (YAML defaults to 1.0, `src/project_yaml/spec.rs:381`) | a point created over REST without `scale` reads 0 |
| `/dnp3/devices/{id}/integrity` and `/freeze` return "triggered" without sending anything | `src/api/dnp3_devices.rs:490-547` | the UI claims an action that didn't happen |
| `dnp3` missing from `protocol_prefix` | `src/alarm_eval.rs:194-201` | DNP3 tags need `device_id = "dnp3_<id>"` by hand; adding a point creates no tag (`src/api/dnp3_devices.rs:265-301`) |

For staleness, the DNP3 rule should be the 104 one: fresh while the session is up and the last integrity
or event poll succeeded. Unsolicited-only outstations must not go stale just because nothing changed.

## R6. Select-before-operate

- DNP3 SBO sends SELECT and then OPERATE back-to-back in the driver and checks the echo
  (`src/dnp3/master.rs:317-371`). That satisfies the protocol.
- What it lacks is the control-room meaning of SBO: the operator *sees* the selection succeed (the station
  accepted, nothing interlocked) and then decides to execute within the timeout.
- There is no interlock hook in the write path; "interlock" exists only as an equipment-type display role
  (`src/equipment_types/mod.rs:57,219`).
- Operator confirmation is the write dialog's button (`client/src/components/WriteDialog.tsx:164-177`) plus
  the optional edition signature (`docs/edition-hooks.md:140-160`).

**Recommendation:**
- step statuses in the command audit (selected / executed / terminated / confirmed);
- an operator-held select API, as specified for 104 (`docs/specs/iec104-driver.md` section 4), used by
  DNP3 as well;
- an optional *interlock expression* per control tag (using the existing expression engine), evaluated
  before select, with the reason shown when it blocks.

## R7. Write refusal on a passive node

- `node_role.rs` promises that "every low-level device write refuses while the node is not active"
  (`src/node_role.rs:11-12`).
- Modbus, OPC UA, BACnet, S7, EtherNet/IP and Voltrus PLC do refuse (`src/modbus/write.rs:12`,
  `src/opcua.rs:1185`, `src/bacnet/write.rs:102`, `src/s7/poller.rs:105`,
  `src/ethernet_ip/poller.rs:149`, `src/voltrus_plc/poller.rs:79`).
- **DNP3 and MQTT do not**: there is no `is_active` check in `src/dnp3/` or on the MQTT write path
  (`src/command_queue/executor.rs:200-260,324`). They rely only on the queue loop skipping work while
  passive (`src/command_queue/processor.rs:71`).
- A DNP3 control already running in `operate_via_poller` when the node is demoted continues to the
  outstation (`src/dnp3/commands.rs:51-82`).

**Recommendation:**
- an `is_active()` check in `dnp3::commands::operate` before SELECT and again before OPERATE;
- an `is_active()` check on the MQTT publish-for-write path;
- a test that demotes during a command.

This matters most during a split (enterprise review).

## R8. Alarm storms

**What exists:**
- ISA-18.2-style on/off delays (`src/alarm_delay.rs:1-36`);
- hysteresis deadband;
- no re-raise while unresolved or during the post-acknowledge cooldown (`src/alarm_cycle.rs:105-118`);
- shelving with expiry, reason and audit (`src/storage/alarm_management.rs:327-397`);
- chatter detection, as analytics and suggestions only (`src/alarm_chatter.rs:1-23`);
- mobile push flood control: 20 a minute, then a summary (`src/mobile.rs:34-37,196-251`).

**Missing for grid use:**
- **flood detection** (the ISA-18.2 KPI of 10 alarms per 10 minutes per operator, with a banner and
  metrics when it is exceeded);
- **suppression by state:** for example, when a station's comm is lost, suppress its point alarms and
  raise one "station comm lost". When a feeder breaker opens, suppress its downstream undervoltage alarms
  (knock-on);
- **grouping** by station or bay in the alarm list;
- **first-out** within a group;
- **priority** separate from severity (`priority = severity`, `src/alarm_cycle.rs:221`);
- throttling for email, webhook and chat (`src/notification/mod.rs:15-105,132-150`): one storm can send
  hundreds of emails.

**Recommendation, in order of value:**
1. comm-loss suppression (cheap: the device status is already known);
2. notification throttling, the same rule as mobile push;
3. a flood KPI and banner;
4. grouping by equipment hierarchy;
5. state-based suppression rules.

The 104 simulator's "event burst" fault (voltrus-explorers spec) is the test tool for all five.

## R9. Overrides and operator tags

- No manual substitution: the only "forced" hits are DNP3 flag constants (`src/dnp3/objects.rs:15-16`).
- No operator tags.

In grid SCADA an operator can:
- substitute a failed telemetry value, flagged SB everywhere it shows;
- put a "do not operate" tag on a device, the control-room equivalent of lock-out/tag-out, which blocks
  controls until it is removed, with audit.

These are standard expectations in control-centre systems (lesson 03's flags table). They are lower
priority for factory customers.

**Recommendation:**
- substitution as a cache overlay with `quality_detail.substituted`, audit and expiry;
- operator tags as a per-device or per-tag block checked in `check_write` (`src/api/commands.rs:293-420`).

---

## Suggested order

1. **R3 and R7** first: small, safety-related, and they affect DNP3 users today.
2. **R5.**
3. **R1 + R4 together** (the events table and quality detail), the prerequisite of the 104 driver.
4. **R2** on top of R1.
5. **R8** items 1–2.
6. **R6.**
7. **R9.**
