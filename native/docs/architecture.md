# Native console architecture

How the GPUI console (`native/`) is put together, and how to add a page, a
REST call, a key binding, an overlay or an animation. Later parity slices
follow these recipes; keep them true when you change the shell.

## The pieces

| Piece | Where | What it does |
|---|---|---|
| REST client | `src/api.rs` | `VoltrusApi`: sign-in cookies, typed mirrors of server rows, and three generic helpers: `get_json`, `send_json`, `send_empty`. |
| Runtime | `src/runtime.rs` | One actor on its own tokio thread: the session, the WebSocket, renewals, every REST call. The UI sends `Command`s, hears `Event`s. Answers from an ended session are dropped by session id. |
| Stress feed | `src/stress.rs` | A deterministic synthetic plant, fed through the runtime's event channel like the real stream. |
| Frame statistics | `src/perf.rs` | Percentiles, drop counting, the stress report. |
| Model | `src/console/mod.rs` | One entity, `Console`: session state, the store, pages, overlay slot, HUD, stress run. |
| Store | `src/console/store.rs` | Tags by data source id; WebSocket updates by key (shared keys routed by list order). |
| Page registry | `src/console/pages.rs` | Every page in one table, `PAGES`. |
| Commands and keys | `src/console/keys.rs` | Every command in one table, `COMMANDS`; key bindings, the View menu, the palette and the help overlay come from it. |
| Keyboard lists | `src/console/nav.rs`, `views::keyboard_list` | A focusable list with a cursor row. |
| Overlay slot | `src/console/overlay.rs`, `views/overlays.rs` | One modal, sheet or popover at a time, with a focus trap. |
| Animation | `src/console/anim.rs` | Easing, progress, `request_frame`. |
| Frame meter | `src/console/meter.rs` | Feeds the HUD (⇧⌘P), the Performance page and the stress report. |
| Views | `src/console/views/` | Functions over `&mut Console`, each part drawn by its own cached view. |
| Screens | `src/screens.rs`, `src/console/screens.rs` | The server's screens and card layouts, and the card grid's rules (compaction, drag, resize, auto-arrange) as pure functions; the session's screens (`Screens`: list, active screen, tags, layouts) that the card dashboard and the mimic viewer share. |
| Mimic | `src/mimic.rs`, `src/console/views/mimic/` | The HMI mimic's model (the server's SCADA rows, the editable `Layout`, the symbol library's geometry, live states, connection routes, the faceplate's command rules, the camera) as pure functions; the page that draws it on a canvas. |
| Local station | `src/station.rs`, `src/console/station.rs`, `views/station.rs` | The station directory, `station.toml` and the bundled server's setup commands as pure functions; local station mode (health checks through `Command::Public`, sign-in with the station's account, retries with back-off) and its screen. |
| Window controls | `views/window_controls.rs` | Minimize, maximize and close, and the drag area, where the system draws no title bar (Windows, Linux). |

## Rules

1. **No frame when nothing moves.** A view calls
   `anim::request_frame(window, &console.meter)` only while something it
   draws is animating (a flash, a tween, a live trend). Nothing loops on
   timers to redraw; the one-second ticker is the only periodic redraw
   (ages, rates). An idle console draws nothing between data batches.
2. **Cached views.** The navbar, the page, the status bar, the toasts, the
   overlay and the HUD are each a `CachedView` drawn with `AnyView::cached`.
   A view that asks for a frame redraws itself and its ancestors (the thin
   root); its siblings replay their last frame. Draw new window parts the
   same way; never put an animation in the root.
3. **Pages stay alive.** A page's view is made on first show and kept; its
   state (cursor, scroll, filters, its `Console::state::<S>()`) survives a
   switch, and switching does not refetch. Fetch in `on_show` only when the
   data is not there yet.
4. **Tokens only.** Colours from `vt_ui::theme::theme(cx)`, sizes from the
   metrics constants (`SPACE_*`, `FONT_*`, `RADIUS_*`, `CONTROL_*`), values
   in `MONO`. No hex colours or magic pixel sizes beyond layout widths.
5. **Lists leave room for the toasts**: `.pb(LIST_TAIL)` on every scrolling
   list, so its last rows scroll clear of the bottom-right toast stack.
6. **Roles**: gate on `console.is_operator()` (admin, demo, integration:
   the server's `demo_protected` routes) or `console.is_admin()`; never a
   list of role names.
7. **No REST from render.** A render function never sends a call or a
   command: every page is drawn hidden after sign-in (the warm-up), so a
   call there runs for pages nobody opened, and a failed one loops. Fetch
   in `on_show`, on a selection, or from a reply.
8. **Page state ends with the session.** On sign-out, on a failed link
   and before a later sign-in, the console drops every `Console::state`
   entry but the operator's own (`kept_across_sessions` in
   `console/mod.rs`: the shell, the polls, the annunciator), so a request
   the old session never answered cannot leave a page busy and nothing
   reaches the next user. Keep session data in page state; keep a new
   UI-only state in that list. Async work that outlives a frame (a save
   panel) compares `console.session_epoch()` before acting.
9. **Enter belongs to what has focus.** A dialog confirms on Enter only
   when its own focus handle is focused (`focus.is_focused(window)`), and a
   list activates a row only when the list has focus, so Enter on a focused
   Cancel, Keep or row button does only what that button does.
10. **Answers name their target.** A call whose answer belongs to one tag,
    form or page of results carries it: `CallKey::new("tags.notes").with(seq)`,
    and the reply is dropped unless its `arg` is the current one. Every
    call key's scope must be a page (or `data.<section>`) with an
    `on_reply`, or `shell`; a unit test checks it.
11. **URLs from the server are checked by origin.** Parse them
    (`reqwest::Url`) and compare scheme, host and port with the session's
    base before sending the session cookie (`screens::is_own`); never a
    string prefix. Follow no redirects with the cookie.

## Add a page

1. Add a variant to `pages::Page`.
2. Write `views/<page>.rs` with
   `pub fn render(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) -> AnyElement`
   (and optionally `on_show`, `on_reply`, `search`, `side_panel`). Declare
   it `pub(crate) mod <page>;` in `views/mod.rs`.
3. Add one row to `pages::PAGES`:

   ```rust
   PageSpec {
       page: Page::Commands,
       id: "commands",            // --page commands; CallKey scope
       title: "Commands",
       icon: Icon::Send,
       digit: Some(5),            // ⌘5; each digit once, or None
       role: Role::Any,           // or Operator / Admin
       placement: Placement::More, // or Tab
       render: views::commands::render,
       badge: None,               // Some(fn(&Console) -> usize)
       on_show: Some(views::commands::on_show),
       on_reply: Some(views::commands::on_reply),
       search: None,              // Some(fn(&Console) -> Option<Entity<TextInput>>), focused by `/`
       side_panel: no_panel,      // width the toasts keep clear of
   }
   ```

That is all: the navbar tab or More item, the ⌘ digit, the View menu, the
palette's "Go to …", the help overlay, `--page` and role gating follow from
the row. Keep page state in your module: `#[derive(Default)] struct
State { … }` and `console.state::<State>()`.
A hook that only reads the console (`search`) reaches that state with
`console.state_ref::<State>()`.

## Add a REST call

1. In `api.rs`, mirror the answer (`#[derive(Deserialize)]`, `#[serde(default)]`
   where the server may omit fields).
2. From the page, send it with a key scoped by the page id:

   ```rust
   console.call(
       CallKey::new("commands.list").with(page_number),
       Call::get::<Vec<api::Command>>(format!("/api/v1/commands?limit=20&offset={offset}")),
   );
   // POST with a body:  Call::send::<IgnoredAny>(Method::POST, path, serde_json::json!({...}))
   // POST, no body:     Call::send_empty::<IgnoredAny>(Method::POST, path)
   // anything else:     Call::new(|api| async move { api.get_json::<T>(path).await })
   ```

3. Handle the answer in the page's `on_reply`:

   ```rust
   pub fn on_reply(console: &mut Console, key: CallKey, reply: Reply, cx: &mut Context<Console>) {
       match key.name {
           "commands.list" => match reply.take::<Vec<api::Command>>() {
               Ok(list) => console.state::<State>().list = list,
               Err(error) => console.show_toast(format!("Commands: {error}"), true, cx),
           },
           _ => {}
       }
       cx.notify();
   }
   ```

The runtime decodes off the UI thread and drops answers for an ended
session. A failure for a key whose page has no `on_reply` becomes a toast.
After a mutation that changes alarms, also send `Command::RefreshAlarms`.
Add an e2e step in `tests/e2e_live.rs` for every new path.

## Add a key binding or command

Add a row to `keys::COMMANDS`:

```rust
command!("Cancel the command", Alarms, X, ["secondary-shift-x"], CONSOLE, CancelCommand, true),
//        label                 group   icon  keys                context  action        in palette
```

declare the action in the `actions!` list, and handle it on the root in
`views/mod.rs` (`.on_action(cx.listener(|console, _: &CancelCommand, window, cx| …))`).
The binding, the help overlay line and the palette entry follow. Contexts:
`CONSOLE` (anywhere), `NOT_TYPING` (not in a text field), `LIST` (a keyboard
list has focus), `MENU` (a popup list, e.g. the palette). `secondary` is ⌘
on macOS and Ctrl elsewhere. Unit tests check every row binds and no two
rows share keys in a context.

## Make a list keyboard-driven

```rust
let list = keyboard_list(
    ListKeys { id: LIST, on_move: None, on_activate: open_row },
    rows.len(),
    rows_on_screen(window, ROW_HEIGHT),
    console,
    cx,
);
let nav = console.list(LIST, cx);
let (cursor, focused, scroll) = (nav.cursor, nav.focus.is_focused(window), nav.scroll.clone());
// rows: .relative() and .when(focused && cursor == Some(row), |row| row.child(focus_ring(&theme)))
// uniform_list(...).track_scroll(scroll).pb(LIST_TAIL)
list.flex_1().min_h_0().child(the_list)
```

j/k and ↑/↓ move, PgUp/PgDn a screenful, Home/End to the ends, Enter calls
`on_activate(.., toggle = false)`, Space `toggle = true`. Focus the list in
the page's `on_show` with `console.focus_list(LIST, window, cx)`.

## Open an overlay

```rust
let overlay = Overlay::modal("shelve", px(420.0), views::alarms::shelve_dialog, cx);
// or Overlay::sheet(id, width, render, cx),
//    Overlay::popover(id, width, button_anchor, Align::Left /* or Right */, render, cx)
console.open_overlay(overlay, window, cx);
```

The render function draws the content only; the frame (backdrop, card,
focus trap, click-outside-closes) is the shell's. Tab cycles inside the
overlay, Esc closes it (a text field's Esc closes it too if you subscribe to
`InputEvent::Cancelled`), and focus returns where it was. Keep the dialog's
state in your page's state; close with `console.close_overlay(window, cx)`.

Every overlay fits the window (`overlay::place`, unit tested): its width
and height are capped to the window less `overlay::MARGIN`, a modal moves
up in a short window, and a popover opens below its button (an
`overlay::Anchor` the button's `canvas` sets as it is drawn, read again on
every draw so the popover follows it), lined up with the button's `align`
edge, flipped to its other edge or shifted when that would cross the
window's edge. The card is opaque (`theme.elevated`, a border and a
shadow) and scrolls what cannot shrink. A menu or list overlay shrinks
instead, so its header and footer stay: give its root `.min_h_0()` and
its header and footer `.flex_none()`, let the rows' container take
`.min_h_0()` and scroll, and make each row `.flex_none()` (rows shrink
otherwise). A `uniform_list` keeps its `h` as the most it takes and gets a
`min_h` of one row; plain rows scroll in a container that tracks the
list's `ListNav::rows` handle, whose children are the rows, so the
keyboard's row stays in view (`ListNav::step`/`select` reveal it). See the
More menu (`views::overlays::more`) and the navbar menu
(`views::navbar::menu`). Anything floating outside the slot (the HUD) is
opaque too and capped to the window.

## The navbar fits every width

`console::navfit` (no GPUI, unit tested) picks what the navbar shows from
the window's width and its labels' widths as the text system measures them
(`views::navbar::measure`, remembered per text): full labels, then
icon-only tabs (tooltips name them), then no wordmark or user name (the
avatar's tooltip names the user), then a search button for the Search box
(⌘K unchanged), then the secondary controls (notifications, settings,
alarm sound, HUD, appearance) folded into the navbar menu (`ShowNavMenu`;
its button carries the unread count and stands in for the bell as the
notifications popover's anchor), then no host or edition badge. The widths
come from the same constants the navbar draws with, so the avatar and
sign-out keep `navfit::EDGE` from the window's edge at every step; a GPUI
test lays the navbar out at widths from 2400 down to 720 and checks that no
part runs into the next. A new navbar part needs a `navfit::Part`, its
width in `navfit::spans`, and a step that hides it if it is not essential.
The window's minimum is 1024×640; `--window WxH` opens another size
(screenshots; it may be smaller) and `--keys down,down` types keys once
the launch overlay is up.

On Windows and Linux the navbar also leaves `navfit::Parts::right` (the
window controls' width) free at its right end. The controls and the drag
area are drawn by the console's root, not by the cached navbar: GPUI
records a `WindowControlArea` while painting and does not replay it for a
cached view, so the navbar only reports its empty middle's bounds
(`Console::navbar_gap`, from a `canvas` in its spacer) and the root puts
the drag area there each frame. A drag area must never lie under a
clickable element: Windows' hit test takes the first control area under
the pointer, so it would swallow the click. On Windows the areas are the
system's own (`WindowControlArea::{Drag, Min, Max, Close}`: snap layouts,
double-click to maximize); elsewhere click handlers call the window. On
macOS AppKit draws the traffic lights and moves the window, so only the
areas are drawn, for the double click: `Window::titlebar_double_click`
does what System Settings says (`AppleActionOnDoubleClick`: zoom,
minimise or nothing), as Zed does.

## Animate

- One-shot transitions: GPUI's `with_animation` with an id that changes per
  occurrence (see the page entrance in `views::page` and the toasts), and
  `console.meter.borrow_mut().expect_frame(now)` while it runs so the meter
  counts its frames.
- Value-driven motion: compute progress from a timestamp
  (`anim::progress(since, now, anim::FLASH)`), draw with `anim::mix` /
  `anim::lerp`, and call `anim::request_frame` while any is running (the
  Overview tiles).
- Continuous motion: only while visible and live (the Trends chart).

## Measure

⇧⌘P shows the HUD: frames per second, frame interval and build time p50,
p95 and max, drops against the display's refresh (as the display reports
it, a ProMotion panel's 120 Hz, else measured from frame intervals), the
last frame's build time, updates per second, tags and peak memory. The
Performance page charts the last ten seconds. `--stress` feeds 10 000
synthetic tags at 20 000 updates/s through the runtime, switching pages
every 2 s; `--stress-seconds N --stress-report FILE` ends the run, prints
the report and writes it. The report breaks frames down by page (the whole
frame's build time while the page is shown, the page's own render
function, its first frame), names the slowest frames, times each batch of
events applied to the store, and gives the share of frames built within a
60 Hz and a 120 Hz frame. `--stress-profile` is the animation showcase
(tiles flashing in ripples, a trend redrawn every frame). CI runs a 20 s
pass and a 10 s profile (`native/scripts/stress-macos.sh`), prints both
reports in the job log and summary, and checks the budget: under 1% of
vsyncs dropped, at least 97% of back-to-back frames one vsync after the
previous (`frame_pacing`), no frame interval over 50 ms, a page's first
frame within 34 ms of the switch, and in the profile 95% of frames built
within a 120 Hz frame. The frame interval p95 is information only: frames
start when the display link wakes the main thread, and on the CI runner
that wake jitters by a millisecond or two with no cause in the console
(`late_starts` splits late starts into a long previous frame, an event
batch, a pause in the data, and other). The report also splits each frame
into the root's layout, the cached views' render, layout and prepaint
(GPUI does all three for a cached view in its prepaint), paint, and
present (handing the frame to the GPU).

## Keep frames cheap

A page that animates is rebuilt every frame (the Overview while tiles
flash, Trends while live), so its render must not scale with the plant:

- Ask the store, not every tag: `store.count(status)`,
  `store.attention_count()`, `store.attention()` (worst first),
  `store.span_ms(now)` and `store.filter(query)` (cached per query until the
  tag list changes) are kept up to date as updates arrive.
- Virtualise lists with `uniform_list`; the Overview's tile rows off screen
  are drawn as empty rows of their measured height.
- Use `tag.label` / `tag.key_label` (shared strings) rather than cloning
  `info.name` / `info.key` into elements.
- After sign-in every page is drawn once, hidden, one per frame
  (`console/warm.rs`), so a page's first show costs no more than a later
  one; the meter keeps those frames out of its figures and reports them as
  the warm-up.

## Add a Data Manager section

The Data Manager (`views/data_manager/`, `--page data`) is one page with a
sidebar of sections grouped Data, Protocols, Insights and Admin, as the web
client's `DataManager.tsx`, then Engineering (the web's System panel, its
header tools, `/flows` and `/scripts`). A section is one module plus one row:

1. Write `views/data_manager/<section>.rs` with
   `pub fn render(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) -> AnyElement`
   (it draws everything right of the sidebar, its `page_header` included)
   and the optional hooks below. Declare it `pub(crate) mod <section>;` in
   `views/data_manager/mod.rs`.
2. Add one row to `data_manager::SECTIONS`:

   ```rust
   SectionSpec {
       id: "modbus",                  // calls are named data.modbus.<what>
       title: "Modbus",
       icon: Icon::Cable,
       group: SectionGroup::Protocols, // Data, Protocols, Insights, Admin or Engineering
       role: Role::Operator,          // web `admin` items; `strictAdmin` is Role::Admin
       render: modbus::render,
       on_open: Some(modbus::on_open), // shown (page opened, sidebar moved): fetch once
       focus: Some(modbus::focus),     // Enter in the sidebar: focus the section's list
       on_reply: Some(modbus::on_reply),
       search: Some(modbus::search),   // `/`
   }
   ```

That is all: the sidebar lists the row for users whose role allows it, a
group appears once it has a row, and nothing is listed for a section that is
not built. The page itself is open to every role (`Role::Any`), but
`pages::opens` offers it (More menu, palette, `--page`) only to a role that
sees at least one section, so nobody gets an empty page. The page routes the
answer of every `CallKey` named
`data.<id>.<what>` to that section's `on_reply`, so a section sends
`console.call(CallKey::new("data.modbus.list"), Call::get::<…>(…))` and
matches on `key.name` there. Keep the section's state in its module
(`console.state::<State>()`, and `console.state_ref::<State>()` in hooks
that get `&Console`). A section that polls checks
`data_manager::current_id(console)` in its tick, so it fetches only while it
is the one on screen. `--page data --section <id>` opens a section from the
command line (screenshots).

Keys: j/k or ↑↓ in the sidebar switch sections (`on_open` runs), Enter goes
in (`focus` runs), Esc anywhere in the section comes back to the sidebar
(the page handles `Dismiss` around the section; overlays and text fields
take their own Esc first). Commands that act on a section's list get rows in
`keys::COMMANDS` with a key context the section sets around its list (the
Sources table uses `keys::DATA_SOURCES`: N, D, ⌫, ⌥↑ ⌥↓, S) and handle them
on that element; a command that must work from anywhere (New data source in
the palette) is handled on the root.

After a change to data sources, `console.refresh_tags()` fetches the tag
list again (`Command::RefreshTags`, answered by `Event::Tags` as at sign-in),
so every page shows what the server now has. Replies come without a window:
to close a dialog after the server answered, keep the window handle in the
section's state and close it in `cx.defer` (see
`data_manager::source_form::close_later`).

The Insights sections (`oee`, `analytics`, `recipes`) share
`data_manager::insights_kit`: the plant's devices from the tag list
(made again only when the list changes), a row of device chips, a bar and
a figure, and `every_while_shown(console, id, every, tick, cx)`, a timer
that runs while section `id` is on screen (`data_manager::section_shown`)
until `tick` answers false (Recipes follows a load's commands with it).
Their charts are their own canvases with a crosshair under the pointer:
the plot's bounds are kept as it paints, so a pointer maps back to a time
and a bar, as with `tag_chart`.
### A device table (the Protocols sections)

The Protocols sections are data over one module,
`data_manager::device_form`: a protocol is a `static PROTOCOL: Protocol`
(base path, list decoder, write role, `DeviceStatus` key, columns with a
drop order for narrow windows, form `Field`s, an optional `Child` table,
`Tool`s, device-file import) and its module calls
`device_form::section_hooks!()` plus a three-line `on_open` and
`on_reply`. Call names come from `calls!("<id>")`. The pieces:

- `Field`s (`text`, `mono`, `optional`, `int`, `flag`, `choice`, or a
  `Kind`) build the form and its body (`device_form::body`, unit tested);
  a `finish` hook reshapes it (composite choices, fallbacks).
- `ChildApi::Rest` reads `{device}/{segment}` (or a list inside `GET
  {device}`), posts and deletes there; `ChildApi::ModbusRegisters`
  replaces the whole list.
- A `Tool` is a `POST {device}/{segment}` (`ToolKind::Post`), a probe
  (`ToolKind::Probe(&ProbeSpec)`: fields, a request, a decoder into
  `ProbeRow`s, and `on_pick`, usually `pick_devices` or `pick_child`) or a
  dialog of the protocol's own (`ToolKind::Open`). Probes wait up to their
  `timeout` (`VoltrusApi::send_slow`), not the client's 10 s.
- `import: Some(DeviceFileKind)` adds Import… (I) and dropping files on
  the section (`ExternalPaths`), parsed by `voltrus_scada_native::device_file`.
- A route the core router lacks answers 404/405 (`api::protocols::not_routed`):
  set `unrouted` to the reason the section shows instead of the table.
- A section that polls while on screen uses `device_form::poll_section`
  (keyed by section, not page) with `data_manager::section_shown`.

Keys are `keys::DATA_DEVICES` rows (N, A, E, D, ⌫, `.`, I, R, T, S, ⇧S);
one pressed before the list arrived (a launch's `--overlay`) runs on the
first device once it does.
Sections with tabs (System, MQTT, EDR) switch them with keys in their own
context (`[` `]`, or the operations pages' `OpsTabbed` T on System's root)
and handle `Dismiss` inside a tab to step back, calling `cx.propagate()`
when there is nothing to go back to, so Esc then reaches the sidebar.

Canvas editors (Flows › editor): build a scene of only what is in view in
render, draw it with one GPUI `canvas()`, and register pointer listeners in
its paint (a hitbox from prepaint; move/up listeners only while a drag
runs). On pointer work, notify only the page's view. Keep geometry (pan,
zoom about a point, hit tests, Bézier wires) in a GPUI-free model with unit
tests (`flows/model.rs`).
The Admin sections (Users, Roles, Notifications, API keys) share
`data_manager::admin_kit`: `ask` (a confirmation before a destructive call;
the section keeps its target in its state), `search_field`, the table
`header`/`row_frame`/`cell`/`actions`, a dialog's `dialog_header`,
`dialog_body` and `dialog_footer`, and `close_later`/`focus_later` for a
dialog the server's answer ends or changes. Their tables set
`keys::DATA_ADMIN_*` key contexts: `DataAdmin` (⌫) plus the section's own
(`DataUsers` N and P, `DataRoles` N, `DataApiKeys` N, `DataRules` N and T).
A dialog that holds a secret (passwords, a new API key) is dropped from the
section's state as soon as its overlay is no longer open.


## The shell: settings, keymap, notifications, edition

`console/shell.rs` holds what surrounds the pages, in its own state
(`Console::state::<Shell>()`): the user's server preferences, local
preferences (`console/prefs.rs`, `preferences.toml`), the bell's
notifications, the edition and sign-in methods. The console calls its
hooks: `init` (end of `Console::new`), `signed_in`, `signed_out`, `tick`
(the one-second ticker), `alarm_raised`, `on_reply` (every `shell.*`
call key) and `on_public_reply`. Its commands attach to the root with
`shell::actions`; its views are `views::{settings, notifications,
edition}`.

- **Public calls** (no session, e.g. the sign-in card's look at the
  server): `Command::Public { base, key, call }` with
  `VoltrusApi::get_public`, answered by `Event::PublicReply` even while
  signed out.
- **Local station mode** (`console/station.rs`): `Console::station` holds
  the station directory, the bundled server and, while in the mode,
  `Local` (status, back-off, the pending retry `Task`). Its health checks
  are public calls under the `station.` scope, routed in `Console::apply`
  before the shell's; the sign-in itself goes through
  `Console::request_sign_in`, as the card's does. The console calls its
  hooks: `signed_in`, `sign_in_failed` (in the mode a failure never
  reaches the card: an unreachable server is tried again after the
  back-off; a refusal, `Event::SignInFailed { refused }`, waits for Retry,
  as each one counts towards locking the account), `session_ended` (a
  `Link::Failed`) and `leave` (sign-out). `views::station` stands in for
  the sign-in card while `Phase::SignIn` and in the mode. Setup steps
  (`station::Step`, blocking `std::process` runs of the bundled server)
  run on the background executor one after the other (`run_steps`), for
  the card's setup or, when the station does not answer and
  `service status` says it is not installed or stopped, the station
  screen's repair.
- **The keymap is rebuilt, not appended**: `shortcuts::rebind` clears
  GPUI's bindings and binds vt-ui's text field keys, every
  `keys::key_bindings()` row (less Quit and Sign out under the kiosk lock)
  and the user's server shortcuts. A new static binding must therefore
  come from `keys::COMMANDS` or the page registry, never from a separate
  `cx.bind_keys`. After changing `/shortcuts` or `/nav-shortcuts` on the
  server, call `shortcuts::reload(console)`.
- **Kiosk lock**: `Console::kiosk_locked()`, in the console only (the
  sign-in card can always be quit); the root captures `Quit` and `SignOut`
  before their handlers, the menus and keymap drop them, the window refuses
  to close, and a stress test (which replaces the session) neither starts
  nor stops.
- **Server shortcuts** need ⌘, ⌥ or ⇧ (or are a function key): a bare
  Enter, Space or arrow would take the key from lists and dialogs.
- **Themes**: `shell::apply_theme` shows the theme chosen for the wanted
  brightness (server appearance, unless `--appearance` pinned one); never
  call `theme::set_theme` directly for the console's own theme.
- **Launch overlays for screenshots**: `--overlay <ActionName>` runs any
  `COMMANDS` row once signed in.
## Charts that need more than a live trend

`vt_ui::chart::trend_chart` draws live trends ("now" at the right, no
pointer). The Tags detail's chart, `views::tag_chart`, adds what a detail
view needs: a clock time axis on round local times, any `[from, to]` (a
past span too), limit lines, annotation marks, a crosshair, overlays with
their own scale when their size differs, and min/max thinning per pixel
column. It records where it painted its plot (`PlotCell`), so a pointer
position maps back to a time (`tag_chart::time_at`). Reuse it for other
detail charts; it is a candidate to move into vt-ui.

Dialogs with text fields keep their fields in the page's state, made on
first open with `tag_detail::text_field`, and subscribe once with
`tag_detail::on_field` (Enter submits, Esc closes). A reply that ends a
dialog cannot close it (replies have no window): close it when sending, or
show the outcome inside it, as the write dialog shows the command id.
## Poll while a page is on screen

A list the server changes without a WebSocket message (the Commands
page's Active list, every 2 s; the shift report, every 30 s) is fetched
again only while its page is on screen:

```rust
// in on_show
ops_kit::poll_while_shown(console, Page::Commands, Duration::from_secs(2), tick, cx);
```

The loop ends by itself when the page goes off screen, the session ends or
a stress test runs; the next `on_show` starts it again. Polls are keyed by
page and tick, so several Data Manager sections may each poll on the one
page; a section's tick fetches only while
`data_manager::current_id(console)` is its id.
It only fetches; the
answer redraws through `on_reply` like any other. Number each request
(`CallKey::new("commands.active").with(seq)`) and drop answers whose
argument is not the newest, so a slow answer never overwrites a fresh one.

## Page keys

Keys that only make sense on one page bind to a key context its root
carries: the Commands page's root has `key_context("OpsCommands OpsPaged
…")`, and `keys::COMMANDS` binds `x` in `"OpsCommands && !TextInput"`, so
the key works wherever focus is inside the page except in a text field.
Handle the action on the page's root (`.on_action(...)`); handle it on the
window's root (`views/mod.rs`) only when the palette should offer it from
any page.

## Text fields

`vt_ui::text_input::TextInput` is one line. `console::text_area::TextArea`
is the multi-line field (Enter is a new line, ↑/↓ move between lines, ⌘↵
submits); it answers the same `text_input` actions and emits the same
`InputEvent`s, and its key context includes `TextInput`, so `!TextInput`
keys stay off while typing in it. A page reads its own state from
`&Console` hooks (such as `search`) with `console.state_ref::<State>()`.

`views/data_manager/scripts/code_editor.rs` is a code editor built from
`TextArea` (monospace, line numbers, no wrap, indent rules, undo, syntax
colours from a per-line tokenizer, only visible lines shaped). Its key
context is `TextInput CodeEditor`; `shortcuts::rebind` adds
`code_editor::key_bindings()` beside `text_area::key_bindings()`.

## Save a file

`ops_kit::save_download(key, path, suggested_name, format, cancelled, cx)`
asks where to save (GPUI's `prompt_for_new_path`, in Downloads), then
fetches `path` as text off the UI thread (`VoltrusApi::download`) and
answers the page of `key` with an `api::ops::Saved` (file, rows, the
server's total).

## Upload a file

reqwest is built without `multipart`, so `api::eng_imports::multipart`
builds the form body. A section picks a file with `cx.prompt_for_paths` or a
drop (`.on_drop::<ExternalPaths>`, `.drag_over::<ExternalPaths>` for the
highlight), reads local previews with `cx.background_executor().spawn` and
the upload inside the `Call` (see `views/data_manager/imports.rs`). Answers
from a pick or a read compare a token kept in the section's state, so a
sign-out in between drops them.

## Build on the screens

A page that draws a screen (the card dashboard, the mimic viewer) shares
one model, `console::screens::Screens`:

```rust
screens::sync(console);                       // in on_show (select calls it): fetches what is missing, once
let model = console.state_ref::<Screens>();   // list, active, tags, layouts, error, generation
let ids = model.map(|m| m.tag_ids(&console.store, &m.active));
screens::select(console, "plts_1");           // or screens::OVERVIEW ("all")
```

Its calls answer under `dashboard.*` keys, which the dashboard page's
`on_reply` hands to `screens::on_reply` whatever page is on show. Changes
(`create`, `rename`, `delete`, `add_tag`, `remove_tag`, `save_layouts`) are
operator routes: check `screens::rights(console.role(), screen)` first. A
fetch that failed is not asked again until `screens::reload`; a screen
whose layouts did not load has none (`Screens::layout_known` is false) and
must not be edited, or a save would replace its stored layouts.
Grid geometry and layout edits are in `voltrus_scada_native::screens`
(`Grid`, `effective`, `place`, `resize`, `nudge`, `grow`, `neighbor`,
`auto_arrange`), with unit tests beside them.

## The mimic: model, drawing, motion

`voltrus_scada_native::mimic` is the whole HMI model with no UI, tested on
the server's own row shapes and the CI plant's seed:

```rust
let equipment: Items<EquipmentRow> = api.get_json(&equipment_path(screen)).await?;
let connections: Items<ConnectionRow> = api.get_json(&connections_path(screen)).await?;
let layout: Layout = mimic::parse(&equipment.items, &connections.items);
// … edit `layout.widgets` / `layout.connections` (plain structs) …
let (equipment, connections) = mimic::to_rows(&layout);   // the PUT bodies: Items { items }
```

- **Editable as is.** `Layout` holds `Widget`s in stacking order (`kind`,
  bound `tags`, box, `config` as a JSON map) and `Connection`s (`from`,
  `to`, `kind`, `waypoints`). `parse` follows the web client's
  `loadLayoutFromAPI` (JSON text in `sensor_bindings`, `config`,
  `waypoints`; order from `config.z`); `to_rows` follows its `toAPI`
  (`z` back into the config, the rotation column from `config.rotation`), so
  `parse(to_rows(layout)) == layout` and the editor slice only changes the
  structs and `PUT`s the rows (operator routes). Unknown widget types and
  config keys survive the round trip.
- **Library and rules.** `SYMBOLS` (31 symbols: view box, binding, nozzle
  ports), `resolve` (legacy pump/valve/motor/tank/pipe widgets → library
  symbols), `Placement`, `port_point`, `route` and `rounded` (the web's
  orthogonal connection routing), `symbol_live` / `is_running` / `flowing`
  (states from bound tags through the `Values` trait), `zone`, `fraction`,
  `status_light`, `shown_tags` (widget states), `commands`, `write_route`,
  `Armed` (faceplate commands), `banner` (alarm banner order), `Camera`
  (fit, zoom about a point, pan, reveal, glide) and `tab_order` /
  `neighbor` (keyboard order).
- **Drawing.** `views/mimic/paint.rs` is a small canvas over GPUI's
  `paint_path` and `paint_quad`: affine transforms (`Xf`), SVG path data
  (`Shape::svg`, parsed once per string), fills with two-stop gradients,
  scaling or hairline strokes with caps and moving dashes, convex clips
  for level fills, and text. Tessellations are cached per shape, transform
  (without translation) and stroke, so a pan re-uses them. The palette
  (`Hmi`) derives the web's `--hmi-*` colours from the theme and takes
  the ISA-101 colours from `symbols/_styles.json`. `symbols.rs` draws the
  library: the ISA-101 symbol files (`mimic::library`, `symbols/*.json`
  embedded by `build.rs`) layer by layer in their state's style, and the
  shaded symbols in code; `svg_path.rs` (in `mimic`) parses the path data
  for both; `widgets.rs` the other widget types,
  `faceplate.rs` and `banner.rs` the side panel and the alarm banner.
- **Frames.** A frame prepares only the widgets and connections in view
  (`Item`: the widget, its `TagView`s from the store by id, its symbol's
  live state) and paints them. It asks for the next frame only while
  something moves (a flowing pipe, a turning impeller or agitator, a
  camera glide); blinking (faults, critical alarms) redraws at its
  half-second steps with a timer; pan, zoom and hover notify only the
  page's view. Motion follows the web's CSS animations
  (`scene::motion`).
- **Pinch.** GPUI does not deliver trackpad magnify gestures; on macOS
  `views/mimic/pinch.rs` reads them with an AppKit local event monitor
  (passing every event on) into a channel the page drains.
- **Commands.** The faceplate arms a command (1 / 0, or its buttons) and
  sends it on confirmation (Enter): `write_route` picks the WebSocket write
  for an admin (`Command::Write`, answered by `Event::Written`) and the
  REST write (`POST /tags/{id}/write`, `tag_api::write_request`) for other
  operators; viewers see no commands. An armed command lapses after
  `ARM_TIMEOUT`. An arm key that comes before its screen and values
  (`--overlay MimicArmOn`/`MimicArmOff` at launch) waits for the first
  equipment whose asked-for choice is enabled (else its other choice),
  opens its faceplate and arms it, and holds it armed for `LAUNCH_HOLD`
  (20 s) so a launch's screenshot catches it; any arm, confirm, dismiss or
  other faceplate ends the hold, and the usual lapse follows.
- **CI plant.** `native/scripts/ci-server.sh` seeds the overview's mimic
  from `native/scripts/mimic-solar-farm.json` (tags by `device/key`) when
  the plant has none. Its command target is INV-1 on `sma_inv_1/remote_run`,
  a uint16 register the script adds at 45, the low word of the inverter
  simulator's operating-hours counter: the simulator keeps a written word
  there (the counter creeps by 1/3600 a second), the data source's
  `source_config` address lets both writes reach it, and the script starts
  it at 1 and leaves it locked (the e2e `live_mimic_command` unlocks it,
  commands STOP/START over both routes and restores both).
- **Editing.** `voltrus_scada_native::mimic::edit` holds the editor's
  rules with no UI: the widget manifests (`MANIFESTS`, the web's
  `registry.ts`) and the inspector's schemas (`schema`, `symbol_fields`),
  `Edit` (the reducer's actions) applied through `History` (undo, redo,
  coalescing by key, `dirty`, `mark_saved`), the grid and stage rules
  (`snap`, `clamp_pos`, `place_at`, `drop_at`), `snap_move` /
  `snap_resize` with their `Guide`s, hit tests (`hit_widget`,
  `hit_handle`, `hit_connection`), the rubber band (`enclosed`), `Clip`
  copy and paste with `fresh_id`s, `rotate` / `mirror`, and `named` for the
  rows' `equipment_name`. `views/mimic/editor/` draws it: the page's
  render hands over to `editor::render` in edit mode (the viewer's own
  `Frame` and `paint_frame`, with the grid, then the marks of
  `editor/stage.rs` in window pixels); the palette and the inspector are
  cached views, so a drag redraws only the stage. A drag applies its move
  as one coalesced history step per frame from window-wide pointer
  listeners; nothing else asks for frames. The editor's actions sit on the
  window's root (`editor::actions`), so the palette and `--overlay` reach
  them; keys bind in `editor::KEYS` (`MimicEdit && !TextInput`) and ⌘S in
  `KEYS_ANYWHERE`. `--edit` with `--page mimic` enters edit mode once the
  screen is in (commands sent meanwhile wait for it). Leaving with unsaved
  edits goes through `editor::holds` (called by `Console::show`,
  `history_step`, `sign_out` and the mimic's screen switch): the dialog
  answers Save (the leave runs once the server has the rows), Discard or
  Cancel.
