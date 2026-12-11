# Scripting

Scripts are JavaScript, run by QuickJS in a sandbox: no files, no network, no
`require` or `import`, and every script has a CPU limit (default 1 s, at most
10 s) and a memory limit (default 1 MiB, at most 64 MiB). They are saved under
**Scripts** (`/api/v1/scripts`) and used in two ways:

* **By a flow.** A `script` node runs the script with the flow's payload as
  `input`; `main(input)` returns what is merged into the payload
  ([flows.md](flows.md)).
* **As a service.** An enabled script that calls `tags.subscribe` at its top
  level starts when it is saved and when the server starts, and stays loaded:
  its callbacks run on every change of the tags it subscribed to.

Both can read, find and write tags, and share code with `use`.

## The tag API

| | |
|---|---|
| `tags.get(key)` | the tag's latest value: `{v, q, s, ts}`, or `null` for an unknown tag |
| `tags.value(key)` | just `v` (a number, or `null` when it could not be read) |
| `tags.find(query)` | tags matching a query: `[{key, name, unit, decimals, min, max, path, device, instance?, type?, role?}]` |
| `tags.instances(type)` | equipment instances of a type with their tags by role: `[{name, type, device, prefix, tags: {run: 'p101a_run', ...}}]` |
| `tags.write(key, value, {reason})` | write through the command queue; answers `{status, command?, code?, message?}` |
| `tags.subscribe(keysOrQuery, callback, {deadband, min_interval_ms})` | call `callback(value, info, key)` with each tag's current value, then on every change |
| `use(name)` | the exports of the script called `name` |
| `log(...)` | a line in the server log, under the script's name |

A value `{v, q, s, ts}` is the value (`null` when unreadable), its data quality
(`good`, `uncertain`, `uncertain_stale`, `bad`, `bad_comm_failure`,
`bad_device_error`, `bad_config_error`), the tag status (`normal`, `warning`,
`critical`, `offline`) and when it was read (Unix ms). Tags are named by their
key, as in the tag list.

### Queries

Every field given must match; patterns take `*` (anything but `/`), `**`
(anything, across `/`) and `?` (one character).

| Field | Matches |
|---|---|
| `keys` | these keys exactly |
| `key` | a pattern on the key: `'p30?_run'` |
| `path` | a pattern on the tag's path (the tag tree): `'site/line2/**'` |
| `device` | the tag's device |
| `name` | a pattern on the tag's name |
| `type` | tags of every instance of an [equipment type](equipment-types.md) |
| `instance` | tags of one instance |
| `role` | with `type` or `instance`: one role or a list (`'run'`, `['run', 'fault']`) |
| `quality` | `good`, `bad` (any bad), `uncertain` (any uncertain) or an exact quality |

```js
tags.find({ type: 'pump', role: 'run' })          // every pump's run feedback
tags.find({ path: 'wtp/filtration/**', quality: 'bad' })
```

A query given to `tags.subscribe` is resolved when the service starts: a tag
added later is picked up when the script is saved again or the server restarts.

### Writes

`tags.write` takes the same road as a write from the HMI, the REST API or a
flow's `write_out` node: the tag's write policy (writable, range, mandatory
reason, rate limit), the command queue with retries, the read-back check, and
the audit trail. The command is made by `script:<name>` with the reason given
(default `script <name>`), so the command list shows which script wrote. It
answers at once:

| `status` | |
|---|---|
| `queued` | in the queue (`command` is its id); the device's answer comes later |
| `rejected` | refused: `code` `unknown_tag`, `not_writable`, `invalid` (out of range, missing reason), `rate_limited`, `signature_required`, `not_active` (a standby node), and `message` |
| `dry_run` | the script editor's **Test** checked the write against the write policy and queued nothing |

A write that the edition wants signed is refused (`signature_required`):
nobody is there to sign for a script. Write to a tag only a script owns, or
give it a write rate limit, so a script error cannot flood a device.

### Subscriptions

```js
tags.subscribe(['p101a_run', 'p101b_run'], function (value, info, key) {
  log(key, 'is', value ? 'running' : 'stopped');
});
tags.subscribe({ type: 'pump', role: 'fault' }, onFault);
tags.subscribe('clearwell_level', onLevel, { deadband: 0.5 });
```

* The callback first runs once per tag with its current value (like CTRL's
  `dpConnect` with `answer = true`), then once per tag that changed: value,
  quality or status. Unchanged tags are never passed again.
* `deadband` (absolute, in the tag's unit) calls only when the value moved
  more than that from the value last passed; a quality or status change always
  calls. `min_interval_ms` calls at most once per interval per tag, with the
  newest value when the interval is over.
* The newest value wins. While callbacks run, changes keep arriving; the next
  run gets each changed tag once, at its newest value, never a backlog.
* The CPU limit applies to the top level and to each run of callbacks; a run
  that exceeds it is stopped, logged, and the service goes on with the next
  change. The memory limit applies to the script's lifetime. An exception in a
  callback is logged and the other callbacks still run.
* A script may hold 64 subscriptions and 20,000 tags.
* `GET /api/v1/scripts/services` lists the services: state, subscriptions, tags,
  callback runs and changes, CPU time in callbacks, errors, and the latency from
  the tag snapshot to the end of the callbacks (p50/p95/p99 of the last 2,048
  runs).

A service keeps the values it computes in its own variables. Saving the script
(or disabling it) stops it, and an enabled one starts again with the new source.
**Test** in the script editor runs the top level once: reads and finds are real,
writes are only checked (`dry_run`), and the subscriptions are listed instead of
started.

### Shared modules

Any script can be a module. `use('utils')` runs the script called `utils` once
per script run (or once per service) and answers its exports:

```js
// script "utils"
exports.specificEnergy = function (kw, flow) { return flow > 0 ? kw / flow : null; };
```

```js
// another script
var u = use('utils');
var kwh_m3 = u.specificEnergy(tags.value('power_kw'), tags.value('output_flow'));
```

`module.exports = ...` works too. Modules may use other modules; a circle is an
error. A disabled script cannot be used. The server finds the module by name in
the scripts table: there is no file or network access, so the sandbox stays as
it was.

## CTRL users start here

| WinCC OA CTRL | Voltrus script |
|---|---|
| `dpConnect("cb", true, "P101.run")` | `tags.subscribe('p101a_run', cb)` |
| `dpConnect` on several DPEs | `tags.subscribe(['a', 'b'], cb)`: one call per changed tag, never the whole list again |
| `dpQueryConnectSingle` | `tags.subscribe({type: 'pump', role: 'fault'}, cb)` |
| `dpGet("P101.speed", v)` | `var v = tags.value('p101a_speed')` (or `tags.get` for quality and time) |
| `dpSet("P101.cmd", 1)` | `tags.write('p101a_cmd', 1)`, through the write policy and command queue |
| `dpNames("*", "Pump")` | `tags.instances('pump')` |
| `dpQuery("SELECT ... WHERE _DPT = \"Pump\"")` | `tags.find({type: 'pump'})` |
| `#uses "utils"` | `var u = use('utils')` |
| `DebugN(...)` | `log(...)` |
| smoothing / deadband config | `{deadband: 0.5}` or `{min_interval_ms: 1000}` on the subscription |
| a CTRL manager running a script | an enabled script that calls `tags.subscribe` |

Differences worth knowing: a callback gets one tag at a time (`value, info,
key`), not parallel arrays; writes answer whether they were queued, and the
device's answer and read-back are in the command list; there is no
`delay()`/`dpWait`: a script reacts to changes instead.

## Internal tags

An internal tag has no device behind it, like a WinCC OA internal datapoint:
its value is whatever was last written to it. Scripts write KPIs, totals and
states to them; operators and pages can too. Apart from where the value comes
from, an internal tag is a tag like any other: history (with its deadband),
alarm limits, screens, the tag API, the write policy and the audit trail all
apply.

* Create one with source type `internal`:
  `POST /api/v1/data-sources {"key": "p101a_specific_energy", "name": "P-101A specific energy", "unit": "kW/(m³/h)", "source_type": "internal"}`,
  or in a project: `tags: [{key: p101a_specific_energy, device: internal, source_type: internal, unit: ...}]`.
* Make it writable (its write policy, with a range), like any tag a script
  writes. A write goes through the command queue as usual; it needs no device,
  so it is acknowledged and in effect at once, and its read-back is confirmed
  at once.
* The last value is stored and comes back after a restart. A tag never
  written has no value (`v` is `null`).
* In a redundant pair the values replicate to the standby with the rest of the
  database; the standby shows them, and keeps them when it takes over.

## Example: a KPI for every instance of a type

[`examples/scripts/pump-specific-energy.js`](../examples/scripts/pump-specific-energy.js)
finds every Pump instance and writes each pump's specific energy (kW per m³/h)
to an internal tag `<prefix>_specific_energy` whenever its power or flow
changes. The type needs `power` and `flow` roles
([equipment-types.md](equipment-types.md)); each pump needs its internal tag,
writable.

```js
var u = use('utils');                       // exports.ratio(a, b) -> a / b or null
var pumps = tags.instances('pump');         // [{name, prefix, tags: {power, flow, ...}}]

pumps.forEach(function (p) {
  var kpi = p.prefix + '_specific_energy';  // an internal tag, e.g. p101a_specific_energy
  if (!p.tags.power || !p.tags.flow || tags.get(kpi) === null) return; // no such tag
  function update() {
    var value = u.ratio(tags.value(p.tags.power), tags.value(p.tags.flow));
    if (value !== null) tags.write(kpi, Math.round(value * 1000) / 1000, { reason: 'specific energy' });
  }
  tags.subscribe([p.tags.power, p.tags.flow], update, { min_interval_ms: 5000 });
});
log('specific energy for', pumps.length, 'pumps');
```

The same script without `tags.subscribe`, put in a flow's `script` node behind a
cron trigger, computes the KPIs on a schedule instead.

## The same API elsewhere

The tag API has one meaning wherever it is offered: `get` (latest value
`{v, q, s, ts}`), `find` (the query above), `subscribe` (snapshot first, then
only changed tags, deadband and minimum interval, newest value wins) and
`write` (write policy, command queue, audit). The public live API for custom
web pages and its browser library use the same semantics and the same names.

## Measured

`scenarios/script-bench/bench.py`: OPC UA simulator with 10,000 tags,
10 % changing every second (1,000 changes/s), one server on a fresh database
(release build, one laptop: Ryzen 5 PRO 4650U), 60 s windows.

100 service scripts, each subscribed to its own 100 tags with a callback that
adds the value to a sum, and one more subscribed to the simulator's send time
that logs `Date.now() - v`.

Measured on v0.58 with the same binary, once with every tag evaluated on
every cache update (`VOLTRUS_FULL_EVALUATION=1`, as in v0.57) and once with
only changed tags evaluated (the default from v0.58):

| | 1 s ticks, 10 % change: all tags → changed only | 100 ms ticks, 1 % change: all tags → changed only |
|---|---|---|
| changes delivered to callbacks | 1,001/s | 1,006/s → 1,005/s |
| broadcaster time per cache update | 13.8 → 5.4 ms | 14.0 → 4.0 ms |
| server CPU, 101 scripts (no scripts: 2.3–2.9 %) | 5.9 → 4.8 % of one core | 17.2 → 9.5 % |
| **cost per change** (extra CPU ÷ changes) | **35 → 25 µs** | **144 → 67 µs** |
| of which in the callbacks (QuickJS) | 9.4 → 8.6 µs | 7.5 → 7.1 µs |
| snapshot to callbacks done, p50 / p95 / p99 (median over services) | 2.5 / 82 / 83 → 2.5 / 85 / 87 ms | 1.8 / 39 / 39 → 1.6 / 31 / 31 ms |
| simulator send → callback, p50 / p95 / p99 | 518 / 924 / 931 → 513 / 912 / 914 ms | 26.6 / 33.4 / 58.6 → 10.9 / 13.8 / 16.0 ms |
| simulator send → server cache, p50 / p95 / p99 (same runs) | 507 / 908 / 909 → 506 / 905 / 907 ms | 10.2 / 11.2 / 23.0 → 6.1 / 7.0 / 7.2 ms |
| cache → callback (difference of the medians) | 10.5 → 6.9 ms | 16.4 → 4.8 ms |

What the numbers say:

* The callbacks are cheap: under 9 µs per change, so 1,000 changes/s cost under
  1 % of a core in JavaScript.
* The rest is per cache update. Before v0.58 every update copied the cache and
  evaluated all 10,000 tags (about 14 ms); now only the updated device's tags
  are looked at, with their configs parsed once, and only tags whose reading
  moved get a new row. In this benchmark all 10,000 tags sit on one OPC UA
  device, the least favourable case: plants with several devices skip more.
* At 1 s ticks the end-to-end latency is the OPC UA subscription's sampling
  (500 ms on average), the same with or without scripts.
* No callback errors and no CPU-limit stops in any run.
