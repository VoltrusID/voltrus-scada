# Upgrade notes

Changes in behaviour that can need action when upgrading. The repository has
no changelog file: release notes are generated from pull requests, so this
page is where such changes are written down. Newest release first.

## v0.86.0

Nothing to do. The native console and Studio now draw the shapes and text that
screens are built from (the industry templates, imported InTouch screens), with
their live colours, levels, movement and blinking, at the screen's own size and
background. Clicking a button or a piece of equipment opens its screen or popup,
and Esc closes a popup. Shapes and text can be added and edited in the Designer
there. Popup screens no longer have a tab outside the Designer, as on the web.

Buttons that write a value or run a script still need the web client: the
console says so and sends nothing. Images and 3D screens are not drawn there yet.

## v0.85.0

Nothing to do. The macOS console can run in Apple's App Sandbox, which a Mac App
Store build needs: recent Studio projects open again there. In that build the local station
setup and the Voltrus Connect (Pro and AI) features are not offered. The direct
download, Windows and Linux are unchanged.

Fixed on macOS: closing a Studio project told its runtime to stop, but the runtime
never heard it and was killed after 5 seconds. It now saves and stops at once. On
macOS and Linux a project's runtime also stops by itself when the console was
killed or crashed.

## v0.84.0

Nothing to do. Live values are painted before the trends beside them, and
Modbus, S7, EtherNet/IP, BACnet and Voltrus PLC devices are read every
`interval_ms`, counted from the start of one read to the start of the next.
Before, the pause came after each read, so the real interval was longer by the
time the read took. A slow device can therefore be read more often than before;
between two reads there is always a pause of at least a tenth of the interval.
Raise `interval_ms` for a device that cannot keep up.

## v0.83.0

- **Two-step sign-in.** Each user can turn on a code from an authenticator app
  for their own account; nobody has to. The web client, the native console and
  the command line ask for it. An older native console cannot sign in to an
  account that has it on; update it first. Pairing the phone app and Studio's
  Deploy do not ask for a code. See [Two-step sign-in](two-step.md).
- **The server keeps its secret.** Without `auth_secret` in the config the server
  used to make a new one at every start, which signed everyone out. It now keeps
  it in `auth-secret` beside the database: back that file up with the database.
  Hot-standby pairs need the same `auth_secret` in both configs.

## v0.82.0

Nothing to do: HTTPS is off until `tls:` is in the config. With `tls: {}` the
server makes its own certificate and serves HTTPS on the same port, or uses the
certificate and key you name. Plain HTTP then works from the server's own
computer only; from the network, pages are sent on to `https://` and anything
carrying data is refused with 426, so change scripts, gateways and consoles to
`https://` when you turn it on. See [HTTPS](https.md).

## v0.81.0

Nothing to do for the server. The native operator console gets the look the
web client got in v0.80.0. Preferences, shortcuts and saved layouts are kept.
What operators will notice:

- **Two bars at the top.** Overview, Screens, Alarms, Trends, Tags and More;
  under Screens a second bar with the site's screens. Dashboard and Mimic are
  now the Cards and Drawing views of the same screen (⌘6 and ⌘7 as before).
  Tag tree and the performance HUD moved to More and the command palette.
- **The server's address** is in the status bar and the tooltip of the
  signed-in user, no longer beside the logo.
- **Drawings are larger.** They are fitted by what is on them, and the alarm
  strip is one line on windows lower than 1200 px.
- **Gauges, bars, lights and the LED display are redrawn** at the same size and
  with the same settings, as in the web client. A tag without limits is no
  longer drawn in red, low limits are shown, a stopped pump's light is hollow,
  and the LED display shows the right digits.
- **On/off tags read as a state** (Running, Closed, Tripped) on cards, in Trends
  and on the Overview.
- **Trends gives every tag its own lane** with its limits, and shows the values
  under the pointer.
- `--screen` works with `--page mimic` without `--edit`, and
  `VOLTRUS_NATIVE_BACKGROUND=1` opens the console behind other windows.

## v0.80.1

Nothing to do. On windows lower than 1200 px (laptops and full HD monitors)
the alarm strip under a plant screen is one line: the counts and the worst
alarm, with its Acknowledge button. The drawing uses the room, so its side
margins are narrower. Taller windows keep three rows, phones and narrow windows
two.

## v0.80.0

Nothing to do. The web client has a new look, that of voltrus.id. Screens,
layouts, colours set on tags and saved settings are kept. What operators will
notice:

- **Two bars at the top.** The first has the pages (Screens, Alarms, Tags,
  Shift, More), the second the site's screens. Screens that do not fit are
  under "N more" instead of being cut off. What was in the ⋮ menu is under
  More. A button switches between light and dark.
- **Alarms is a page**, not a drawer: those waiting for someone first, with
  the live value, the limit, the shelve form and the tag's `alarm_action`
  ("What to do") beside the list. Phones keep the list.
- **Repeats of an alarm take one row.** Open alarms of the same source, kind
  and severity are shown once with how often they were raised; Acknowledge and
  Shelve on that row apply to all of them. The server still keeps, counts and
  logs each alarm on its own.
- **On/off tags are shown as a state** (Running, Closed, Tripped) instead of a
  line chart: tags from 0 to 1 without decimals or unit, on the default chart
  type. The word and picture come from the tag's name. Pick another chart type
  to have the number back. The History mode still draws them as a chart.
- **Charts on cards have no axis figures.** The value is above the chart and
  the full chart is one click away.
- **Screens nobody has arranged** lay their cards out anew, with on/off tiles
  half as wide. Arranged screens stay as they are.
- **Gauges, bars, trends and lights on plant screens are redrawn**, at the same
  size and with the same settings. The value takes the colour of the tag's alarm
  state. A tag without limits used to be drawn in red, and low limits were not
  shown; both are fixed. A thin amber or red line marks where a tag is out of
  limits. A status light on an on/off tag that is off is now hollow, not green.
- **The LED display shows its digits right.** Most were drawn with the wrong
  segments, and the decimal point was missing.
- The alarm banner under a plant screen shows two alarms on windows lower than
  1000 px, three on taller ones.

The client serves its two typefaces (Plus Jakarta Sans and JetBrains Mono, SIL
OFL 1.1) itself; nothing is loaded from the internet.

## v0.79.0

Nothing to do. MCP answers now fit the size limit instead of being refused:

- **`read_history` sizes its answer to the caller's byte limit** (400 KB, or
  `mcp.public.max_response_bytes` on the public endpoint, 96 KB by default).
  When the series would not fit, it reads them again with fewer points per tag
  (wider buckets, sparser samples) and says so: `"downsampled": true`,
  `bucket_ms` (the span each point stands for) and a `note`. On the public
  demo, 2 tags over 24 h with `agg: sampling` were refused (over 96 KB); they
  now answer with fewer samples per tag. It refuses only when even 24
  points per tag do not fit. `times_omitted` is gone: uneven series always
  keep their times.
- **Public list answers that are too long are cut, not refused.** On the
  public endpoint a list answer over `max_response_bytes` (`read_live_values`,
  `list_tags`, `list_alarms`, ...) keeps as many leading entries as fit and
  adds `cut_to_fit`: `field`, `shown`, `total` and a note that more are
  available. `count` then counts what is shown, and `list_tags`' own
  `truncated` is `true`. An answer with nothing to cut is refused as before.

## v0.78.0

Nothing to do; a server without a `history:` block gets the defaults below.

- **History answers have a point budget.** `GET /api/v1/history`,
  `GET /api/v1/export/csv` and MCP `read_history` answer at most
  `history.max_points` points (default 200 000), all tags together, each tag
  thinned evenly to its share. A trend of one tag is unchanged; a trend of
  every tag of a large project gets fewer points per tag (365 tags over 24 h:
  547 each instead of 2 000, or 10 000 with full detail). The answer carries
  `points_per_tag`. On the public demo the trend of every tag over a day at
  full detail had taken the server from 66 MB to 316 MB for a moment.
- `points=N` (new) asks for fewer points per tag; the web client sends the
  chart's width in pixels, and `points=180` for the live sparklines it loads
  at sign-in (they used to ask for every sample of 30 minutes and keep 180).
- At most `history.max_concurrent` (default 4) history queries build at once;
  others wait up to 30 s, then get 503 with a message.
- `history.roles.<role>` sets stricter limits for a role: `max_tags`,
  `max_window_hours`, `max_points`, `max_concurrent`. A query over a limit is
  answered 400 (429 for too many at once) with a message the Trends page
  shows. See [historian.md](historian.md#query-limits).
- A simulated tag that was never fed could be asked for a generated history
  of one point per second over any custom window (ten years: 315 million
  points). It is capped like stored history.

## v0.77.0

Nothing to do; every existing command and option works as before (tests pin
them: `tests/cli_legacy.rs`). New:

- **A command-line client for running servers** ([cli.md](cli.md)):
  `voltrus login`, `status`, `tags list|get|read|watch|write`,
  `alarms list|active|ack|shelve|unshelve|journal|summary|watch`, `events`,
  `audit`, `history` (CSV/JSON export, aggregates), `devices`, `users`,
  `screens`, `project pull|diff|apply` (infrastructure as code with exit
  codes for CI), `api`, `completions`. Saved credentials go to
  `~/.config/voltrus/cli.toml` (`%APPDATA%\Voltrus SCADA\cli.toml` on
  Windows), readable by the user only.
- `voltrus discover --protocol` adds S7, EtherNet/IP, OPC UA, DNP3 and BACnet
  to the Modbus TCP scan. Without `--protocol` it prints the same JSON as
  before.
- `voltrus --version`.
- `GET /api/v1/auth/me` answers for an API key too (`api_key: true`, its
  role), so a client can tell which role a key has.

Fixes:

- `voltrus backup` and the archive `export` copied the database at about
  80 KB/s (5 pages per 250 ms): 40 seconds for a 3 MB database, hours for a
  large one. They copy 4 MB per step now.
- Applying a project file and then comparing it with the server reported
  changes that were not there: screen symbols and connections listed in
  another order than export writes them, and floats that came back one digit
  off from stored JSON. Both compare equal now, so `voltrus project diff`
  right after `project apply` (or `project import`) is clean.

## v0.76.2

Nothing to do. The Linux (musl) release binaries are built with Zig 0.15.2
again. The newer Zig the release build had picked up replaces musl's malloc with one
that never gives freed memory back, so a long-running server's memory only
went up (the public demo: 30 MB after start, 140 MB after a day). Building
Voltrus yourself with `cargo zigbuild` for a `*-linux-musl` target: use Zig
0.15.x. `GET /api/v1/history` answers the same JSON with less memory: a trend
of every tag no longer builds an intermediate JSON tree (one day of every tag
of the demo plant at `detail=full` peaked at 376 MB, now 309 MB).

## v0.76.1

Nothing to do. `explain_stop` names the machine without "Running", lists as
"already stopped" only the machines on the same screens as the one asked
about (its line or area; every machine when it is on no screen), reads
another machine's stop code only from its own tags, says when a machine was
stopped for the whole window, and keeps older stops' alarms to the machine's
own, so answers stay small.

## v0.76.0

Nothing to do when upgrading. New, all optional and off unless configured:
`mcp.public` (anonymous read-only MCP access for a public demo),
`mcp.instructions` (plant notes for AI clients) and the read tool
`explain_stop`. See [mcp.md](mcp.md#public-read-only-endpoint). A client that
counts the MCP tools sees one more.

## v0.75.2

Two items can need action:

- A Prometheus scraper that signs in as a non-admin user needs an API key
  (`X-API-Key`, or `?api_key=` on `/metrics`) or an admin account.
- A script that signs in as a viewer or operator and reads device addresses
  from `/api/v1/modbus-devices` or `/api/v1/docs/topology` needs an API key or
  a configuration role (admin, demo). `/api/v1/networks` needs a configuration
  role or an `integration` key, `/api/v1/integration/connection-info` an admin.

The first start on a database with many stored alarms takes longer, because it
adds three small indexes; on a slow disk count on up to a minute for 250,000
alarms.

**Shared demo accounts (`shared_accounts`) and viewers:**

* **A shared demo account can't sign.** Electronic signatures name one person,
  and a shared login is many people. Wrong passwords at a signature by a shared
  account are no longer counted, so they never lock the account or end the
  other visitors' sessions.
* **A shared demo account can't pair phones.** Each visitor's phone took one of
  the site's 50 places for a week, so a visitor could fill them and block
  pairing for everyone, the admin included. Pairing is refused for it now.
* **Phones are limited per user:** at most 10 paired phones each (the site keeps
  its limit of 50), and at most 5 open pairing codes; a new code drops the
  oldest. The new refusal answers 409 with the code `user_device_limit`.
* **`/metrics` needs an API key or an admin sign-in.** It was open to every
  signed-in user.
* **Viewers and operators no longer see how the server reaches its devices:**
  device addresses and ports in `/api/v1/modbus-devices` (`ip` and `port` are
  `null`) and in `/api/v1/docs/topology` (empty), and the host name in
  `/api/v1/system` and `/api/v1/hw/report` (empty).
  `/api/v1/integration/connection-info` is admin only and `/api/v1/networks`
  (the server's interfaces) needs a configuration role.

**Alarms and recording:**

* **Opening alarms, trends, exports or statistics no longer stops recording.**
  These reads used the same database connection as the historian. On a large
  database or a slow disk they took many seconds, and until they ended no sample
  was stored, no alarm was evaluated and every page waited. They now have
  read-only connections of their own. The gaps this left in the stored history
  stay: they are missing samples, not a display fault.
* **The alarm lists, the alarm summary and the task that ends expired shelving**
  (every minute) no longer read the whole alarm history.
* **The alarm panel under a screen counts every open alarm.** It looked at the
  latest 50 alarms only, so an older open alarm was missing from it while the
  bell counted it. New: `GET /api/v1/alarms?status=unresolved`, every alarm that
  has not cleared, acknowledged and shelved ones included.
* **`status=active` and the alarm summary leave out alarms that have cleared.**
  An alarm that cleared before it was shelved came back as active when the
  shelving ended.
* **Alarm analytics name the tag.** `source_name` was empty, and the web client
  showed only bars and numbers. A tag has one row, under its current name.
* **A screen that is slow to load shows "Loading…"**, not the picture of the
  screen before it under the new name.

## v0.75.1

One item can need action: a script or page that looks for unread tags by the
quality `bad_comm_failure` must also accept the new `bad_no_value`.

* **Setup no longer stops at "VCRUNTIME140.dll was not found".** On a PC where
  an older Windows Setup (up to v0.74.3) failed because the Visual C++ runtime
  was missing, the new Setup ran the old program once more, and Windows showed
  that message again; an unattended install waited there for a click. Setup now
  asks Windows about the service and never runs the program it replaces.
  Nothing needs action: there is no need to delete the old `voltrus.exe` first.
* **A device that is off when the server starts is shown as offline.** The
  native console said "0 offline" and "No value received yet" until the
  device's next connection attempt, up to 30 seconds later, and the web client
  showed the last stored values as current for as long. Clients now get every
  tag and device link as soon as they connect.
* **New data quality `bad_no_value`:** the tag was not read since the server
  started and its device is not known to be offline. These tags had
  `bad_comm_failure` before, which now always means an unreachable device.
  Their status stays `offline`. A script or page that tests for
  `bad_comm_failure` to find unread tags should test for both.
* **Devices that never answered are listed as offline** in `/api/v1/live`,
  `/api/v1/health`, `voltrus_device_up` (0) and the MCP device list, where
  they were missing or `unknown`. In `/api/v1/live` their `timestamp` is 0.
* **Isolated drivers report a device that stops answering.** With
  `driver_isolation.protocols` set (off by default), a device that stopped
  answering stayed online, with its last values and no `device_disconnected`
  event, for as long as its driver process ran. Values of polled devices only
  turned stale. It now goes offline as it does without isolation, so expect
  communication alarms and events that were missing before.
* **Quick Start leaves gauges room:** a register that read 98 got a gauge of
  0–100. The range is now at least half again the scanned value (0–200).
  Existing tags keep their range; change it in the Data Manager.

## v0.75.0

Read two items first. CSV files made with a tag's CSV button in v0.47.0 to
v0.74.5 hold generated numbers, not measurements: discard them and export the
period again. Tags of a Voltrus PLC showed 0.00 as a normal value and never
raised their limit alarms: check their limits, because they alarm from now on.

* **The wizard's Quick Start connects the PLC.** System > Wizard > Quick
  Start said the PLC was connected, but never saved its address or started
  polling, so its tags stayed OFFLINE. It now adds a Modbus device (Data
  Manager > Modbus) that is polled at once and after a restart, with its tags
  on a dashboard of their own. It scans the addresses you give, leaves out
  registers that read 0 unless you ask for them, and adds up to 200 tags per
  scan. A PLC that cannot be read, or a range with nothing in it, is an error
  and nothing is set up. The Full Wizard's Modbus auto-scan had the same
  fault and the same fix.
  `POST /api/v1/wizard/create` now answers 400, 409, 422 or 502 in those
  cases instead of 200 with a warning, and its result has a `screen_id`.
  **Action** where Quick Start or the auto-scan was used before: what it left
  behind is not removed by itself and never gets a value.
  1. Delete the empty screen: Edit, then the × on its tab. Quick Start's is
     named " — MODBUS"; the Full Wizard's "<industry> — MODBUS".
  2. Delete its tags. Their keys look like `modbus_:holding_40001` (Full
     Wizard: `modbus_<industry>:holding_40001`), with a colon; the new ones
     have a dot. One by one with *del* in the Data Manager's tag list, or all
     at once with an admin API key. The first command only lists them:

     ```bash
     URL=http://localhost:3000; KEY=<admin API key>
     dead() { curl -s -H "X-API-Key: $KEY" "$URL/api/v1/data-sources" |
       jq -r '.[] | select(.source_type == "modbus" and
         (.key | test("^modbus_[^:]*:(holding|input|coil|discrete)_[0-9]+$")))
         | "\(.id) \(.key)"'; }
     dead
     dead | while read -r id _; do
       curl -s -X DELETE -H "X-API-Key: $KEY" "$URL/api/v1/data-sources/$id"; done
     ```
  3. Run Quick Start again.
* **Vertical template tags can be linked to a PLC.** The tags a vertical
  template makes (`vt_<name>:PH-1`) never got a value. They now read the
  register with the tag's name (`PH-1`) of the Modbus device with their device
  ID (`vt_<name>`). The Full Wizard saves the PLC as that device and asks for
  each tag's register address; Data Manager > Modbus asks for the ones still
  missing. With protocol Simulation the tags are simulated. **Action** for
  template tags made before: add a Modbus device with the ID the tags have as
  device, then enter their addresses there.
* **The Full Wizard connects the other protocols too.** OPC UA, Siemens S7,
  EtherNet/IP, DNP3 and BACnet were only a screen name. The wizard now saves
  the device and says whether its port answers; add its tags in the Data
  Manager. MQTT is no longer offered: devices publish to Voltrus's own broker,
  there is no MQTT device to connect.
* **Running a template twice** (vertical or FEED, same name) made a second
  copy of every tag. It now skips the tags that are there. Copies made before
  stay: delete the ones you do not need in the Data Manager.
* **CSV files from a tag's CSV button (`GET /api/v1/export/csv`) were not
  measurements. Action: discard them.** In every version up to and
  including v0.74.5 this export wrote numbers from the simulator's generator
  for every tag, device tags included, also for times before the server was
  installed. It never read the history. The stored history itself, its charts,
  `GET /api/v1/data/export`, the CSV export of the native console and reports
  are not affected: export the period again after the upgrade.
  The file now holds stored samples only. The columns are the same
  (`timestamp` in Unix seconds, then one per tag), but there is one row per
  sample time instead of evenly spaced rows, values are not rounded to two
  decimals, and a cell is empty when that tag has no sample at that time.
  `agg`, `detail`, `device`, `screen` and a comma-separated `sensor` work as
  they do for `/api/v1/history`. A key that holds a comma or quote is quoted,
  and one that starts with `=`, `+`, `-` or `@` gets a leading `'`.
* **Only simulated tags get generated values.** A tag of type `api` or any type without a poller used to show a made-up value
  with good quality (often `0.00 NORMAL`) while nothing fed it, and a made-up
  history. It now reads offline until a value arrives, and its trend shows
  what was stored. Tags of type `random_walk`, `sine`, `step`, `sawtooth`,
  `constant`, `noise`, `none` and `simulation` are unchanged. **Action** if an
  `api` tag was used to show a fixed number: change its type to `none`.
* A tag's detail page shows "no data" until the first reading, no longer the
  tag's base value as `NORMAL`.
* The trend chart on that page labels its time axis in the browser's time
  zone (it was UTC). Editing a note no longer moves it by the UTC offset.
* **History charts show samples at the time they were taken.** Trends drew the
  samples of a range evenly spaced between the first and the last one, so
  after an outage every point sat at the wrong time and the line ran across the
  outage. Points are now at their own times and the line is open where
  there is no data. Tags stored only on change (OPC UA, IEC 104, a deadband) are
  drawn as steps. `GET /api/v1/history` has a new `times` array per
  series for this (Unix ms of each value); everything else in the answer is
  unchanged. **Action** for programs that compute a time as
  `start + i * interval`: read `times[i]` instead.
* **CSV exports keep their columns when a name has a comma.** The telemetry
  export (`GET /api/v1/data/export?format=csv`), the BI query, scheduled egress
  files, the security event export and both analytics exports wrote names as they
  are. A name with a comma, quote or line break is now quoted. In these files, the
  audit log and the NIS2 asset export, a text that starts with `=`, `+`, `-` or
  `@` gets a leading `'` so a spreadsheet does not run it as a formula; numbers
  are left alone. **Action** only for programs that split such lines at every
  comma: use a CSV reader.
* New shift handover and maintenance entries start on today's date in the
  browser's time zone. They used the UTC date, which is yesterday until 07:00
  in Jakarta. Dates of entries saved before are not changed.
* **The automatic shift report follows the time zone of the computer that shows
  it.** Morning, afternoon and night (06-14, 14-22, 22-06) were counted in UTC, so
  in Jakarta a "morning" report covered 13:00-21:00. The web client and the
  native console now work out the shift on their own clock and ask the server
  for it; the server still stores and compares UTC only. A new handover entry
  starts on the shift in progress, and after midnight a night entry has the date
  the shift started on. Entries saved before are not changed. Upgrade
  the native console too: an older one still shows the UTC shift. **Action** for
  scripts: `GET /api/v1/shift-handover/auto-report` without parameters is still
  the UTC shift; send `shift_date`, `shift_period`, `from` and `to` (Unix
  seconds) for another one.
* **More charts leave outages open.** The native console's trends, tag chart and
  sparklines and `<vt-trend>` on custom pages no longer draw a line across a
  stretch without data. The multi-tag trend widget draws every tag at its own
  sample times on one time axis, and starts with history instead of empty.
* The history archive (`retention` with `archive: true`) puts a leading `'` before
  a device or tag name that starts with `=`, `+`, `-` or `@`, like the other CSV files.
* Adding a Siemens S7 or EtherNet/IP tag or an OPC UA node through the API
  answers the `id` that `DELETE .../tags/{id}` (or `/nodes/{id}`) takes. It was
  the id of the data source made with it. **Action** for scripts that used the
  answer as a data source id: find the data source by its key instead
  (`GET /api/v1/data-sources`).
* **Tags of a simulated type that get real values have their real history.** A
  tag made through the API or MCP without a type is a `random_walk`. When
  values were pushed for it, the screen showed them but its trend and CSV
  were made up. They now hold the stored samples, and are empty for a range
  without any. Simulated tags for which nothing was ever stored are
  unchanged. **Action:** discard CSV files of such tags exported before, and
  give the tags the type `api`, so they never show a simulated value while
  their source is silent.
  Its live value reads offline, no longer simulated, once its device goes
  offline.
* **Voltrus PLC tags show the PLC's values.** A tag added to a Voltrus PLC
  device was saved under the device's name while its readings are kept under
  the device's id, so it never found them: it showed 0.00 as a normal value,
  live and in its history, and **its limit alarms were never raised**.
  Existing tags are repaired at the first start, and screens bound to them
  follow. Readings the server stored before are in their history again.
  Tags of all other protocols were not affected. **Action:**
  * Check the alarm limits set on these tags: they raise alarms from now on.
  * A tag that still reads OFFLINE while its PLC is polled could not be
    matched: two devices had the same name, or the device was renamed or
    deleted. The server's log names each one at start. Give the devices
    different names, delete the tag from the device and in the Data Manager,
    and add it again.
  * Deleting a Voltrus PLC tag or device now also deletes the tags it made in
    the Data Manager, as for the other protocols. Two Voltrus PLC devices can
    no longer have the same name.
  * `POST /api/v1/voltrus-plc/devices/{id}/tags` answered the id of the tag in
    the Data Manager; it now answers the id that
    `DELETE .../tags/{tag_id}` takes.
* **Voltrus PLCs on Linux can be read.** A Voltrus PLC device with transport
  `grpc`, the default, connected but never got a value. It now reads the Linux
  runtime ([voltrus-plc.md](voltrus-plc.md)). A device added before starts reading by
  itself after the upgrade. The API refuses a transport other than `grpc` and
  `websocket`.
* **Voltrus PLC tags can be written from screens**, flows, recipes and the
  commands API once they are set writable; before, such a command failed with
  "Unsupported protocol". A write the PLC refuses is now a failed command with
  the PLC's reason; an ESP32's refusal used to count as a success. **Action**:
  update the PLC's runtime first ([voltrus-plc.md](voltrus-plc.md#writing)).
  ESP32 firmware from before the change *forces* the variable and drops the
  decimals.

## v0.74.5

The Windows installer works on a PC without Microsoft's Visual C++ runtime.
v0.74.4 was tagged but never published, so this release also brings the
changes listed under v0.74.4.

* **Windows installer on a clean PC.** `voltrus.exe` and `voltrus-native.exe`
  from the installer needed `VCRUNTIME140.dll`, which Windows does not
  include. Without it neither program started, and Setup ended with "this
  computer could not be set up as a station (voltrus station init failed)".
  The runtime is now built into both programs. **Action** if Setup failed
  that way: run the new Setup; it sets the station up. A Visual C++ runtime
  installed by hand as a workaround is no longer needed by Voltrus. The
  Windows zip never had this problem.
* **Building the installer yourself** now needs Python 3:
  `native/scripts/installer-windows.ps1` refuses programs that need the
  Visual C++ runtime. The static runtime is set in `.cargo/config.toml`,
  which a `RUSTFLAGS` environment variable replaces; add flags with
  `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS` instead.

## v0.74.4

Nothing needs action for most sites. Two fixes for what a site keeps after a
reconnect or a power cut:

* **IEC 104 values no longer go back in time.** A station can send the events
  it buffered while disconnected after it has answered the general
  interrogation with the present state. A time-tagged value older than the
  one already shown now goes to the events table only and no longer replaces
  the current value, so a breaker that tripped and reclosed stays closed.
  Against an interrogation answer (no time tag), a station time counts as
  older only when it is more than `max_clock_skew_secs` before that answer
  arrived. **Action** for a station whose clock runs well behind the server's
  (or jumps back without marking its time invalid): sync it
  (`clock_sync_secs`) or keep it on NTP/GPS, or its changes can be taken as
  old ones (see [iec104.md](iec104.md), "Order").
* **Command and audit log writes survive a power cut.** Command status
  changes (a write marked `sent` before it goes to the device), the
  operator's write with its audit entry, and the hash-chained audit log are
  now flushed to disk before they return, as alarm changes already were.
  Before, a power cut could lose a `sent` and send the command again after
  the restart. The audit log writer now appends whatever is queued (up to
  500 entries) in one transaction.

## v0.74.3

Fixes in the web client and the first start:

* **Imports show at once.** After Menu > InTouch Import > Import, the
  generated "Imported: …" screens, devices, tags and alarms now show without
  reloading the page (the client refetches everything it had cached).
* **S7 and OPC UA devices from an import poll at once.** A project import
  (and so the InTouch tag import) now starts the S7 and OPC UA devices it
  creates, and restarts running ones it changes, as it already did for
  Modbus. Before, they polled only after a server restart.
* **Device names in S7, OPC UA and EtherNet/IP tag refs.** A project file may
  name such a tag's device (`device: PLC_MIX`, a binding `{PLC_MIX/lt101}`),
  as the InTouch tag import and window conversion write it. The import now
  stores the device's id instead (`2/lt101`), the form the web client, the
  console and writes use. Before, the name stayed in screen bindings, so
  every S7 value on a converted InTouch window stayed blank; and importing
  the same tag file again after a restart made new copies of its tags.
  Screens imported before this version keep their name refs: import the
  converted windows again to fix them.
* **Sparkline axis on narrow tags.** A card's trend no longer pads every tag
  by 2 units: a 0–1 power factor at 0.96 used to sit on a -1.1..2.9 axis. The
  headroom now shrinks with the tag's range (min to max) when that range is
  under 40 units, and the axis labels get the decimals they need. Tags with a
  wider range look as before.
* **No PLTS demo screens.** A server started with `devices: []` no longer
  creates the demo screens "PLTS 1" and "PLTS 2" (with tags no device reads);
  the project starts empty. Tags and screens seeded from `devices:` in
  `config.yaml` are seeded once per database: deleting them sticks, where
  earlier versions seeded them again at every start once no tag was left.
  Existing PLTS screens and tags are left alone; delete them if you don't
  use them.

## v0.74.2

Nothing needs action. A security fix for the script engine:

* **rquickjs 0.15** (RUSTSEC-2026-0709). rquickjs-sys before 0.15.0 bundles
  a QuickJS snapshot with known use-after-free bugs, which a script could use
  to break out of the sandbox into the Voltrus process. Scripts behave as
  before: the same `input`/`main`, tag API (`tags`, `use`, `log`), CPU and
  memory limits, and error messages. A script source containing a NUL byte is
  still refused with the same message (rquickjs 0.15 itself would now run it).

## v0.74.1

Nothing needs action. Dependency and CI maintenance:

* **The embedded MQTT broker is built without WebSocket support.** It never
  listened on WebSocket (only MQTT over TCP on its configured port), so
  nothing changes for clients. This drops ws_stream_tungstenite 0.13, which
  has a stack overflow when a peer sends many empty messages
  (RUSTSEC-2026-0694).
* **crossbeam-epoch 0.9.21** (RUSTSEC-2026-0204, invalid pointer
  dereference), used by the broker's metrics. The advisory no longer needs
  an exception in `deny.toml`; four exceptions for advisories that no longer
  match any dependency are gone too.
* chacha20, pin-project-lite and spin move off yanked releases.

## v0.74.0

OPC UA client fixes, found testing against Prosys OPC UA Simulation Server
2026.2.4, an asyncua server and a node-opcua server. What can need action:

* **Values no longer freeze after a server restart.** Before, a restarted
  server or a dropped network left every value of the device at its last
  reading, still Good and Online, until Voltrus itself restarted. Now a lost
  connection (or a subscription with no publish response for 90 intervals, at
  least 30 s) ends the session: the device goes Offline, its values
  BadCommFailure, and a new session with new subscriptions starts with
  backoff (first retry after 1 s). A silent network (no TCP reset) counts as
  lost after 3 missed keep-alives (about 30 s).
* **Nodes that hold no number show BadConfigError** instead of no value at
  all: strings, arrays, structures, DateTime, empty values, and nodes the
  server refuses to monitor (BadNodeIdUnknown and the like). The log says
  once per tag what the node holds. A tag is one number or boolean, as before.
* **GUID node ids** (`ns=2;g=...`) are sent in the standard byte order. Before,
  a GUID copied from the server's documentation or another client named
  another node (BadNodeIdUnknown), and Browse showed GUIDs byte-swapped. Node
  ids saved from an older Browse still work (the log says so once); browse and
  add them again to store the standard form.

Fixed, no action needed:

* **Secure connections by IP address or through NAT** work. The server
  certificate's host names are no longer checked against the address; the
  certificate must still be in `pki/trusted`. An untrusted server certificate
  is now refused before any session is made, with the file it was saved to; a
  copy left in `pki/rejected` after trusting it no longer blocks the
  connection.
* **A server that rejects the Voltrus client certificate** says so
  (BadSecurityChecksFailed: trust `pki/own/cert.der` on the server, Prosys:
  Certificates tab) instead of the server certificate being blamed, and a
  wrong password or a refused anonymous login says so at once instead of
  being retried silently.
* **URLs without the server's path** (`opc.tcp://host:53530`) connect: the
  endpoint's path comes from the server, asked with FindServers when the root
  only answers for discovery (Prosys). The session keeps the host and port
  typed, so a server advertising a computer name this host cannot resolve, or
  a port forward, works too. `localhost` falls through to the address that
  listens (IPv4 or IPv6).
* **Large values and responses** no longer drop the session: responses up to
  64 MiB in any number of chunks, arrays up to 1,048,576 elements, strings up
  to 16 MiB (async-opcua's defaults were 320 KiB, 1,000 and 64 KiB in
  places).
* **Browse** lists the variables inside folders and objects below Objects (8
  levels, 20,000 variables, every child past the server's per-call limit),
  each with its path, data type and a suggested tag name (`Simulation.Counter`).
  It no longer lists objects as nodes to add. `POST
  /api/v1/opcua/devices/{id}/browse` adds `name`, `path`, `data_type` and
  `truncated`.

## v0.73.1

Nothing needs action. Fixed ([scene-3d.md](scene-3d.md)):

* **3D value labels no longer overlap** where equipment stands close (crude
  tanks, leaf filters). Each label moves to the nearest free spot with a
  leader line to its equipment, keeps clear of the title, key figures, area
  buttons and legend, and alarms get the best spots. Labels with no room at
  the current zoom show on hover or click; the *Value labels* button says how
  many.

## v0.73.0

Nothing needs action. New ([scene-3d.md](scene-3d.md)):

* **3D screens**: a screen whose settings row has `view: 3d` is a live 3D
  plant layout. Its rows are equipment (`model3d`: 17 procedural models from
  tanks and crystallisers to filter presses, columns, exchangers, pumps,
  compressors and condensers), pipe runs (`pipe3d`, flow animation), areas
  with camera presets and 2D links (`area3d`) and key figures (`kpi3d`), all
  with the usual bindings and actions. Levels fill, states colour, alarms
  pulse, a click opens the 2D faceplate popup. Browsers without WebGL2 get
  live cards.
* **2D ↔ 3D links**: `scene3d: {screen, area}` on a 2D screen's settings row
  (the toolbar's 3D button opens it there), `area` on an `open` action, and
  `screen` on areas and on the 3D screen's settings row (its 2D buttons).
  `GET /api/v1/screens` names each screen's `screen_view` (`2d`, `3d`).
* **The three industry templates ship a 3D plant** (`frac_3d`,
  `refinery_3d`, `food_3d`) and a *3D view ›* button in every screen header.
  Re-applying a template to a project made from an older one adds these
  screens and buttons (merge import).

## v0.72.0

Nothing needs action. New ([templates.md](templates.md)):

* **Third industry template: liquid-food plant with CIP and ammonia
  refrigeration** (`liquid-food`): receiving and silos, mixing tank, HTST
  pasteuriser with divert, buffer tanks and filler; a CIP station with two
  circuits and a program per object type; screw compressors, evaporative
  condenser, receiver, pumped recirculator, chillers, ammonia leak detection
  with ventilation and ESD. 9 screens, 9 popups, 4 product recipes and 2 CIP
  program sets.
* **Batch checks** (`source_config.batch.checks`): conditions a step must
  hold for a time (temperature × time × concentration), read by the
  Integrator records (pass/fail). Batch definitions also take `title`,
  `report_title` and per-value `names`. Tag renames rewrite the refs in checks.
* **Expressions** gain `log10`, `ln`, `exp`, `pow`, `min` and `max`.
* **Simulation**: a `count` wave takes `marks` (several counts a cycle);
  simulation expressions may name the simulated device's own tags.
* **Production definitions**: `count_above`, and `scale` on time aggregates.

## v0.71.0

Nothing needs action. New and changed ([templates.md](templates.md)):

* **Second industry template: edible-oil physical refinery** (`physical-refinery`):
  crude receiving, degumming, bleaching, leaf filters, deodoriser/deacidifier,
  ice-condensing vacuum, FAD scrubber, RBD storage and utilities; 8 screens,
  7 popups, 4 feedstock grades, alarms for vacuum loss, temperature and FFA.
* **Recipes move the simulation**: a number in a `registers` simulation can be
  `{tag: <ref>, or: <default>}` or `{expr: '<expression>', or: <default>}`.
  The dry fractionation template now follows its recipe's temperatures,
  agitator speed and squeeze pressure. Its crystalliser low-temperature
  warning moved from 14 °C to 8 °C (the super olein recipe cools to 12 °C),
  and the Olein IV 58 recipe squeezes at 15.5 bar instead of 16.
* **Production definitions** (`source_config.production` on a tag): shifts,
  a running tag, values and derived figures, read by the Integrator shift and
  daily production reports.
* **Tag renames reach report definitions**: renaming a tag rewrites the refs
  to it in `source_config.batch` (`number`, `values[].tag`) and
  `source_config.production` (`running`, `values[].tag`) of every tag.

## v0.70.0

Nothing needs action. New ([templates.md](templates.md)):

* **Industry templates**: whole simulated plants applied as a merge import.
  The first is an edible-oil dry fractionation line. `voltrus project
  templates`, `voltrus project template <ID> [OUT.yaml]`,
  `GET /api/v1/project-templates`, `GET …/{id}/project.yaml`,
  `POST …/{id}/apply?dry_run=true|publish=true` (admin); web: System › Wizard ›
  *Industry templates*.
* **Simulation data type `registers`**: a waveform per register of a simulated
  Modbus device (`sequence` programs with ramps, holds and cooling curves,
  `count`, `counter`, and the classic waves), on the wall clock.

## v0.68.0

Nothing needs action. New ([screen-format.md](screen-format.md)):

* **Drawing parts**: `shape` (rectangle, rounded rectangle, ellipse, line,
  polyline, polygon with line colour, width, style and fill), `text` (font,
  size, weight, italic, alignment, colour, value display with a printf-style
  format) and `image` (from the new image library or embedded), with grouping
  and stacking as before.
* **Screen settings**: a screen can be a replace, overlay or popup screen with
  its own design size, position, modal option, title bar and runtime scaling.
  Stored as one row `equipment_type: screen`, id `__screen`; screens without it
  stay 1920 × 1080 replace screens.
* **Click actions** on any component: open, close or toggle a screen; write
  (set, reset, toggle, momentary, a value); enter a number within limits; run
  a script (`POST /api/v1/screens/{id}/actions/run`, operate permission, from
  the published screen only).
* **Animation** on any component, bindable: blink, disabled, move, size and
  rotate offsets; on shapes percent fill; sliders.
* **Image library**: `GET`/`POST /api/v1/images`, `GET`/`DELETE
  /api/v1/images/{id}`; project section `images`. New table `screen_images`
  (tracked migration `0002_screen_images`, expand-only).
* Saving a screen and importing a project now refuse malformed parts, actions
  and sliders (`400` naming each problem). Screens saved before have none of
  these keys and are not affected.
* Expressions gain `format("%.1f", x)`.

## v0.67.0

Nothing needs action. New:

* **Import from InTouch** ([import-intouch.md](import-intouch.md)): the DBDump CSV
  of an InTouch application (and optionally its `dde.cfg`) becomes a Voltrus
  project: S7, Modbus TCP and OPC devices per access name, tags with units,
  ranges, scaling, alarms (priority 1-100 critical, above warning, changeable)
  and history settings, internal tags for memory tags, and one generated screen
  per tag group. A dry-run plan and a migration report listing every skipped tag
  and its reason come first. In the web client: menu, *InTouch Import*; on the
  command line: `voltrus import intouch DB.CSV`; over HTTP:
  `POST /api/v1/import/intouch`. Free, in the core server. Reads only the CSV
  and `dde.cfg`, never windows or other binary files.
* **S7 linear scaling**: an S7 tag can carry `scaling: {raw_min, raw_max,
  eng_min, eng_max, clamp}`. Reads are converted to engineering units before
  they reach the cache, writes back to raw (also through the driver process);
  with `clamp`, reads hold at the limits and out-of-range writes are refused.
  In the project format, `POST /api/v1/s7/devices/{id}/tags` and the S7 tag API
  answers. The schema gains the column `s7_tags.scaling` (tracked migration
  `0001_s7_tag_scaling`, expand-only).
* **History off per tag**: `history_enabled: false` in a tag's `source_config`
  keeps the tag live only, nothing is stored ([historian.md](historian.md)).
  The import uses it for tags InTouch did not log.

## v0.66.0

Nothing needs action. Driver isolation stays **opt-in**
([driver-isolation.md](driver-isolation.md)); it now covers Voltrus PLC:

* `driver_isolation.protocols` accepts `voltrus_plc`: polling and the device
  write API (`POST /api/v1/voltrus-plc/devices/{id}/write`) then run in its
  driver process.
* Measured against a fake PLC runtime (`tests/driver_isolation_voltrus_plc*.rs`):
  - a `kill -9` of the driver: values again 509 ms after the device went offline;
  - a variable change to the server's cache, 50 ms poll, median of 40: 51.49 ms in
    the server process, 51.42 ms through the driver process.
* Not isolated, by design: the embedded MQTT broker (a server, not a device
  driver) and internal tags (database writes).

## v0.65.0

Nothing needs action. Driver isolation stays **opt-in**
([driver-isolation.md](driver-isolation.md)); it now covers BACnet/IP:

* `driver_isolation.protocols` accepts `bacnet`: polling, COV subscriptions
  and writes (WriteProperty) of BACnet devices then run in its driver process.
* Measured against the repository's BACnet simulator
  (`tests/driver_isolation_bacnet*.rs`):
  - a value through the driver process 21 ms after start;
  - a write through the driver process, read back after 216 ms;
  - a `kill -9` of the driver: values again 509 ms after the device went offline;
  - a present-value change to the server's cache, 50 ms poll, median of 40:
    51.36 ms in the server process, 51.52 ms through the driver process.
* Test fix: `screen_round_trip` no longer fails when its two project exports fall
  on both sides of a second boundary.

## v0.64.0

Nothing needs action. Driver isolation stays **opt-in**
([driver-isolation.md](driver-isolation.md)); it now covers telecontrol:

* `driver_isolation.protocols` accepts `dnp3` and `iec104`. Polling, events
  (sequence of events, forwarded to the server's event store), controls and
  commands, and the DNP3 integrity poll of the API then run in that protocol's
  driver process.
* The node's role in a redundant pair reaches the driver process within 100 ms:
  an IEC 104 driver on a passive node holds a stopped connection (STOPDT), and
  controls are refused on a passive node.
* Measured (`tests/driver_isolation_telecontrol.rs`, `tests/driver_isolation_iec104_latency.rs`):
  - a `kill -9` of the IEC 104 or the DNP3 driver brought values back 508 ms after
    the device went offline;
  - an IEC 104 spontaneous change reaches the server's cache in 1.27 ms (median
    of 50) with the driver in the server and 1.41 ms through a driver process.

## v0.63.1

Nothing needs action. Fixed: S7 writes failed with "S7 Write Var response too
short" when the device answered with the 15-byte acknowledgement for one item
(the repository's S7 simulator does). The check now asks for the header and the
parameters (14 bytes) and still checks the item's return code.

* `tests/driver_isolation_s7.rs`: S7 tags read and written through the driver
  process against the S7 simulator (read and write of tags only): three writes,
  each read back by the driver's poller, 1–2 ms per write.
* The live data path is unchanged (the fix is in the write answer's parser).

## v0.63.0

Nothing needs action. Driver isolation stays **opt-in** (off unless
`driver_isolation.protocols` lists a protocol;
[driver-isolation.md](driver-isolation.md)).

* Writes to devices of an isolated protocol (Modbus, OPC UA, S7, EtherNet/IP)
  now run in that protocol's driver process. Write policy, audit trail,
  read-back and the write timeout stay in the server.
* A write in flight when its driver process dies fails at once. When the driver
  process hangs, the write fails once the process is killed (measured: 10.9 s,
  with the server's own timing undisturbed, at most 1 ms late on a 10 ms tick).
* Fixed: with OPC UA isolated (0.61, 0.62), OPC UA writes failed with "device
  not connected"; they now use the driver process's session.
* Measured write round trip (test device on this host, median of 20): 91 µs in
  the server process, 221 µs through the driver process.

## v0.62.0

Nothing needs action. Driver isolation ([driver-isolation.md](driver-isolation.md))
covers two more protocols:

* `driver_isolation.protocols` accepts `s7` and `ethernet_ip`. Their devices
  are then polled in a supervised child process, like `modbus` and `opcua`.
  Still off by default.
* `tests/driver_isolation.rs` now also runs S7 polling in the child against the
  repository's S7 simulator. A `kill -9` of the S7 driver process brought
  values back 506 and 510 ms after the device went offline (2 runs).
* Writes to devices, DNP3, IEC 104, BACnet, Voltrus PLC and MQTT still run in
  the server process.

## v0.61.0

Nothing needs action. New: driver isolation, off by default
([driver-isolation.md](driver-isolation.md)).

* `driver_isolation: {protocols: [modbus, opcua]}` polls the devices of those
  protocols in a child process per protocol (`voltrus driver-host <protocol>`,
  the same executable), supervised by the server: a
  driver process that crashes, is killed or stops answering for 10 s is
  restarted (0.5 s backoff doubling to 30 s), its devices offline meanwhile; the
  server and every other driver keep running. `driver_processes` in
  `/api/v1/health/ready` lists them and counts restarts.
* Isolated in 0.61: Modbus TCP and OPC UA polling. Still in the server process:
  the other protocols, writes to devices, simulated devices and Modbus devices
  bound to a network interface. The traffic view is not recorded for isolated
  devices.
* Measured cost (screen latency benchmark, 100 tags at 50 ms, Modbus
  isolated): first read to painted p50 4 ms either way, p95 19 against 17 ms,
  p99 30 against 25 ms; about +0.5 % of one core
  ([benchmarks/driver-isolation.md](benchmarks/driver-isolation.md)).
## v0.60.1

Custom page components ([custom-web-ui.md](custom-web-ui.md#components)):

* **The default theme is now ISA-101 light/mid grey with dark text** (plant
  `#D3D6DA`, panels `#E0E3E6`, text `#1B1F24`). A page that wants the dark
  look of v0.59.0 sets `<html data-vt-theme="dark">`. Page CSS can follow the
  theme with `var(--vt-stage)`, `--vt-panel`, `--vt-text`, `--vt-muted`,
  `--vt-rule`.
* **`<vt-alarms>` shows the page's alarms only**: by default the alarms of the
  tags the page's components are bound to; `path`, `device`, `type`,
  `instance`, `tags` or `query` scope it to an area, asset or tag query, and
  `scope="all"` shows every alarm as before.
* **`<vt-trend>` draws on a fixed scale**, the tag's engineering range (or
  `min=`/`max=`), with the normal band between the alarm limits; it no longer
  autoscales, so small changes no longer look like spikes. The live endpoint's
  snapshot `meta` carries each tag's alarm `limits`.
* Docs no longer compare Voltrus with other SCADA products.

## v0.60.0

Nothing needs action. New: nothing is lost across crashes and outages, and an
MQTT publisher with store-and-forward. Measured in
[benchmarks/lose-nothing.md](benchmarks/lose-nothing.md).

* **Crash-safe historian.** Each persistence pass appends its samples to a
  spool next to the database (`<db_path>.historian.spool`) before writing
  them; the database records the spool position in the same transaction. Samples
  queued while the database refuses writes now survive `kill -9`, a crash or a
  power cut and are written once at the next start (`history_buffer.restored_rows`
  in `/api/v1/health/ready`). A crash loses at most the pass in progress. Before,
  the queue was in memory and a crash lost all of it.
  `historian_spool: false` restores the old behaviour; `historian_spool_sync`
  (default on) syncs each append ([historian.md](historian.md#store-and-forward-and-crashes)).
* **Events** (IEC 104 / DNP3 sequence of events) go through the same kind of
  spool (`<db_path>.events.spool`). Before, a batch the database refused was
  dropped.
* **Alarms are stored before anyone hears of them.** Raise, acknowledge,
  resolve and shelve each commit the alarm, audit and journal rows in one
  transaction flushed to the disk before the WebSocket message, notifications
  or API answer. An alarm the database refuses waits with its original time in
  `<db_path>.alarms.spool` and is stored and announced when the database is
  back, also after a restart ([alarms.md](alarms.md#alarms-and-database-outages)).
* While the historian's writes fail, the writes whose data waits in a spool
  give up after 300 ms instead of the 5 s busy timeout, so the persistence pass
  keeps sampling.
* **MQTT publisher** (`mqtt_publisher:` in `config.yaml`): tag values to an
  external broker, one topic per tag (`<prefix>/<path or key>`, payload
  `{v,q,s,ts}`), report by exception, retained, QoS 0 or 1, TLS, optional
  heartbeat. Messages wait on disk (`<db_path>.mqtt.spool`) while the broker is
  away and are sent in order when it is back, also after a restart
  ([mqtt-publisher.md](mqtt-publisher.md)). It reads the tag snapshot the live
  path already builds; it does not sit in front of the screen.
* New files next to the database: `*.historian.spool`, `*.events.spool`,
  `*.alarms.spool`, and with the publisher `*.mqtt.spool` and `*.mqtt.ack`.
  They stay under 256 KiB when nothing waits. Back them up with the database or
  leave them out; a missing spool only means nothing was waiting.
* New table `spool_marks` (created at start).

## v0.59.0

Nothing needs action. New: custom web pages
([custom-web-ui.md](custom-web-ui.md)).

* Folders in `custom/` (or `custom_ui.dir`) are served at `/custom/<page>/` on
  the server's own port. A page gets a short-lived page token
  (`POST /api/v1/live/token`) and opens `GET /api/v1/live/ws`, a JSON WebSocket:
  the tag API of scripts ([scripting.md](scripting.md)) over the network:
  `get`, `find` (the same queries as `tags.find`), and `subscribe` to keys or
  a query: a snapshot, then only the tags that changed
  (optional deadband and minimum interval per subscription), the open alarms
  and their changes, writes and alarm acknowledgements through the same write
  policy, command queue and audit trail as the web client, a heartbeat every
  5 s and structured errors.
* Tokens carry the account's rights (read; write for operator, demo and
  integration roles). Admin accounts get no page token: sign in to custom pages
  as an operator or viewer.
* `/custom/voltrus-live.js` (client library) and `/custom/voltrus-components.js`
  (ISA-101 equipment symbols, values, trends, alarm list, buttons) are built
  into the server: one ES module each, no bundler.
* A folder named `custom` in the server's working directory (or a Studio
  project) is now served at `/custom/`. Set `custom_ui.enabled: false` to turn
  this off.
* `opcua-sim --wave` gives the benchmark tags process-like values.
* Fixed: the live data path (v0.58) could skip a device updated twice within
  the same millisecond until its next full pass (up to 1 s). Devices now carry
  an update number in the cache.

## v0.58.0

Nothing needs action. New: internal tags; the live data path evaluates only
what changed.

* **Internal tags** (source type `internal`): tags with no device behind
  them, whose value is what was last written to them. Scripts write KPIs to them with `tags.write`; history, alarms,
  deadbands, screens, the tag API, the write policy and the audit trail work
  as for device tags. A write is acknowledged and in effect at once (read-back
  confirmed without a device). The last value is stored
  (`internal_tag_values`), comes back after a restart, replicates to the
  standby of a redundant pair and stays after a takeover
  ([scripting.md](scripting.md#internal-tags)).
* `tags.instances(type)` also gives each instance's `prefix`.
* The live data broadcaster (WebSocket clients, subscribed scripts) keeps
  the evaluated tags between cache updates and re-evaluates only the tags of
  devices that were updated, without copying the cache or parsing tag configs
  on every update; every tag is evaluated again once a second (staleness,
  generated values). `VOLTRUS_FULL_EVALUATION=1` restores the old behaviour.

## v0.57.1

Nothing needs action. Faster live dashboard in the web client:

* A changed value appears sooner on the Grid dashboard. Every poll re-sends
  each tag, and each card used to redraw its trend before the browser could
  show the new value: on a dashboard of 100 cards polled every 50 ms, about
  16 ms (median) went from the update arriving to the value on screen. Cards
  now re-render only when their value, quality or status changes, and the
  sparkline trends are drawn right after the frame that shows the value, at
  most 4 times a second per card. Measured with the benchmark in
  [benchmarks/e2e-latency.md](benchmarks/e2e-latency.md): about 4 ms instead
  of 16 ms from the update arriving to the painted value.

## v0.57.0

Nothing needs action. New: a tag API for scripts ([scripting.md](scripting.md)).

* Scripts can read (`tags.get`, `tags.value`), find (`tags.find` by key, path,
  device, name, equipment type, instance, role or quality;
  `tags.instances(type)`), write (`tags.write`, through the tag's write policy,
  the command queue and the audit trail, as `script:<name>`) and subscribe to
  tags (`tags.subscribe(keysOrQuery, callback, {deadband, min_interval_ms})`).
* An enabled script that calls `tags.subscribe` at its top level runs as a
  service: it starts when saved and with the server, its callbacks run with
  each tag's current value and then on every change, under the script's CPU
  limit per run. `GET /api/v1/scripts/services` shows them.
* Shared modules: `use("utils")` loads another script's exports. `log(...)`
  writes to the server log.
* Script errors now carry the script's message (`Script error: x is not
  defined`) instead of "Exception generated by QuickJS".
* A script already saved that happens to contain the text `tags.subscribe`
  starts as a service after the upgrade. Scripts without it behave as before.

## v0.56.2

Nothing needs action. Fixed in the native app (Voltrus SCADA console and
Studio):

* ⌘Q on macOS quits at once. On v0.56.1 the window still stayed on screen,
  frozen, after ⌘Q until the console had signed out of the server (up to
  3 s), Studio had saved the open project and its runtime had stopped (up to
  5 s more): on macOS the quit ran before AppKit closed the window. The app
  now hides its windows first, and the process ends at most 0.5 s after ⌘Q
  without tearing down its connections. A Studio project is still saved to
  its files before the process ends; its runtime is told to stop and, when it
  needs longer than that, finishes saving and exits by itself (the next open
  of the project stops it if it is still running).
* Security: the server's mail library (lettre) is updated to 0.11.26
  (RUSTSEC-2026-0665, -0666, -0667).

## v0.56.1

Nothing needs action. Fixes in the native app (Voltrus SCADA console and
Studio):

* The console shows the release you installed. The status bar, the sign-in
  screen and Settings > About said "Voltrus SCADA console 0.3.3" on v0.56.0:
  the console had a version number of its own that no release page or
  download mentions. It now carries the product version (0.56.1 here); the
  Windows file version and the macOS app version use it too. The console's
  own 0.3.x numbering ends.
* Quitting (⌘Q / Ctrl+Q, or closing the window) closes the window at once.
  It used to stay on screen while the console signed out, Studio saved the
  open project and its runtime stopped: about 0.35 to 0.55 s with a small
  Studio project on Linux, up to 2 s when the server did not answer the
  sign-out, and longer with a large project. That work now runs after the
  window is gone, the sign-out and the save side by side, and the process
  still waits for it, so the project's files are written as before.

## v0.56.0

Fixed in the native app (Voltrus SCADA console 0.3.3): on macOS, scrolling a
Studio project's Project page no longer turns the page area blank. Its side
column was measured about ten times taller than its cards, so the page
scrolled on into empty space; it now stops at the last card.

New: IEC 60870-5-104 stations ([iec104.md](iec104.md)), and an events table that keeps every telecontrol event with
the device's time stamp ([events.md](events.md)). DNP3 now records every event object of a response there (the cache
still holds the last value), and passes its point flags on as `quality_detail`.

The OPC UA client benchmark moved to its own repository,
[opcua-bench](https://github.com/dzulfikar08/opcua-bench), as a standalone
benchmark of OPC UA client libraries (Voltrus's ingest path is one of the
measured clients). `scenarios/opcua-bench` stays for measuring the whole
server; its README points to the new repository.

Behaviour changes for DNP3 controls (breakers, switches, analog outputs):

* A DNP3 write is sent **once**. It used to be retried up to 3 times, also
  after the outstation refused it (interlock, local mode) or after a timeout
  whose outcome was unknown, which could operate the equipment twice. Other
  protocols keep their 3 retries.
* A DNP3 write that cannot reach its outstation within **10 seconds** expires
  instead of waiting up to 30 minutes for the device to come back. A breaker
  command must not land half an hour after the operator gave it.
* A passive node of a redundant pair refuses DNP3 controls and MQTT command
  publishes in the driver itself, as it already did for the other protocols.
  A DNP3 control is also refused between SELECT and OPERATE when the node is
  demoted in between.
* `POST /api/v1/dnp3/devices/{id}/integrity` now runs an integrity poll on the
  connected session and answers with the number of points (409 when the device
  is not connected, 502 when the outstation does not answer). It used to
  answer "triggered" without sending anything. `POST .../freeze` answers 501:
  counter freeze is not implemented yet, where it used to claim success.
* A DNP3 point created over the REST API without `scale` reads the raw value
  (scale 1). It used to read 0. Points created with `scale: 0` on purpose are
  unchanged; points created over REST without a scale should be checked.
* The native console (Voltrus SCADA console 0.3.3) no longer offers "Freeze
  counters" on a DNP3 device, since the server refuses it until counter freeze
  is implemented.

Robust infrastructure ([plans/robust-infra.md](plans/robust-infra.md)): health probes, a drain on
stop, tracked migrations, a historian queue, and packaging for containers and clusters.

* New probes, without sign-in: `GET /api/v1/health/live` (the process answers; the database is not
  checked) and `GET /api/v1/health/ready` (503 while stopping or when the database does not answer
  within 2 s; with `?role=active` also 503 on the standby of a pair). `GET /api/v1/health` is
  unchanged. Every response carries an `x-voltrus-version` header.
* A stop drains: readiness turns 503 first, the server keeps serving for `shutdown_delay_ms`
  (default 0, or `VOLTRUS_SHUTDOWN_DELAY_MS`), then asks browsers to reconnect (WebSocket close
  1012) and writes its last samples. The web client reconnects after 250 ms on 1012 instead of
  backing off.
* The database records its migrations in `schema_migrations` and every binary version that opened
  it in `schema_versions`. `voltrus db migrations [CONFIG]` shows both, read-only. When a newer
  version has opened the file (a rollback after an upgrade), start-up warns and readiness reports it
  under `schema`. New migrations must be expand-only within a release.
* When the database refuses a historian write, the samples wait in memory and are written first at
  the next pass, instead of being dropped. `history_buffer_max_rows` (default 100,000) caps the
  queue; beyond it the oldest samples are dropped and logged.
* `deploy/voltrus.service` now has `TimeoutStopSec=20` (was 10), so systemd does not kill the
  process during its final write. Installs that copied the unit file should update their copy.
* `voltrus --watchdog [CONFIG]` checks `/api/v1/health/live` on the configured port (it used to check
  port 8080) and restarts only the server it started (it used to `pkill -f voltrus`).
* The image's entrypoint renders `/data/config.yaml` from `VOLTRUS_CONFIG_TEMPLATE` on every start
  when that is set ([docker.md](docker.md)). From this release on, the release workflow
  publishes `ghcr.io/voltrusid/scada:<version>` (amd64 and arm64). New: Docker Compose files
  ([deploy/compose](../deploy/compose/README.md)), a Helm chart
  ([deploy/helm/voltrus-scada](../deploy/helm/voltrus-scada/README.md)) and an offline bundle
  (`deploy/bundle`).

## v0.55.2

Nothing needs action. Fixes in the native app (Voltrus SCADA console 0.3.2),
found on macOS:

* The sign-in screen no longer opens shifted up after a disconnect, with the
  title under the traffic lights and the sign-in card running past the
  window's bottom. It opens at its top, scrolls when the window is short, and
  the card is as tall as its content.
* Double-clicking the title bar zooms the window on macOS (or minimises it,
  as System Settings › Desktop & Dock says), in the console's navbar and on
  the sign-in screen.
* Closing a Studio project (Close project, Simulate devices, Reload from
  files, Disconnect) can no longer wait forever on "Saving and closing…". The
  card shows the step and the seconds; saving the files stops after 90 s;
  *Force close* appears after 5 s. A close that could not save says so and
  offers to open the project again: its runtime keeps the changes.
* The pages drawn out of sight after sign-in (to make the first switch to
  each fast) no longer share a cached frame with the page on show. Replaying
  that transparent frame is the likely cause of an empty page area seen on
  macOS on the Project page.


Nothing needs action. The macOS downloads are now signed with a Developer ID
certificate and notarised by Apple: the Studio app (`voltrus-native-…-macos-aarch64.zip`)
is stapled and opens without the Gatekeeper prompt, and the Core binaries in the
macOS archives (`voltrus`, `modbus-sim`) carry Developer ID signatures that
Gatekeeper checks online.

## v0.55.0

Nothing needs action. The release adds Voltrus SCADA Studio in the native app
(project folders, simulated devices, deploy with a reviewed plan, inspections,
Spec → SCADA from a power meter's manual), the Designer's mobile layouts and
PWA, and the new Voltrus SCADA icon; dompurify is 3.5.1.

## v0.54.0

### Security fixes from the IEC 62443-4-2 review

* **500 responses no longer carry the error text.** The body is now
  `{"error": "Internal server error", "error_id": "<12 hex digits>"}`; the
  full error is in the server log next to the same ID. MCP tool errors read
  `Internal server error (error ID …)`. Many refusals that used to come back
  as 500 now have their proper status with the same message: 400 for invalid
  input, 404 for a missing record, 409 for a conflict (an SNMP scan already
  running, changing the MQTT broker while it runs), 502 when a device or the
  SMTP server failed (BACnet discover and browse, EtherNet/IP browse, SMTP
  test). A failed AI proposal apply still answers 500 with its message.
* **Admin-set passwords follow the password rules.** Creating a user or
  resetting a password in `POST /api/v1/users` and `PUT /api/v1/users/{id}`
  needs at least 8 characters (counted as characters, not bytes), and the
  Enterprise password policy applies there as it does to self-service
  changes. The user then has to set a new password at first sign-in. Not for
  an admin who sets their own password this way, nor for shared demo
  accounts (`shared_accounts`). Scripts that create users and sign in with
  them have to change the password first (`POST /api/v1/auth/change-password`).
* **Admin only now:** SMTP settings and test mail (`/api/v1/settings/smtp*`),
  saving and testing the AI provider settings (`PUT /api/v1/ai/settings`,
  `POST /api/v1/ai/settings/test`), egress jobs (`/api/v1/egress/jobs*`),
  creating, deleting and testing outbound webhooks, the audit log and its
  export (`/api/v1/audit`, `/api/v1/audit/export`), and MQTT broker
  configuration, start and stop. The `demo` role and `integration` API keys
  get 403 there; they keep the rest of the configuration they had. Webhook
  lists show header values and URL credentials masked to everyone but admins.
  The web client hides these pages from demo users.
* **SMTP password must be typed again when the server changes.** Saving the
  SMTP settings with the masked password (`********`) or no password keeps
  the stored password only if host, port, user name and encryption are
  unchanged. Otherwise the answer is 400 and the password has to be entered
  again, so the stored password cannot be sent to another server.
### `voltrus restore` after a crash restored nothing

If the server had been killed or lost power, the database's `-wal` and `-shm`
files were left next to it. `voltrus restore` replaced `data.db` but left
those files, and on the next start SQLite applied them to the restored file:
the server came back with the old data (or a corrupt database) although the
restore had reported success. Restore now removes the replaced database's
`-wal` and `-shm` after taking the pre-restore backup. The pre-restore backup
(`voltrus-pre-restore-<time>.tar.gz`) is now written next to the database
instead of into the current directory.
### Security fixes: MQTT broker sign-in, `db_encryption_key`, dependencies

* **The embedded MQTT broker now checks usernames and passwords.** With
  `mqtt_broker.auth.mode: config` and users listed, earlier versions still let
  any client connect and publish. Now a client must send a listed username
  and its password, or the connection is refused. Check that every device and
  gateway publishing to the broker has credentials set before upgrading.
  `mode: none`, or `config` with no users, still accepts any client (a warning
  is logged for the second).
* **`db_encryption_key` never encrypted the database.** The standard build uses
  plain SQLite, which ignores the key; earlier versions logged "Database
  encryption key applied successfully" anyway. Now an error is logged at start
  saying the database is not encrypted. Nothing changes on disk. Use disk
  encryption (LUKS, BitLocker, FileVault) for data at rest and remove the
  setting.
* **Dependencies with published vulnerabilities updated:** lettre 0.11.25
  (SMTP injection and STARTTLS response injection), rusqlite 0.43 /
  SQLite via libsqlite3-sys 0.40, cookie 0.18.3, url 2.5.9, calamine 0.39
  (malformed .xls files), tokio 1.54.1, webpki-roots 1.0.12. A new `Security`
  workflow checks RustSec and npm advisories on every change and daily.
* **Releases carry SBOMs and signed build provenance**; see
  [security/release-integrity.md](security/release-integrity.md).

### Security events, detection thresholds, health and sign-in answers

* **`GET /api/v1/health` lists devices only when signed in.** Without a
  session, API key (`X-API-Key`) or device token the body is just
  `{"status": "ok"}`; with one it keeps `devices` (device id to
  `online`/`offline`). Health checks that only look at the status code
  (Docker `HEALTHCHECK`, `health-check.sh`, CI, the native console) are
  unchanged. Monitoring that reads `devices` must send an API key.
* **Locked accounts answer like a wrong password.** A sign-in on an account
  locked for this address (10 wrong passwords), or from a new address while
  the account backs off after 50, now answers `401` with the same body as a
  wrong password or an unknown user: `{"error": "Invalid credentials, or too
  many attempts: try again later"}`. It used to answer `403 Account locked`
  or `429`, which told an attacker the account exists. The lock itself and
  its `login_locked` security event are unchanged; an address locked across
  all accounts still answers `429`. Scripts that looked for `403` or
  "locked" in the sign-in answer have to treat `401` as "wrong or locked".
  The native console's station mode now retries every refused station
  sign-in after 16 minutes (once a lock would have run out).
* **New security log events** (`security_log`, Enterprise *Security* tab):
  `login_success` and `logout` (user, address, user agent; a token refresh is
  not a sign-in), `access_denied` (a signed-in user or key answered 403, with
  method, route and role; at most one entry per user and route per minute,
  the next one counts the refusals left out). A self-service password change
  writes `change_password` to the audit log.
* **The IEC 62443 thresholds act.** `failed_login_threshold` (per address and
  per existing account), `rate_limit_threshold` (requests answered 429 per
  address) and `suspicious_401_threshold` (per address), each over its
  `*_window_secs`, now write a `failed_login_threshold`,
  `rate_limit_threshold` or `auth_401_threshold` event (severity `critical`)
  when crossed, and raise an alarm on the source `security` that every
  client and paired phone shows; acknowledging it resolves it. A key alerts
  once per crossing, again only after it fell below the threshold and 15
  minutes passed; at most one alarm per kind per minute (every crossing is
  still logged). Notification rules for the source key `security` send it
  by e-mail or webhook. The per-401 `auth_401` entries stay as they were.
  Threshold changes take effect within 10 seconds.

### Modbus 32- and 64-bit integer registers

Modbus registers take three more types: `uint32` (2 registers), `int64` and
`uint64` (4 registers), in the device's word order like `int32` and
`float64`. They are accepted everywhere a register type is (REST, MCP,
project files, device templates, device file import, the AI register mapper).
Before, an unsigned 32-bit value had to be read as `int32` (wrong above
2147483647) and a 64-bit counter could not be read at all. Values are still
64-bit floats inside Voltrus, so a 64-bit integer is exact only up to 2^53
(9 007 199 254 740 992); larger ones are rounded. A script that relied on
`uint32` being refused gets it accepted now. The built-in device templates now
map the simulators' 64-bit counters (`uint64`) instead of leaving them out, and
the Schneider PM5560 template has the meter's energy registers (see
[device-templates.md](device-templates.md#schneider-pm5560)).

### Designer live collaboration

Phase 4 of the Designer ([collaboration.md](collaboration.md)). Several
people edit one screen at the same time, in the browser or the native
console; the server relays and checks every change over the existing
WebSocket and writes the draft rows itself. The upgrade adds the table
`design_comments`; nothing existing is migrated.

What changes for people and API clients:

* **On by default.** The Designer no longer has unsaved changes or a
  conflict dialog: edits are written to the draft about every 2 seconds (the
  Save button and Ctrl+S write at once). Turn it off with `PUT
  /api/v1/settings/design-history {"collaboration": false}`; the Designer then
  saves whole layouts as before, and open sessions are written and closed.
* **REST and MCP writes during a session** take the screen's lock: the
  session's pending edits are written first, so a `PUT …/scada-layout` with a
  `base_seq` or `base_revision` loaded before those edits gets a 409 (as if
  someone had saved), and a write without a base lands on top of them. The
  editors see the write at once. Revert and publish behave the same way.
* **Older editors during a session.** A web Designer or native console from
  before this release saves whole layouts with the base it loaded. While
  someone edits that screen live, the session writes every few seconds, so
  such a save almost always gets a 409 and its conflict dialog; reload it
  (or update the console) to join the session instead.
* **Reads and versions write the session first.** `GET …/state`, `…/diff`,
  `…/blame`, `…/history` and creating a version (REST and MCP) write a live
  session's pending edits before they read, so they show what the editors
  see. Publishing while live sends the `seq` of the summary it showed as
  `base_seq`; a draft that moved since gets a 409.
* **Comments:** mentions notify each user once per comment (an edit does not
  notify again), only users who may open comments (roles that configure), at
  most 10 names per comment and 30 notifications a minute per author; a user
  writes at most 30 comments a minute (429 beyond). Commenting on a screen
  that does not exist is a 404. Deleting a screen deletes its comments and
  ends its live session. The upgrade adds the table `design_comment_mentions`.
* **Access changes take effect at once** for live sessions: changing a role,
  a password, disabling or deleting a user, signing out and revoking a key
  make open WebSockets check their grant immediately (not at the 30-second
  re-check), and a session member's next message is checked again.
* **Change log:** a session's writes are batches by each author with source
  `designer` and the note *Live session*. A screen edited by two people in one
  write gets two batches.
* **Edits that fail validation are not written** (unknown tag in a new binding,
  an equipment instance or faceplate that does not exist, a connection whose
  widget is gone, values out of range): the failing fields are put back for
  everyone, everyone who changed the object since the last write is told, and
  the audit log has `design_collab_rejected`. A connection that keeps sending
  edits that fail is sent away. The layout `PUT`s are unchanged and still
  accept what they accepted before.
* **WebSocket:** new message types (`Design*`) on `/api/v1/ws`. Clients that
  ignore unknown `type`s are unaffected. The server-sent events fallback does
  not carry them: collaboration needs the WebSocket (the Designer saves whole
  layouts when only the fallback works).
* **Reverse proxies** must pass WebSocket upgrades for `/api/v1/ws` (as the
  live data already needs).
* Dependencies: `yrs` 0.28.2 (MIT) on the server and console, `yjs` 13.6.33,
  `y-protocols` 1.0.7 and `lib0` 0.2.120 (MIT) in the web client; `dashmap` moves
  from 6.1.0 to 6.2.1 (required by `yrs`).

### Designer version history: change log, versions, draft and published

Phase 3 of the Designer ([version-history.md](version-history.md)). The
upgrade adds the tables `design_changes`, `design_batches`, `design_versions`,
`design_screen_state`, `scada_equipment_published` and
`scada_connections_published`; existing rows are not touched and the log
starts empty (history begins with the first write after the upgrade).

Nothing changes for screens nobody publishes: a screen that was never
published shows its draft to everybody, as before. Once a screen is
published:

* **Operators see the published screen.** `GET …/scada-equipment`,
  `…/scada-connections` and `…/scada-layout` answer roles that cannot
  configure (operator, viewer, read-only API keys) with the published rows.
  Configure roles (admin, demo, integration keys) get the draft, or the
  published rows with `?published=1`; the web 2D view and 3D twin ask for
  them. Scripts with an integration key that read rows to show them to
  operators should add `?published=1`. Every GET answer has `view: "draft"` or
  `"published"`.
* **Every write changes the draft.** REST layout `PUT`s, MCP, project import
  and equipment propagation are unchanged for clients; their changes appear to
  operators when the screen is published. A project import publishes only
  with `?publish=1` / `--publish` / MCP `publish: true`.
* Turn the two-stage flow off with `PUT /api/v1/settings/design-history
  {"publishing": false}`: everybody sees the draft again.

Other changes visible to API clients:

* Layout `PUT`s answer `{ok, revision, seq, batch}` and accept `base_seq` next
  to `base_revision`; a 409 also has `seq` and `changes_since` (who changed
  what). The shapes of the old fields are unchanged.
* `voltrus project export` writes `published_version: <name>` on published
  screens; import ignores it, older servers refuse it as an unknown field
  (export with an older version, or remove the line, to go back).
* A new signed action `design_publish` for editions with electronic
  signatures ([edition-hooks.md](edition-hooks.md)).
* The change log grows with every save. Consecutive saves of one widget by one
  person within 60 s are one row, and rows older than 30 days are squashed to
  one per object and author per hour; set `keep_days` to prune (default:
  keep). States by `seq:` at or below what retention squashed or pruned are
  refused (410 `state_gone`).
* Git sync needs the `git` command line on the server only if you turn it on.
  It pushes the **whole project** (devices and their addresses, tags, flows,
  settings), not only screens. Remotes must carry no credentials, token auth
  needs `https://`, and a local remote and `work_dir` must be inside the data
  folder.
* A config snapshot (and so a rollback, including a go-live rollback) now
  covers the screens' published copies: rolling back changes what operators
  see, not only the draft. Snapshots taken before this release have no
  published rows and leave them as they are.
* Publish after import (`?publish=1`, `--publish`, MCP `publish`) follows the
  site's switches: refused while publishing is off, publish requests when
  approval is required, and the signed action `design_publish` where the
  edition wants one (REST: `X-Voltrus-Signature` header; the CLI cannot sign).
* With approval required, dropping it or turning publishing off waits for a
  second admin (`POST /api/v1/settings/design-history/approve`).
* Version names of digits only, `draft`, `published`, and names starting with
  `seq:`, `id:` or `name:` are refused; `id:<n>` and `name:<name>` pick one.

## v0.53.0

### New tags have no alarm limits; alarms clear when their limit goes

On a fresh database the first start used to create the configured devices'
tags with alarm limits nobody set: high warning 80 and high critical 90 for
any register (and fixed limits for registers named `voltage`, `current`,
`power`, `frequency`, `power_factor` and `energy_total`, including a high
power-factor alarm at 0.98). Tags from vertical templates got the range's
minimum and maximum as high limits, and a template's "below" alarm became a
high limit. A flow reading 1178 m³/h was then in critical alarm on its first
poll. Now:

* Tags created at first start, from vertical templates and from FEED
  templates have no high or low limits until someone sets them. A vertical
  template's own alarms still become limits on its tags: "above" a high
  limit, "below" a low limit (it used to be stored as a high limit), and
  "equal" a low limit when it is the bottom of the tag's range (safety
  contacts such as `SAFE_DOOR`, `SAFE_ROPE` and `NAV_<light>` alarm at 0;
  they used to get no alarm at all) or a high limit otherwise. A tag with
  several template alarms keeps them all, and the template's deadband is
  written to the tag. An "above 0" alarm (the lift template's `OPS_FAULT`)
  still sets no limit, since a high limit of 0 is "not set".
* An active limit alarm clears on the next evaluation (persistence interval)
  when its condition no longer exists because the tag changed: its limit was
  removed or disabled, its limit moved so the current value is inside it
  (with the tag's deadband), or the tag was deleted or no longer reads a
  device. Before, such alarms stayed active forever, since evaluation only
  cleared an alarm once the value came back inside the limit it was raised
  on. The alarm's audit trail gets an `auto_resolved` entry whose details
  say why: `limit_removed`, `limit_changed`, `tag_deleted` or `not_alarmed`,
  with a message such as "Raw Water Intake Flow FT-101: high critical limit
  removed (was 90 m³/h)". A removed limit clears its alarm even while the
  tag has no good value; a changed one waits for a good value inside the new
  limit (with the deadband stored on the alarm) and, on a tag with an off
  delay, for that value to stay inside for the off delay.
* Renaming a tag's key moves its active limit alarms to the new key, so they
  are not cleared and raised again.
* Alarms raised by a flow's alarm node are stored with `alarm_type`
  `event`, not `high`, so limit evaluation never clears them (it used to
  clear them when the tag of the same key read below 0). An event alarm has
  no condition to return to normal, so **acknowledging it resolves it** (the
  audit trail gets a `resolved` entry by the operator, reason
  `event_acknowledged`). It no longer holds back limit alarms on the same
  key, and its acknowledgement cooldown applies to it only. The upgrade
  retypes flow alarms stored before (`high`, value, limit and deadband 0,
  and a message not written by limit evaluation) as `event`. API clients
  and the SDKs see `alarm_type: "event"`; value and threshold are 0.

**Existing tags keep their limits.** A limit seeded by an earlier version
cannot be told apart from the same limit set on purpose, so the upgrade
changes no stored limit. At start the server logs a warning for each kind of
unconfigured limit it still finds on tags never edited since (no
`*_enabled` flag in their settings):

* first-start tags with the seeded limits exactly as seeded (name, colour,
  range, base and limits unchanged);
* vertical and FEED template tags still as the template wrote them (orange,
  template name, base in the middle of the range) whose high warning limit is
  still the range minimum or whose high critical limit is still the range
  maximum. Two-state tags (range 0–1, bool, coil, discrete input, FEED DI/DO)
  are not listed for a critical limit at the maximum: that is how a fault bit
  is alarmed, so a seeded one looks the same as one set on purpose;
* vertical template tags whose "below" alarm was stored as a high limit
  (the warning names them; move the value to the low limit).

Review those tags and set real limits or clear them; once cleared, any alarm
raised on them clears on the next evaluation. Template "equal 0" safety
alarms are not added to existing tags: set a low limit of 0 on them, or
create the template again.

### S7, OPC UA and EtherNet/IP tags read their device's values

Tags on S7, OPC UA and EtherNet/IP devices were never linked to what their
pollers read: the live data API and dashboards showed a generated value with
quality `good`, history was generated, limits never raised alarms and queued
writes found the device offline. They now read the poller's values, so after
the upgrade these tags show real readings, **their limits start raising
alarms**, and an offline device shows `bad_comm_failure`. Check the limits
on such tags before upgrading a running plant. Each tag records its tag name
(`source_config.tag`); existing tags get it at the first start.

* Earlier S7 samples stay in history under `<area>_<offset>` (`db_0`); new
  samples are stored under the tag's name.
* A device name already used by an S7 device, or by an OPC UA or EtherNet/IP
  device, is refused on create and rename (their tag keys would clash and
  one tag could clear the other's alarms). Existing duplicates keep working
  but should be renamed.
* `POST /api/v1/s7/devices/{id}/start` and a device update now apply each
  tag's data type (a REAL at `DB1.DBD4` was read as a DWORD until the server
  restarted).

### Stricter project files and REST bodies

Enumerated fields in the project format (Modbus `register_type`,
`register_area` and `endianness` on devices and templates, template
`protocol`, BACnet `object_type`, SCADA `connection_type`, faceplate kinds)
are checked when the file is loaded; an unknown value is an error naming the
field and the allowed values. Before, `uint32` was accepted and read as
`float32`. `POST`/`PUT` on `/api/v1/data-sources`, `/api/v1/screens`,
`/api/v1/modbus-devices` and `PUT .../registers` answer 400 for an unknown
field or a bad enum value; the fields `GET` returns are accepted, so
read-modify-write keeps working. Fix scripts that send extra fields.
`docs/project-schema.json` describes the project format.

### Viewers can read alarm details; alarm messages are rounded

* Any signed-in user, viewers included, can now read
  `GET /api/v1/alarms/summary`, `/alarms/analytics`, `/alarms/audit`,
  `/alarms/{id}/journal`, `/annotations` and `/annotations/{id}`. They were
  operator or configuration tier, so read-only users got 403 errors in the
  alarm panel. Acknowledging, shelving and editing annotations keep their
  tiers. See the roles table in `docs/edition-hooks.md`.
* New alarm messages use the tag's decimals (0 to 6) and unit: `reached
  2.20 m (warning: 2.20 m)` instead of `reached 2.3550000190734863m
  (warning: 2.2m)`. Email and chat notifications round the same way;
  outbound webhook JSON keeps the raw numbers. Anything that parses alarm
  message text should be checked.
* Edit controls are hidden for roles that cannot use them (the server
  already refused the actions).

### AI copilot: proposals are validated and applied all or nothing

Applying a proposal now writes through the same REST handlers as the UI, so
it gets their validation, and undoes its earlier writes if one fails. Some
inputs that used to be accepted are refused: Modbus addresses outside their
area or range (`400001`), register types the driver does not have, an edited
configuration that is not valid, PDF or binary uploads, and approving a
proposal that is not pending. A provider's 401/403 is returned as 400
`ai_invalid_api_key`, a provider 429 as 429 with `Retry-After`, and a reply
cut off at the token limit as 502 `ai_truncated`.

## v0.52.0

### Sign-in lockout is per address, not per account

Ten wrong passwords for an account used to lock the account for everyone for
15 minutes, so anyone who could reach the sign-in page could keep a user
(an admin, the operators of a plant) locked out by sending a few wrong
passwords every 15 minutes. Failed sign-ins are now counted in a new table,
`login_failures`, against the client address the server resolves (the
`trusted_proxy` rules: a proxy header is read only from the proxy's own
address; IPv6 addresses count per /64 network):

* 10 wrong passwords for one account from one address within 15 minutes
  lock that account **for that address** for 15 minutes (403, as before).
  The user still signs in from any other address.
* 30 wrong passwords (or unknown usernames) from one address across all
  accounts within 15 minutes lock that address out of sign-in for 15 minutes
  (429), against password spraying. A user who signed in from that address
  in the last 30 days is not locked out by it (someone else behind the same
  NAT can't shut the plant out). Failures from this machine (127.0.0.1,
  ::1) don't count here, and the in-memory limit of 10 failures a minute
  per address doesn't apply to it: the native console and a local reverse
  proxy connect from it.
* 50 wrong passwords for one account from all addresses within 15 minutes
  make sign-ins to it from addresses the user has not signed in from in the
  last 30 days wait a minute (429), renewed by every further failure in
  those 15 minutes. Addresses the user did sign in from are not slowed down.
  The trade-off: during a sustained attack from many addresses, the user
  cannot sign in from a new device until the attack stops or an admin
  resets the password.
* A successful sign-in clears the count of that account and address (not
  the address's count across accounts). Changing the password, or an admin
  resetting it (Users, or `voltrus --reset-admin-password` for admin),
  clears every count and lock of the account.
* The in-memory limit of 5 tries a minute is now per account and address,
  no longer per account.
* Wrong passwords typed inside a session (electronic signatures, and now
  also the current password when changing it, which was not limited
  before) are counted apart from sign-in: 10 within 15 minutes lock these
  checks for 15 minutes and end the user's sessions, but no longer lock
  sign-in. They do count towards the account's 50.
* Attempts are counted before the password is checked, so requests sent in
  parallel cannot get past a limit. Windows are fixed, starting at the first
  failure, so up to twice a limit can get through around the end of one.

Behind a reverse proxy on another machine, list it in `trusted_proxy`: if
every client shows up as the proxy's address, all users share one address,
and 30 failures from anyone lock out of sign-in every user who has not
signed in through it in the last 30 days.

The upgrade creates the table and lifts any lock of the old kind; if it
cannot create the table the server does not start. The `failed_attempts`
and `locked_until` columns of `users` are left in place but no longer used.

### OEE: devices with several metrics need a state metric

The OEE monitor used to decide whether a machine runs from whichever metric
the cache happened to list first when no state metric was configured. It now
tracks such a device only if the device has a single metric. A device with
several metrics and no `metric` in its `oee_threshold_<device id>` setting
gets no downtime events until one is chosen:

```json
{ "metric": "spindle_speed", "running_above": 0 }
```

The server logs a warning once per device, and `GET /api/v1/oee/metrics`
answers with `"tracking": "not tracked: choose a state metric ..."` for it.
Readings that are not good (bad quality, stale, NaN) no longer change the
state either.

### Modbus: `float64` in `little` and `swapped` order

`little` and `swapped` used to apply only inside each half of a 64-bit
value: the high 32 bits always came first. They now reverse the whole value,
as the 32-bit orders do (`little`: `GH EF CD AB`, `swapped`: `HG FE DC BA`;
see docs/device-templates.md). 32-bit values and `big` are unchanged.

A device with `float64` registers whose readings were correct with `little`
or `swapped` before the upgrade keeps the old layout under the new names
`little_dword` and `swapped_dword`: change the device's `endianness` (device
API, project YAML or template). Readings of such a device that suddenly look
like tiny or huge numbers after the upgrade are the sign it needs this.

### Flow schedules: day fields written with `*`

Schedules now read the two day fields as Vixie cron does: a field that
starts with `*` counts as unrestricted, and then a day must match both
fields. Up to v0.51 a starred step such as `*/2` counted as restricted, so a
day matching either field fired.

Only schedules with a `*`-prefixed step in one day field and a restricted
other day field change, for example `0 0 */2 * mon`: it used to fire on
every odd day and every Monday, and now fires on Mondays that fall on an odd
day. To keep the old behaviour, write the step without the star:
`0 0 1-31/2 * mon`. Plain `*` and schedules with only one day field
restricted behave as before.

Schedules with a fixed minute and hour also handle daylight saving time
differently: they fire once when the clock goes back, and at the change
when the clock skips their time (docs/flows.md).
