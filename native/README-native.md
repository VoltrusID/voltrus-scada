# Voltrus SCADA: native operator console (`voltrus-native`)

A desktop console for the Voltrus SCADA server, drawn on the GPU with
[GPUI](https://gpui.rs) (Metal on macOS). It speaks the same REST API and
MessagePack WebSocket as the web client, so it needs nothing on the server
beyond a user account.

The look and controls come from `vt-ui`, the Voltrus design system shared
with Voltrus Tools (in the `voltrus-explorers` repository): colour tokens
from the bundled Voltrus dark and light themes, one spacing and type scale,
Plus Jakarta Sans for text and figures, JetBrains Mono for addresses and
raw data.

## What it does

- **Sign in** under the Voltrus logo, with the server address, username and
  password. A server whose licence includes white-label branding shows its
  product name, the line under it and its accent colour instead of
  Voltrus's (the logo stays Voltrus's). The address and username are remembered in
  `<config dir>/voltrus-native/config.toml`
  (`~/Library/Application Support/voltrus-native/` on macOS); the password
  never is. When the server flags a generated or reset password, the console
  asks for a new one before anything else.
- **Local station mode** on the computer that runs the server as a service
  (see [Local station mode](#local-station-mode)): no sign-in card, the
  console signs in to the station by itself and keeps doing so.
- **Top navbar**, in the window's title bar row (right of the macOS traffic
  lights, and the window's drag area; on Windows and Linux it also carries
  minimize, maximize and close at its right end): the Voltrus logo and
  "Voltrus SCADA"; Overview, Screens, Alarms (with the count still to
  acknowledge), Trends, Tags and More; then search, notifications, settings,
  the alarm sound, the light/dark switch, who is signed in (the tooltip has
  their role and the server's address) and Sign out.
- **Screens bar**, under it on the Screens pages: the site's screens as tabs
  (those that do not fit go under "N more"; the open one keeps its tab), the
  switch between a screen's cards and its drawing, and the page's controls.
  A drawing is fitted by what is on it, not by the empty stage around it.
- **Overview**: tag count, tags that need attention, alarms to acknowledge and
  live updates per second; the worst tags and the open alarms (with
  Acknowledge); a tile per tag with its value, status and a 15-minute
  sparkline.
- **Tags**: every tag in a virtualised table (name, key, value and unit
  coloured by the server's status, status, age, 15-minute sparkline), filtered
  by name or key, ↑/↓ to move. The detail panel (widened across the page
  from its header or the palette) shows the value and its
  facts, and a chart with its own span: 5 min to 7 days running live at the
  display's rate, or a custom stretch in the past; Auto or Full detail and
  sample, average or min/max aggregation; overlays of up to five other tags
  (a very different size gets its own scale); warning and critical lines; a
  crosshair that reads every line's value; points, lowest, highest and
  average over the span. ⇧⌘S saves what the chart shows as CSV to a file you
  pick. Operators (admin, demo, integration) see the tag's notes on the chart
  and in a list (Enter shows a note's moment), add one with ⇧⌘N or a
  right-click on the chart, and delete them. Writing (⇧⌘W, Enter on a row):
  operators write through the server's command queue, immediate or queued,
  with a reason, checked against the write policy and answered with the
  command's id (copyable); an admin can also write directly over the
  WebSocket. Operators edit the write policy (writable, minimum, maximum,
  writes per minute, reason required, deadband). Add to Trends.
- **Alarms**: a summary strip (critical, warning and info alarms waiting,
  shelved, raised in the last 24 h, mean time to acknowledge: the server's
  summary for the admin, demo and integration roles, counted from the open
  alarms for others); the list filtered to open, to acknowledge,
  acknowledged, shelved or the whole history (resolved alarms too), searched
  with `/` (source, key, message, priority, `#id`) and sorted by priority,
  newest or source; a priority pill and HI/LO per row. Keys on the list:
  Enter opens the detail sheet (every fact, the actions and the ISA-18.2
  lifecycle journal, j/k to step through the list), `a` acknowledges, `s`
  or Space shelves (a dialog: 15 min to 8 h and a reason) or unshelves,
  ⇧A or ⇧⌘A acknowledges all after a confirmation, ←/→ switch the filter
  and `o` the order. The same roles get the Analytics view (the ten most
  frequent sources of the last 24 h, an alarm-flood warning) and the Audit
  trail (every acknowledge, shelve and unshelve, with the shelve's reason).
  Alarm times show on the computer's clock.
- **Alarm sound**: while an open alarm waits for acknowledgement a tone
  loops, set by the worst one's priority (a fast two-tone warble for
  critical, a double beep every 2.5 s for warning, a chime every 5 s for
  info). The tones are synthesized, so no sound file ships. The navbar's
  speaker, the palette and ⇧⌘M mute it; the choice is remembered per user
  and server in `<config dir>/voltrus-native/alarm-sound.toml`.
- **Trends**: the chosen tags on one time axis over 5 min, 30 min, 1 h, 6 h or 24 h,
  filled from the server's history and extended by live values. While the
  link is live the chart moves on once a second. A tag on the chart keeps
  a day of history (its range fetched from the server when it is added):
  live values of the last 15 minutes at full rate, older ones thinned to
  one per 20 seconds, as do the tags the shown mimic screen's trend widgets
  draw (an hour fetched for them). The other tags keep 35 minutes, what the sparklines
  and the mimic's faceplate draw, so a plant of thousands of tags does not
  hold a day of each.
- **Data Manager** (More menu, palette; offered to a role that sees at least
  one section): a sidebar of sections grouped Data, Protocols, Insights,
  Admin and Engineering as in the web client (only built sections are
  listed; ↑↓ switch, Enter goes in, Esc comes back; `--section <id>` opens
  one). **Sources**: every data source in a virtualised table
  (order, name, key, unit, range, limits, source type, card, per-tag
  shortcut), `/` to search, sorting by clicking a header or S (⇧S reverses);
  N or New source and Enter or a double click open the form (General: name,
  key, unit, decimals, range, limits, base, card kind, colour, low limits and
  deadband, alarm delays, recorded per-tag shortcut; Source: the type and
  its settings, a Modbus device with one register or an expression); D
  duplicates, ⌫ deletes after a confirmation, ⌥↑/⌥↓ or dragging a row
  reorders (shown at once, saved to the server).
  **OEE** (every user; writes need an operator): a device's OEE,
  availability, performance and quality over 8 h, 24 h or 7 d as figure
  cards with bars (←→ move, Enter shows what the figure is made of:
  A × P × Q, the running and planned time, downtime by machine state);
  the downtime events (N opens one with a machine state, Enter closes an
  open one with a reason) and the shift schedule (T switches; N adds a
  shift with its start, length and days, ⌫ deletes); `,`/`.` step the
  devices, `[`/`]` the ranges, R fetches again (also every 15 s on
  screen). **Analytics** (every user): a device metric (the device's tags,
  ↑↓) as buckets over 1 h to 30 d, each bucket's low-to-high span a bar
  with its average marked, the range's figures, a crosshair and readout
  following the pointer; ←→ move between bars, Enter (or a double click)
  drills into a bar with finer buckets and ⌫ or Esc comes back; M switches
  to the comparison of the range's recent half with the half before; E
  saves the buckets as CSV. **Recipes** (operators): saved device values by
  device and category (`/` searches); N saves a device's current values,
  Enter opens a recipe (name, category, description; its values beside the
  live ones), L loads it after a confirmation and follows the commands the
  server queued (every 2 s until each is done; Retry writes a failed one
  again; Open in Commands shows them on the Commands page), ⌫ deletes.
  **Protocols** (Modbus, OPC UA, Siemens S7, EtherNet/IP, DNP3, BACnet), each
  a device table like Sources (`/` search, header or S sort, the poller's
  or the WebSocket's online state per device, columns dropping as the
  window narrows) whose rows expand (Space) into their registers, nodes,
  tags, points or objects. N adds a device, Enter edits, A adds a child, E
  enables or disables, ⌫ removes a device or a child after a confirmation,
  `.` lists the row's actions (start and stop polling, restart, browse,
  integrity poll, freeze, simulation), T runs the section's scan or
  discovery, whose results are picked to add devices, registers, nodes,
  tags or objects. Modbus also has duplicate (D, registers included),
  simulation profiles and the simulation switch; Modbus and BACnet import
  Modbus Poll and BACnet Explorer device files from Import… (I) or dropped
  on the section, with a report of what was added. Modbus reads are open to
  every user and its changes to operators; the server's other protocol
  handlers answer only admins, so only admins see those sections.
  **Admin** (as the web client's group): **Users** (admin only): every
  account with its role; N adds one (name, the password typed twice in
  masked fields, role), Enter changes the role and optionally the password,
  P resets a password, the row's disable button disables an account after a
  confirmation (or enables it again at once; the status column says
  "disabled"), ⌫ deletes after a confirmation; the console refuses
  demoting, disabling or deleting yourself or the last enabled admin. **Roles** (admin only):
  the server's RBAC roles with their permissions picked from the 24 the
  server accepts. **Notifications** (operators): who hears of a tag's (or
  every tag's) alarms by email, webhook or push; N, Enter, Space turns a
  rule on or off, T sends a test through the server and shows each
  target's outcome, ⌫ deletes. **API keys** (admin only): name, prefix,
  role, maker, last use and expiry; N makes a read-only or integration key
  with a lifetime and shows its secret once (masked until revealed, C or
  Copy), ⌫ revokes. The palette offers New user, New role, New API key and
  New notification rule.
- **Dashboard** (⌘6): the server's screens as card dashboards, as the web
  client's card view lays them out (its 24-column grid and saved layouts).
  Screen tabs sit in a bar under the navbar (1–9 jump to them, [ and ] step;
  1 is the overview, which has every tag). Each card draws its tag's chart
  type: a sparkline with the warning and critical limits, a gauge, a big
  number with its level bar, a picture or a Markdown note; a click or Enter
  opens the tag, the arrows move between cards. Operators edit (E): drag a
  card to move it and its corner to resize it, the grid reflowing under it
  at the display's rate; arrows move the focused card and Shift-arrows
  resize it; A arranges the cards by device; T adds tags, Backspace removes
  one; screens are created (N), renamed and deleted. E, Esc or Done saves
  the layout. Only the cards in view are drawn.
- **Mimic** (⌘7): a screen's HMI mimic, as the web client's SCADA view
  draws it (`scada-equipment` and `scada-connections`): all 31 widget
  types, the ISA-101 symbol library (`symbols/*.json`, the files the web
  draws: pumps, valves with their actuators, vessels, heat exchangers,
  instruments, pipes; manual, interlock and alarm priority badges) and the
  31 shaded library symbols, with their live values and states, process
  areas, and the connections between them, pipes flowing while their
  equipment runs. Drag or scroll to pan; pinch, ⌘-scroll, ⌘+/⌘− zoom
  about the pointer and ⌘0 fits, all at the display's rate. Tab and the
  arrows walk the equipment, Enter or a click opens its faceplate (state,
  value against its limits, a 30-minute trend, related run and fault
  tags), Esc closes it. Operators command from it: 1 arms START/OPEN/ON
  (or the set point, stepped with ⇧↑/⇧↓), 0 arms STOP/CLOSE/OFF, Enter
  confirms within 6 s; an admin's command goes over the WebSocket, other
  operators' through the policy-checked REST write. The alarm banner
  under the stage lists the newest active alarms, acknowledged in place.
  Screen tabs and [ / ] as on the Dashboard.
- **Mimic editor** (E on the mimic, or Edit; operators), as the web
  client's SCADA editor: a palette of the library symbols by category,
  ISA-101 first (drawn by the stage's painter), and the widget types,
  searchable (/),
  click to add at the centre or drag onto the stage; click, ⇧-click, a
  rubber band (⌥ anywhere) or ⌘A select; drags move the selection and the
  eight handles resize, snapping to the 10-pixel grid (dots every 20) and
  lining up with other widgets' edges and centres (guide lines; ⌘ held:
  free), on the 1920×1080 stage; the knob (R, ⇧R) turns a symbol a
  quarter, H mirrors it. The connect tool (C; V back) joins a source and a
  target as a process pipe, power line or signal. The inspector edits
  position and size, the type's settings, tag bindings (searched in the
  store), z-order ([ ]), duplicate and delete; a connection's type; or
  shows the screen's summary. ⌘Z / ⇧⌘Z (100 steps, typing in one field
  is one), ⌘C / ⌘V / ⌘D, arrows nudge 1 (⇧ 10), ⌫ deletes. ⌘S saves the
  rows (`PUT scada-equipment` and `scada-connections`); a failure keeps
  the edits. Done, another screen, another page or signing out with
  unsaved edits asks Save / Discard / Cancel (the web client saves on a
  screen switch without asking).
- **Tag tree** (⌘5): the tags filed by their path (or their device when
  they have none), folded and unfolded with Space or Enter, searched on the
  server as you type (`/`), each tag with its live value; Enter on a tag
  opens it on the Tags page. Operators move a branch or one tag to another
  path (each tag keeps its place below the branch; empty clears it) and set
  the naming convention (ISA-5.1, IEC 61346, KKS, a custom pattern, or any
  name).
- **Status bar**: link state (live, reconnecting with the reason, offline),
  server, updates per second, tag and alarm counts, and a warning when the
  alarm list could not be fetched.
- **Toasts** for new alarms, link losses and failed actions: bottom right,
  above the status bar and left of any side panel, up to three stacked
  upward, each gone after 6 seconds.
- Light or dark (⇧⌘L), standard Edit menu in text fields.
- **Keyboard first**: ⌘K opens the command palette (every page and
  command, fuzzy search); `?` lists every shortcut; ⌘1–⌘9 go to pages,
  ⌘[ and ⌘] go back and forward; in every list j/k or ↑/↓ move a visible
  cursor, PgUp/PgDn/Home/End jump, Enter opens and Space toggles; `/`
  focuses the page's filter; Tab walks the controls (trapped inside a
  dialog) and Esc closes or goes back. Pages beyond the tabs sit in the
  navbar's More menu; narrow windows show the tabs as icons.
- **Smooth**: each window part is its own cached view, pages stay alive so
  switching is instant, and animations (tile flashes and level tweens, the
  Trends chart scrolling at the display rate while live, page entrances,
  toast slides) ask for frames only while they move.
- **Performance HUD** (⇧⌘P) and the **Performance** page: frame rate, frame
  time and build time percentiles, dropped frames against the display's
  refresh, events per second, tags and peak memory. `--stress` feeds a
  deterministic 10 000-tag synthetic plant through the same store path as
  the WebSocket, without a server, and prints a report when it ends.
- **Settings** (⌘,, or the gear in the navbar): the appearance (light,
  dark or system), kept on the server per user (`settings/ui-theme`) and
  applied at sign-in unless `--appearance` pins it; any of vt-ui's bundled
  themes for dark and for light, picked from a searchable list that shows
  each theme as the cursor moves (Enter keeps it, Esc goes back); the
  language (`settings/ui-lang`, kept for the web client; this console's
  text stays English); the alarm cooldown (operators save it, others read
  it); the history aggregation default; system notifications for new
  critical alarms (macOS; during a flood at most one every 2 s, counting
  the alarms raised meanwhile); the kiosk lock (in the console: no Quit,
  Sign out, window close or stress test; the sign-in card can be quit); and
  the edition, versions and add-on features. ⇧⌘L and the
  navbar's sun and moon also keep the choice on the server. Local choices
  sit in `<config dir>/voltrus-native/preferences.toml`.
- **Keyboard shortcuts from the server**: the user's `nav-shortcuts`
  (Overview, Alarms) and per-tag `shortcuts`, shared with the web client,
  become key bindings at sign-in. The shortcut editor (in Settings or the
  palette) lists every target and tag: Enter records new keys, Space
  clears; shortcuts that only mean something in the web client, that take
  a built-in key, or that are a key without ⌘, ⌥ or ⇧ (other than a
  function key; Enter, Space and the arrows belong to lists and dialogs)
  are kept but say why they are not bound here.
- **Notifications**: the navbar's bell counts unread user notifications
  (mentions in shift handovers and annotations, fetched every 30 s); its
  popover (⌥⌘N) shows the alarms to acknowledge and the notifications,
  Enter marks one read, Space dismisses it.
- **Edition**: the licence tier as a badge in the navbar and on the
  sign-in card (`/api/license/status`), and the server's sign-in methods
  (`/api/v1/auth/providers`) under the sign-in form. Single sign-on is
  listed but not usable here: the server has no hand-off that gives a
  desktop client the session, so the card says so and offers the web
  sign-in.
- **Status bar clock** on the computer's time, beside the server's version
  and the console's. The console carries the product release version (the
  workspace's `[workspace.package]` version in `Cargo.toml`, the same as the
  server's), not a number of its own; a build that ships it under another
  release number sets `VOLTRUS_RELEASE_VERSION` (the Enterprise installer:
  its tag), and Settings > About then shows the core release beside it.
- **Quit** (⌘Q, closing the window): the window goes at once; the sign-out
  (at most 3 s) and Studio's save to files run side by side, then the
  project's runtime stops (5 s grace), before the process exits.
- **Time zone**: every time (alarms, audit, commands, exports, analytics,
  snapshots, MQTT messages, the status bar, the chart axis) shows on the
  computer's zone with the offset that zone had at that instant, so a time
  from before a daylight-saving change reads as the wall clock read then,
  not one hour off. Date and time inputs (`2026-11-01 01:30`) are read with
  the zone's rules at that wall time: a time the clock skipped reads as
  after the change, a repeated one as its first pass. The zone is re-read
  once a second (`TZ`, else the `/etc/localtime` link, the way macOS
  records the zone), so changing it in System Settings updates every time
  within a second or two without a restart. A zone is the `LocalZone`
  handle in `zone.rs`, on the IANA rules of `jiff`.
- **Operations pages** in the More menu (and the palette): **Commands**
  (the write command queue: a History of every command, filtered by status
  with `[` `]` and paged with ← →, an Active list fetched every 2 s while it
  is on screen, a side panel with every field and the audit trail, and
  Cancel for operators with `x`); **Shift handover** (operators: the log by
  date and shift, new entries written in a dialog with multi-line notes, `n`,
  where @mentions are highlighted and named; the server's automatic report
  of the current shift, fetched every 30 s while shown); **Audit log**
  (operators: search with `/`, action, user and time filters, sort with `s`
  or the column heads, pages of 50, `e` saves the filtered log as CSV).
  **Export data…** (palette or View menu) saves telemetry from
  `/api/v1/data/export`, raw or aggregated, as JSON or CSV, to a file you
  pick.

The network side runs on its own tokio thread: it signs in, keeps the
WebSocket open (pinged every 15 s; 30 s without a word from the server
counts as a dead link, which leaves Live and reconnects), reconnects with
backoff (2 s, 5 s, then every 10 s) and loads the tags and alarms again
after a reconnect, and renews the session token with the session's
refresh token (`POST /auth/refresh`) at two thirds of the lifetime the
server gave it (10 of the core's 15 minutes; less when an edition's idle
timeout or session limit shortens it), before each reconnect, and when a
request is refused with 401 (which is then sent once more), so REST calls
keep working. While the server's session policy has an idle timeout, key
presses, clicks and scrolling are reported (`POST /auth/activity`, at most
once per min(60 s, timeout / 3)), so only an operator who walked away is
signed out; a session the server ended says why, in the web client's
words. A request any edition wants signed (an electronic signature)
asks for it in the same prompt as tag writes and alarm actions and is sent
again with it, whatever the page. It does not keep the password (only while the server wants it
changed), and a renewal or a sign-in elsewhere leaves the user's other
sessions alone (a sign-in replaces only the refresh token it presents). Only the operator's own
sign-in waits for the server; every other REST call (tags, alarms,
history, alarm actions, password changes, renewals) runs on its own and
never holds up the tag stream. Answers that arrive after the session ended
are dropped. When the server refuses a renewal (the refresh token revoked
or expired, for instance after a password or role change, or a deletion) the session
ends and the sign-in card says so. Signing out, quitting and starting a stress
test all sign the session out of the server, which revokes its refresh
token. When a session ends (sign-out, a refused renewal, or before the next
sign-in) every page's state goes with it; only the operator's own
preferences stay.

## Build and run

```bash
cargo build --release -p voltrus-scada-native
./target/release/voltrus-native
```

Options, mainly for kiosks and screenshots:

```
voltrus-native [--sign-in] [--page overview|tags|alarms|trends|performance|tagtree|commands|shift|audit] [--tag <key>]
               [--range 5m|30m|1h|6h|24h] [--appearance dark|light] [--hud]
               [--overlay palette|help|<action>|tag-write|tag-policy|tag-note|tag-compare|tag-range|tag-expand]
               [--alarms history|analytics|audit|detail|shelve|confirm]
               [--window WxH] [--keys <keystrokes>]
               [--stress [--stress-tags N] [--stress-rate N] [--stress-switch-ms N]
                         [--stress-seconds N] [--stress-report FILE]]
               [--stress-profile]
```

`--sign-in` signs in at once with `VOLTRUS_NATIVE_URL` (default
`http://localhost:3000`), `VOLTRUS_NATIVE_USER` (default `admin`) and
`VOLTRUS_NATIVE_PASSWORD`. `--tag` opens one tag's detail; `--range` picks the Trends range.
`--overlay tag-…` opens one of that tag's dialogs (`tag-expand` widens its detail).
`--overlay` also runs a palette command by its action name once signed in,
e.g. `--overlay OpsExportData` (the data export dialog),
`--overlay OpsNewHandover` (a new shift handover entry) or
`--overlay ShellOpenSettings` (the settings sheet).
`--alarms` opens the Alarms page on a view (history, analytics, audit) or
with a dialog open on its worst alarm (detail, shelve) or the
acknowledge-all confirmation.
`--window 1280x800` opens the window at that size in points (the minimum,
1024×640, gives way to a smaller size, to show the navbar's narrow steps),
and `--keys down,down,down` types those keys once the console and its
`--overlay` are up (a menu scrolled by the keyboard). In a narrow window the
navbar shows its tabs as icons, a search button and one menu for
notifications, settings, the alarm sound, the HUD and the appearance
(`--overlay ShowNavMenu` opens it).
`--stress-seconds 20 --stress-report report.txt` runs the stress test for
20 seconds, prints the report (frames, frame time p50/p95/max, drops,
page-switch time, memory, the share of frames built within a 60 Hz and a
120 Hz frame, event-batch apply time, each page's frame and render times
and its first frame, the slowest frames, and the post-sign-in warm-up kept
apart), writes it to the file and quits. `--stress-profile` is the
animation showcase: the Overview stays put, its tiles flash in ripples and
a trend card redraws every frame, at 120 fps on a ProMotion display (the
meter takes the refresh rate from the display).

How the console is built, and how to add a page, a REST call, a key, an
overlay or an animation: [`docs/architecture.md`](docs/architecture.md).

Requires a recent stable Rust (edition 2024). CI checks formatting, lints
and tests on Linux, builds and tests on Windows, and runs the end-to-end
test, the bundle, the stress pass and the screenshots on macOS. On Linux
(X11 or Wayland) GPUI and the alarm sound need the system's libraries; on
Debian or Ubuntu:

```bash
sudo apt-get install pkg-config clang cmake libasound2-dev libfontconfig-dev \
  libfreetype-dev libwayland-dev libx11-xcb-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libvulkan1
```

TLS (`https://` and `wss://`) trusts the operating system's certificate
store and the bundled webpki roots. For a plant CA that is not installed on
the computer, name a PEM file in the console's `config.toml`:
`ca_file = "/path/to/plant-ca.pem"` (a relative path is read from
`config.toml`'s directory). Certificates in it that are not valid are left
out, and the sign-in card says what could not be used. Certificates are
always verified.

## Local station mode

One computer can be the whole station, as with a classic single-PC HMI: the
server runs there as a system service bound to 127.0.0.1 (a Windows service,
`VoltrusSCADA`; a launchd LaunchAgent, `id.voltrus.scada.server`, on macOS),
so closing the console, or a GPU driver reset taking it down, never stops
polling, alarms, history or writes. The console is only the window onto it.

The station lives in one directory: `%ProgramData%\Voltrus SCADA` on
Windows, `~/Library/Application Support/Voltrus SCADA` on macOS,
`$XDG_DATA_HOME/voltrus-scada` (or `~/.local/share/voltrus-scada`) elsewhere,
or `VOLTRUS_STATION_DIR` when set; the server's `voltrus station` and
`voltrus service` commands resolve it the same way. `voltrus station init`
writes there the server's `config.yaml`, its `data.db`, `logs/` and the
console's credential, `station.toml`:

```toml
url = "http://127.0.0.1:3000"
username = "station"
password = "<generated>"
```

Every local account that can read `station.toml` (on Windows: every member
of Users) signs in as that account, so `station init` creates it as an
operator: it runs the plant but cannot administer the server. To engineer
the station, sign out and sign in as `admin` (`station init` saves its
generated password in `initial-admin-password` in the station folder,
readable by administrators only, and prints where; the Windows
installer's last page and the web sign-in page on the same computer say so
too, until it is replaced), or give `station`
another role under Users; `station init` keeps the role it finds.

- **At launch**, without `--sign-in` or `--stress…`, a `station.toml` in the
  station directory puts the console in local station mode. Instead of the
  sign-in card it shows "Connecting to this station…", asks
  `GET /api/v1/health` (again after 1 s, 2 s, 4 s, then every 5 s while the
  server does not answer), then signs in with the station's account through
  the normal sign-in. While the server is unreachable the screen says why,
  shows the station directory and offers Retry (and "Sign in to another
  server"). A session the server later ends is signed in again, once, by
  itself. A sign-in the server refuses (wrong password, locked or disabled
  account) is not tried again by itself, as each refusal counts towards
  locking the account (10 within 15 minutes): the screen shows the server's
  reason, and Retry reads `station.toml` again and tries once. A locked
  account is tried again by itself once its lock has run out (after 16
  minutes), so an unattended station comes back. Servers that answer a lock
  like a wrong password ("Invalid credentials, or too many attempts") get
  that retry for every such refusal; one attempt per 16 minutes never
  locks. A session that ends right
  after its sign-in (within a minute) is signed in again after the back-off,
  not at once. When the server asks for a new password for `station` (it
  expired under an add-on edition's policy, or an administrator reset it),
  the console signs out and says to run `voltrus station init
  --new-password` as administrator; it never changes the password itself,
  as `station.toml` would keep the old one.
  The station's address and account are not remembered as the last sign-in.
  Each attempt is one line on stderr (`voltrus-native: station: …`, and
  `voltrus-native: station: signed in to <url> as <user>`), for scripts.
- **Sign out** leaves local station mode for the normal sign-in card, which
  then offers **Use this station** to go back.
- **Set up this computer as a station**: with no `station.toml` but the
  server beside the console (`voltrus.exe` in the console's folder on
  Windows, `Contents/MacOS/voltrus` in the macOS app), the sign-in card
  offers to run the server's `station init`, `service install` and
  `service start` (each with `--dir <station directory>`, off the UI thread,
  their errors shown on the card), then enters local station mode. A setup
  that fails keeps its error and the button on the card (run it again; each
  step is idempotent), even when `station init` already wrote
  `station.toml`. On Windows the station needs an administrator
  (`station init` hardens the folder's permissions, `service install`
  registers the service): the installer does it. From a zip, put the
  console and `voltrus.exe` in a folder under Program Files first (the
  service runs as LocalSystem, so `service install` refuses an executable
  a standard user could replace) and run the console as administrator once.
  `station init` also refuses a station folder with anything in it owned by
  another account (`%ProgramData%` lets standard users create folders, so
  one could prepare a config or database there before the install).
- **A station that does not answer** with the server beside the console is
  asked about its service (`voltrus service status --dir <station
  directory>`, off the UI thread). Not installed (a setup that stopped
  after `station init`): the station screen offers **Finish setting up this
  station** (`service install`, `service start`). Stopped: **Start the
  station server** (`service start`). Starting (the computer has just
  started): the screen says so and the console connects by itself; after five
  minutes it counts as not answering. Running: it keeps asking. Errors show
  with the command's output.

## Studio

The console is also the engineering workstation (design note:
[`docs/studio.md`](../docs/studio.md)). The sign-in screen's **Studio** card
starts a **New project…** (a folder picked in the save panel gets a
`project.yaml` and a `.gitignore` with `.voltrus/`) or opens one (**Open
project…**, the recent ones, or `--project <folder>`, which starts a project
in a folder without `project.yaml`).

- **The project's runtime** is the bundled server run as a child of the
  console while the project is open: `voltrus station init --dir
  <folder>/.voltrus --engineering` (the runtime's `station` account is an
  admin of that runtime; on Windows the folder keeps the engineer's own
  permissions), then `voltrus service run --dir <folder>/.voltrus` on a free
  loopback port from 3100 up. The console signs in to it through local
  station mode. Nothing is installed and no service is registered. Closing
  the project or quitting saves the files and stops the runtime; a runtime
  left behind by a console that was killed is stopped when the project opens
  again (`.voltrus/runtime.pid`). From a build, set `VOLTRUS_STUDIO_SERVER`
  to a `voltrus` binary.
- **The files are the source of truth** (`voltrus-project/1`, one entity per
  file). When they changed since the runtime last loaded or wrote them (a
  `git pull`, an editor), opening loads them with `--mode replace`, after
  exporting what the runtime held to `.voltrus/backups/<time>.yaml`.
  **Save to files** (⌥⌘S, the palette) runs `voltrus project export
  <folder>`; a save without edits leaves every file alone, the manifest's
  time stamp included. **Reload from files** restarts the runtime.
- **Simulate devices** restarts the runtime with `simulate_devices: true` in
  `.voltrus/config.yaml`: every Modbus device without a simulation of its own
  is fed by the poller's simulator, one waveform per register across its
  tag's range (coils toggle), so alarms, trends and screens can be tested
  with no plant. It is never written to the project.
- **Deploy to a server** on the Project page: the server's address and an
  admin's username and password (not stored), merge or replace, screens as
  drafts or published. **Review changes** exports the runtime's project and
  posts it to the server's `POST /api/v1/project/import?dry_run=true`; the
  plan (creates, updates with the fields that differ, deletes, warnings) is
  listed by section. **Apply** downloads the server's current project into
  `.voltrus/deploys/<host>/<time>.yaml`, then imports the same document. An
  invalid project is refused with its errors.
- **Inspections** on the Project page: `voltrus project inspect` on the files,
  the playbook (`playbook/alarm-philosophy.yaml`, `tag-naming.yaml`; a new
  project starts with commented starters) and the runtime's facts, on open,
  after every save and with **Inspect**. Each finding shows its severity, rule
  and place; **Fix** imports the fixed entity into the runtime (merge) and
  saves the files; **Suppress…** asks for the reason and keeps it in
  `playbook/inspections.yaml`. Rules: [studio.md](../docs/studio.md#inspections-the-playbooks-enforced).
  Findings from the naming rule offer the **rename wizard** (the runtime's
  copilot proposes names to `playbook/tag-naming.yaml`, reviewed, then
  applied).
- **Operator action**: a tag's alarm carries what the operator does
  (`alarm.action` in the project, `alarm_action` in source_config); the tag
  form edits it and the alarm sheet shows it first.
- **Pro** (Voltrus Connect, Tools Pro / Team): *Sign in to Voltrus Connect*
  on the Project page (the browser signs in, `voltrus-voltrus-scada://connect`
  comes back to the app: macOS through the bundle's Info.plist; Linux and
  Windows start `voltrus-native <url>`, which hands it to the waiting console
  over loopback (a one-time key in `connect.callback`, private to the
  account). The scheme is registered by `native/packaging/linux/id.voltrus.scada.desktop`
  and the Windows installer, and for a plain binary at sign-in (a desktop
  entry and `xdg-mime` on Linux, `HKCU\Software\Classes` on Windows),
  then *Suggest a fix (AI)* on findings and the **Alarm report** (alarms per
  hour, the top 10 bad actors).
- **From manuals** (Spec → SCADA; also **New project from manuals…** on the
  Studio card): a power meter's manual (uploaded to the Voltrus knowledge
  library, up to 24 MB, or picked from it) and the needs form (meters, values,
  alarms, trends) become a project from the knowledge service
  (`POST /api/connect/ai/kb/scada/generate`), reviewed with the manual page,
  quote and confidence of every register, editable as YAML, then the
  project runtime's dry run and the import (merge, then *Save to files*;
  `generation.json` kept in `ai/`). Voltrus AI Plus, or the account's free AI
  imports; locked otherwise, with what unlocks it
  ([studio.md](../docs/studio.md#spec--scada)). `VOLTRUS_STUDIO_MANUALS_FIXTURE`
  names a recorded generate answer to show as the review (screenshots).
- **Help**: the Help menu and the palette open https://forum.voltrus.id.
- **Pro**, shown locked until the Tools Pro / Team entitlement is checked in
  Studio: deploy history and one-click rollback, AI (tags from a datasheet,
  screens from a P&ID, alarm rationalisation), Connect sync and team review,
  advanced simulation.

The `Studio end to end` step of the macOS workflow runs
`native/tests/studio_live.rs` against the release server: a hand-written
project opened with simulation, values crossing an alarm limit, saved
canonically (twice, the second a no-op), deployed to a second runtime with a
dry-run plan, applied after a snapshot, and planned again with no changes;
and a project generated from a manual (the recorded PM3200 answer in
`native/tests/fixtures/manuals/`) through a new project's dry run and import.

```bash
VOLTRUS_STUDIO_SERVER=$PWD/target/release/voltrus \
  cargo test -p voltrus-scada-native --test studio_live -- --nocapture
```

## Windows

```powershell
cargo build --release -p voltrus-scada-native -p voltrus
.\target\release\voltrus-native.exe
```

Builds with the MSVC toolchain (`x86_64-pc-windows-msvc`) and links the C
runtime statically (`.cargo/config.toml`), because a clean Windows has no
`VCRUNTIME140.dll`. A `RUSTFLAGS` environment variable replaces that setting;
the installer script (which needs Python 3) refuses binaries built without it. CI builds,
lints and tests it on `windows-2025` and runs `native/scripts/smoke-windows.ps1`.
A release build is a windowed program (no console window opens beside it);
run it with redirected output (`Start-Process -RedirectStandardError …`) to
read what it prints. The window has no system title bar (as on macOS, the
navbar is the title bar row), so the console draws its own minimize,
maximize/restore and close at the navbar's right end, and on the sign-in
and station screens; the navbar's empty middle moves the window, a
double-click maximizes it, and Windows' snap layouts appear over maximize.
Keys read Ctrl where macOS has ⌘.

macOS only: the system notification for critical alarms, trackpad pinch on
mimic screens (Ctrl-scroll and Ctrl+/Ctrl− zoom everywhere), the display's
refresh rate in the HUD and the stress report, and the app menu bar (every
command is in the palette and on its keys).

## Packages

- **Windows installer** (`native/packaging/windows/voltrus-scada.iss`, Inno
  Setup 6.3 or later, built by `native/scripts/installer-windows.ps1` from
  release binaries): installs the console and the server to
  `Program Files\Voltrus SCADA`, then runs `voltrus station init`,
  `voltrus service install` and `voltrus service start` (each with
  `--dir "%ProgramData%\Voltrus SCADA"`, output in its `logs\setup.log`), so
  the server runs as the `VoltrusSCADA` service on 127.0.0.1 and the console
  signs in to it by itself. `station init` leaves the station folder to
  SYSTEM and Administrators; Users may read `station.toml`. Uninstalling stops and
  removes the service and keeps the plant data unless asked (`/REMOVEDATA`
  when silent). The installer is not code-signed (the project has no
  signing certificate), so Windows SmartScreen warns before it runs: choose
  **More info**, then **Run anyway**. The console's
  icon and version resource come from `native/build.rs`
  (`native/packaging/windows/voltrus.ico`, made from `AppIcon.svg` by
  `swift native/scripts/windows-icon.swift`).
- **macOS app bundle** (`native/scripts/bundle-macos.sh`): ad-hoc signed
  by default; with `SIGN_IDENTITY` (and `NOTARIZE=1`) signed with a Developer
  ID and notarised, as the release workflow does;
  with `SERVER=target/release/voltrus` it carries the server as
  `Contents/MacOS/voltrus`, which the console can set up as a local station.

- **Mac App Store package** (`native/scripts/build-mas.sh`): the same bundle signed
  for the App Sandbox (`packaging/entitlements.mas*.plist`), the server inheriting
  the console's access. `sandbox` makes an ad hoc copy to try on this Mac,
  `package` the signed `.pkg`. The binaries are the direct download's:
  `src/sandbox.rs` asks at run time, keeps a bookmark per recent project folder,
  and hides the local station setup and what Voltrus Connect sells.

## Layout

```
native/src/
  lib.rs            api, runtime, ws_types, stress, perf, tag_api, zone and station (no UI; used by the tests)
  station.rs        the local station: its directory, station.toml, the bundled server and
                    its setup commands, the retry back-off
  studio.rs         Studio's project folder, its runtime (prepare, start, stop), saving to
                    the files, deploy snapshots
  api/studio.rs     the project export and the import plan of a deploy target
  kb.rs             Spec → SCADA: the knowledge service client (libraries, uploads,
                    generate), the needs form's checks, the review model, AI access
  zone.rs           the operator's time zone: the offset at each instant, wall times read
                    with the zone's rules, the system zone re-read when it changes
  tag_api.rs        tag writes and policies, tag tree, naming convention, annotations,
                    the detail chart's history query, CSV
  api.rs            REST client: login and logout cookies, generic JSON helpers,
                    data sources, alarms, history, password change
  api/ops.rs        commands, shift handover, audit log and data export: mirrors,
                    paths, text downloads
  api/admin.rs      users, RBAC roles, API keys and notification rules: mirrors,
                    request bodies checked as the server checks them
  ws_types.rs       MessagePack WebSocket messages (mirror of the server's)
  runtime.rs        the network actor: Command in, Event out, generic calls
  stress.rs         the deterministic synthetic plant
  perf.rs           frame statistics and the stress report
  screens.rs        screens, card layouts and the card grid's rules (compaction,
                    drag, resize, auto-arrange; shared with the mimic viewer)
  main.rs           command line, window, theme, menus
  console/
    mod.rs          the Console model: phases, navigation, overlays, stress run
    alarms.rs       alarm filters, sort, search, summary counts, shelve durations
    audio.rs        the alarm annunciator: synthesized tones, mute per user
    pages.rs        the page registry
    keys.rs         actions, key bindings, menus, the command table
    nav.rs          keyboard lists
    overlay.rs      the overlay slot and the palette's search
    anim.rs, meter.rs  animation helpers, the frame meter
    store.rs        tags, values, statuses and history; update rate
    screens.rs      the session's screens: list, active screen, tags, layouts
    config.rs       remembered address and username
    station.rs      local station mode: health checks, automatic sign-in, setup
    studio.rs       Studio: open, close, save, reload, simulate (views/studio.rs: the
                    sign-in screen's Studio card and the Project page)
                    views/manuals.rs: the From manuals page (Spec → SCADA)
    text_area.rs    the multi-line text field (handover notes)
    views/          one cached view per window part, one module per page
    shell.rs        settings, notifications, edition, kiosk lock (state and server calls)
    shortcuts.rs    server-kept shortcuts as live key bindings
    prefs.rs        workstation preferences (themes per brightness, kiosk, …)
native/scripts/     CI: the solar-farm plant, app bundle, Windows installer and its
                    station check, screenshots
native/packaging/   Info.plist, icons, licence notices, the Windows installer script
```

## Tests

```bash
cargo test -p voltrus-scada-native     # unit tests and wire round trips

# End to end against a running server:
VOLTRUS_E2E_URL=http://localhost:3000 \
VOLTRUS_E2E_USERNAME=admin \
VOLTRUS_E2E_PASSWORD=... \
cargo test -p voltrus-scada-native --test e2e_live -- --nocapture --test-threads=1
```

Set `VOLTRUS_E2E_EXPECT_UPDATES=1` to fail when no live values arrive. Run
the end-to-end tests one at a time: they share the server and its admin
account, and the first changes the admin password and back. The Tags
test moves a tag in the tree and back, saves the naming convention it
found, sets a write policy and writes through the command queue (refused
without the reason, then accepted), adds and deletes a note, and reads a
custom span of full-detail, averaged history.

The `Native console` workflow (`.github/workflows/native.yml`) runs on macOS:
formatting, clippy, the tests, then a release build of the console, the
server and the Modbus simulator. `native/scripts/ci-server.sh` starts the
solar-farm scenario, resets the admin password with
`voltrus --reset-admin-password`, replaces it through the API, and sets
plant-like alarm limits. The end-to-end test runs against that server
(signing in, tags, history, live values, acknowledging an open alarm, the
alarm summary, history and analytics, shelving an alarm with a reason and
finding it on the shelf, in its journal and in the audit trail, unshelving
it, and changing the admin password and back), and
`native/scripts/screenshots-macos.sh` captures the signed-in console:
`overview`, `tags` (with a tag's detail open), `alarms`, `trends` (5 min) and
`overview-light`, the Alarms page's views and dialogs (`alarms-history`,
`-analytics`, `-audit`, `-detail`, `-shelve`, `-confirm`, `alarms-light`),
the operations pages (`ops-commands`, `ops-shift`, `ops-shift-new`,
`ops-audit`, `ops-audit-light`, `ops-export`), plus the `sign-in` screen.
The end-to-end test also writes a scheduled command and cancels it, writes
a handover entry and reads it back by date and shift, pages, filters, sorts
and exports the audit log, and saves a telemetry export. The screenshots, a zipped,
ad-hoc signed `Voltrus SCADA.app`, and the demo plant
(`voltrus-demo-plant.tar.gz`: the server, the Modbus simulator,
`ci-server.sh` and the scenario) are the workflow's artifacts. Tagged
releases attach their own build of the app, signed with the Developer ID
certificate and notarised (release.yml).

To run the demo plant on a Mac (Apple silicon; `curl`, `jq` and `openssl`
ship with macOS 15):

```bash
gh run download <run id> -n voltrus-native-demo-plant-macos-arm64 -D plant
cd plant && tar -xzf voltrus-demo-plant.tar.gz
VOLTRUS_PLANT_PASSWORD=demo-plant-1 native/scripts/ci-server.sh work
```

It serves `http://127.0.0.1:3000` (Modbus simulators on 5020 and 5021) and
leaves everything running. Sign in to the console as `admin` with
`VOLTRUS_PLANT_PASSWORD` (at least 8 characters; when unset the script picks
a random one and prints it). Stop it with `kill $(cat work/*.pid)`.

Manual WebSocket debugging:

```bash
cargo run -p voltrus-scada-native --example ws_probe -- http://localhost:3000 admin <password>
```

## Server behaviour to know

- The alarm-flood banner counts the alarms raised in the last 5 minutes from
  the alarm list (`triggered_at`), in the web client and in the console
  alike. The analytics' `trigger_count` is a 24-hour figure per source and
  is not a 5-minute count.
- The login token comes only in the `Set-Cookie` header. It is base64url
  without padding, so the value needs no decoding and the WebSocket `Auth`
  message accepts it as is. The console still percent-decodes it
  (`api.rs:percent_decode`) so it also works against a server from before
  that change, which encoded the padding as `%3D`.
- Writes address the data source's numeric id. The server answers every
  write on the connection that sent it: `acked` or `failed` for a write it
  tried (the cache takes the value only on `acked`), `rejected` with the
  reason for a refusal (not the admin role, a non-numeric id, an unknown or
  non-writable tag). The console still reports no answer after 10 seconds,
  for an answer lost with the connection, and corrects that if it comes
  later.
- The server's `active` alarm list holds unacknowledged alarms only
  (`acknowledged` also holds acknowledged ones that have since resolved), so
  the console also fetches the acknowledged and shelved lists and drops
  resolved ones. Raising an alarm, acknowledging, shelving, unshelving and
  resolving are all pushed over the WebSocket (`Alarm`, `AlarmUpdate`); the
  console fetches the lists again on each, and every 10 seconds in case a
  message was lost with the connection.
- The alarm summary counts waiting alarms by priority, case-insensitively:
  `critical`; `high`, `major`, `warning` and `medium` as warning; any other
  as info, like the console's local count for other roles. Acknowledging takes
  no comment (`POST /alarms/{id}/acknowledge` has no body); a shelve's reason
  is kept on the alarm and in the audit trail. Alarm sound needs an audio
  output device; without one the speaker's tooltip says why.
- Tag keys are register names, so two devices may share one (solar-farm has
  `frequency` twice). `GET /history` answers keyed by key unless asked
  `keyed_by=id`; the console always asks for the id form, so each tag gets its
  own history. The WebSocket still names tags by key (the console tells them
  apart by their order, see `console/store.rs`).
- `POST` and `PUT /api/v1/data-sources` store a `source_config` string
  as-is and an object as its JSON text (the console sends an object, the web
  client a string). `POST` ignores the alarm delays, which follow in a
  `PUT`.
- `PUT /api/v1/shortcuts` replaces the user's whole map; a `null` or empty
  shortcut stores no entry (the cleared tag leaves `GET /shortcuts`), so the
  console still sends the full map without the cleared entry. The default
  "permissive" name rule refuses parentheses, so a duplicate is named
  `<name> copy` (the web names its duplicates the same way).
- `settings/ui-theme` accepts only `light`, `dark` or `system`, so the
  bundled theme chosen for each brightness is kept on the workstation.
- `PUT /nav-shortcuts` replaces the user's whole map too, and
  `GET /nav-shortcuts` answers the defaults merged with the user's choices;
  a `null` or empty entry there is kept as "none" (the target leaves the
  answer instead of falling back to its default). The editor sends every
  entry each time, as the web client does.
- Single sign-on providers (`auth/providers`, from an add-on edition)
  finish in a browser; there is no loopback redirect or device code that
  would hand the session to a desktop client.
- `GET /api/v1/data-sources/{id}/write-policy` reads a tag's write policy
  (the same fields `PATCH` takes). The write dialog and the policy editor
  read it each time they open, so the console checks limits and the reason
  against what the server has, not only against a policy it saved itself.
  When the read fails the editor says so and saving sends only what changed
  (the choices made and the limits typed), leaving the rest as stored.
- `GET /api/v1/history` takes a `sensor` filter (a tag key or a
  comma-separated list; `device` too), and the detail chart asks only for
  the open tag and its overlays. `agg=avg` and `agg=minmax` bucket the
  series for Modbus tags as for the others, on multiples of the bucket
  length; `agg=minmax` adds `min` and `max` arrays next to `values`, which
  the web client draws as a band and the console, drawing the mean line
  only, ignores.
- A REST write records a command for the device (`pending`); the command
  queue sends it. The command carries the device's id as `device_ref`
  (a Modbus device's text id, also when the device exists only in the
  configuration file) next to the numeric `device_id`, which is 0 for a
  Modbus device; the console shows `device_ref`.
- Shift handover routes (all operator-only) list entries with the author's
  user id and `author_username` (`null` when the account is gone; the console
  then shows `#id`). The automatic report places
  the shift in progress on the server's UTC clock (a night shift belongs to
  the date it started on, so between midnight and 06:00 UTC it is
  yesterday's) and sends its window as `period_start`/`period_end`
  (Unix seconds); the console shows that window and the alarms raised in it.
- The audit log's `created_at`, `from` and `to` are Unix seconds (the web
  client sends and reads seconds too). An unknown command
  answers 404 "Command not found"; cancelling a command already
  sent answers 400.
- Engineering routes: a config snapshot covers devices, tags, flows,
  screens and recipes (not alarms, which a rollback leaves alone) and can be
  deleted; the MQTT broker's configuration is cleared with
  `DELETE /mqtt-broker/config` (400 while the broker runs; the console has no
  button for it yet), and a message published through
  `POST /mqtt-broker/publish` shows in the broker's message log like any
  other. The broker's status reports `auth_enabled` from the mode alone, so
  a form that turned authentication on before any user exists reads back
  as on. Flows store no wires or positions (process steps run in
  stored order, then the outputs), so the editor's wires reorder steps and
  positions last while it is open; `start`/`stop` store `enabled` as well
  as changing the running engine (an unknown flow id answers 404). Saving a
  script with new source re-checks it and clears an old `syntax_error` once
  it parses. CSV/Excel imports write readings only and take no `replace`
  mode (400; the web wizard no longer offers it): to replace readings,
  `DELETE /api/v1/telemetry?device_id=&metric=&from=&to=` (admin; Unix
  seconds; `metric` optional) removes the range first, which the console
  does not call yet. The Node-RED import only converts and
  reports.
- Users, roles and API keys are admin-only routes. A user's role is one of
  `admin`, `demo`, `operator`, `viewer` or `user`; only admin and demo pass
  the operator routes. The server reads the role from the user's row on
  every request, so a role change applies at once and a deleted user is
  signed out; a role or password change or a deletion also revokes the
  user's refresh tokens. `PUT /users/{id}` with `disabled: true` disables an
  account: its sessions end at once, its refresh tokens are revoked and
  refresh refuses a disabled account even with a token that was not,
  login answers 403 "Account disabled"
  (after a correct password), and `disabled: false` re-enables it; the
  `GET /users` rows carry `disabled`. Deleting a user also deletes their
  notifications and keeps the annotations and shift handovers they wrote under
  a hidden `[deleted user]` account. The server refuses demoting, disabling
  or deleting the last enabled admin, and disabling yourself, with 400
  (the console's own checks say the same earlier).
- RBAC roles (`/api/v1/roles`) store a JSON list of permissions, refused
  unless every one is in `models::ALL_PERMISSIONS` (the web's role editor
  lists the same 24 names). By design a custom role is an assignable
  catalogue entry: nothing checks its permissions, and what a user may reach
  is set by the built-in `role` on the user (see above). `PUT
  /users/{id}/role` assigns one and `GET /users/{id}/role` reads it back as
  `{user_id, role_id, role}` (`null` when none is assigned).
- API keys expire in Unix seconds (the web client sends seconds too) and are shown once; the list keeps only
  the first eight characters. Their stored `permissions` text is by design not
  checked (the create response says so): the key `role` alone decides, `api`
  keys read, `integration` keys also pass operator routes.
- `POST /notifications/test` answers 200 with a per-target status (sent or
  the error) for webhooks, email, Telegram and WhatsApp; email needs SMTP configured (else
  400 "SMTP is not configured"), push is not testable. `POST` and
  `PUT /notifications/settings` run the same checks (target list, email and
  URL shapes, Telegram and WhatsApp config) and answer 400 with the reason; a `PUT`
  that changes the channel or the config checks the result against the
  stored values. The console's own checks (`check_targets`) say the same
  earlier.
