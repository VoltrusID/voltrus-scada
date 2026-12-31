//! Studio (docs/studio.md): the console as the engineering workstation. A
//! project folder is opened or created from the sign-in card (or
//! `--project <folder>`); its runtime, the bundled `voltrus` server run as
//! a child of the console in `<folder>/.voltrus`, starts by itself, and the
//! console signs in to it through local station mode (`console::station`)
//! with the runtime's own admin account. The Project page
//! (`views::studio`) saves the runtime back to the files, reloads them,
//! switches *Simulate devices* and deploys to a server with a reviewed plan.
//! Closing the project or quitting saves the files and stops the runtime.
//!
//! The runtime work (`station init`, loading the files, starting and
//! stopping the server, `project export`) runs off the UI thread
//! (`voltrus_scada_native::studio`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, PathPromptOptions, Window};
use serde::{Deserialize, Serialize};
use voltrus_scada_native::studio::{self, Cancel, Prepared, Project, Runtime};
use voltrus_scada_native::{connect, sandbox};

use super::{Console, Page, station};

/// Whether a project is open: the Project page is offered only then
/// (`pages::opens` has no console at hand).
#[cfg(not(test))]
static OPEN: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

#[cfg(not(test))]
fn set_open(open: bool) {
    OPEN.store(open, Ordering::Relaxed);
}

// Tests run side by side on threads of one process: each test's console
// keeps its own flag.
#[cfg(test)]
thread_local! {
    static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub fn is_open() -> bool {
    OPEN.with(std::cell::Cell::get)
}

#[cfg(test)]
fn set_open(open: bool) {
    OPEN.with(|flag| flag.set(open));
}

/// How many recent projects the sign-in card lists.
const RECENT: usize = 5;
const PREFS: &str = "studio.toml";

/// Studio's state in the console.
#[derive(Default)]
pub struct Studio {
    /// The server Studio runs (`studio::server`).
    pub server: Option<PathBuf>,
    /// The open project, while one is.
    pub open: Option<Open>,
    /// What runs now (starting, saving, reloading, stopping), for the card
    /// and the Project page.
    pub work: Option<String>,
    /// A project closing: its files being saved, then its runtime stopped.
    pub closing: Option<Closing>,
    /// The project whose files the last close could not save: the sign-in
    /// card offers to open it again (its runtime kept the changes).
    pub reopen: Option<PathBuf>,
    /// Why the last Studio action failed.
    pub error: Option<String>,
    /// What the last action did (saved, loaded), for the Project page.
    pub notice: Option<String>,
    /// Recently opened project folders, newest first.
    pub recent: Vec<PathBuf>,
    /// The bookmarks of `recent` in the App Sandbox (`sandbox`).
    bookmarks: BTreeMap<PathBuf, String>,
    /// The station directory before a project took its place.
    station_dir: Option<PathBuf>,
    /// The open project's last inspection, or why it failed.
    pub inspection: Option<Result<studio::Inspection, String>>,
    /// An inspection runs.
    pub inspecting: bool,
    /// Voltrus Connect and the Pro features it unlocks.
    pub pro: Pro,
}

/// Studio's Pro side (docs/studio.md#licence-fit): the Voltrus Connect
/// account and what the console says it may use (Tools Pro / Team, the AI
/// rules), the assistant's answers per finding and the alarm report.
#[derive(Default)]
pub struct Pro {
    /// A sign-in waiting for the browser's redirect.
    pub pending: Option<connect::Pending>,
    /// Where the redirect arrives on Linux and Windows while a sign-in waits.
    pub handoff: Option<connect::Handoff>,
    /// The access token of the signed-in account (refresh token saved).
    pub access: Option<String>,
    /// What `GET /api/connect/ai/status` said.
    pub status: Option<connect::AiStatus>,
    /// What runs now.
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    /// The assistant's answer per finding (`rule|at`).
    pub answers: std::collections::HashMap<String, Result<connect::Answer, String>>,
    /// The alarm report, once loaded.
    pub report: Option<Result<Vec<voltrus_scada_native::api::AlarmAnalyticsEntry>, String>>,
}

impl Pro {
    /// Pro features are on: signed in, entitled.
    pub fn unlocked(&self) -> bool {
        self.access.is_some() && self.status.as_ref().is_some_and(connect::AiStatus::pro)
    }
}

static OPEN_URLS: std::sync::OnceLock<(
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
)> = std::sync::OnceLock::new();

fn open_urls() -> &'static (
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
) {
    OPEN_URLS.get_or_init(|| async_channel::bounded(8))
}

/// `Application::on_open_urls`: queue each URL for the console.
pub fn deliver_urls(urls: Vec<String>) {
    for url in urls {
        let _ = open_urls().0.try_send(url);
    }
}

/// The console's listener for opened URLs (the Connect sign-in redirect).
pub fn listen_for_urls(cx: &mut Context<Console>) -> gpui::Task<()> {
    let urls = open_urls().1.clone();
    cx.spawn(async move |this, cx| {
        while let Ok(url) = urls.recv().await {
            if this
                .update(cx, |console, cx| {
                    super::views::studio::on_open_url(console, &url, cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
}

/// A project closing (`close`): what it does now, since when, and the
/// switch that stops it (*Force close*).
pub struct Closing {
    pub name: String,
    pub step: CloseStep,
    pub since: Instant,
    pub cancel: Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStep {
    /// `voltrus project export`, at most [`studio::SAVE_LIMIT`].
    Saving,
    /// The runtime asked to stop, killed after its grace period.
    Stopping,
}

/// How long a close runs before the sign-in card offers *Force close*.
pub const FORCE_AFTER: Duration = Duration::from_secs(5);

impl Closing {
    /// What the card says, with the seconds once it takes a while.
    pub fn text(&self) -> String {
        let seconds = self.since.elapsed().as_secs();
        let step = match self.step {
            CloseStep::Saving => format!("Saving {} to its files…", self.name),
            CloseStep::Stopping => format!("Stopping {}'s runtime…", self.name),
        };
        if seconds >= 3 {
            format!("{step} {seconds} s")
        } else {
            step
        }
    }

    /// *Force close* is offered.
    pub fn forceable(&self) -> bool {
        !self.cancel.is_cancelled() && self.since.elapsed() >= FORCE_AFTER
    }
}

/// An open project and its runtime.
pub struct Open {
    pub project: Project,
    /// *Simulate devices* is on in the runtime.
    pub simulate: bool,
    /// What the last start did with the files.
    pub prepared: Option<Prepared>,
    runtime: Option<Runtime>,
}

#[derive(Default, Serialize, Deserialize)]
struct Prefs {
    #[serde(default)]
    recent: Vec<PathBuf>,
    /// In the App Sandbox, the bookmark that opens each recent folder again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    bookmarks: BTreeMap<PathBuf, String>,
}

fn prefs_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("voltrus-native").join(PREFS))
}

impl Studio {
    pub fn new() -> Self {
        let Prefs {
            recent,
            mut bookmarks,
        } = prefs_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str::<Prefs>(&text).ok())
            .unwrap_or_default();
        let mut opened = BTreeMap::new();
        let recent = recent
            .into_iter()
            .map(|path| {
                // Access to the folder first, or its manifest cannot be seen.
                let Some(bookmark) = bookmarks.remove(&path) else {
                    return path;
                };
                let path = sandbox::resolve(&bookmark).unwrap_or(path);
                opened.insert(path.clone(), bookmark);
                path
            })
            .filter(|path| path.join(studio::MANIFEST).is_file())
            .take(RECENT)
            .collect();
        Self {
            server: studio::server(),
            recent,
            bookmarks: opened,
            ..Self::default()
        }
    }

    /// Whether this computer can run a project: the server is beside the
    /// console (or named by `VOLTRUS_STUDIO_SERVER`).
    pub fn available(&self) -> bool {
        self.server.is_some()
    }

    fn remember(&mut self, root: &Path) {
        self.recent.retain(|path| path != root);
        self.recent.insert(0, root.to_owned());
        self.recent.truncate(RECENT);
        if sandbox::active()
            && let Some(bookmark) = sandbox::bookmark(root)
        {
            self.bookmarks.insert(root.to_owned(), bookmark);
        }
        let recent = &self.recent;
        self.bookmarks.retain(|path, _| recent.contains(path));
        let Some(path) = prefs_path() else {
            return;
        };
        let prefs = Prefs {
            recent: self.recent.clone(),
            bookmarks: self.bookmarks.clone(),
        };
        if let (Some(dir), Ok(text)) = (path.parent(), toml::to_string(&prefs)) {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(path, text);
        }
    }
}

/// The sign-in card's *New project…*: a folder picked in the save panel
/// becomes a project, then opens.
pub fn new_project(_: &mut Console, cx: &mut Context<Console>) {
    let directory = dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let prompt = cx.prompt_for_new_path(&directory, Some("my-plant"));
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(root))) = prompt.await {
            let _ = this.update(cx, |console, cx| create(console, root, cx));
        }
    })
    .detach();
}

/// The sign-in card's *New project from manuals…*: a new project, opened on
/// the From manuals page (Spec → SCADA, `views::manuals`).
pub fn new_project_from_manuals(_: &mut Console, cx: &mut Context<Console>) {
    let directory = dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let prompt = cx.prompt_for_new_path(&directory, Some("my-plant"));
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(root))) = prompt.await {
            let _ = this.update(cx, |console, cx| {
                console.pending_page = Some(Page::Manuals);
                create(console, root, cx);
                if console.studio.work.is_none() {
                    // Refused (a project is already there): no page to open.
                    console.pending_page = None;
                }
            });
        }
    })
    .detach();
}

/// The sign-in card's *Open project…*: a folder with a `project.yaml`.
pub fn open_project(_: &mut Console, cx: &mut Context<Console>) {
    let prompt = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open project".into()),
    });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(mut paths))) = prompt.await
            && let Some(root) = paths.pop()
        {
            let _ = this.update(cx, |console, cx| open_path(console, root, cx));
        }
    })
    .detach();
}

/// Start a project in `root` and open it.
pub fn create(console: &mut Console, root: PathBuf, cx: &mut Context<Console>) {
    match Project::create(&root) {
        Ok(project) => start(console, project, false, cx),
        Err(error) => fail(console, error, cx),
    }
}

/// Open the project in `root` (a recent one, `--project`, the picker).
pub fn open_path(console: &mut Console, root: PathBuf, cx: &mut Context<Console>) {
    match Project::open(&root) {
        Ok(project) => {
            // *Simulate devices* stays as the project was last left.
            let simulate = std::fs::read_to_string(project.config_path())
                .is_ok_and(|config| studio::simulation_on(&config));
            start(console, project, simulate, cx);
        }
        Err(error) => fail(console, error, cx),
    }
}

fn fail(console: &mut Console, error: String, cx: &mut Context<Console>) {
    eprintln!("voltrus-native: studio: {error}");
    console.studio.work = None;
    console.studio.error = Some(error);
    cx.notify();
}

/// Prepare the project's runtime and start it, off the UI thread, then
/// sign in to it in local station mode.
fn start(console: &mut Console, project: Project, simulate: bool, cx: &mut Context<Console>) {
    let Some(server) = console.studio.server.clone() else {
        fail(
            console,
            "Studio needs the Voltrus SCADA server beside the console (the app carries it); \
             set VOLTRUS_STUDIO_SERVER to a voltrus binary when running from a build."
                .into(),
            cx,
        );
        return;
    };
    if console.studio.work.is_some() {
        return;
    }
    if console.studio.open.is_some() {
        fail(console, "Close the open project first.".into(), cx);
        return;
    }
    console.studio.error = None;
    console.studio.reopen = None;
    console.studio.notice = None;
    console.studio.work = Some(format!("Starting {}…", project.name()));
    console.studio.remember(&project.root);
    cx.notify();
    cx.spawn(async move |this, cx| {
        let started = cx
            .background_executor()
            .spawn(async move {
                let prepared = studio::prepare(&server, &project, simulate)?;
                let runtime = Runtime::spawn(&server, &project)?;
                Ok::<_, String>((project, prepared, runtime))
            })
            .await;
        let _ = this.update(cx, |console, cx| match started {
            Ok((project, prepared, runtime)) => {
                eprintln!(
                    "voltrus-native: studio: opened {} (files {})",
                    project.root.display(),
                    if prepared.loaded {
                        "loaded"
                    } else {
                        "unchanged"
                    }
                );
                console.studio.work = None;
                console.studio.notice = prepared.backup.as_ref().map(|backup| {
                    format!(
                        "The files changed since the runtime last had them, so they were loaded. \
                         What the runtime held before is saved in {}.",
                        backup.display()
                    )
                });
                if console.studio.open.is_none() && console.studio.station_dir.is_none() {
                    console.studio.station_dir = console.station.dir.clone();
                }
                console.station.dir = Some(project.runtime_dir());
                console.studio.open = Some(Open {
                    project,
                    simulate,
                    prepared: Some(prepared),
                    runtime: Some(runtime),
                });
                set_open(true);
                // The Project page, unless the command line asked for another.
                console.pending_page.get_or_insert(Page::Project);
                station::open(console, cx);
                inspect(console, cx);
            }
            Err(error) => fail(console, error, cx),
        });
    })
    .detach();
}

/// Close the open project: its files are saved (at most
/// [`studio::SAVE_LIMIT`]), the session ends and the runtime stops (at
/// most its grace period), off the UI thread, with the step and the time on
/// the sign-in card and *Force close* after [`FORCE_AFTER`]; then `next`
/// opens, or the sign-in card shows. Files that could not be saved are
/// said, and the card offers to open the project again: its runtime keeps
/// the changes.
pub fn close(
    console: &mut Console,
    next: Option<(Project, bool)>,
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    if console.studio.open.is_none() || console.studio.work.is_some() {
        return;
    }
    // Unsaved Designer edits ask first (Save, Discard, Cancel); closing
    // again after that goes ahead.
    if super::views::mimic::editor::holds(
        console,
        super::views::mimic::editor::Leave::SignOut,
        window,
        cx,
    ) {
        return;
    }
    let Some(open) = console.studio.open.take() else {
        return;
    };
    set_open(false);
    let cancel = Cancel::new();
    let closing = Closing {
        name: open.project.name(),
        step: CloseStep::Saving,
        since: Instant::now(),
        cancel: cancel.clone(),
    };
    console.studio.inspection = None;
    console.studio.error = None;
    console.studio.reopen = None;
    console.studio.work = Some(closing.text());
    console.studio.closing = Some(closing);
    console.studio.notice = None;
    // The session ends before the runtime does (sign-out also leaves local
    // station mode).
    console.sign_out(window, cx);
    console.station.dir = console.studio.station_dir.take();
    station::leave(console, cx);
    tick_closing(cx);
    let server = console.studio.server.clone();
    cx.spawn(async move |this, cx| {
        let root = open.project.root.clone();
        let saving = cancel.clone();
        let (saved, open) = cx
            .background_executor()
            .spawn(async move {
                let saved = save_files(server.as_deref(), &open, Some(&saving));
                (saved, open)
            })
            .await;
        let _ = this.update(cx, |console, cx| {
            if let Some(closing) = &mut console.studio.closing {
                closing.step = CloseStep::Stopping;
                console.studio.work = Some(closing.text());
            }
            cx.notify();
        });
        cx.background_executor()
            .spawn(async move { stop_runtime(open, Some(&cancel)) })
            .await;
        let _ = this.update(cx, |console, cx| {
            let closing = console.studio.closing.take();
            console.studio.work = None;
            if let Err(error) = saved {
                let name = closing.map(|closing| closing.name).unwrap_or_default();
                eprintln!("voltrus-native: studio: closing {name}: {error}");
                console.studio.error = Some(unsaved(&name, &error));
                console.studio.reopen = Some(root);
                cx.notify();
                // A restart does not go on over files it could not save.
                return;
            }
            match next {
                Some((project, simulate)) => start(console, project, simulate, cx),
                None => cx.notify(),
            }
        });
    })
    .detach();
}

/// Why a close left the files as they were, and what to do.
fn unsaved(name: &str, error: &str) -> String {
    format!(
        "{name} is closed, but its files were not saved: {error}. \
         Its runtime keeps the changes: open {name} again and use Save to files."
    )
}

/// While a project closes, its step and time on the card, once a second.
fn tick_closing(cx: &mut Context<Console>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let going = this
                .update(cx, |console, cx| {
                    let Some(closing) = &console.studio.closing else {
                        return false;
                    };
                    console.studio.work = Some(closing.text());
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !going {
                break;
            }
        }
    })
    .detach();
}

/// *Force close*: the save and the runtime's grace period stop at once.
pub fn force_close(console: &mut Console, cx: &mut Context<Console>) {
    if let Some(closing) = &console.studio.closing {
        closing.cancel.cancel();
        cx.notify();
    }
}

/// The sign-in card's *Open again* after a close that could not save.
pub fn reopen(console: &mut Console, cx: &mut Context<Console>) {
    if let Some(root) = console.studio.reopen.take() {
        open_path(console, root, cx);
    }
}

/// Save the open project's files, blocking: at most
/// [`studio::SAVE_LIMIT`], and until `cancel`.
fn save_files(server: Option<&Path>, open: &Open, cancel: Option<&Cancel>) -> Result<(), String> {
    match server {
        Some(server) => {
            studio::save_within(server, &open.project, studio::SAVE_LIMIT, cancel).map(|_| ())
        }
        None => Ok(()),
    }
}

/// Stop the project's runtime, blocking: at most its grace period, and
/// until `cancel`.
fn stop_runtime(mut open: Open, cancel: Option<&Cancel>) {
    if let Some(mut runtime) = open.runtime.take() {
        runtime.stop_within(cancel);
    }
}

/// The open project of a console that quits, taken off it: saved, then
/// stopped, off the window ([`Console::shutdown`]).
pub struct Quitting {
    server: Option<PathBuf>,
    open: Open,
}

impl Quitting {
    /// Save the project to its files, blocking (at most [`studio::SAVE_LIMIT`]).
    pub fn save(&self) -> Result<(), String> {
        save_files(self.server.as_deref(), &self.open, None)
    }

    /// Tell the runtime to stop and wait for it until `deadline` at most
    /// (`studio::Runtime::stop_until`): a runtime still saving finishes on
    /// its own after the console is gone.
    pub fn stop_until(mut self, deadline: Instant) {
        if let Some(mut runtime) = self.open.runtime.take() {
            runtime.stop_until(deadline);
        }
    }
}

/// The console quits: its open project, to save and stop.
pub fn take_for_quit(console: &mut Console) -> Option<Quitting> {
    let open = console.studio.open.take()?;
    set_open(false);
    Some(Quitting {
        server: console.studio.server.clone(),
        open,
    })
}

/// The Project page's *Save to files*: the runtime written to the folder.
pub fn save(console: &mut Console, cx: &mut Context<Console>) {
    let (Some(server), Some(open)) = (console.studio.server.clone(), &console.studio.open) else {
        return;
    };
    if console.studio.work.is_some() {
        return;
    }
    let project = open.project.clone();
    console.studio.work = Some("Saving to files…".into());
    console.studio.error = None;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let saved = cx
            .background_executor()
            .spawn(async move { studio::save(&server, &project).map(|saved| (saved, project)) })
            .await;
        let _ = this.update(cx, |console, cx| {
            console.studio.work = None;
            match saved {
                Ok((saved, project)) => {
                    inspect(console, cx);
                    console.studio.notice = Some(if saved.changed {
                        format!("Saved to {}.", project.root.display())
                    } else {
                        "The files already match the runtime.".to_owned()
                    });
                }
                Err(error) => console.studio.error = Some(error),
            }
            cx.notify();
        });
    })
    .detach();
}

/// Restart the runtime with `simulate`, or (`reload`) after the files
/// changed outside: the session ends, the runtime stops, starts again
/// (loading the files when they changed) and the console signs in again.
pub fn restart(
    console: &mut Console,
    simulate: bool,
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    let Some(open) = &console.studio.open else {
        return;
    };
    let project = open.project.clone();
    close(console, Some((project, simulate)), window, cx);
}

/// The Project page's *Simulate devices* switch.
pub fn toggle_simulation(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) {
    let Some(open) = &console.studio.open else {
        return;
    };
    let simulate = !open.simulate;
    restart(console, simulate, window, cx);
}

/// The open project's runtime stopped by itself: say so (called while the
/// Project page draws).
pub fn check_runtime(console: &mut Console, _: &mut Context<Console>) {
    let Some(open) = &mut console.studio.open else {
        return;
    };
    if let Some(status) = open.runtime.as_mut().and_then(Runtime::exited) {
        open.runtime = None;
        let log = open.project.runtime_dir().join("logs").join("voltrus.log");
        console.studio.error = Some(format!(
            "The project's runtime stopped ({status}); see {}. Reopen the project to start it again.",
            log.display()
        ));
    }
}

/// Open the project named on the command line once the window is up.
pub fn launch(console: &mut Console, root: PathBuf, _: &mut Window, cx: &mut Context<Console>) {
    if root.join(studio::MANIFEST).is_file() {
        open_path(console, root, cx);
    } else {
        create(console, root, cx);
    }
}

/// Run the project's inspections (`voltrus project inspect`) off the UI
/// thread: the files with the playbook, and the runtime's facts.
pub fn inspect(console: &mut Console, cx: &mut Context<Console>) {
    let (Some(server), Some(open)) = (console.studio.server.clone(), &console.studio.open) else {
        return;
    };
    if console.studio.inspecting {
        return;
    }
    let project = open.project.clone();
    console.studio.inspecting = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_executor()
            .spawn(async move { studio::inspect(&server, &project).map(|i| (i, project)) })
            .await;
        let _ = this.update(cx, |console, cx| {
            console.studio.inspecting = false;
            // Not for a project closed meanwhile.
            let current = console
                .studio
                .open
                .as_ref()
                .map(|open| open.project.root.clone());
            console.studio.inspection = match result {
                Ok((inspection, project)) if current.as_ref() == Some(&project.root) => {
                    Some(Ok(inspection))
                }
                Ok(_) => return,
                Err(error) => Some(Err(error)),
            };
            cx.notify();
        });
    })
    .detach();
}

/// Suppress a finding with the engineer's reason, then inspect again.
pub fn suppress(
    console: &mut Console,
    rule: &str,
    at: &str,
    reason: &str,
    cx: &mut Context<Console>,
) -> Result<(), String> {
    let Some(open) = &console.studio.open else {
        return Ok(());
    };
    studio::suppress(&open.project, rule, at, reason)?;
    inspect(console, cx);
    Ok(())
}

/// A project open in the console as Studio opens one, without its runtime
/// (tests): the Project page shows next.
#[cfg(test)]
pub(crate) fn open_without_runtime(console: &mut Console, project: Project) {
    console.studio.open = Some(Open {
        project,
        simulate: false,
        prepared: None,
        runtime: None,
    });
    set_open(true);
    console.pending_page = Some(Page::Project);
}
