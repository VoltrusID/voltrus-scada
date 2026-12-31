//! Local station mode: the console on the computer that runs the server as
//! a service signs in to it by itself, with the credential the server's
//! `voltrus station init` left in the station directory
//! (`voltrus_scada_native::station`). Until the server answers, the window
//! shows the station's state instead of the sign-in card
//! (`views::station`) and keeps asking; a session that ends is started
//! again. Signing out leaves the mode for the sign-in card, whose "Use this
//! station" comes back to it.
//!
//! On a computer with the server beside the console but no station yet,
//! the sign-in card offers to set one up: the server's `station init`,
//! `service install` and `service start`, run off the UI thread. A setup
//! that failed keeps its error and its button on the card. A station that
//! does not answer is asked about its service (`service status`): one not
//! installed (a setup that stopped after `station init`) offers to finish
//! the setup, a stopped one to start it; one still starting (the computer
//! has just started) is waited for, without an error.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Task, Window};
use serde::de::IgnoredAny;
use voltrus_scada_native::runtime::{Call, CallKey, Command, Reply};
use voltrus_scada_native::station::{self, Credential, Service, Step};

use super::{Console, Launch};

/// The scope of the health checks' keys (`Command::Public`).
pub const SCOPE: &str = "station";
const HEALTH: &str = "station.health";
/// A session that ends sooner than this after its sign-in is signed in
/// again after the back-off, not at once: a session the server keeps
/// ending must not turn into a stream of sign-ins.
const SHORT_SESSION: Duration = Duration::from_secs(60);
/// A locked account is tried again this long after the refusal, once its
/// lock has run out (the server locks for 15 minutes); a locked account's
/// refusal does not count as another failed attempt. Servers that answer a
/// lock like a wrong password ("…or too many attempts") get the same retry:
/// one wrong password per 16 minutes stays below any lock (failures count
/// for 15 minutes).
const LOCKED_RETRY: Duration = Duration::from_secs(16 * 60);
/// A service that is still starting after this long is shown as a server
/// that does not answer.
const STARTING_LIMIT: Duration = Duration::from_secs(5 * 60);

/// The station as the console knows it.
#[derive(Default)]
pub struct Station {
    /// The station directory, if this computer has one.
    pub dir: Option<PathBuf>,
    /// The server beside the console, which can set a station up.
    pub server: Option<PathBuf>,
    /// The directory holds a credential (`station.toml`), as last looked.
    pub available: bool,
    /// Local station mode, while in it.
    pub local: Option<Local>,
    /// Setting up this computer as a station, while it runs or once it
    /// failed.
    pub setup: Option<Setup>,
}

impl Station {
    pub fn new(launch: &Launch) -> Self {
        let mut station = Self {
            dir: launch.station_dir.clone(),
            server: launch.bundled_server.clone(),
            ..Self::default()
        };
        station.look();
        station
    }

    /// Look for the credential again.
    fn look(&mut self) {
        self.available = self.dir.as_deref().is_some_and(station::exists);
    }

    /// Whether the sign-in card offers to set this computer up: no station
    /// yet, or a setup that is running or failed (after `station init`
    /// made `station.toml`, the rest may still be missing).
    pub fn offers_setup(&self) -> bool {
        self.server.is_some()
            && self.dir.is_some()
            && self.local.is_none()
            && (!self.available || self.setup.is_some())
    }

    /// Whether the sign-in card offers to go back to the station.
    pub fn offers_return(&self) -> bool {
        self.available && self.local.is_none() && self.setup.is_none()
    }
}

/// Local station mode.
pub struct Local {
    pub dir: PathBuf,
    pub status: Status,
    /// Failed attempts in a row, for the back-off.
    failures: u32,
    /// Counts health checks: an answer to an older one is dropped.
    seq: i64,
    /// The credential the last health check read, for its sign-in.
    credential: Option<Credential>,
    /// The next attempt, while waiting for it.
    retry: Option<Task<()>>,
    /// The station's service as the bundled server last reported it while
    /// the station did not answer (`None` once it answers, or unknown).
    pub service: Option<Result<Service, String>>,
    /// Asking the bundled server about the service.
    querying: bool,
    /// Since when the service has been reported as starting.
    pub(in crate::console) starting_since: Option<Instant>,
    /// Finishing the setup or starting the service, while it runs or once
    /// it failed.
    pub fix: Option<Setup>,
    /// When the current session signed in.
    pub(in crate::console) live_since: Option<Instant>,
}

impl Local {
    /// Whether the operator may retry: an attempt waits for its timer, or
    /// the server refused the credential (no attempt until asked).
    pub fn idle(&self) -> bool {
        self.retry.is_some() || matches!(self.status, Status::Refused(_))
    }

    /// What an unanswered health check means ([`Status::Unreachable`]).
    pub fn silence(&self) -> Silence {
        // Without a readable `station.toml` waiting does not help.
        if self.credential.is_none() {
            return Silence::Failure;
        }
        match (&self.service, self.starting_since) {
            (None, _) if self.querying => Silence::Asking,
            (Some(Ok(Service::Starting)), Some(since)) if since.elapsed() < STARTING_LIMIT => {
                Silence::Starting
            }
            _ => Silence::Failure,
        }
    }
}

/// Why a station does not answer, as far as its service tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// Not known yet: the service is being asked about.
    Asking,
    /// The service is still starting: it will answer by itself.
    Starting,
    /// Something is wrong.
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Asking the server whether it is up.
    Connecting,
    /// The server answered; signing in with the station's credential.
    SigningIn,
    /// The last attempt failed: why, before the next one.
    Unreachable(String),
    /// The server refused the station's credential: why. Not tried again
    /// until the operator retries, as each refusal counts towards locking
    /// the account.
    Refused(String),
    /// Signed in.
    Live,
}

/// Setting up this computer as a station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setup {
    Running(Step),
    Failed(String),
}

/// Enter local station mode and start asking the server.
pub fn open(console: &mut Console, cx: &mut Context<Console>) {
    let Some(dir) = console.station.dir.clone() else {
        return;
    };
    console.error = None;
    console.station.local = Some(Local {
        dir,
        status: Status::Connecting,
        failures: 0,
        seq: 0,
        credential: None,
        retry: None,
        service: None,
        querying: false,
        starting_since: None,
        fix: None,
        live_since: None,
    });
    check(console, cx);
}

/// Leave local station mode for the sign-in card.
pub fn leave(console: &mut Console, cx: &mut Context<Console>) {
    console.station.local = None;
    console.station.look();
    cx.notify();
}

/// Retry now (the station screen's Retry), the back-off starting over;
/// after a refusal, once: `station.toml` is read again (`voltrus station
/// init` may have changed the password).
pub fn retry(console: &mut Console, cx: &mut Context<Console>) {
    if let Some(local) = &mut console.station.local {
        local.failures = 0;
        if matches!(local.status, Status::Refused(_)) {
            local.status = Status::Connecting;
        }
        check(console, cx);
    }
}

/// Ask the station's server whether it is up (`GET /api/v1/health`); its
/// answer comes back as a public reply ([`on_public_reply`]).
fn check(console: &mut Console, cx: &mut Context<Console>) {
    let Some(local) = &mut console.station.local else {
        return;
    };
    local.retry = None;
    match station::load(&local.dir) {
        Err(error) => {
            local.credential = None;
            wait(console, error, cx);
        }
        Ok(credential) => {
            // The status stays as it was (why the last attempt failed)
            // until this one is answered.
            local.seq += 1;
            let base = credential.url.clone();
            let key = CallKey::new(HEALTH).with(local.seq);
            local.credential = Some(credential);
            console.send(Command::Public {
                base,
                key,
                call: Call::new(|api| async move {
                    // The root cause (connection refused) says more than
                    // reqwest's "error sending request".
                    api.get_public::<IgnoredAny>("/api/v1/health")
                        .await
                        .map_err(|error| anyhow::anyhow!("{}", error.root_cause()))
                }),
            });
            cx.notify();
        }
    }
}

/// The last attempt failed: say why, and try again after the back-off.
fn wait(console: &mut Console, reason: String, cx: &mut Context<Console>) {
    let Some(local) = &mut console.station.local else {
        return;
    };
    local.failures = local.failures.saturating_add(1);
    // One line per attempt, for whoever started the console (CI greps it).
    eprintln!("voltrus-native: station: {reason}");
    local.status = Status::Unreachable(reason);
    let delay = station::retry_delay(local.failures);
    local.retry = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let _ = this.update(cx, check);
    }));
    cx.notify();
}

/// The answer to a health check: up, so sign in; else wait and ask again.
pub fn on_public_reply(
    console: &mut Console,
    key: CallKey,
    reply: Reply,
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    let Some(local) = &mut console.station.local else {
        return;
    };
    if key.name != HEALTH || key.arg != local.seq || local.retry.is_some() {
        return;
    }
    if let Some(error) = reply.error() {
        let reason = format!("The server is not answering: {error}");
        wait(console, reason, cx);
        query_service(console, cx);
        return;
    }
    // Up: whatever the service was, it serves.
    local.service = None;
    local.starting_since = None;
    let Some(credential) = local.credential.clone() else {
        return;
    };
    if local.status == Status::Live {
        // Up and signed in already (a check after the session ended
        // raced a sign-in): nothing to do.
        return;
    }
    local.status = Status::SigningIn;
    console.request_sign_in(
        credential.url,
        credential.username,
        credential.password,
        None,
        window,
        cx,
    );
}

/// Signed in: in local mode, the station is live.
pub fn signed_in(console: &mut Console, server: &str, username: &str) {
    if let Some(local) = &mut console.station.local {
        // `failures` stays: a session that ends at once keeps backing off
        // (`session_ended`).
        local.status = Status::Live;
        local.live_since = Some(Instant::now());
        local.retry = None;
        // For whoever started the console (CI greps it).
        eprintln!("voltrus-native: station: signed in to {server} as {username}");
    }
}

/// A sign-in failed. In local mode the card is not shown: a server that
/// did not answer is tried again after the back-off, one that `refused`
/// the credential is not (until Retry). `true` when handled so.
pub fn sign_in_failed(
    console: &mut Console,
    error: &str,
    refused: bool,
    cx: &mut Context<Console>,
) -> bool {
    let Some(local) = &mut console.station.local else {
        return false;
    };
    console.busy = false;
    if refused {
        let error_lower = error.to_lowercase();
        let locked = error_lower.contains("locked") || error_lower.contains("too many attempts");
        let mut reason = format!("The server refused the station's sign-in: {error}");
        if locked {
            reason.push_str(" It is tried again once the lock has run out.");
        }
        // For whoever started the console (CI greps it).
        eprintln!("voltrus-native: station: {reason}");
        local.retry = None;
        local.status = Status::Refused(reason);
        // A wrong password waits for the operator; a lock runs out by
        // itself, and an unattended station should come back after it.
        if locked {
            local.retry = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOCKED_RETRY).await;
                let _ = this.update(cx, retry);
            }));
        }
        cx.notify();
    } else {
        wait(
            console,
            format!("Signing in to the station failed: {error}"),
            cx,
        );
    }
    true
}

/// The session ended (the server refused it): in local mode, sign in
/// again; at once after a session that lasted, after the back-off after
/// one that ended right after its sign-in.
pub fn session_ended(console: &mut Console, cx: &mut Context<Console>) {
    let Some(local) = &mut console.station.local else {
        return;
    };
    let lasted = local
        .live_since
        .take()
        .is_some_and(|since| since.elapsed() >= SHORT_SESSION);
    if lasted {
        local.status = Status::Connecting;
        local.failures = 0;
        check(console, cx);
    } else {
        wait(
            console,
            "The session ended right after signing in".to_owned(),
            cx,
        );
    }
}

/// The server wants the station account's password changed (expired, or
/// reset by an administrator). In local mode that is not done on the card,
/// as `station.toml` would keep the old password: the session is closed
/// and the station screen says how to renew it. `true` when handled so.
pub fn password_change_asked(console: &mut Console, cx: &mut Context<Console>) -> bool {
    let Some(local) = &mut console.station.local else {
        return false;
    };
    let reason = "The server asks for a new password for the station's account (it expired, \
                  or an administrator reset it). An administrator can set one with \
                  `voltrus station init --new-password`, then press Retry."
        .to_owned();
    eprintln!("voltrus-native: station: {reason}");
    local.retry = None;
    local.live_since = None;
    local.status = Status::Refused(reason);
    console.send(Command::SignOut);
    cx.notify();
    true
}

/// Ask the bundled server whether the station's service is installed and
/// running, off the UI thread: the station screen then offers to finish
/// the setup or start the service.
fn query_service(console: &mut Console, cx: &mut Context<Console>) {
    // A Studio project's runtime is the console's child, not a service.
    if console.studio.open.is_some() {
        return;
    }
    let (Some(server), Some(dir)) = (console.station.server.clone(), console.station.dir.clone())
    else {
        return;
    };
    let Some(local) = &mut console.station.local else {
        return;
    };
    if local.querying || matches!(local.fix, Some(Setup::Running(_))) {
        return;
    }
    local.querying = true;
    cx.spawn(async move |this, cx| {
        let service = cx
            .background_executor()
            .spawn(async move { station::service_status(&server, &dir) })
            .await;
        let _ = this.update(cx, |console, cx| {
            if let Some(local) = &mut console.station.local {
                local.querying = false;
                local.starting_since = matches!(service, Ok(Service::Starting))
                    .then(|| local.starting_since.unwrap_or_else(Instant::now));
                local.service = Some(service);
                cx.notify();
            }
        });
    })
    .detach();
}

/// Where a run of setup steps reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The sign-in card's "Set up this computer as a station".
    Card,
    /// The station screen's "Finish setting up" or "Start the server".
    Screen,
}

/// The progress of a run for `target`; `None` once there is nowhere to
/// show it (local station mode ended).
fn progress(console: &mut Console, target: Target) -> Option<&mut Option<Setup>> {
    match target {
        Target::Card => Some(&mut console.station.setup),
        Target::Screen => console.station.local.as_mut().map(|local| &mut local.fix),
    }
}

/// "Set up this computer as a station": the bundled server's setup steps
/// one after the other, off the UI thread, then local station mode.
pub fn set_up(console: &mut Console, cx: &mut Context<Console>) {
    console.error = None;
    run_steps(console, Target::Card, Step::SETUP, cx);
}

/// The station screen's "Finish setting up this station"
/// ([`Step::FINISH`]) or "Start the station server" ([`Step::START`]),
/// then a health check at once.
pub fn repair(console: &mut Console, steps: &'static [Step], cx: &mut Context<Console>) {
    run_steps(console, Target::Screen, steps, cx);
}

fn run_steps(
    console: &mut Console,
    target: Target,
    steps: &'static [Step],
    cx: &mut Context<Console>,
) {
    let (Some(server), Some(dir), Some(first)) = (
        console.station.server.clone(),
        console.station.dir.clone(),
        steps.first().copied(),
    ) else {
        return;
    };
    let Some(slot) = progress(console, target) else {
        return;
    };
    if matches!(slot, Some(Setup::Running(_))) {
        return;
    }
    *slot = Some(Setup::Running(first));
    cx.spawn(async move |this, cx| {
        for &step in steps {
            let shown = this.update(cx, |console, cx| {
                let Some(slot) = progress(console, target) else {
                    return false;
                };
                *slot = Some(Setup::Running(step));
                cx.notify();
                true
            });
            if !matches!(shown, Ok(true)) {
                return;
            }
            let (server, dir) = (server.clone(), dir.clone());
            let result = cx
                .background_executor()
                .spawn(async move { station::run(&server, step, &dir) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |console, cx| {
                    if let Some(slot) = progress(console, target) {
                        *slot = Some(Setup::Failed(error));
                    }
                    console.station.look();
                    cx.notify();
                });
                return;
            }
        }
        let _ = this.update(cx, |console, cx| {
            console.station.look();
            match target {
                Target::Card => {
                    console.station.setup = None;
                    open(console, cx);
                }
                Target::Screen => {
                    if let Some(local) = &mut console.station.local {
                        local.fix = None;
                        local.service = None;
                        local.starting_since = None;
                        local.failures = 0;
                        check(console, cx);
                    }
                }
            }
        });
    })
    .detach();
    cx.notify();
}
