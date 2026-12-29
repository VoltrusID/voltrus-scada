# Custom web pages

A customer or system integrator can put their own web pages into a Voltrus SCADA
project and give them live tags, alarms and permission-checked writes. The
server hosts the pages on its own port, next to the web client; a page gets a
short-lived page token from the signed-in session and opens one WebSocket that
speaks small JSON messages.

Three pieces, all served by the server:

| | What |
|---|---|
| `/custom/<page>/` | your files, from the custom folder |
| `/custom/voltrus-components.js` | the [components](#components): equipment symbols, values, trends, alarms, buttons |
| `/custom/voltrus-live.js` | the [client library](#client-library) the components use, for pages that draw their own |
| `POST /api/v1/live/token` | a [page token](#page-tokens) |
| `GET /api/v1/live/ws` | the [live WebSocket](#protocol) |

A page built from the components needs no JavaScript of its own:

```html
<!doctype html>
<meta charset="utf-8">
<script type="module" src="/custom/voltrus-components.js"></script>
<vt-status></vt-status>
<vt-pump tag="p101a_run" alarm="p101a_fault" label="P-101A"></vt-pump>
<vt-tank level="raw_tank_level" label="T-101"></vt-tank>
<vt-value tag="intake_flow" label="Intake flow"></vt-value>
<vt-alarms></vt-alarms>
```

The example page [`scenarios/wtp-hmi/custom/plant-overview/`](../scenarios/wtp-hmi/custom/plant-overview/)
uses nothing else.

![The example page: intake, clearwell and power sections in the light ISA-101 theme: symbols, values with units, two fixed-scale trends and the page's alarm list](images/custom-web-ui.png)

## Hosting

Pages live in the custom folder, one folder per page:

```
custom/
  plant-overview/
    index.html
    page.css
```

`/custom/plant-overview/` serves `index.html`; `/custom/` lists the pages. The
folder is `custom_ui.dir` in `config.yaml`; by default `custom/` in the Studio
project folder when the runtime serves a Studio project (`project_dir`), else
`custom/` in the server's working directory. Files are read on every request, so
an edit shows on the next reload.

```yaml
custom_ui:
  enabled: true              # false: no pages, no tokens, no live endpoint
  dir: /srv/voltrus/custom   # default: <project_dir>/custom or ./custom
  allowed_origins: []        # other origins whose pages may connect (default: none)
  token_ttl_secs: 300        # how long a page token can open a connection (30..3600)
  max_connections: 200       # live connections open at once, all users together
```

Pages get the same security headers as the web client. The Content Security
Policy allows scripts and styles from the server itself only (and Google Fonts
for styles), so put scripts in `.js` files: inline `<script>` blocks and
`onclick=` attributes do not run. The pages themselves are public, like the
sign-in page; the data needs a page token.

### Other origins

By default the live endpoint accepts browser connections only from pages of the
same server (the `Origin` must match the `Host` the request came to). A page
hosted elsewhere needs its origin in `custom_ui.allowed_origins`, and, to fetch
a token with the session cookie, in `cors_origin` too. Clients that are not
browsers send no `Origin` and are not limited by it; they still need a token.

## Page tokens

`POST /api/v1/live/token` (`?read_only=true` for a token without write rights)
answers for the user of the session cookie or for an API key (`X-API-Key`):

```json
{"token": "vlt1.eyJzdWIiOi…", "expires_in": 300, "user": "op1", "role": "operator",
 "can_write": true, "url": "/api/v1/live/ws", "protocol": 1}
```

* A token opens a connection within `token_ttl_secs` (default 5 minutes). The
  connection then stays open while the account keeps its access; the client
  library takes a new token for every reconnect.
* Its rights follow the role. Viewers and read-only API keys get read only;
  operators, demo users and integration keys may also write and acknowledge
  alarms. A page can ask for less with `read_only=true`.
* **Admin accounts get no page token** (403, code `admin_refused`). Sign in to
  custom pages with an operator or viewer account.
* Sign-in itself is the normal one (`POST /api/v1/auth/login`, or the web
  client): lockout, password rules and add-on sign-in providers apply. There is
  no Basic-auth shortcut.
* A page token is not a session token: it is signed under its own prefix, is
  accepted only by `/api/v1/live/ws`, and no other route takes it.
* The connection is checked again every 30 seconds and whenever access changes
  anywhere: a disabled or deleted user, another role, a sign-out of the session
  the token came from, or a revoked key closes it (code 1008).

## Protocol

`GET /api/v1/live/ws` upgrades to a WebSocket. Every message is one JSON object in a
text frame, with a `type`. Version 1.

### Client to server

| `type` | Fields | |
|---|---|---|
| `hello` | `token`, `version` (1) | must be the first message, within 10 s |
| `subscribe` | `id`, `tags` (keys) or `query`, `deadband`?, `min_interval_ms`? | tag values; the same `id` again replaces the list. A `query` is resolved when subscribing |
| `get` | `req`, `tags` | the latest values, once |
| `find` | `req`, `query` | tags matching a [query](scripting.md#queries) |
| `subscribe_alarms` | `id` | the open alarms, then every change |
| `unsubscribe` | `id` | |
| `write` | `req`, `tag`, `value`, `reason`? | needs write rights |
| `ack_alarm` | `req`, `alarm` (id) | needs write rights |
| `ping` | | answered with `pong`; also keeps the connection from going idle |

### Server to client

| `type` | Fields | |
|---|---|---|
| `welcome` | `version`, `user`, `role`, `can_write`, `heartbeat_ms`, `limits` | after a valid `hello` |
| `snapshot` | `id`, `values`, `meta` | every tag of a new subscription, once |
| `values` | `req`, `values` | answer to `get` (`null` for an unknown tag) |
| `found` | `req`, `tags` | answer to `find`: `[{key, name, unit, decimals, min, max, path, device, instance?, type?, role?}]` |
| `update` | `id`, `values` | only the tags that changed |
| `alarms` | `id`, `active` | the open alarms (also after missed events) |
| `alarm` | `id`, `event`, `alarm` | `raised`, `acknowledged`, `resolved`, `shelved`, `unshelved` |
| `write_result` | `req`, `status`, `code`?, `message`?, `command`? | `acked`, `failed`, `expired`, `cancelled`, `rejected`, or `queued` after 15 s without an answer |
| `ack_result` | `req`, `ok`, `code`, `message` | |
| `heartbeat` | `ts` | every 5 s |
| `pong` | | |
| `error` | `code`, `message`, and `id` or `tags` where it applies | see [errors](#errors) |

A value is `{"v": 412.5, "q": "good", "s": "normal", "ts": 1765400000123}`: `v`
the value (`null` when it could not be read), `q` the data quality (`good`,
`uncertain`, `uncertain_stale`, `bad`, `bad_comm_failure`, `bad_device_error`,
`bad_config_error`, `bad_no_value`), `s` the tag status (`normal`, `warning`, `critical`,
`offline`), `ts` when the value was read (Unix ms). `meta` on the snapshot gives
each tag's `name`, `unit`, `decimals`, `min` and `max` as configured, and its
alarm `limits` (`high_warn`, `high_crit`, `low_warn`, `low_crit`, `null` when not
set). `history_silence_ms` is the longest stretch without stored samples that is
normal for the tag: 0 when every reading is stored, the heartbeat of its history
deadband, or `null` when it is stored on change only.

```
→ {"type":"hello","token":"vlt1.…","version":1}
← {"type":"welcome","version":1,"user":"op1","role":"operator","can_write":true,"heartbeat_ms":5000,"limits":{…}}
→ {"type":"subscribe","id":"s1","tags":["raw_tank_level","p101a_run"],"deadband":0.5}
← {"type":"snapshot","id":"s1","values":{"raw_tank_level":{"v":58.2,"q":"good","s":"normal","ts":…},"p101a_run":{…}},"meta":{…}}
← {"type":"update","id":"s1","values":{"raw_tank_level":{"v":58.9,"q":"good","s":"normal","ts":…}}}
→ {"type":"write","req":"r1","tag":"p101a_run","value":0}
← {"type":"write_result","req":"r1","status":"acked","command":"live-…","latency_ms":12}
```

* **Only what changed.** After the snapshot, an `update` carries only the tags
  of that subscription whose value, quality or status changed; the rest of the
  list is never resent. Several changes that arrive together share one frame.
* **Deadband and rate.** `deadband` (absolute, in the tag's unit) sends a value
  only when it moved more than that from the last value sent; a quality or
  status change always goes out. `min_interval_ms` sends a tag at most once per
  interval, and the newest value when the interval is over.
* **Latest value wins.** A client that reads slowly does not build a backlog:
  each tag is sent at its newest value when the client is ready again.
* **Writes** take the same road as `POST /api/v1/tags/{id}/write` and the web
  client: the tag's write policy (writable, range, mandatory reason, rate
  limit), the command queue and the audit trail, under the user or key of the
  token (origin `session` or `api_key`). A write that needs an electronic
  signature is refused with code `signature_required`; sign it in the HMI.
  Acknowledging an alarm is audited like the web client's.
* **Alarms** come as the open list first (`active`, `acknowledged` or `shelved`,
  not resolved: `id`, `tag`, `name`, `severity`, `priority`, `state`, `message`,
  `value`, `ts`), then one `alarm` message per change. A change event carries
  the fields that changed; merge it into the alarm with the same `id`.

### Limits

| | |
|---|---|
| message from the client | 256 KiB |
| subscriptions per connection | 32 |
| tags per connection | 10,000 |
| messages from the client | 50 per second (bursts of 100) |
| writes and acknowledgements | 10 per second per connection |
| idle | closed after 60 s with nothing from the client (the library pings every 20 s) |
| slow client | a frame not taken within 10 s closes the connection |
| connections | `custom_ui.max_connections` (503 when full) |

HTTP requests (the token route, the pages) are rate limited like the rest of the
API.

### Errors

`{"type":"error","code":"unknown_tags","message":"…","id":"s1","tags":["no_such_tag"]}`

| `code` | |
|---|---|
| `unauthorized` | invalid or expired token, or the account changed; the connection closes |
| `hello_timeout`, `bad_message`, `unsupported_version` | |
| `unknown_tags` | tags of a subscription that do not exist (the others are subscribed) |
| `too_many_subscriptions`, `too_many_tags`, `rate_limited` | |
| `idle_timeout` | the connection closes |

On `write_result` and `ack_result`: `read_only`, `forbidden`, `unknown_tag`,
`not_writable`, `invalid`, `rate_limited`, `signature_required`, `not_active`
(a standby node of a redundant pair), `internal`.

### One API with scripts

The live endpoint is the [scripting tag API](scripting.md#the-tag-api) over the
network, with the same meaning: `get` is `tags.get`, `find` takes the same
queries as `tags.find`, `subscribe` behaves as `tags.subscribe` (snapshot first,
then only changed tags, deadband and minimum interval, newest value wins), and
`write` goes through the same write policy, command queue and audit as
`tags.write`. Only the identity differs: a page writes as its signed-in user, a
script as `script:<name>`.

| Script | Live endpoint | voltrus-live.js |
|---|---|---|
| `tags.get(key)` | `get` | `live.get(keys)` |
| `tags.find(query)` | `find` | `live.find(query)` |
| `tags.subscribe(keysOrQuery, cb, opts)` | `subscribe` | `live.subscribe(keysOrQuery, cb, opts)` |
| `tags.write(key, value)` | `write` | `live.write(key, value)` |

## Client library

`voltrus-live.js` is one ES module (about 210 lines, MIT licensed, source in
[`sdks/voltrus-live/`](../sdks/voltrus-live/)). It works from a
`<script type="module">` with no bundler, fetches a token, reconnects with
backoff and subscribes again, and calls one callback per tag.

```js
import { connect } from '/custom/voltrus-live.js';

const live = connect({
  onStatus: (state, detail) => console.log(state), // connecting | open | closed | signed_out
  // readOnly: true, base: 'https://scada.example.com', getToken: async () => '…'
});
const off = live.subscribe('raw_tank_level', (value, info) => {
  // info: { v, q, s, ts, unit, name, decimals, min, max }
});
live.subscribe('chlorine_residual', show, { deadband: 0.02 });
live.subscribe({ type: 'pump', role: 'run' }, (running, info, key) => mark(key, running));
const pumps = await live.find({ type: 'pump' });
const now = await live.get(['raw_ph', 'treated_ph']);
live.alarms((open, event) => render(open));
await live.write('p101a_run', 0);   // resolves with the result; rejects with .code
await live.ackAlarm(42);
live.info;                           // { user, role, can_write, … } once connected
off();                               // stop that callback
```

Tags asked for in one go are sent as one subscription. A token request answered
401 or 403 sets the state `signed_out`; sign in (for instance with
`POST /api/v1/auth/login`) and call `live.reconnect()`.

## Components

`voltrus-components.js` is the fixed component set for custom pages. A page
author, a person or an AI, picks components, places them and binds them to
tags. Nobody draws symbols or chooses colours: the look is built in and a page
cannot change it.

* An ISA-101 light/mid grey plant with dark text (plant `#D3D6DA`, panels
  `#E0E3E6`, text `#1B1F24`). Colour appears only for abnormal states.
* A dark theme with the same rules for control rooms that want one:
  `<html data-vt-theme="dark">` (or `<meta name="vt-theme" content="dark">`).
  The theme is the only choice a page makes; page CSS can follow it with
  `var(--vt-stage)`, `--vt-panel`, `--vt-text`, `--vt-muted` and `--vt-rule`.
* The alarm colours of the Voltrus HMI: priority 1 red square, 2 orange
  triangle, 3 yellow diamond. Critical alarms are priority 1, warnings
  priority 2, others priority 3.
* No glow, gradients or drop shadows.
* Every value with its unit (the tag's configured unit, or `unit=`).
* Plus Jakarta Sans.

The components render inside a closed shadow root; page CSS places them (grid,
flex, margins) but does not reach inside.

### States

Every equipment symbol shows the same states:

| State | Looks like |
|---|---|
| running (open, closed breaker, online, producing) | body filled dark grey (light grey in the dark theme) |
| stopped | body hollow, grey outline |
| alarm, unacknowledged | outline in the priority colour, priority mark, both blinking |
| alarm, acknowledged | outline in the priority colour and the priority mark, steady |
| bad quality, stale or offline | dashed magenta outline, "No data", value struck through |

An alarm counts when an open alarm is on one of the component's tags, or when
its `alarm` tag is non-zero.

### Alarms of this page only

`<vt-alarms>` (list or banner) shows the open alarms of its page, not the whole
plant's. By default the page is the tags its components are bound to. To scope
it to an area, an asset or a tag query instead, set one of:

| Attribute | Shows the alarms of |
|---|---|
| `path="wtp/intake/**"` | tags under a path of the tag tree (an area) |
| `device="wtp"` | the tags of a device |
| `type="pump"`, `instance="P-101B"` | an equipment type or one instance (an asset) |
| `tags="p101b_fault,raw_tank_level"` | these tags |
| `query='{"key":"p10*"}'` | any [tag query](scripting.md#queries) |
| `scope="all"` | every tag of the plant |

### Trends

`<vt-trend>` draws on a fixed scale: the tag's engineering range (`min` and
`max` of the tag, or `min=` / `max=` on the element), never the spread of the
data, so a small move looks small. The band between the tag's low and high
alarm limits is shaded as the normal band, and the limits are dashed lines. The
line is open where there is no data: an outage in the stored history, a value
that went stale, or a lost connection. For a tag stored on change only, a silent
stretch of history is normal and stays joined.

![The example page with one unacknowledged alarm: pump P-101B outlined red with a blinking priority-1 square, the banner and the alarm list offering Acknowledge](images/custom-web-ui-alarm.png)

### For AI authors

Write one HTML file that loads `/custom/voltrus-components.js` and places these
elements. Use only these elements and plain layout CSS (grid, flex, gaps,
headings). Do not draw SVG, pick colours, add shadows or gradients, or write
JavaScript: the components do all of it. Use tag keys exactly as configured in
the project.

| Element | Attributes | Shows |
|---|---|---|
| `<vt-pump>` | `tag` (run, non-zero = running), `alarm`?, `value`?, `unit`?, `label` | pump |
| `<vt-compressor>` | same as pump | compressor |
| `<vt-chiller>` | same as pump | chiller |
| `<vt-valve>` | `tag` (non-zero = open), `alarm`?, `label` | valve |
| `<vt-tank>` | `level` (tag), `min`? `max`? (default the tag's range), `unit`?, `alarm`?, `label` | tank with its level |
| `<vt-incomer>` | `tag` (breaker closed), `value`? (e.g. voltage), `unit`?, `alarm`?, `label` | incomer breaker on a busbar |
| `<vt-ups>` | `tag`? (online), `value`? (e.g. charge %), `alarm`?, `label` | UPS |
| `<vt-pv>` | `tag`? (producing), `value`? (power), `alarm`?, `label` | PV array |
| `<vt-instrument>` | `tag` (measurement), `function` (e.g. `PT`, `AT`), `loop` (e.g. `101`), `unit`?, `label` | ISA instrument bubble and its value |
| `<vt-value>` | `tag`, `label`?, `unit`?, `decimals`? | a value with its unit |
| `<vt-trend>` | `tag`, `minutes` (default 10), `min`? `max`? (default the tag's range), `label`?, `unit`? | trend on a fixed scale with the normal band, live values after the history the session may read |
| `<vt-alarms>` | `mode` (`list` or `banner`), `max` (rows, default 8), scope: `path`/`device`/`type`/`instance`/`tags`/`query`/`scope="all"` (default: this page's tags) | this page's open alarms, with Acknowledge when the user may |
| `<vt-button>` | `tag`, `value`, `label`, `confirm`? (question asked first) | writes the value; disabled for read-only users |
| `<vt-status>` | | connection state, user, and a sign-in form when signed out |

Equipment symbols take `size="s"` or `size="l"`; `decimals` overrides the tag's
decimals. A complete page:

```html
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Pump station</title>
  <link rel="stylesheet" href="page.css">
  <script type="module" src="/custom/voltrus-components.js"></script>
</head>
<body>
  <header><h1>Pump station</h1><vt-status></vt-status></header>
  <vt-alarms mode="banner"></vt-alarms>
  <div class="row">
    <vt-tank level="wet_well_level" label="Wet well"></vt-tank>
    <vt-pump tag="p1_run" alarm="p1_trip" value="p1_speed" label="P-1"></vt-pump>
    <vt-pump tag="p2_run" alarm="p2_trip" value="p2_speed" label="P-2"></vt-pump>
    <vt-valve tag="dv1_open" label="DV-1"></vt-valve>
    <vt-instrument tag="discharge_pressure" function="PT" loop="110" label="Discharge"></vt-instrument>
  </div>
  <div class="row">
    <vt-value tag="flow_out" label="Outflow"></vt-value>
    <vt-trend tag="wet_well_level" minutes="30"></vt-trend>
    <vt-button tag="p1_run" value="0" label="Stop P-1" confirm="Stop pump P-1?"></vt-button>
  </div>
  <vt-alarms max="10"></vt-alarms>
</body>
</html>
```

```css
/* page.css: layout only */
body { margin: 0; padding: 20px; background: var(--vt-stage); color: var(--vt-text); font-family: 'Plus Jakarta Sans', system-ui, sans-serif; }
header { display: flex; justify-content: space-between; align-items: baseline; }
.row { display: flex; flex-wrap: wrap; gap: 28px; align-items: flex-end; margin: 16px 0; }
vt-alarms[mode="banner"] { display: block; }
```

## The example page

[`scenarios/wtp-hmi/custom/plant-overview/`](../scenarios/wtp-hmi/custom/plant-overview/)
is an overview of the water treatment plant simulator: intake (tank, two pumps,
one with a trip, a valve, raw turbidity), clearwell and distribution, power
(mains incomer, PV inverter, ESS battery), two trends, the alarm banner and list,
and Start/Stop buttons for P-101A that are disabled for viewers.

```
(cd scenarios/wtp-hmi/plant-sim-rs && cargo build --release)
scenarios/wtp-hmi/plant-sim-rs/target/release/voltrus-plant-sim &   # the plant, Modbus on :5030
cd scenarios/wtp-hmi && ../../target/release/voltrus voltrus.yaml   # serves ./custom
python3 scenarios/wtp-hmi/seed.py --log server.log  # names, units, alarms, write policies
```

Then open `http://localhost:3100/custom/plant-overview/` and sign in as an
operator or viewer (create one under Users; admins get no page token).

## Measured

`scenarios/live-bench/bench.py` starts the OPC UA simulator with N tags, a
server on a fresh database, imports the tags and runs one client
(`client.mjs`, Node's WebSocket) signed in as a viewer, subscribed to every tag
(the N simulator tags plus the server's own 6).
Latency is the time from the value's read timestamp to its arrival at the
client, on one machine (Ryzen 5 PRO 4650U laptop), 60 s windows.


Measured on v0.59 (release build). The OPC UA simulator ticks every 1 s or
100 ms and changes the share of tags given; one tag (`send_time`) carries the
simulator's send time, so latency is split into simulator → server cache (OPC
UA) and server cache → page (this endpoint).

| Tags | Tick, change | Frames/s | Values/s | Bytes/s | Sim → page p50 / p95 | Sim → cache p50 / p95 | Value read → page p50 / p95 / p99 |
|---|---|---|---|---|---|---|---|
| 166 | 1 s, 100 % | 1.2 | 155 | 10.7 kB | 508 / 908 ms | 507 / 908 ms | 508 / 908 / 908 ms |
| 166 | 100 ms, 10 % | 6.2 | 176 | 12.6 kB | 6.3 / 7.2 ms | 6.1 / 6.5 ms | 7 / 107 / 108 ms |
| 1,000 | 1 s, 100 % | 1.2 | 950 | 65.5 kB | 410 / 912 ms | 408 / 908 ms | 410 / 912 / 914 ms |
| 1,000 | 100 ms, 10 % | 6.9 | 1,008 | 70.8 kB | 7.4 / 8.4 ms | 6.3 / 6.7 ms | 8 / 109 / 110 ms |

* The endpoint adds about 0.2 ms (166 tags) to 1.1 ms (1,000 tags) at the
  median between the server cache and the page; the rest is the OPC UA
  subscription's sampling (up to one tick).
* Changes that arrive together share a frame: one frame per cache update, plus
  the heartbeat. Each value is about 70 bytes of JSON; only changed tags are
  sent.
* Deadband, with values that move like a process signal (`opcua-sim --wave`:
  a slow ±10 sine plus noise of σ 0.2, every tag changing every second):

| Tags | Deadband | Values/s | Bytes/s | Cut |
|---|---|---|---|---|
| 166 | none | 155 | 12.0 kB | |
| 166 | 0.5 | 75.7 | 5.9 kB | 51 % |
| 166 | 1.0 | 45.7 | 3.6 kB | 70 % |
| 1,000 | none | 933 | 72.1 kB | |
| 1,000 | 0.5 | 450 | 34.8 kB | 52 % |

```
scenarios/live-bench/bench.py --bin target/release --tags 166 --rate-ms 100 --change-pct 10
scenarios/live-bench/bench.py --bin target/release --tags 166 --rate-ms 1000 --change-pct 100 --wave --deadband 0.5
```

## Not in version 1

* History over the live connection (`vt-trend` reads `/api/v1/history` with the
  session cookie, so a page signed in with an API key token shows live values
  only).
* Writes that need an electronic signature, and string tags.
