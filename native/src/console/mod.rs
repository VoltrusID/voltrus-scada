//! The operator console: one model entity, [`Console`]; views are functions
//! over it, and each part of the window (navbar, page, status bar, toasts,
//! overlay, HUD) is drawn by its own cached view (`views::cached`), so an
//! animation redraws only its part. `native/docs/architecture.md` explains
//! how to add pages, REST calls, keys, overlays and animations.

pub mod alarms;
mod anim;
mod audio;
pub mod config;
pub mod keys;
mod meter;
mod nav;
pub(crate) mod navfit;
pub mod overlay;
pub mod pages;
mod prefs;
mod redraw;
pub mod screens;
mod shell;
pub mod shortcuts;
mod station;
pub mod store;
pub(crate) mod studio;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod text_area;
mod views;
mod warm;

/// Whether `id` names a Data Manager section (`--section`).
pub fn data_manager_section(id: &str) -> bool {
    views::data_manager::SECTIONS
        .iter()
        .any(|spec| spec.id == id)
}

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, ScrollHandle, SharedString, Subscription, Task,
    Window, px,
};
use voltrus_scada_native::api::Alarm;
use voltrus_scada_native::perf::{self, Report};
use voltrus_scada_native::runtime::{Call, CallKey, Command, Event, Handle, Link, Reply};
use voltrus_scada_native::stress::StressOptions;
use voltrus_scada_native::zone::LocalZone;
use vt_ui::text_input::{InputEvent, InputKind, TextInput};
use vt_ui::theme::ThemeCatalog;

pub use keys::{Quit, key_bindings, menus};
pub use pages::Page;
pub use studio::deliver_urls;
pub use views::tag_detail::TagDialog;

use meter::Meter;
use nav::{ListNav, Move};
use overlay::{Overlay, Palette};
use pages::Role;
use store::{Rate, Store};
use views::cached::CachedView;

/// How often, in seconds, the open alarms are fetched again while signed in.
const ALARM_REFRESH_SECS: u64 = 10;

/// How often the HUD redraws its figures while shown.
const HUD_REFRESH: Duration = Duration::from_millis(250);
/// How long after entering the console `--keys` are typed.
const LAUNCH_KEYS_AFTER: Duration = Duration::from_secs(3);

/// Pages remembered for ⌘[ and ⌘].
const HISTORY_DEPTH: usize = 32;

/// How long after ⌘Q the process may still wait for the sign-out and the
/// Studio runtime to stop, out of sight, before it exits (a Studio save in
/// progress is waited for past it: see [`finish_quit`]).
pub const QUIT_DEADLINE: Duration = Duration::from_millis(500);

/// When quitting began (the first [`quit_started`]).
static QUIT_STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Quitting began: the first call notes the time (and traces
/// `quit_start`); every call returns it.
pub fn quit_started() -> Instant {
    *QUIT_STARTED.get_or_init(|| {
        trace_quit("quit_start");
        Instant::now()
    })
}

/// `VOLTRUS_QUIT_TRACE=<file>`: quitting appends `quit_start <unix ms>`
/// and `exit <unix ms>` lines to the file (native/scripts/quit-macos.sh
/// times the quit with them).
pub fn trace_quit(mark: &str) {
    use std::io::Write as _;
    let Some(path) = std::env::var_os("VOLTRUS_QUIT_TRACE") else {
        return;
    };
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{mark} {ms}");
    }
}

/// The work [`Console::shutdown`] started, which [`finish_quit`] waits for.
struct QuitWork {
    /// Signalled once the open Studio project is saved to its files and
    /// its runtime told to stop (none without a project).
    project: Option<std::sync::mpsc::Receiver<()>>,
    /// Signalled once the sign-out and the project's work are both done.
    done: std::sync::mpsc::Receiver<()>,
}

static QUIT_WORK: std::sync::Mutex<Option<QuitWork>> = std::sync::Mutex::new(None);

/// The app quits, its windows hidden already: wait for what
/// [`Console::shutdown`] started, then end the process at once
/// (`std::process::exit`), without tearing down the windows, the network
/// runtime or its connections. The Studio save is the operator's work and
/// is waited for (at most `studio::SAVE_LIMIT`); the sign-out and the
/// runtime's stop get what is left of [`QUIT_DEADLINE`] after ⌘Q. A
/// runtime still stopping then saves and exits by itself.
pub fn finish_quit() {
    let deadline = quit_started() + QUIT_DEADLINE;
    let work = QUIT_WORK.lock().ok().and_then(|mut slot| slot.take());
    if let Some(work) = work {
        if let Some(project) = &work.project {
            let _ = project.recv();
        }
        let _ = work
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
    trace_quit("exit");
    {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
    }
    std::process::exit(0);
}

/// Console state that is the operator's own, not the session's: kept when
/// a session ends (see [`Console::reset_session`]). Everything else in
/// `Console::state` goes.
fn kept_across_sessions(id: TypeId) -> bool {
    [
        TypeId::of::<shell::Shell>(),
        TypeId::of::<views::ops_kit::Polls>(),
        TypeId::of::<audio::Annunciator>(),
        // Unsaved Designer edits, restored when the same user signs in.
        TypeId::of::<views::mimic::editor::Drafts>(),
    ]
    .contains(&id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    SignIn,
    ChangePassword,
    Console,
}

/// Trend ranges: an id and its label. Five minutes is drawn from the
/// server's shortest history (see [`history_range`]) plus live values.
pub const RANGES: [(&str, &str); 5] = [
    ("5m", "5 min"),
    ("30m", "30 min"),
    ("1h", "1 h"),
    ("6h", "6 h"),
    ("24h", "24 h"),
];

pub fn range_ms(range: &str) -> f64 {
    match range {
        "5m" => 5.0 * 60_000.0,
        "30m" => 30.0 * 60_000.0,
        "6h" => 6.0 * 3_600_000.0,
        "24h" => 24.0 * 3_600_000.0,
        _ => 3_600_000.0,
    }
}

/// The history every tag is filled with at sign-in: what the sparklines
/// (15 min) and the mimic's faceplate (30 min) draw.
pub const SHORT_HISTORY_RANGE: &str = "30m";

/// The history fetched for a tag a mimic trend widget draws (up to 300
/// samples; a tag polled every 10 s fills them in 50 minutes).
pub const MIMIC_HISTORY_RANGE: &str = "1h";

/// The server's `range` parameter that covers a trend range.
pub fn history_range(range: &str) -> &str {
    if range == "5m" { "30m" } else { range }
}

/// A range id as `--range` gives it, if the console offers it.
pub fn parse_range(text: &str) -> Option<&'static str> {
    RANGES.iter().map(|(id, _)| *id).find(|id| *id == text)
}

pub struct Inputs {
    pub url: Entity<TextInput>,
    pub username: Entity<TextInput>,
    pub password: Entity<TextInput>,
    pub code: Entity<TextInput>,
    pub new_password: Entity<TextInput>,
    pub confirm_password: Entity<TextInput>,
    pub filter: Entity<TextInput>,
    pub trend_filter: Entity<TextInput>,
    pub write: Entity<TextInput>,
}

pub struct Toast {
    pub message: SharedString,
    pub error: bool,
    pub id: u64,
    pub shown_at: Instant,
}

/// Toasts shown at once; a newer one pushes the oldest out.
const MAX_TOASTS: usize = 3;

/// A device's link as the server last reported it (WebSocket
/// `DeviceStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceLink {
    pub online: bool,
    pub latency_ms: Option<u64>,
}

/// An overlay to open once signed in (`--overlay`), for screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOverlay {
    Palette,
    Help,
    /// A dialog of the Tags page's detail, once `--tag` opened a tag.
    Tags(TagDialog),
    /// Run a command of [`keys::COMMANDS`] by its action's name
    /// (`--overlay ShellOpenSettings`).
    Action(&'static str),
    /// A view or dialog of the Alarms page (`--alarms`).
    Alarms(alarms::Launch),
    /// The Data Manager's form for a new data source.
    NewSource,
    /// The dashboard's tag picker, on its `--screen`.
    AddTags,
}

/// How a stress run goes (`--stress …` or the palette).
#[derive(Debug, Clone, PartialEq)]
pub struct StressPlan {
    pub options: StressOptions,
    /// Switch to the next page this often; `None` stays put.
    pub switch_every: Option<Duration>,
    /// End the run (and quit, when launched with it) after this long.
    pub stop_after: Option<Duration>,
    /// Where to write the report too.
    pub report: Option<PathBuf>,
}

impl Default for StressPlan {
    fn default() -> Self {
        Self {
            options: StressOptions::default(),
            switch_every: Some(Duration::from_secs(2)),
            stop_after: None,
            report: None,
        }
    }
}

/// A stress run in progress.
pub struct StressRun {
    pub plan: StressPlan,
    pub started: Instant,
    /// Updates the store applied since the start.
    pub applied: u64,
    last_switch: Instant,
    /// Quit when the run ends on its own (launched with `--stress-seconds`).
    quit_when_done: bool,
    _task: Task<()>,
}

/// What the command line sets up, for screenshots, kiosks and stress runs.
pub struct Launch {
    pub sign_in: Option<(String, String, String)>,
    pub page: Option<Page>,
    /// A tag key to open on the Tags page once the tag list arrives.
    pub tag: Option<String>,
    /// The trend range to start with, one of [`RANGES`].
    pub range: Option<&'static str>,
    pub hud: bool,
    pub overlay: Option<LaunchOverlay>,
    pub stress: Option<StressPlan>,
    /// The dashboard's screen to show (`--screen`): an id, or a position
    /// from 1 (the overview).
    pub screen: Option<String>,
    /// Open the dashboard in edit mode (`--edit`).
    pub edit: bool,
    /// The Data Manager's section to show (`--section`), a
    /// [`data_manager_section`] id.
    pub section: Option<String>,
    /// The computer's time zone at launch.
    pub zone: LocalZone,
    /// `--appearance`: pinned light (false) or dark (true); the server's
    /// theme preference is then not applied.
    pub appearance: Option<bool>,
    /// `--keys`: keystrokes typed once the console and its launch overlay
    /// are up (screenshots of a menu scrolled by the keyboard).
    pub keys: Option<String>,
    /// The local station's directory (`station::dir`), if this platform
    /// has one.
    pub station_dir: Option<PathBuf>,
    /// The server installed beside the console, which can set this
    /// computer up as a station.
    pub bundled_server: Option<PathBuf>,
    /// Open in local station mode (`station::start`): the station has a
    /// credential and the command line signs in to nothing else.
    pub local_station: bool,
    /// `--project <folder>`: open (or start) this Studio project.
    pub project: Option<PathBuf>,
}

/// The cached views that draw the window's parts.
struct Views {
    navbar: Entity<CachedView>,
    status_bar: Entity<CachedView>,
    toasts: Entity<CachedView>,
    overlay: Entity<CachedView>,
    hud: Entity<CachedView>,
    /// One per page, made on its first show and kept: a page keeps its
    /// state (scroll, cursor, filters) and switching back draws at once.
    pages: HashMap<Page, Entity<CachedView>>,
}

pub struct Console {
    runtime: Handle,
    /// [`Console::shutdown`] ran: quitting has started.
    quitting: bool,
    pub catalog: Rc<ThemeCatalog>,
    pub phase: Phase,
    pub link: Link,
    pub user: Option<(String, String)>,
    pub server: String,
    /// The server's version (`GET /api/v1/version`), once it answered.
    pub server_version: Option<String>,
    /// The operator's clock: every time shows on the offset it had at that
    /// instant. Re-read from the system once a second.
    pub zone: LocalZone,
    pub store: Store,
    pub alarms: Vec<Alarm>,
    /// Why the alarm list could not be fetched last time: it is stale.
    pub alarms_error: Option<String>,
    pub devices: HashMap<String, DeviceLink>,
    pub page: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
    /// Counts page switches: each one starts the page's entrance anew.
    pub switch_seq: u64,
    pub switched_at: Instant,
    /// The tag (data source id) open in the Tags page's detail panel.
    pub selected: Option<i64>,
    /// Tags (data source ids) on the Trends chart.
    pub trend: BTreeSet<i64>,
    /// Tags drawn by the trend widgets of the mimic screen last shown: they
    /// keep a long history too (a widget draws up to 300 samples, which
    /// for a slowly polled tag reach back further than the short stretch).
    pub mimic_trend: BTreeSet<i64>,
    pub range: &'static str,
    pub inputs: Inputs,
    pub busy: bool,
    pub error: Option<String>,
    /// The password the server wants changed has expired (rather than
    /// being a generated one): the change card says so.
    pub password_expired: bool,
    /// The server asked for a two-step code: the sign-in card has a field
    /// for it.
    pub needs_code: bool,
    /// Server history has arrived since the tag list (for the ready file).
    history_loaded: bool,
    pub write_result: Option<(i64, Result<String, String>)>,
    /// The tag whose write awaits the server's answer.
    pub writing: Option<i64>,
    pub rate: Rate,
    /// Oldest first; each dismisses itself after a while.
    pub toasts: Vec<Toast>,
    toast_seq: u64,
    pub focus: FocusHandle,
    lists: HashMap<&'static str, ListNav>,
    scrolls: HashMap<&'static str, ScrollHandle>,
    pub overlay: Option<Overlay>,
    /// Where focus goes back to when the overlay closes.
    return_focus: Option<FocusHandle>,
    pub palette: Option<Palette>,
    /// Where the navbar's More button is, for its menu.
    pub more_anchor: overlay::Anchor,
    /// Where the navbar's menu button is (the secondary controls folded
    /// into one menu in a narrow window), for its menu.
    pub menu_anchor: overlay::Anchor,
    /// What the navbar showed at its last draw (see `navfit`).
    pub nav_fit: navfit::Fit,
    /// The screens' view last on show, cards or drawing: what the navbar's
    /// Screens tab opens.
    pub screens_view: Page,
    /// The navbar's empty middle, where the window drags from on Windows
    /// and Linux and takes the title bar's double click everywhere
    /// (`views::window_controls`).
    pub navbar_gap: overlay::Anchor,
    /// The sign-in and station screens' scrolling (`views::sign_in`): back
    /// at the top whenever they show again.
    pub entry_scroll: gpui::ScrollHandle,
    /// The last frame drew the console's pages (not the sign-in or station
    /// screen).
    pub(crate) drew_console: bool,
    /// The local station, and local station mode while in it.
    pub station: station::Station,
    /// Studio: the open project and its runtime (docs/studio.md).
    pub studio: studio::Studio,
    pub meter: Meter,
    pub hud: bool,
    hud_task: Option<Task<()>>,
    pub stress: Option<StressRun>,
    pub last_report: Option<Report>,
    views: Views,
    /// Per-page state owned by the page's module (see [`Console::state`]).
    states: HashMap<TypeId, Box<dyn Any>>,
    pending_page: Option<Page>,
    pending_tag: Option<String>,
    pending_overlay: Option<LaunchOverlay>,
    pending_keys: Option<String>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
    /// Pages to draw once, hidden, one per frame after sign-in (see
    /// [`Console::warm_step`]); the next is last.
    warm: Vec<Page>,
    /// Counts session resets (see [`Console::session_epoch`]).
    session_epoch: u64,
    /// Counts sign-ins: a later one resets what the earlier left.
    sessions: u64,
    /// A status had more open alarms than a fetch lists
    /// ([`runtime::OPEN_ALARMS_LIMIT`](voltrus_scada_native::runtime::OPEN_ALARMS_LIMIT)).
    pub(crate) alarms_capped: bool,
}

fn input(
    text: String,
    placeholder: &'static str,
    cx: &mut Context<Console>,
    configure: impl FnOnce(TextInput) -> TextInput,
) -> Entity<TextInput> {
    cx.new(|cx| configure(TextInput::new(cx).text(text).placeholder(placeholder)))
}

impl Console {
    pub fn new(
        runtime: Handle,
        events: async_channel::Receiver<Event>,
        catalog: Rc<ThemeCatalog>,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = config::load();
        let station = station::Station::new(&launch);
        let inputs = Inputs {
            url: input(
                saved.url.unwrap_or_else(|| "http://localhost:3000".into()),
                "http://scada.plant.local:3000",
                cx,
                TextInput::mono,
            ),
            username: input(
                saved.username.unwrap_or_default(),
                "Username",
                cx,
                |input| input,
            ),
            password: input(String::new(), "Password", cx, TextInput::secure),
            code: input(String::new(), "6-digit code", cx, TextInput::mono),
            new_password: input(
                String::new(),
                "New password (8 or more characters)",
                cx,
                TextInput::secure,
            ),
            confirm_password: input(
                String::new(),
                "Repeat the new password",
                cx,
                TextInput::secure,
            ),
            filter: input(String::new(), "Filter tags  /", cx, |input| input),
            trend_filter: input(String::new(), "Find a tag  /", cx, |input| input),
            write: input(String::new(), "New value", cx, |input| {
                input.kind(InputKind::Number).mono()
            }),
        };

        // Events come in batches: everything waiting is applied in one
        // update, which notifies once, so a busy stream costs one redraw
        // per frame at most.
        let pump = cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while batch.len() < 2048
                    && let Ok(event) = events.try_recv()
                {
                    batch.push(event);
                }
                let applied = this.update_in(cx, |console, window, cx| {
                    let started = Instant::now();
                    let values_only = redraw::values_only(&batch);
                    for event in batch {
                        console.apply(event, window, cx);
                    }
                    console.signal_ready();
                    let now = Instant::now();
                    let took = meter::ms(started, now);
                    let mut frames = console.meter.borrow_mut();
                    frames.batch_applied(took);
                    frames.expect_frame(now);
                    drop(frames);
                    if values_only {
                        console.values_changed(cx);
                    } else {
                        cx.notify();
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        });

        let mut subscriptions = Vec::new();
        for field in [
            inputs.url.clone(),
            inputs.username.clone(),
            inputs.password.clone(),
            inputs.code.clone(),
        ] {
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                |console, _, event: &InputEvent, window, cx| {
                    if *event == InputEvent::Submitted {
                        console.sign_in(window, cx);
                    }
                },
            ));
        }
        // The code belongs to the account that was asked for it.
        for field in [inputs.url.clone(), inputs.username.clone()] {
            subscriptions.push(cx.subscribe(&field, |console, _, event: &InputEvent, cx| {
                if *event == InputEvent::Changed && console.needs_code {
                    console.forget_code(cx);
                    cx.notify();
                }
            }));
        }
        for field in [inputs.new_password.clone(), inputs.confirm_password.clone()] {
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                |console, _, event: &InputEvent, _, cx| {
                    if *event == InputEvent::Submitted {
                        console.change_password(cx);
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &inputs.write,
            window,
            |console, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => console.write_selected(window, cx),
                InputEvent::Cancelled => console.focus_page(window, cx),
                _ => {}
            },
        ));
        // A page's search field: typing filters, Enter or Esc goes back to
        // the list with the cursor on the first match.
        for (field, list) in [
            (inputs.filter.clone(), views::tags::LIST),
            (inputs.trend_filter.clone(), views::trends::LIST),
        ] {
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                move |console, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Changed => {
                        if let Some(nav) = console.lists.get_mut(list) {
                            nav.cursor = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Submitted | InputEvent::Cancelled => {
                        let nav = console.list(list, cx);
                        nav.step(Move::First);
                        window.focus(&nav.focus);
                        cx.notify();
                    }
                    InputEvent::Blurred => {}
                },
            ));
        }

        // Once a second: ages and the update rate move on even when no data
        // arrives, and every few seconds the alarms are fetched again, for an
        // `AlarmUpdate` lost with a dropped connection.
        let ticker = cx.spawn(async move |this, cx| {
            let mut tick: u64 = 0;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                tick += 1;
                let alive = this.update(cx, |console, cx| {
                    // The computer's zone changed (travel, a daylight-saving
                    // rule): the notify below redraws every time on it.
                    if let Some(zone) = console.zone.refresh() {
                        console.zone = zone;
                    }
                    if console.phase == Phase::Console {
                        if tick.is_multiple_of(ALARM_REFRESH_SECS) {
                            console.send(Command::RefreshAlarms);
                        }
                        shell::tick(console, tick, cx);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        let views = Views {
            navbar: CachedView::new(views::navbar::render, cx),
            status_bar: CachedView::new(views::status_bar::render, cx),
            toasts: CachedView::new(views::toasts::render, cx),
            overlay: CachedView::new(views::overlays::render, cx),
            hud: CachedView::new(views::hud::render, cx),
            pages: HashMap::new(),
        };

        let focus = cx.focus_handle();
        let mut console = Self {
            runtime,
            quitting: false,
            catalog,
            phase: Phase::SignIn,
            link: Link::SignedOut,
            user: None,
            server: String::new(),
            server_version: None,
            zone: launch.zone,
            store: Store::default(),
            alarms: Vec::new(),
            alarms_error: None,
            devices: HashMap::new(),
            page: Page::Overview,
            back: Vec::new(),
            forward: Vec::new(),
            switch_seq: 0,
            switched_at: Instant::now(),
            selected: None,
            trend: BTreeSet::new(),
            mimic_trend: BTreeSet::new(),
            range: launch.range.unwrap_or("1h"),
            inputs,
            busy: false,
            password_expired: false,
            needs_code: false,
            history_loaded: false,
            error: None,
            write_result: None,
            writing: None,
            rate: Rate::default(),
            toasts: Vec::new(),
            toast_seq: 0,
            focus,
            lists: HashMap::new(),
            scrolls: HashMap::new(),
            overlay: None,
            return_focus: None,
            palette: None,
            more_anchor: Rc::default(),
            menu_anchor: Rc::default(),
            nav_fit: navfit::Fit::Full,
            screens_view: Page::Dashboard,
            navbar_gap: Rc::default(),
            entry_scroll: gpui::ScrollHandle::new(),
            drew_console: false,
            station,
            studio: studio::Studio::new(),
            meter: Rc::new(RefCell::new(meter::FrameMeter::default())),
            hud: false,
            hud_task: None,
            stress: None,
            last_report: None,
            views,
            states: HashMap::new(),
            pending_page: launch.page,
            pending_tag: launch.tag,
            pending_overlay: launch.overlay,
            pending_keys: launch.keys,
            _tasks: vec![pump, ticker, studio::listen_for_urls(cx)],
            _subscriptions: subscriptions,
            warm: Vec::new(),
            session_epoch: 0,
            sessions: 0,
            alarms_capped: false,
        };
        let focus_field = if console.inputs.username.read(cx).value().is_empty() {
            console.inputs.username.clone()
        } else {
            console.inputs.password.clone()
        };
        focus_field.update(cx, |field, _| field.focus(window));
        if launch.hud {
            console.set_hud(true, cx);
        }
        if let Some(plan) = launch.stress {
            console.start_stress(plan, true, window, cx);
        } else if let Some((url, username, password)) = launch.sign_in {
            console
                .inputs
                .url
                .update(cx, |field, cx| field.set_text(url, cx));
            console
                .inputs
                .username
                .update(cx, |field, cx| field.set_text(username, cx));
            console
                .inputs
                .password
                .update(cx, |field, cx| field.set_text(password, cx));
            console.sign_in(window, cx);
        } else if let Some(root) = launch.project.clone() {
            studio::launch(&mut console, root, window, cx);
        } else if launch.local_station {
            station::open(&mut console, cx);
        }
        let mimic_screen = (launch.page == Some(Page::Mimic))
            .then(|| launch.screen.clone())
            .flatten();
        views::dashboard::launch(&mut console, launch.screen, launch.edit);
        if let Some(section) = launch.section.as_deref() {
            views::data_manager::launch(&mut console, section);
        }
        views::mimic::editor::launch(
            &mut console,
            launch.edit && launch.page == Some(Page::Mimic),
            mimic_screen,
        );
        shell::init(&mut console, launch.appearance, window, cx);
        console
    }

    fn send(&self, command: Command) {
        self.runtime.send(command);
    }

    /// Run a generic REST call for the session; its answer comes back to
    /// the `on_reply` of the page whose id is the key's scope.
    pub fn call(&self, key: CallKey, call: Call) {
        self.send(Command::Call { key, call });
    }

    /// Fetch the tag list again after a data source changed on the server;
    /// it arrives like the sign-in's list (`Event::Tags`).
    pub fn refresh_tags(&self) {
        self.send(Command::RefreshTags);
    }

    /// A page module's own state, made on first use. Keyed by type, so a
    /// page keeps its state in its own module without a field here.
    pub fn state<S: Default + 'static>(&mut self) -> &mut S {
        self.states
            .entry(TypeId::of::<S>())
            .or_insert_with(|| Box::new(S::default()))
            .downcast_mut::<S>()
            .expect("states are keyed by their type")
    }

    /// A page module's state, if made: for hooks that get `&Console`.
    pub fn state_ref<S: 'static>(&self) -> Option<&S> {
        self.states
            .get(&TypeId::of::<S>())
            .and_then(|state| state.downcast_ref::<S>())
    }

    /// The keyboard list `id`, made on first use.
    pub fn list(&mut self, id: &'static str, cx: &mut gpui::App) -> &mut ListNav {
        self.lists.entry(id).or_insert_with(|| ListNav::new(cx))
    }

    /// A scroll handle that outlives the page's view, so a page scrolled
    /// away from comes back where it was.
    pub fn scroll(&mut self, id: &'static str) -> ScrollHandle {
        self.scrolls.entry(id).or_default().clone()
    }

    // ── Runtime events ────────────────────────────────────────────────────

    fn apply(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        // What a signed-out session's tasks reported before the runtime
        // heard of the sign-out arrives here before the next sign-in.
        let session_data = !matches!(
            event,
            Event::Link(_)
                | Event::SignedIn { .. }
                | Event::SignInFailed { .. }
                | Event::PasswordChanged(_)
                | Event::PublicReply { .. }
        );
        if session_data && self.user.is_none() {
            return;
        }
        match event {
            Event::Link(link) => {
                if let Link::Failed(reason) = &link {
                    // The session ended; the sign-in card says why too.
                    self.busy = false;
                    self.error = Some(reason.clone());
                    let open = self.overlay.is_some();
                    self.reset_session(window, cx);
                    if open {
                        window.focus(&self.focus);
                    }
                    if self.phase == Phase::Console {
                        self.show_toast(reason.clone(), true, cx);
                    }
                    // A local station signs in again by itself.
                    station::session_ended(self, cx);
                }
                // A live Designer session leaves while the link is down
                // and joins again when it is back.
                if link != self.link {
                    views::mimic::editor::on_design_link(self, &link);
                }
                self.link = link;
            }
            Event::SignedIn {
                username,
                role,
                server,
                must_change_password,
                password_expired,
            } => {
                self.busy = false;
                self.error = None;
                // The station's account cannot take a new password here:
                // `station.toml` would keep the old one.
                if must_change_password && station::password_change_asked(self, cx) {
                    return;
                }
                // Before the pages show: what an earlier session left must
                // not reach this one, and what they fetch now must stay.
                if self.sessions > 0 {
                    self.reset_session(window, cx);
                }
                self.sessions += 1;
                station::signed_in(self, &server, &username);
                // A stress run's synthetic server is not worth remembering,
                // nor is the station's own account.
                if self.stress.is_none() && self.station.local.is_none() {
                    config::save(&server, &username);
                }
                self.user = Some((username, role));
                self.server = server;
                self.server_version = None;
                if self.stress.is_none() {
                    self.call(
                        CallKey::new("shell.version"),
                        Call::get::<voltrus_scada_native::api::Version>("/api/v1/version"),
                    );
                }
                self.inputs
                    .password
                    .update(cx, |field, cx| field.set_text("", cx));
                self.password_expired = password_expired;
                self.forget_code(cx);
                if must_change_password {
                    self.phase = Phase::ChangePassword;
                } else {
                    self.enter_console(window, cx);
                }
                shell::signed_in(self, cx);
            }
            Event::SignInFailed {
                message,
                refused,
                two_step,
            } => {
                if !station::sign_in_failed(self, &message, refused, cx) {
                    self.busy = false;
                    // The first ask is a step, not a mistake.
                    let first = two_step && !self.needs_code;
                    self.error = (!first).then_some(message);
                    if two_step {
                        self.needs_code = true;
                        self.inputs.code.update(cx, |field, cx| {
                            field.set_text("", cx);
                            field.focus(window);
                        });
                    }
                }
            }
            Event::PasswordChanged(result) => {
                self.busy = false;
                match result {
                    Ok(()) => {
                        self.error = None;
                        for field in [&self.inputs.new_password, &self.inputs.confirm_password] {
                            field.update(cx, |field, cx| field.set_text("", cx));
                        }
                        self.enter_console(window, cx);
                        self.show_toast("Password changed", false, cx);
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Event::Tags(list) => {
                self.store.replace(list);
                views::dashboard::tags_changed(self);
                self.trend.retain(|id| self.store.position(*id).is_some());
                if self.trend.is_empty() {
                    self.trend = self
                        .store
                        .tags
                        .iter()
                        .take(4)
                        .map(|tag| tag.info.id)
                        .collect();
                }
                if self
                    .selected
                    .is_some_and(|id| self.store.position(id).is_none())
                {
                    self.selected = None;
                }
                self.send(Command::Subscribe(self.store.keys()));
                if self.stress.is_none() {
                    // Every tag's recent past for the sparklines; the
                    // trended tags' whole range follows.
                    self.send(Command::History {
                        range: SHORT_HISTORY_RANGE.to_owned(),
                        keys: Vec::new(),
                    });
                }
                self.sync_trend(true);
                if let Some(index) = self
                    .pending_tag
                    .take()
                    .and_then(|key| self.store.by_key(&key))
                {
                    let id = self.store.tags[index].info.id;
                    self.open_tag(id, window, cx);
                }
            }
            Event::Updates(updates) => {
                let applied = self.store.apply(&updates);
                self.rate.record(applied, Instant::now());
                if let Some(run) = &mut self.stress {
                    run.applied += applied as u64;
                }
            }
            Event::Alarms { alarms, capped } => {
                self.alarms = alarms;
                self.alarms_error = None;
                self.alarms_capped = capped;
                views::alarms::alarms_changed(self, window, cx);
            }
            Event::AlarmsFailed(error) => self.alarms_error = Some(error),
            Event::AlarmRaised(alarm) => {
                let name = self
                    .store
                    .by_key(&alarm.tag_id)
                    .map_or(alarm.tag_id.clone(), |index| {
                        self.store.tags[index].info.name.clone()
                    });
                let severity = views::capitalized(&alarm.severity);
                let value = vt_ui::chart::format_value(alarm.value);
                self.show_toast(format!("{severity} alarm: {name} at {value}"), true, cx);
                shell::alarm_raised(self, &alarm, cx);
            }
            // Merged by time: a short fetch for every tag and a trended
            // tag's longer one each fill their own stretch.
            Event::History { series, .. } => {
                self.store.backfill(&series);
                self.history_loaded = true;
            }
            Event::Written { tag, result, late } => {
                // A late answer to an earlier write must not settle the one
                // now waiting.
                if late && self.writing == Some(tag) {
                    return;
                }
                if self.writing == Some(tag) {
                    self.writing = None;
                }
                if result.is_ok() {
                    views::tag_write::written(self, tag, cx);
                }
                views::sign::written(self, tag, &result, window, cx);
                self.write_result = Some((tag, result));
            }
            Event::Done { action, result } => {
                if let Err(error) = result {
                    self.show_toast(format!("{action} failed: {error}"), true, cx);
                }
            }
            Event::SignatureNeeded { action, ask } => {
                views::sign::ask(self, action, ask, window, cx);
            }
            Event::Signed { action, result } => {
                views::sign::settled(self, &action, result, window, cx);
            }
            Event::Reply { key, reply } => {
                self.reply(key, reply, cx);
                // A reply may ask for a signature; the prompt needs the
                // window the reply handlers do not get.
                views::sign::after_reply(self, window, cx);
            }
            Event::DeviceStatus {
                device_id,
                online,
                latency_ms,
            } => {
                self.devices
                    .insert(device_id, DeviceLink { online, latency_ms });
            }
            Event::Design(message) => {
                views::mimic::editor::on_design(self, &message, window, cx);
            }
            Event::PublicReply { key, reply } => {
                if key.scope() == station::SCOPE {
                    station::on_public_reply(self, key, reply, window, cx);
                } else {
                    shell::on_public_reply(self, key, reply, cx);
                }
            }
        }
    }

    /// Route a generic REST reply to the page whose id is the key's scope;
    /// a failure nobody handles becomes a toast.
    fn reply(&mut self, key: CallKey, reply: Reply, cx: &mut Context<Self>) {
        if key == CallKey::new("shell.version") {
            self.server_version = reply
                .take::<voltrus_scada_native::api::Version>()
                .ok()
                .map(|answer| answer.version);
            return;
        }
        if key.scope() == "shell" {
            shell::on_reply(self, key, reply, cx);
            return;
        }
        match pages::by_id(key.scope()).and_then(|spec| spec.on_reply) {
            Some(on_reply) => on_reply(self, key, reply, cx),
            None => {
                if let Some(error) = reply.error() {
                    self.show_toast(format!("{} failed: {error}", key.name), true, cx);
                }
            }
        }
    }

    fn enter_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Console;
        // The kiosk lock holds from here on.
        shortcuts::rebind(self, cx);
        let page = self.pending_page.take().unwrap_or(self.page);
        let page = if pages::opens(pages::spec(page), self.role()) {
            page
        } else {
            Page::Overview
        };
        self.back.clear();
        self.forward.clear();
        self.switch_to(page, window, cx);
        self.warm_up();
        match self.pending_overlay.take() {
            Some(LaunchOverlay::Palette) => self.open_palette(window, cx),
            Some(LaunchOverlay::Help) => self.open_help(window, cx),
            Some(LaunchOverlay::Tags(dialog)) => views::tag_detail::launch(self, dialog),
            Some(LaunchOverlay::Action(name)) => {
                if let Some(command) = keys::COMMANDS
                    .iter()
                    .find(|command| (command.action)().name() == name)
                {
                    // Not before the console's first frame is drawn: until
                    // then the page's focus is not in the drawn frame, and
                    // the action would reach no handler. Frame callbacks
                    // run before the frame draws, hence two.
                    let action = command.action;
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| {
                            window.dispatch_action(action(), cx);
                        });
                    });
                }
            }
            Some(LaunchOverlay::Alarms(view)) => views::alarms::launch(self, view, window, cx),
            Some(LaunchOverlay::NewSource) => {
                views::data_manager::sources::new_source(self, window, cx);
            }
            Some(LaunchOverlay::AddTags) => views::dashboard::launch_picker(self),
            None => {}
        }
        if let Some(keys) = self.pending_keys.take() {
            // After the launch overlay has had its frames (and a menu its
            // rows): typed as the operator would.
            cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(LAUNCH_KEYS_AFTER).await;
                let _ = cx.update(|window, cx| {
                    for key in keys
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter(|key| !key.is_empty())
                    {
                        if let Ok(keystroke) = gpui::Keystroke::parse(key) {
                            window.dispatch_keystroke(keystroke, cx);
                        }
                    }
                });
            })
            .detach();
        }
    }

    // ── Sign-in ───────────────────────────────────────────────────────────

    pub fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .inputs
            .url
            .read(cx)
            .value()
            .trim()
            .trim_end_matches('/')
            .to_owned();
        let username = self.inputs.username.read(cx).value().trim().to_owned();
        let password = self.inputs.password.read(cx).value().to_owned();
        let code = self.inputs.code.read(cx).value().trim().to_owned();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            self.error = Some("The server address starts with http:// or https://".into());
        } else if username.is_empty() || password.is_empty() {
            self.error = Some("Enter your username and password".into());
        } else if self.needs_code && code.is_empty() {
            self.error = Some("Enter the code from your authenticator app".into());
        } else {
            let code = self.needs_code.then_some(code);
            self.request_sign_in(url, username, password, code, window, cx);
            return;
        }
        cx.notify();
    }

    /// Sign in to `url`: the sign-in card's fields, or the local station's
    /// credential (`station`).
    fn request_sign_in(
        &mut self,
        url: String,
        username: String,
        password: String,
        code: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.busy = true;
        self.send(Command::SignIn {
            url,
            username,
            password,
            code,
        });
        window.focus(&self.focus);
        cx.notify();
    }

    /// Back to a sign-in card without the code: signed in, or another
    /// account or server.
    fn forget_code(&mut self, cx: &mut Context<Self>) {
        self.needs_code = false;
        self.inputs
            .code
            .update(cx, |field, cx| field.set_text("", cx));
    }

    pub fn change_password(&mut self, cx: &mut Context<Self>) {
        let new = self.inputs.new_password.read(cx).value().to_owned();
        let confirm = self.inputs.confirm_password.read(cx).value().to_owned();
        if new.chars().count() < 8 {
            self.error = Some("Use at least 8 characters".into());
        } else if new != confirm {
            self.error = Some("The two passwords differ".into());
        } else {
            // The runtime knows the current password from signing in.
            self.error = None;
            self.busy = true;
            self.send(Command::ChangePassword {
                current: String::new(),
                new,
            });
        }
        cx.notify();
    }

    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Unsaved mimic edits ask first (Save, Discard, Cancel).
        if views::mimic::editor::holds(self, views::mimic::editor::Leave::SignOut, window, cx) {
            return;
        }
        if self.stress.is_some() {
            self.finish_stress(cx);
        }
        self.send(Command::SignOut);
        self.phase = Phase::SignIn;
        self.entry_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        self.user = None;
        // Local station mode ends: the sign-in card offers to come back.
        station::leave(self, cx);
        // A password change still in flight is never answered once the
        // session ends, so nothing else would clear this.
        self.busy = false;
        self.store = Store::default();
        self.devices.clear();
        self.selected = None;
        self.trend.clear();
        self.mimic_trend.clear();
        self.reset_session(window, cx);
        for nav in self.lists.values_mut() {
            nav.cursor = None;
        }
        for field in [&self.inputs.new_password, &self.inputs.confirm_password] {
            field.update(cx, |field, cx| field.set_text("", cx));
        }
        self.inputs
            .password
            .update(cx, |field, _| field.focus(window));
        cx.notify();
    }

    /// Forget what the ended session left, so none of it reaches the next
    /// user or server and no request it never answered keeps a page busy:
    /// every page's state but the operator's own ([`kept_across_sessions`]),
    /// the alarms (which silences the annunciator), a write in flight, the
    /// overlay and the shell's session data. On sign-out, on a failed link
    /// and before a later sign-in shows the pages.
    fn reset_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The Designer's unsaved edits outlive it (as a draft).
        views::mimic::editor::stash(self);
        self.session_epoch += 1;
        self.states.retain(|id, _| kept_across_sessions(*id));
        self.writing = None;
        self.write_result = None;
        self.alarms.clear();
        self.alarms_error = None;
        self.alarms_capped = false;
        views::alarms::signed_out(self);
        self.overlay = None;
        self.palette = None;
        self.return_focus = None;
        shell::signed_out(self, window, cx);
    }

    /// Changes whenever a session's state is reset: work started in one
    /// session (a save panel, a timer) compares it to know the session it
    /// served has ended.
    pub fn session_epoch(&self) -> u64 {
        self.session_epoch
    }

    // ── Roles ─────────────────────────────────────────────────────────────

    /// The signed-in user's role group, `None` when signed out.
    pub fn role(&self) -> Option<Role> {
        let (_, role) = self.user.as_ref()?;
        Some(match role.to_ascii_lowercase().as_str() {
            "admin" => Role::Admin,
            "demo" | "integration" => Role::Configure,
            "operator" => Role::Operate,
            _ => Role::Any,
        })
    }

    /// Whether the user may see what needs `needed`.
    pub fn allows(&self, needed: Role) -> bool {
        self.role().is_some_and(|role| role >= needed)
    }

    /// Any signed-in user.
    pub fn is_signed_in(&self) -> bool {
        self.allows(Role::Any)
    }

    /// Operator, demo, integration or admin: writes tags, cancels commands,
    /// acknowledges and shelves alarms, loads recipes, runs flows, hands
    /// over shifts, records downtime, reads the alarm journal.
    pub fn may_operate(&self) -> bool {
        self.allows(Role::Operate)
    }

    /// Demo, integration or admin: the server's configuration routes
    /// (devices, screens, data sources, write policies, settings,
    /// annotations, …).
    pub fn may_configure(&self) -> bool {
        self.allows(Role::Configure)
    }

    /// Strictly admin: users, roles, API keys.
    pub fn is_admin(&self) -> bool {
        self.allows(Role::Admin)
    }

    /// Whether a stress run may start: it replaces the session, so not
    /// under the kiosk lock, and only for an admin or before signing in.
    pub fn may_start_stress(&self) -> bool {
        !self.kiosk_locked() && (self.user.is_none() || self.is_admin())
    }

    // ── Navigation ────────────────────────────────────────────────────────

    /// Show `page`, remembering the current one for ⌘[.
    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == self.page && self.phase == Phase::Console {
            self.focus_page(window, cx);
            return;
        }
        if !pages::opens(pages::spec(page), self.role()) {
            self.show_toast(format!("{} needs another role", page.title()), true, cx);
            return;
        }
        if views::mimic::editor::holds(self, views::mimic::editor::Leave::Page(page), window, cx) {
            return;
        }
        self.back.push(self.page);
        if self.back.len() > HISTORY_DEPTH {
            self.back.remove(0);
        }
        self.forward.clear();
        self.switch_to(page, window, cx);
    }

    /// ⌘[ and ⌘]: back or forward through the pages shown.
    pub fn history_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if views::mimic::editor::holds(
            self,
            views::mimic::editor::Leave::History(forward),
            window,
            cx,
        ) {
            return;
        }
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let Some(page) = from.pop() else {
            return;
        };
        to.push(self.page);
        self.switch_to(page, window, cx);
    }

    fn switch_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(page, Page::Dashboard | Page::Mimic) {
            self.screens_view = page;
        }
        self.page = page;
        self.switch_seq += 1;
        self.switched_at = Instant::now();
        self.meter.borrow_mut().page_switch(self.switched_at);
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        self.page_view(page, cx);
        if let Some(on_show) = pages::spec(page).on_show {
            on_show(self, window, cx);
        } else {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    /// The cached view drawing `page`, made on its first show.
    fn page_view(&mut self, page: Page, cx: &mut Context<Self>) -> Entity<CachedView> {
        self.views
            .pages
            .entry(page)
            .or_insert_with(|| {
                CachedView::new(
                    move |console, window, cx| views::page(console, page, window, cx),
                    cx,
                )
            })
            .clone()
    }

    /// Put focus where the page's keys work: its first list, or the root.
    pub fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match pages::spec(self.page).on_show {
            Some(on_show) => on_show(self, window, cx),
            None => window.focus(&self.focus),
        }
        cx.notify();
    }

    /// Focus the keyboard list `id`, its cursor on the first row if it
    /// has none.
    pub fn focus_list(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let nav = self.list(id, cx);
        if nav.cursor.is_none() && nav.len > 0 {
            nav.cursor = Some(0);
        }
        window.focus(&nav.focus);
    }

    /// `/`: the page's search field.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = pages::spec(self.page)
            .search
            .and_then(|search| search(self))
        {
            field.update(cx, |field, _| field.focus(window));
        }
    }

    /// Move the cursor of keyboard list `id`; the new row.
    pub fn list_move(
        &mut self,
        id: &'static str,
        step: Move,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let row = self.list(id, cx).step(step);
        cx.notify();
        row
    }

    /// Esc: close the overlay, else the page's detail, else back to the
    /// page's list.
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        } else if self.page == Page::Tags && self.selected.is_some() {
            self.selected = None;
            self.focus_page(window, cx);
        } else {
            self.focus_page(window, cx);
        }
        cx.notify();
    }

    /// Tab and Shift-Tab; inside an overlay, focus stays in it.
    pub fn focus_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = |window: &mut Window| {
            if forward {
                window.focus_next();
            } else {
                window.focus_prev();
            }
        };
        let Some(trap) = self.overlay.as_ref().map(|overlay| overlay.focus.clone()) else {
            step(window);
            return;
        };
        // Walk the tab stops until one inside the overlay; a handful of
        // controls behind it are skipped at most once around.
        for _ in 0..256 {
            step(window);
            if trap.contains_focused(window, cx) {
                return;
            }
        }
        window.focus(&trap);
    }

    // ── Overlays ──────────────────────────────────────────────────────────

    /// Open `overlay` in the slot (closing any other), focusing it.
    pub fn open_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_none() {
            self.return_focus = window.focused(cx);
        }
        self.palette = None;
        window.focus(&overlay.focus);
        self.overlay = Some(overlay);
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.palette = None;
        match self.return_focus.take() {
            Some(focus) => window.focus(&focus),
            None => window.focus(&self.focus),
        }
        cx.notify();
    }

    pub fn overlay_is(&self, id: &str) -> bool {
        self.overlay
            .as_ref()
            .is_some_and(|overlay| overlay.id == id)
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let overlay = Overlay::modal("palette", px(600.0), views::overlays::palette, cx);
        self.open_overlay(overlay, window, cx);
        let field = cx.new(|cx| TextInput::new(cx).placeholder("Go to a page or run a command…"));
        let subscription = cx.subscribe_in(
            &field,
            window,
            |console, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed => {
                    console.search_palette(cx);
                    console.list(views::overlays::PALETTE_LIST, cx).cursor = Some(0);
                    cx.notify();
                }
                InputEvent::Submitted => console.run_palette(None, window, cx),
                InputEvent::Cancelled => console.close_overlay(window, cx),
                InputEvent::Blurred => {}
            },
        );
        field.update(cx, |field, _| field.focus(window));
        self.palette = Some(Palette {
            input: field,
            results: Vec::new(),
            _subscription: subscription,
        });
        self.search_palette(cx);
        self.list(views::overlays::PALETTE_LIST, cx).cursor = Some(0);
    }

    fn search_palette(&mut self, cx: &mut Context<Self>) {
        let role = self.role();
        if let Some(palette) = &mut self.palette {
            let query = palette.input.read(cx).value().to_owned();
            palette.results = overlay::search(&overlay::entries(role), &query);
        }
    }

    /// Run the palette's entry at result `row` (the cursor's by default).
    pub fn run_palette(&mut self, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let row = row.or_else(|| self.list(views::overlays::PALETTE_LIST, cx).cursor);
        let action = self.palette.as_ref().and_then(|palette| {
            let index = *palette.results.get(row?)?;
            overlay::entries(self.role())
                .into_iter()
                .nth(index)
                .map(|entry| entry.action)
        });
        self.close_overlay(window, cx);
        if let Some(action) = action {
            window.dispatch_action(action, cx);
        }
    }

    pub fn open_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let overlay = Overlay::sheet("help", px(440.0), views::overlays::help, cx);
        self.open_overlay(overlay, window, cx);
    }

    pub fn open_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let overlay = Overlay::popover(
            "more",
            px(240.0),
            self.more_anchor.clone(),
            overlay::Align::Left,
            views::overlays::more,
            cx,
        );
        self.open_overlay(overlay, window, cx);
        // The menu's list, inside the overlay, takes the keys.
        let nav = self.list(views::overlays::MORE_LIST, cx);
        nav.cursor = Some(0);
        nav.reveal(0);
        window.focus(&nav.focus);
    }

    /// The navbar's menu: the controls a narrow window folds into it
    /// (notifications, settings, alarm sound, HUD, appearance). Nothing
    /// while they are on the navbar.
    pub fn open_nav_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.nav_fit.folds_controls() {
            return;
        }
        let overlay = Overlay::popover(
            views::navbar::MENU,
            views::navbar::MENU_WIDTH,
            self.menu_anchor.clone(),
            overlay::Align::Right,
            views::navbar::menu,
            cx,
        );
        self.open_overlay(overlay, window, cx);
        let nav = self.list(views::navbar::MENU, cx);
        nav.cursor = Some(0);
        nav.reveal(0);
        window.focus(&nav.focus);
    }

    // ── Selection ─────────────────────────────────────────────────────────

    /// Open tag `id` in the Tags page's detail panel.
    pub fn select(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.selected != Some(id) {
            self.write_result = None;
            self.inputs
                .write
                .update(cx, |field, cx| field.set_text("", cx));
        }
        self.selected = Some(id);
        views::tag_detail::fetch_open(self);
        cx.notify();
    }

    /// Show one tag on the Tags page, with the filter cleared so that the
    /// list row is the tag's position.
    pub fn open_tag(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs
            .filter
            .update(cx, |field, cx| field.set_text("", cx));
        self.show(Page::Tags, window, cx);
        self.select(id, cx);
        if let Some(row) = self.store.position(id) {
            let nav = self.list(views::tags::LIST, cx);
            nav.select(row);
            window.focus(&nav.focus);
        }
    }

    /// Tags matching the Tags page's filter, as positions in the store;
    /// kept by the store until the tag list changes.
    pub fn visible_tags(&self, cx: &gpui::App) -> Rc<[usize]> {
        self.store.filter(self.inputs.filter.read(cx).value())
    }

    pub fn toggle_trend(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.trend.remove(&id) {
            self.trend.insert(id);
        }
        self.sync_trend(false);
        cx.notify();
    }

    pub fn set_range(&mut self, range: &'static str, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.sync_trend(true);
        }
        cx.notify();
    }

    /// Keep a day of history only for the tags on the Trends chart and on
    /// the shown mimic's trend widgets (the others keep the short stretch
    /// the sparklines and faceplates draw), and fetch history for the tags
    /// that need it: the newly kept ones, or every trended one (`all`)
    /// after a new tag list or range.
    pub fn sync_trend(&mut self, all: bool) {
        let long: BTreeSet<i64> = self.trend.union(&self.mimic_trend).copied().collect();
        let added = self.store.keep_long(&long);
        if self.stress.is_some() {
            return;
        }
        let keys = |ids: &mut dyn Iterator<Item = i64>| -> Vec<String> {
            let mut keys: Vec<String> = ids
                .filter_map(|id| self.store.get(id))
                .map(|tag| tag.info.key.clone())
                .collect();
            keys.sort();
            keys.dedup();
            keys
        };
        let trend = if all {
            keys(&mut self.trend.iter().copied())
        } else {
            keys(&mut added.iter().copied().filter(|id| self.trend.contains(id)))
        };
        let mimic = keys(&mut added.iter().copied().filter(|id| !self.trend.contains(id)));
        for (range, keys) in [
            (history_range(self.range), trend),
            (MIMIC_HISTORY_RANGE, mimic),
        ] {
            if !keys.is_empty() {
                self.send(Command::History {
                    range: range.to_owned(),
                    keys,
                });
            }
        }
    }

    /// The shown mimic screen's trend widgets draw these tags: keep their
    /// history long (see [`Self::sync_trend`]).
    pub fn set_mimic_trend(&mut self, tags: BTreeSet<i64>) {
        if self.mimic_trend != tags {
            self.mimic_trend = tags;
            self.sync_trend(false);
        }
    }

    /// Once the console shows live data (signed in, the link live, the tag
    /// list and history loaded; a stress run's plant), create the file
    /// `VOLTRUS_NATIVE_READY_FILE` names, if set: the screenshot script
    /// waits for it instead of a fixed time.
    fn signal_ready(&self) {
        static READY: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        static SIGNALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(path) = READY
            .get_or_init(|| std::env::var_os("VOLTRUS_NATIVE_READY_FILE").map(Into::into))
            .as_ref()
        else {
            return;
        };
        let ready = self.phase == Phase::Console
            && self.link == Link::Live
            && !self.store.tags.is_empty()
            && (self.history_loaded || self.stress.is_some());
        if ready
            && !SIGNALLED.swap(true, std::sync::atomic::Ordering::SeqCst)
            && let Err(error) = std::fs::write(path, b"ready\n")
        {
            eprintln!("voltrus-native: cannot write {}: {error}", path.display());
        }
    }

    /// The user pressed a key, clicked or scrolled: the runtime reports it
    /// (throttled) while the session has an idle timeout.
    pub fn note_activity(&self) {
        if self.user.is_some() && self.stress.is_none() {
            self.send(Command::Activity);
        }
    }

    // ── Commands to the server ────────────────────────────────────────────

    /// Enter in the write field: the write dialog's mode decides how the
    /// value goes (`views::tag_write`). The field writes only from its
    /// dialog, which each opening starts empty.
    pub fn write_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_is("tag-write") {
            views::tag_write::submit(self, window, cx);
        }
    }

    pub fn acknowledge(&mut self, alarm: i64) {
        self.send(Command::Acknowledge(alarm));
    }

    pub fn acknowledge_all(&mut self) {
        self.send(Command::AcknowledgeAll);
    }

    /// Shelve `alarm` for `seconds` with the operator's `reason`.
    pub fn shelve(&mut self, alarm: i64, seconds: u64, reason: String) {
        self.send(Command::Shelve {
            alarm,
            seconds,
            reason,
        });
    }

    pub fn unshelve(&mut self, alarm: i64) {
        self.send(Command::Unshelve(alarm));
    }

    /// The window closes or the console quits: report a stress run, stop
    /// the runtime, which signs the session out of the server first.
    /// Quitting waits while the Designer has unsaved edits: the dialog
    /// asks first (and quits once answered). Whether it waits.
    pub fn holds_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        views::mimic::editor::holds(self, views::mimic::editor::Leave::Quit, window, cx)
    }

    /// Start what quitting does, off the window, and return at once: report
    /// a stress run, sign the session out of the server while Studio saves
    /// the open project to its files and then tells its runtime to stop.
    /// [`finish_quit`] waits for it (bounded) when the app quits, after the
    /// windows are hidden. Only the first call does it.
    pub fn shutdown(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        let deadline = quit_started() + QUIT_DEADLINE;
        if let Some(report) = self.stress_report() {
            println!("{report}");
            self.write_report(&report);
        }
        let runtime = self.runtime.clone();
        let project = studio::take_for_quit(self);
        let (project_done, project_rx) = std::sync::mpsc::channel();
        let (done, done_rx) = std::sync::mpsc::channel();
        let waits_for_project = project.is_some();
        let work = std::thread::Builder::new()
            .name("quit".into())
            .spawn(move || {
                std::thread::scope(|scope| {
                    if let Some(project) = project {
                        scope.spawn(move || {
                            if let Err(error) = project.save() {
                                eprintln!("voltrus-native: studio: {error}");
                            }
                            // After the save: the runtime stops.
                            project.stop_until(deadline);
                            let _ = project_done.send(());
                        });
                    }
                    runtime.shutdown(deadline.saturating_duration_since(Instant::now()));
                });
                let _ = done.send(());
            });
        match work {
            Ok(_) => {
                if let Ok(mut slot) = QUIT_WORK.lock() {
                    *slot = Some(QuitWork {
                        project: waits_for_project.then_some(project_rx),
                        done: done_rx,
                    });
                }
            }
            Err(error) => eprintln!("voltrus-native: could not start quitting: {error}"),
        }
    }

    /// Quit: the window goes at once, the rest of [`Console::shutdown`]
    /// finishes before the process exits ([`finish_quit`]).
    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        quit_started();
        // Off the screen first. On macOS `cx.quit()` runs `terminate:`,
        // and so [`finish_quit`], before AppKit gets to close a removed
        // window: without this the window stayed up, frozen, until the
        // sign-out and the Studio save were done.
        cx.hide();
        self.shutdown();
        window.remove_window();
        cx.quit();
    }

    // ── Stress test ───────────────────────────────────────────────────────

    /// Feed a synthetic plant through the runtime (no server) and measure.
    /// `launched` runs come from the command line and quit when they end.
    pub fn start_stress(
        &mut self,
        plan: StressPlan,
        launched: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Counting starts afresh; the frames until the synthetic session
        // shows and every page is warmed are the warm-up, reported apart.
        let mut meter = self.meter.borrow_mut();
        meter.reset();
        meter.set_warming(true);
        drop(meter);
        self.send(Command::Stress(plan.options));
        // The ticker's alarm refresh would only report "not signed in".
        self.alarms_error = None;
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive =
                    this.update_in(cx, |console, window, cx| console.stress_tick(window, cx));
                if alive.is_err() {
                    break;
                }
            }
        });
        let now = Instant::now();
        self.stress = Some(StressRun {
            plan,
            started: now,
            applied: 0,
            last_switch: now,
            quit_when_done: launched,
            _task: task,
        });
        self.set_hud(true, cx);
        cx.notify();
    }

    fn stress_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &mut self.stress else {
            return;
        };
        let now = Instant::now();
        if run
            .plan
            .stop_after
            .is_some_and(|after| now.duration_since(run.started) >= after)
        {
            let quit = run.quit_when_done;
            self.finish_stress(cx);
            if quit {
                self.send(Command::Shutdown);
                cx.quit();
            } else {
                self.sign_out(window, cx);
            }
            return;
        }
        if self.phase == Phase::Console
            && self.overlay.is_none()
            && run
                .plan
                .switch_every
                .is_some_and(|every| now.duration_since(run.last_switch) >= every)
        {
            run.last_switch = now;
            let position = pages::PAGES
                .iter()
                .position(|spec| spec.page == self.page)
                .unwrap_or(0);
            let next = pages::PAGES[(position + 1) % pages::PAGES.len()].page;
            self.show(next, window, cx);
        }
    }

    /// The running stress test's figures so far.
    pub fn stress_report(&self) -> Option<Report> {
        let run = self.stress.as_ref()?;
        let meter = self.meter.borrow();
        let (interval, cpu) = meter.stats.whole_run();
        Some(Report {
            duration: run.started.elapsed(),
            tags: run.plan.options.tags,
            rate: run.plan.options.rate,
            applied: run.applied,
            frames: meter.stats.total,
            expected: meter.stats.expected,
            dropped: meter.stats.dropped,
            refresh_ms: meter.stats.refresh_ms(),
            interval,
            cpu,
            switches: meter.switches.len(),
            switch: meter.switch_spread(),
            peak_rss_bytes: perf::peak_rss_bytes(),
            mode: if run.plan.options.profile {
                "profile"
            } else {
                "stress"
            },
            refresh_source: meter.stats.refresh_source(),
            built_60: meter.stats.built_within(1000.0 / 60.0),
            built_120: meter.stats.built_within(1000.0 / 120.0),
            apply: meter.apply_spread(),
            warm_up: meter.warm_up(),
            pages: meter.page_figures(),
            phases: meter.phases(),
            late: meter.late_starts(),
            on_next_vsync: meter.stats.on_next_vsync(),
            stalls: meter.stalls(),
            slowest: meter.slowest(),
        })
    }

    fn write_report(&self, report: &Report) {
        let Some(path) = self
            .stress
            .as_ref()
            .and_then(|run| run.plan.report.as_ref())
        else {
            return;
        };
        if let Err(error) = std::fs::write(path, report.to_string()) {
            eprintln!(
                "voltrus-native: could not write the stress report to {}: {error}",
                path.display()
            );
        }
    }

    /// End the stress run: print and keep its report, stop the feed.
    pub fn finish_stress(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.stress_report() else {
            return;
        };
        println!("{report}");
        self.write_report(&report);
        self.last_report = Some(report);
        self.stress = None;
        cx.notify();
    }

    // ── Appearance, HUD and toasts ────────────────────────────────────────

    /// ⇧⌘L: the other brightness, in the theme chosen for it, kept on the
    /// server (see `shell::toggle_appearance`).
    pub fn toggle_appearance(&mut self, cx: &mut Context<Self>) {
        shell::toggle_appearance(self, cx);
    }

    /// Show or hide the performance HUD. While shown it redraws its own
    /// view a few times a second; hidden, it costs nothing.
    pub fn set_hud(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.hud = shown;
        self.hud_task = shown.then(|| {
            let hud = self.views.hud.clone();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor().timer(HUD_REFRESH).await;
                    if hud.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }

    pub fn show_toast(
        &mut self,
        message: impl Into<SharedString>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.toast_seq += 1;
        let id = self.toast_seq;
        if self.toasts.len() == MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            message: message.into(),
            error,
            id,
            shown_at: Instant::now(),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |console, cx| {
                let before = console.toasts.len();
                console.toasts.retain(|toast| toast.id != id);
                if console.toasts.len() != before {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Open alarms nobody has acknowledged yet: the Alarms tab's badge.
    pub fn unacknowledged(&self) -> usize {
        self.alarms
            .iter()
            .filter(|alarm| !is_shelved(alarm) && alarm.acknowledged_at.is_none())
            .count()
    }
}

pub fn is_shelved(alarm: &Alarm) -> bool {
    alarm.state == "shelved"
        || alarm
            .shelved_until
            .is_some_and(|until| until > time_now_secs())
}

pub fn severity_rank(severity: &str) -> u8 {
    match severity.to_ascii_lowercase().as_str() {
        "critical" => 0,
        "high" | "major" => 1,
        "warning" | "medium" => 2,
        _ => 3,
    }
}

pub fn time_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}
