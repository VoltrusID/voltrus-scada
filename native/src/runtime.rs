//! The console's network side: one actor on its own tokio thread owns the
//! session (REST sign-in, the WebSocket tag stream, reconnects) and reports to
//! the window through [`Event`]s.
//!
//! The actor waits only on the operator's own sign-in. Every other REST call
//! (tags, alarms, history, alarm actions, password changes, token renewals
//! and every generic [`Command::Call`]) runs as its own task and comes back
//! as an input tagged with its session, so tag updates keep flowing while
//! the server answers, and a signed-out session's answers are dropped.
//!
//! The session renews its tokens with its refresh token
//! (`POST /auth/refresh`) at two thirds of the lifetime the server gave the
//! token, before a reconnect, and when a request is refused with 401 (the
//! request is then sent once more); the password is not kept (only while
//! the server wants it changed). When the server refuses a renewal
//! (revoked, idle or too long, account locked) the session ends instead of
//! trying again, saying why.
//!
//! While the session has an idle timeout, the window reports the user's
//! input ([`Command::Activity`]) and the actor tells the server
//! (`POST /auth/activity`) at most once per min(60 s, timeout / 3).
//!
//! The WebSocket is pinged every [`PING_EVERY`]; a socket silent for
//! [`SILENT_FOR`] is taken for dead and reconnected, so a link that died
//! without a close does not pass for live.
//!
//! # Generic REST calls
//!
//! A feature that needs an endpoint does not add a command or an event:
//! it sends `Command::Call { key, call }` with a [`Call`] built from the
//! [`VoltrusApi`] helpers, and gets `Event::Reply { key, reply }` back with
//! the decoded answer (decoded here, off the UI thread). The [`CallKey`]
//! names the feature (`"alarms.summary"`) and an optional argument, so the
//! console routes the reply to the page that asked.

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::api::{
    self, Alarm, DataSource, HistorySeries, HookRequest, Hooks, Method, SessionEnd, SessionPolicy,
    VoltrusApi,
};
use crate::signature::{self, Ask, Signable, Signature};
use crate::stress::{self, StressFeed, StressOptions};
use crate::tag_api::{self, WriteMode};
use crate::ws_types::{ClientMessage, ServerMessage, TagUpdateEntry};

/// Names a generic REST call so its answer finds the code that asked:
/// `"<page id>.<what>"` (the console routes by the part before the dot),
/// plus an argument such as an alarm id or a page number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallKey {
    pub name: &'static str,
    pub arg: i64,
}

impl CallKey {
    pub const fn new(name: &'static str) -> Self {
        Self { name, arg: 0 }
    }

    #[must_use]
    pub const fn with(self, arg: i64) -> Self {
        Self {
            name: self.name,
            arg,
        }
    }

    /// The part of the name before the first dot: the page id.
    pub fn scope(&self) -> &'static str {
        self.name.split('.').next().unwrap_or(self.name)
    }
}

type CallFuture = Pin<Box<dyn Future<Output = Result<Box<dyn Any + Send>, String>> + Send>>;
type CallFn = Box<dyn FnOnce(VoltrusApi) -> CallFuture + Send>;

/// A REST call to run with the session's client. Build one with
/// [`Call::get`], [`Call::send`], [`Call::send_empty`] or, for anything
/// else, [`Call::new`].
pub struct Call(CallFn);

impl Call {
    /// Any async work with the session's client; its result is the reply.
    pub fn new<T, F, Fut>(call: F) -> Self
    where
        T: Send + 'static,
        F: FnOnce(VoltrusApi) -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        Self(Box::new(move |api: VoltrusApi| -> CallFuture {
            Box::pin(async move {
                call(api)
                    .await
                    .map(|value| Box::new(value) as Box<dyn Any + Send>)
                    .map_err(|error| error.to_string())
            })
        }))
    }

    /// `GET path`, decoded as `T`.
    pub fn get<T: DeserializeOwned + Send + 'static>(path: impl Into<String>) -> Self {
        let path = path.into();
        Self::new(move |api| async move { api.get_json::<T>(&path).await })
    }

    /// `method path` with a JSON body, the answer decoded as `T`.
    pub fn send<T: DeserializeOwned + Send + 'static>(
        method: Method,
        path: impl Into<String>,
        body: serde_json::Value,
    ) -> Self {
        let path = path.into();
        Self::new(move |api| async move { api.send_json::<_, T>(method, &path, &body).await })
    }

    /// `method path` without a body, the answer decoded as `T`
    /// (`serde::de::IgnoredAny` when only success matters).
    pub fn send_empty<T: DeserializeOwned + Send + 'static>(
        method: Method,
        path: impl Into<String>,
    ) -> Self {
        let path = path.into();
        Self::new(move |api| async move { api.send_empty::<T>(method, &path).await })
    }
}

/// The answer to a [`Command::Call`]: the decoded value, or why there is
/// none.
pub struct Reply(Result<Box<dyn Any + Send>, String>);

impl Reply {
    pub fn failed(error: impl Into<String>) -> Self {
        Self(Err(error.into()))
    }

    pub fn ok<T: Send + 'static>(value: T) -> Self {
        Self(Ok(Box::new(value)))
    }

    /// The value, if the call succeeded and answered a `T`.
    pub fn take<T: 'static>(self) -> Result<T, String> {
        let value = self.0?;
        value
            .downcast::<T>()
            .map(|value| *value)
            .map_err(|_| format!("the reply is not a {}", std::any::type_name::<T>()))
    }

    pub fn error(&self) -> Option<&str> {
        self.0.as_ref().err().map(String::as_str)
    }
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Ok(_) => f.write_str("Reply(Ok(..))"),
            Err(error) => f.debug_tuple("Reply").field(&Err::<(), _>(error)).finish(),
        }
    }
}

/// What the window asks for.
pub enum Command {
    SignIn {
        url: String,
        username: String,
        password: String,
        /// Of two-step sign-in, once the server asked for it.
        code: Option<String>,
    },
    /// End the session: the server is told (`POST /auth/logout`, which
    /// revokes the refresh token) and the socket closes.
    SignOut,
    /// Replace the signed-in user's password. An empty `current` means the
    /// password the session signed in with, kept only while the server
    /// wants it changed.
    ChangePassword {
        current: String,
        new: String,
    },
    /// Stream these tag keys (WebSocket `Subscribe` takes keys).
    Subscribe(Vec<String>),
    /// Write `value` to the tag with this data source id.
    Write {
        id: i64,
        value: f64,
    },
    Acknowledge(i64),
    AcknowledgeAll,
    /// Shelve an alarm for `seconds` with the operator's `reason`
    /// (`POST /alarms/{id}/shelf`; the server takes an empty reason too).
    Shelve {
        alarm: i64,
        seconds: u64,
        reason: String,
    },
    Unshelve(i64),
    /// Send `action` again with the user's electronic signature, after the
    /// server asked for one ([`Event::SignatureNeeded`]). A REST tag write
    /// is retried by the console itself; this sends the others. Answered by
    /// [`Event::Written`] for a direct write, else [`Event::Signed`].
    Sign {
        action: Signable,
        signature: Signature,
    },
    /// The user declined to sign `action` (closed the prompt): a request
    /// waiting for the signature ([`Signable::Request`]) fails.
    DeclineSign(Signable),
    /// The user pressed a key, clicked or scrolled: reported to the server
    /// (throttled) while the session has an idle timeout.
    Activity,
    RefreshAlarms,
    /// Load history over `range` (`30m`, `1h`, `6h`, `24h`, `7d`) for the
    /// tags with these keys, or every tag when empty.
    History {
        range: String,
        keys: Vec<String>,
    },
    /// A generic REST call for the session; answered by [`Event::Reply`]
    /// with the same key.
    Call {
        key: CallKey,
        call: Call,
    },
    /// End any session and feed a synthetic plant instead (see
    /// [`crate::stress`]); `SignOut` stops it. A session it ends is signed
    /// out of the server, as by `SignOut`.
    Stress(StressOptions),
    /// Stop the actor, signing the session out of the server first (for a
    /// moment at most); see [`Handle::shutdown`].
    Shutdown,
    /// Fetch the tag list again (after a data source was added, changed,
    /// removed or reordered); answered by [`Event::Tags`] as at sign-in.
    RefreshTags,
    /// A call to a public endpoint of the server at `base`, without a
    /// session (the sign-in card's sign-in methods and edition): answered
    /// by [`Event::PublicReply`] under the same key, signed in or not.
    Public {
        base: String,
        key: CallKey,
        call: Call,
    },
    /// A frame of the Designer's live collaboration (`Design*`), sent on
    /// the socket as it is; dropped while the socket is down (the
    /// Designer joins again when the link is back).
    Design(ClientMessage),
}

/// Passwords stay out of logs.
impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignIn { url, username, .. } => f
                .debug_struct("SignIn")
                .field("url", url)
                .field("username", username)
                .finish_non_exhaustive(),
            Self::SignOut => f.write_str("SignOut"),
            Self::ChangePassword { .. } => f.debug_struct("ChangePassword").finish_non_exhaustive(),
            Self::Subscribe(tags) => f.debug_tuple("Subscribe").field(tags).finish(),
            Self::Write { id, value } => f
                .debug_struct("Write")
                .field("id", id)
                .field("value", value)
                .finish(),
            Self::Acknowledge(id) => f.debug_tuple("Acknowledge").field(id).finish(),
            Self::AcknowledgeAll => f.write_str("AcknowledgeAll"),
            Self::Shelve {
                alarm,
                seconds,
                reason,
            } => f
                .debug_struct("Shelve")
                .field("alarm", alarm)
                .field("seconds", seconds)
                .field("reason", reason)
                .finish(),
            Self::Unshelve(id) => f.debug_tuple("Unshelve").field(id).finish(),
            // The signature's own `Debug` leaves the password out.
            Self::Sign { action, signature } => f
                .debug_struct("Sign")
                .field("action", action)
                .field("signature", signature)
                .finish(),
            Self::DeclineSign(action) => f.debug_tuple("DeclineSign").field(action).finish(),
            Self::Activity => f.write_str("Activity"),
            Self::RefreshAlarms => f.write_str("RefreshAlarms"),
            Self::History { range, keys } => f
                .debug_struct("History")
                .field("range", range)
                .field("keys", keys)
                .finish(),
            Self::Call { key, .. } => f
                .debug_struct("Call")
                .field("key", key)
                .finish_non_exhaustive(),
            Self::Stress(options) => f.debug_tuple("Stress").field(options).finish(),
            Self::Shutdown => f.write_str("Shutdown"),
            Self::RefreshTags => f.write_str("RefreshTags"),
            Self::Public { base, key, .. } => f
                .debug_struct("Public")
                .field("base", base)
                .field("key", key)
                .finish_non_exhaustive(),
            Self::Design(message) => f.debug_tuple("Design").field(message).finish(),
        }
    }
}

/// The connection to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    SignedOut,
    SigningIn,
    Live,
    Reconnecting {
        attempt: u32,
        retry_in_secs: u64,
        reason: String,
    },
    /// The session ended: the server refused its credentials.
    Failed(String),
}

impl Link {
    pub fn label(&self) -> &'static str {
        match self {
            Self::SignedOut => "Signed out",
            Self::SigningIn => "Signing in",
            Self::Live => "Live",
            Self::Reconnecting { .. } => "Reconnecting",
            Self::Failed(_) => "Offline",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RaisedAlarm {
    pub alarm_id: i64,
    pub tag_id: String,
    pub severity: String,
    pub message: String,
    pub value: f64,
    pub ts: i64,
}

/// What the window hears back.
#[derive(Debug)]
pub enum Event {
    Link(Link),
    SignedIn {
        username: String,
        role: String,
        server: String,
        /// The server wants a new password before the operator works.
        must_change_password: bool,
        /// ... because the old one expired (not a generated one).
        password_expired: bool,
    },
    SignInFailed {
        message: String,
        /// The server refused the credentials (wrong password, locked or
        /// disabled account), as opposed to being unreachable or busy:
        /// trying them again only counts towards locking the account.
        refused: bool,
        /// The account asks for a two-step code, or refused the one sent.
        two_step: bool,
    },
    PasswordChanged(Result<(), String>),
    Tags(Vec<DataSource>),
    Updates(Vec<TagUpdateEntry>),
    Alarms {
        alarms: Vec<Alarm>,
        /// A status had more than [`OPEN_ALARMS_LIMIT`] open alarms: only
        /// the newest of each are listed.
        capped: bool,
    },
    /// The open alarms could not be fetched: the list shown is stale.
    AlarmsFailed(String),
    AlarmRaised(RaisedAlarm),
    History {
        range: String,
        series: HashMap<String, HistorySeries>,
    },
    /// The answer to a write to the tag with this data source id.
    Written {
        tag: i64,
        result: Result<String, String>,
        /// The answer came after the write was reported unanswered.
        late: bool,
    },
    /// Outcome of an alarm action, for a toast.
    Done {
        action: String,
        result: Result<(), String>,
    },
    /// The server wants `action` signed (an Enterprise add-on): ask the
    /// user, then send [`Command::Sign`]. `ask.error` says why the last
    /// signature was refused.
    SignatureNeeded {
        action: Signable,
        ask: Ask,
    },
    /// The answer to a signed [`Command::Sign`] sent through REST: what
    /// the server reported (a write's command id), if anything.
    Signed {
        action: Signable,
        result: Result<Option<String>, String>,
    },
    /// The answer to a [`Command::Call`].
    Reply {
        key: CallKey,
        reply: Reply,
    },
    /// A device's link to the server came up or went down.
    DeviceStatus {
        device_id: String,
        online: bool,
        latency_ms: Option<u64>,
    },
    /// The answer to a [`Command::Public`].
    PublicReply {
        key: CallKey,
        reply: Reply,
    },
    /// A frame of the Designer's live collaboration (`Design*`).
    Design(ServerMessage),
}

/// Cheap handle for sending commands to the actor.
#[derive(Clone, Debug)]
pub struct Handle {
    commands: mpsc::UnboundedSender<Command>,
    /// Answers once the actor has stopped (`None` without an actor).
    stopped: Option<Arc<Mutex<std::sync::mpsc::Receiver<()>>>>,
}

impl Handle {
    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Stop the actor ([`Command::Shutdown`]), waiting up to `wait` for it
    /// to sign the session out of the server.
    pub fn shutdown(&self, wait: Duration) {
        if self.send(Command::Shutdown)
            && let Some(stopped) = &self.stopped
            && let Ok(stopped) = stopped.lock()
        {
            let _ = stopped.recv_timeout(wait);
        }
    }

    /// A handle with no actor behind it: the commands sent wait on the
    /// returned receiver, for tests of the window side.
    pub fn recorder() -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (commands, receiver) = mpsc::unbounded_channel();
        (
            Self {
                commands,
                stopped: None,
            },
            receiver,
        )
    }
}

/// Start the actor thread. Events arrive on the returned receiver.
pub fn start() -> std::io::Result<(Handle, async_channel::Receiver<Event>)> {
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = async_channel::unbounded();
    let (stopped_tx, stopped_rx) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("scada-io")
        // Network and the stress feed must not take the CPU from frames.
        .on_thread_start(crate::perf::below_the_ui)
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("scada-runtime".into())
        .spawn(move || {
            crate::perf::below_the_ui();
            runtime.block_on(actor(command_rx, Out(event_tx)));
            let _ = stopped_tx.send(());
        })?;
    Ok((
        Handle {
            commands: command_tx,
            stopped: Some(Arc::new(Mutex::new(stopped_rx))),
        },
        event_rx,
    ))
}

#[derive(Clone)]
struct Out(async_channel::Sender<Event>);

impl Out {
    fn send(&self, event: Event) {
        let _ = self.0.try_send(event);
    }

    /// Events the window has not taken yet.
    fn backlog(&self) -> usize {
        self.0.len()
    }
}

enum Input {
    Command(Command),
    Socket(Socket),
    /// Time to reconnect after socket `u64` closed.
    Retry(u64),
    /// A write of session `u64` the server has not confirmed in time.
    WriteTimeout(u64, String),
    /// Time for session `u64` to renew its tokens before they expire; the
    /// second number is the renewal it was scheduled for (see
    /// `Session::renewal`), so only the latest schedule renews.
    Renew(u64, u64),
    /// A REST answer for session `u64`.
    Rest(u64, Rest),
    /// A request of session `u64` asks for a renewal or a signature.
    Hook(u64, HookRequest),
}

enum Socket {
    /// Open and authenticated; the sender writes to the socket.
    Open(u64, mpsc::Sender<ClientMessage>),
    Message(u64, ServerMessage),
    Closed(u64, String),
}

/// What a REST task brings back to the actor.
enum Rest {
    Tags(Result<Vec<DataSource>, String>),
    /// The open alarms, and whether a list came back full (more may be open).
    Alarms(Result<(Vec<Alarm>, bool), String>),
    History {
        range: String,
        result: Result<HashMap<String, HistorySeries>, String>,
    },
    Action {
        action: String,
        result: Result<(), String>,
    },
    /// An alarm action the server wants signed, or the answer to a signed
    /// one (`signed`).
    Signable {
        action: Signable,
        signed: bool,
        result: Result<Option<String>, String>,
        ask: Option<Ask>,
    },
    PasswordChanged(Result<(), String>),
    /// A renewal (`POST /auth/refresh`): the new tokens.
    Renewed(Result<Tokens, SignInError>),
    /// An activity report sent at that moment: whether the server took it.
    Activity {
        at: Instant,
        ok: bool,
    },
    Reply {
        key: CallKey,
        reply: Reply,
    },
}

#[derive(Debug, Clone)]
struct SignInError {
    message: String,
    /// The server refused the credentials (not merely unreachable).
    refused: bool,
    /// The server ended the session (idle, or at its maximum length).
    end: Option<SessionEnd>,
}

impl SignInError {
    fn new(error: &anyhow::Error) -> Self {
        let server = error.downcast_ref::<api::ServerError>();
        Self {
            message: error.to_string(),
            refused: api::refused(error),
            end: server.and_then(|error| SessionEnd::from_code(error.code.as_deref())),
        }
    }
}

/// A session's tokens after a renewal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tokens {
    token: String,
    /// The server revoked the one the renewal sent.
    refresh: String,
    /// How long the server lets the new token live, when it said.
    ttl: Option<Duration>,
}

/// Renew the tokens with a copy of the session's client and its refresh
/// token: no password, and the user's other sessions keep theirs (a new
/// sign-in would revoke every refresh token of the user).
async fn renew_tokens(mut api: VoltrusApi) -> Result<Tokens, SignInError> {
    match api.refresh_session().await {
        Ok(()) => Ok(Tokens {
            token: api.token.unwrap_or_default(),
            refresh: api.refresh.unwrap_or_default(),
            ttl: api.token_ttl,
        }),
        Err(error) => Err(SignInError::new(&error)),
    }
}

/// One alarm fetch at a time, so an alarm storm costs one request at a
/// time; a refresh asked for during a fetch runs once it ends, so a change
/// the running fetch may have missed is fetched.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Refresh {
    running: bool,
    dirty: bool,
}

impl Refresh {
    /// A refresh is wanted; whether to start a fetch now.
    fn request(&mut self) -> bool {
        if self.running {
            self.dirty = true;
            false
        } else {
            self.running = true;
            true
        }
    }

    /// The running fetch ended; whether to start another.
    fn finish(&mut self) -> bool {
        if self.dirty {
            self.dirty = false;
            true
        } else {
            self.running = false;
            false
        }
    }
}

/// Writes reported as unanswered whose late answer still counts.
const LATE_WRITES: usize = 32;

/// Writes awaiting the server's acknowledgement. The server answers a write
/// on the connection that sent it; ids still carry a random per-session
/// nonce, so they stay unique across sessions.
#[derive(Debug)]
struct Writes {
    nonce: String,
    next: u64,
    /// Command id → data source id and the value written (sent again if
    /// the server asks for a signature).
    pending: HashMap<String, (i64, f64)>,
    /// Timed-out writes, oldest first.
    late: VecDeque<(String, i64, f64)>,
}

impl Writes {
    fn new(nonce: String) -> Self {
        Self {
            nonce,
            next: 0,
            pending: HashMap::new(),
            late: VecDeque::new(),
        }
    }

    /// A new command id for a write of `value` to `tag`.
    fn issue(&mut self, tag: i64, value: f64) -> String {
        self.next += 1;
        let id = format!("native-{}-{}", self.nonce, self.next);
        self.pending.insert(id.clone(), (tag, value));
        id
    }

    /// Forget a write that never left.
    fn cancel(&mut self, id: &str) {
        self.pending.remove(id);
    }

    /// The tag of a write that waited too long, if it still waited.
    fn time_out(&mut self, id: &str) -> Option<i64> {
        let (tag, value) = self.pending.remove(id)?;
        if self.late.len() == LATE_WRITES {
            self.late.pop_front();
        }
        self.late.push_back((id.to_owned(), tag, value));
        Some(tag)
    }

    /// The tag and value of an acknowledged write of ours, and whether it
    /// had timed out.
    fn acknowledge(&mut self, id: &str) -> Option<(i64, f64, bool)> {
        if let Some((tag, value)) = self.pending.remove(id) {
            return Some((tag, value, false));
        }
        let position = self.late.iter().position(|(late, ..)| late == id)?;
        self.late
            .remove(position)
            .map(|(_, tag, value)| (tag, value, true))
    }

    /// The tags of every waiting write, when the connection drops.
    fn abandon(&mut self) -> Vec<i64> {
        self.pending.drain().map(|(_, (tag, _))| tag).collect()
    }
}

/// A random id for this session's writes: std's per-process random hash
/// keys over the time and process id.
fn nonce() -> String {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos()),
    );
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())
}

/// The password a change starts from: the console does not ask again for
/// the one it signed in with, so an empty `given` means the session's (kept
/// only while the server wants it changed); `None` when there is none.
fn current_password(given: String, session: Option<&str>) -> Option<String> {
    if given.is_empty() {
        session.map(str::to_owned)
    } else {
        Some(given)
    }
}

struct Session {
    /// Never reused: answers for an older session are dropped.
    id: u64,
    api: VoltrusApi,
    /// The password signed in with, kept in memory only while the server
    /// wants it changed (the change needs it); renewals use the refresh
    /// token.
    password: Option<String>,
    /// The server holds the session until the password is changed: no
    /// socket and no data yet.
    held: bool,
    socket: Option<mpsc::Sender<ClientMessage>>,
    /// Identifies the current socket; events from older ones are ignored.
    generation: u64,
    /// The current socket's task. Dropping it (the session ends, or a new
    /// socket replaces it) closes the connection.
    reader: AbortOnDrop,
    failures: u32,
    alarms: Refresh,
    writes: Writes,
    /// A renewal is on its way: the refresh token changes with each, so a
    /// second one at the same time would be refused.
    renewing: bool,
    /// Counts renewals; a scheduled [`Input::Renew`] for an older one is
    /// dropped, so reconnects do not start a second renewal schedule.
    renewal: u64,
    /// The closed socket to reopen once the renewal on its way ends.
    reopen: Option<u64>,
    /// The server's idle and absolute limits for this session.
    policy: SessionPolicy,
    /// When user input was last reported (`POST /auth/activity`).
    activity: Option<Instant>,
    /// Requests refused with 401 waiting for the renewal on its way.
    renew_waiters: Vec<oneshot::Sender<Option<String>>>,
    /// Requests waiting for the user's signature, by request id.
    signing: HashMap<u64, oneshot::Sender<Option<Signature>>>,
    /// Forwards the session's [`HookRequest`]s to the actor.
    _hooks: AbortOnDrop,
}

/// How the server starts the refusal (WebSocket `AuthError`, REST 403 `code`)
/// of a session that must change its password first.
pub const PASSWORD_CHANGE_REQUIRED: &str = "password_change_required";

pub fn ws_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    let scheme = if base.starts_with("https://") {
        base.replacen("https://", "wss://", 1)
    } else {
        base.replacen("http://", "ws://", 1)
    };
    format!("{scheme}/api/v1/ws")
}

/// Renewing this often keeps the core's 15-minute session token fresh,
/// when the server does not say how long its token lives.
const RENEW_EVERY: Duration = Duration::from_secs(10 * 60);

/// When to renew a token the server lets live `ttl`: at two thirds of it
/// (an edition may shorten tokens to its idle timeout or to what is left of
/// the session), [`RENEW_EVERY`] when it did not say.
pub fn renew_after(ttl: Option<Duration>) -> Duration {
    ttl.map_or(RENEW_EVERY, |ttl| (ttl * 2 / 3).max(Duration::from_secs(1)))
}

/// How often the WebSocket is pinged.
pub const PING_EVERY: Duration = Duration::from_secs(15);

/// A WebSocket that brings nothing (not even the answer to a ping) for this
/// long is dead: closed and reconnected.
pub const SILENT_FOR: Duration = Duration::from_secs(30);

/// The WebSocket's keep-alive: pings and how long silence may last.
#[derive(Debug, Clone, Copy)]
struct Heartbeat {
    ping: Duration,
    silent: Duration,
}

const HEARTBEAT: Heartbeat = Heartbeat {
    ping: PING_EVERY,
    silent: SILENT_FOR,
};

/// After a renewal the server did not answer, try again this soon: the
/// token still has minutes left.
const RENEW_RETRY: Duration = Duration::from_secs(30);

/// How long a write may wait for the server's acknowledgement.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long quitting waits for the server to sign the session out.
const LOGOUT_WAIT: Duration = Duration::from_secs(2);

/// The most open alarms of one status a fetch lists.
pub const OPEN_ALARMS_LIMIT: usize = 200;

pub fn backoff(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_secs(2),
        2 => Duration::from_secs(5),
        _ => Duration::from_secs(10),
    }
}

async fn actor(mut commands: mpsc::UnboundedReceiver<Command>, out: Out) {
    let (input_tx, mut inputs) = mpsc::unbounded_channel::<Input>();
    let forward = input_tx.clone();
    tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            if forward.send(Input::Command(command)).is_err() {
                break;
            }
        }
    });
    let mut actor = Actor::new(out, input_tx);
    while let Some(input) = inputs.recv().await {
        if !actor.handle(input).await {
            break;
        }
    }
}

/// Send `input` to the actor after `delay`.
fn schedule(inputs: &mpsc::UnboundedSender<Input>, delay: Duration, input: Input) {
    let inputs = inputs.clone();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = inputs.send(input);
    });
}

/// Run a REST call for `session` and hand its answer to the actor.
fn spawn_rest(
    inputs: &mpsc::UnboundedSender<Input>,
    session: u64,
    task: impl Future<Output = Rest> + Send + 'static,
) {
    let inputs = inputs.clone();
    tokio::spawn(async move {
        let rest = task.await;
        let _ = inputs.send(Input::Rest(session, rest));
    });
}

/// Fetch the open alarms. The server's `active` list holds only
/// unacknowledged alarms, so the acknowledged and shelved ones come from
/// their own lists; resolved alarms are dropped.
fn fetch_alarms(inputs: &mpsc::UnboundedSender<Input>, session: &Session) {
    let api = session.api.clone();
    // One more than listed, to know whether there are more.
    let limit = OPEN_ALARMS_LIMIT as i64 + 1;
    spawn_rest(inputs, session.id, async move {
        let (active, acknowledged, shelved) = tokio::join!(
            api.alarms("active", limit),
            api.alarms("acknowledged", limit),
            api.alarms("shelved", limit),
        );
        Rest::Alarms(match (active, acknowledged, shelved) {
            (Ok(active), Ok(acknowledged), Ok(shelved)) => {
                let (lists, capped) = cap_lists([active, acknowledged, shelved]);
                Ok((open_alarms(lists), capped))
            }
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => Err(error.to_string()),
        })
    });
}

/// Lists fetched with one row more than [`OPEN_ALARMS_LIMIT`] (newest
/// first): each cut to the limit, and whether any had more.
pub fn cap_lists(mut lists: [Vec<Alarm>; 3]) -> ([Vec<Alarm>; 3], bool) {
    let mut capped = false;
    for list in &mut lists {
        if list.len() > OPEN_ALARMS_LIMIT {
            list.truncate(OPEN_ALARMS_LIMIT);
            capped = true;
        }
    }
    (lists, capped)
}

/// The unresolved alarms of several lists, each once, in list order.
pub fn open_alarms(lists: [Vec<Alarm>; 3]) -> Vec<Alarm> {
    let mut seen = std::collections::HashSet::new();
    lists
        .into_iter()
        .flatten()
        .filter(|alarm| alarm.resolved_at.is_none() && alarm.state != "resolved")
        .filter(|alarm| seen.insert(alarm.id))
        .collect()
}

type ActionFuture = std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;

struct Actor {
    out: Out,
    inputs: mpsc::UnboundedSender<Input>,
    session: Option<Session>,
    /// The synthetic plant's feed while a stress test runs instead of a
    /// session; dropping it stops the feed.
    stress: Option<AbortOnDrop>,
    subscribed: Vec<String>,
    /// Session and socket ids. Never reused, so neither a signed-out
    /// session's answers nor an old socket's messages pass for current ones.
    ids: u64,
    /// The sockets' keep-alive (shorter in tests).
    heartbeat: Heartbeat,
}

impl Actor {
    fn new(out: Out, inputs: mpsc::UnboundedSender<Input>) -> Self {
        Self {
            out,
            inputs,
            session: None,
            stress: None,
            subscribed: Vec::new(),
            ids: 0,
            heartbeat: HEARTBEAT,
        }
    }

    fn next_id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    /// Handle one input; false once the actor should stop.
    async fn handle(&mut self, input: Input) -> bool {
        match input {
            Input::Command(command) => return self.command(command).await,
            Input::Socket(socket) => self.socket(socket),
            Input::Retry(generation) => self.retry(generation),
            Input::WriteTimeout(session, id) => self.write_timeout(session, &id),
            Input::Renew(session, renewal) => self.renew(session, renewal),
            Input::Rest(session, rest) => {
                if self.session.as_ref().is_some_and(|s| s.id == session) {
                    self.rest(rest);
                }
            }
            Input::Hook(session, request) => {
                if self.session.as_ref().is_some_and(|s| s.id == session) {
                    self.hook(request);
                }
                // Else the request's answer is dropped with it: a renewal
                // reads as failed, a signature as declined.
            }
        }
        true
    }

    async fn command(&mut self, command: Command) -> bool {
        match command {
            Command::SignIn {
                url,
                username,
                password,
                code,
            } => {
                self.end_session();
                self.out.send(Event::Link(Link::SigningIn));
                let mut api = VoltrusApi::new(&url);
                match api.login_with(&username, &password, code.as_deref()).await {
                    Ok(login) => {
                        let must_change = login.must_change_password;
                        self.out.send(Event::SignedIn {
                            username: login.username,
                            role: login.role,
                            server: api.base.clone(),
                            must_change_password: must_change,
                            password_expired: login.password_expired,
                        });
                        self.begin(api, must_change.then_some(password), login.session);
                    }
                    Err(error) => {
                        self.out.send(Event::SignInFailed {
                            message: error.to_string(),
                            refused: api::refused(&error),
                            two_step: api::wants_code(&error),
                        });
                        self.out.send(Event::Link(Link::SignedOut));
                    }
                }
            }
            Command::ChangePassword { current, new } => {
                let Some(s) = &self.session else {
                    self.out
                        .send(Event::PasswordChanged(Err("Not signed in".into())));
                    return true;
                };
                let Some(current) = current_password(current, s.password.as_deref()) else {
                    self.out.send(Event::PasswordChanged(Err(
                        "Enter the current password".into()
                    )));
                    return true;
                };
                let api = s.api.clone();
                spawn_rest(&self.inputs, s.id, async move {
                    Rest::PasswordChanged(
                        api.change_password(&current, &new)
                            .await
                            .map_err(|error| error.to_string()),
                    )
                });
            }
            Command::SignOut => {
                self.sign_out();
                self.out.send(Event::Link(Link::SignedOut));
            }
            Command::Subscribe(tags) => {
                for tag in &tags {
                    if !self.subscribed.contains(tag) {
                        self.subscribed.push(tag.clone());
                    }
                }
                if let Some(socket) = self.session.as_ref().and_then(|s| s.socket.as_ref()) {
                    let _ = socket.try_send(ClientMessage::Subscribe { tag_ids: tags });
                }
            }
            Command::Design(message) => {
                if let Some(socket) = self.session.as_ref().and_then(|s| s.socket.as_ref()) {
                    let _ = socket.try_send(message);
                }
            }
            Command::Write { id, value } => self.write(id, value, None),
            Command::Acknowledge(id) => self.signable(Signable::Acknowledge(id), None),
            Command::AcknowledgeAll => self.signable(Signable::AcknowledgeAll, None),
            Command::Shelve {
                alarm,
                seconds,
                reason,
            } => self.signable(
                Signable::Shelve {
                    alarm,
                    seconds,
                    reason,
                },
                None,
            ),
            Command::Sign { action, signature } => self.signable(action, Some(signature)),
            Command::DeclineSign(Signable::Request { id, .. }) => {
                if let Some(answer) = self.session.as_mut().and_then(|s| s.signing.remove(&id)) {
                    let _ = answer.send(None);
                }
            }
            Command::DeclineSign(_) => {}
            Command::Activity => self.activity(Instant::now()),
            Command::Unshelve(id) => {
                self.action(format!("Unshelve alarm {id}"), move |api| {
                    Box::pin(async move { api.unshelve_alarm(id).await })
                });
            }
            Command::RefreshAlarms => self.refresh_alarms(),
            Command::History { range, keys } => {
                if let Some(s) = &self.session {
                    let api = s.api.clone();
                    spawn_rest(&self.inputs, s.id, async move {
                        let result = api
                            .history(&range, &keys)
                            .await
                            .map_err(|error| error.to_string());
                        Rest::History { range, result }
                    });
                }
            }
            Command::Call { key, call } => match &self.session {
                Some(s) => {
                    let api = s.api.clone();
                    spawn_rest(&self.inputs, s.id, async move {
                        Rest::Reply {
                            key,
                            reply: Reply((call.0)(api).await),
                        }
                    });
                }
                None => self.out.send(Event::Reply {
                    key,
                    reply: Reply::failed(if self.stress.is_some() {
                        "A stress test has no server to ask"
                    } else {
                        "Not signed in"
                    }),
                }),
            },
            Command::Stress(options) => {
                // A real session the stress run replaces is signed out of
                // the server, so its refresh token does not outlive it.
                self.sign_out();
                self.stress = Some(spawn_stress(self.out.clone(), options));
            }
            Command::Shutdown => {
                // Quitting signs out too, waiting a moment at most.
                if let Some(s) = self.end_session() {
                    let _ = tokio::time::timeout(LOGOUT_WAIT, s.api.logout()).await;
                }
                return false;
            }
            Command::RefreshTags => {
                if let Some(s) = &self.session {
                    let api = s.api.clone();
                    spawn_rest(&self.inputs, s.id, async move {
                        Rest::Tags(api.data_sources().await.map_err(|error| error.to_string()))
                    });
                }
            }
            Command::Public { base, key, call } => {
                let out = self.out.clone();
                let api = VoltrusApi::new(&base);
                tokio::spawn(async move {
                    let reply = Reply((call.0)(api).await);
                    out.send(Event::PublicReply { key, reply });
                });
            }
        }
        true
    }

    /// End the session and revoke it on the server too; nobody waits for
    /// the answer.
    fn sign_out(&mut self) {
        if let Some(s) = self.end_session() {
            let api = s.api;
            tokio::spawn(async move {
                let _ = api.logout().await;
            });
        }
    }

    /// Start a session after a successful sign-in; `password` only when the
    /// server wants it changed.
    ///
    /// A session that must change its password first opens no socket and
    /// loads nothing: the server answers everything but the change with 403
    /// `password_change_required` (and refuses the socket), so the feed
    /// starts once the change is done ([`Self::open_feed`]).
    fn begin(&mut self, api: VoltrusApi, password: Option<String>, policy: SessionPolicy) {
        self.subscribed.clear();
        let id = self.next_id();
        let generation = self.next_id();
        let held = password.is_some();
        // Renew well before the token expires.
        schedule(
            &self.inputs,
            renew_after(api.token_ttl),
            Input::Renew(id, 0),
        );
        // The session's requests renew a refused token and ask for
        // signatures through the actor.
        let (hooks, mut requests) = mpsc::unbounded_channel::<HookRequest>();
        let inputs = self.inputs.clone();
        let forward = AbortOnDrop(tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                if inputs.send(Input::Hook(id, request)).is_err() {
                    break;
                }
            }
        }));
        let api = api.with_hooks(Hooks::new(hooks));
        self.session = Some(Session {
            id,
            api,
            password,
            held,
            socket: None,
            generation,
            reader: AbortOnDrop(tokio::spawn(async {})),
            failures: 0,
            alarms: Refresh::default(),
            writes: Writes::new(nonce()),
            renewing: false,
            renewal: 0,
            reopen: None,
            policy,
            activity: None,
            renew_waiters: Vec::new(),
            signing: HashMap::new(),
            _hooks: forward,
        });
        if !held {
            self.open_feed();
        }
    }

    /// Open the session's socket and load its tags and alarms.
    fn open_feed(&mut self) {
        let generation = self.next_id();
        let Some(s) = self.session.as_mut() else {
            return;
        };
        s.held = false;
        s.generation = generation;
        let token = s.api.token.clone().unwrap_or_default();
        s.reader = spawn_socket(
            self.inputs.clone(),
            generation,
            ws_url(&s.api.base),
            token,
            self.heartbeat,
        );
        self.load();
    }

    /// Fetch the session's tags and open alarms (at the start, and after a
    /// reconnect: the list may have changed while the link was down).
    fn load(&mut self) {
        let Some(s) = &self.session else {
            return;
        };
        let tags = s.api.clone();
        spawn_rest(&self.inputs, s.id, async move {
            Rest::Tags(tags.data_sources().await.map_err(|error| error.to_string()))
        });
        self.refresh_alarms();
    }

    /// The user did something: tell the server, at most once per the
    /// policy's interval, while the session has an idle timeout.
    fn activity(&mut self, now: Instant) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        let Some(interval) = s.policy.activity_interval() else {
            return;
        };
        if s.activity
            .is_some_and(|last| now.duration_since(last) < interval)
        {
            return;
        }
        s.activity = Some(now);
        let api = s.api.clone();
        spawn_rest(&self.inputs, s.id, async move {
            Rest::Activity {
                at: now,
                ok: api.record_activity().await.is_ok(),
            }
        });
    }

    /// A request of the session asks for a renewal or a signature.
    fn hook(&mut self, request: HookRequest) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        match request {
            HookRequest::Renew { stale, answer } => {
                // Renewed since the request went out: it retries with the
                // current token.
                if s.api.token.as_deref() != Some(stale.as_str()) {
                    let _ = answer.send(s.api.token.clone());
                    return;
                }
                s.renew_waiters.push(answer);
                self.start_renewal();
            }
            HookRequest::Sign {
                id,
                what,
                ask,
                answer,
            } => {
                s.signing.insert(id, answer);
                self.out.send(Event::SignatureNeeded {
                    action: Signable::Request { id, what },
                    ask,
                });
            }
            HookRequest::Signed { id, what, result } => self.out.send(Event::Signed {
                action: Signable::Request { id, what },
                result: result.map(|()| None),
            }),
        }
    }

    /// Drop the session (its socket task is aborted and its answers
    /// ignored) or stop the stress feed.
    fn end_session(&mut self) -> Option<Session> {
        self.subscribed.clear();
        self.stress = None;
        self.session.take()
    }

    /// The server refused the session's credentials: end it, as signing in
    /// again with them would only count towards locking the account.
    fn refuse(&mut self, reason: &str) {
        self.refuse_for(reason, None);
    }

    /// [`Self::refuse`], saying why when the server ended the session
    /// itself (idle, or at its maximum length).
    fn refuse_for(&mut self, reason: &str, end: Option<SessionEnd>) {
        let policy = self.session.as_ref().map(|s| s.policy).unwrap_or_default();
        if let Some(mut s) = self.end_session() {
            for tag in s.writes.abandon() {
                self.out.send(Event::Written {
                    tag,
                    result: Err("The session ended before the device answered".into()),
                    late: false,
                });
            }
        }
        // The server holds a session whose password must be changed (it
        // expired, or an admin reset it, while signed in): signing in again
        // leads to the change-password screen.
        if reason.starts_with(PASSWORD_CHANGE_REQUIRED) {
            self.out.send(Event::Link(Link::Failed(
                "Your password must be changed. Sign in again to change it.".into(),
            )));
            return;
        }
        if let Some(end) = end {
            self.out
                .send(Event::Link(Link::Failed(end.message(&policy))));
            return;
        }
        let reason = reason.trim_end_matches('.');
        self.out.send(Event::Link(Link::Failed(format!(
            "Your session ended ({reason}). Please sign in again."
        ))));
    }

    fn refresh_alarms(&mut self) {
        if let Some(s) = self.session.as_mut()
            && !s.held
            && s.alarms.request()
        {
            fetch_alarms(&self.inputs, s);
        }
    }

    fn action(
        &self,
        action: String,
        call: impl FnOnce(VoltrusApi) -> ActionFuture + Send + 'static,
    ) {
        if let Some(s) = &self.session {
            let api = s.api.clone();
            spawn_rest(&self.inputs, s.id, async move {
                let result = match call(api).await {
                    // Declined at the signature prompt, which said so.
                    Err(error) if api::declined(&error) => Ok(()),
                    result => result.map_err(|error| error.to_string()),
                };
                Rest::Action { action, result }
            });
        }
    }

    /// An action an Enterprise server may want signed: sent unsigned first
    /// (`signature` is `None`), then again with the user's signature. A
    /// direct write goes over the WebSocket; the rest through REST.
    fn signable(&mut self, action: Signable, signature: Option<Signature>) {
        if let Signable::TagWrite {
            tag,
            value,
            mode: WriteMode::Direct,
            ..
        } = action
        {
            self.write(tag, value, signature);
            return;
        }
        if let Signable::Request { id, .. } = &action {
            // A request waiting in the shared request path: it goes again
            // with the signature and reports through its hooks.
            let waiting = self.session.as_mut().and_then(|s| s.signing.remove(id));
            match (waiting, signature) {
                (Some(answer), Some(signature)) => {
                    let _ = answer.send(Some(signature));
                }
                (Some(answer), None) => {
                    let _ = answer.send(None);
                }
                (None, _) => self.out.send(Event::Signed {
                    action,
                    result: Err("The request is no longer waiting".into()),
                }),
            }
            return;
        }
        let Some(s) = &self.session else {
            if signature.is_some() {
                self.out.send(Event::Signed {
                    action,
                    result: Err("Not connected".into()),
                });
            }
            return;
        };
        // These ask for a signature through their own events.
        let api = s.api.unsigned();
        let signed = signature.is_some();
        spawn_rest(&self.inputs, s.id, async move {
            let signature = signature.as_ref();
            let result = match &action {
                Signable::Acknowledge(id) => api.ack_alarm(*id, signature).await.map(|()| None),
                Signable::AcknowledgeAll => api.ack_all(signature).await.map(|()| None),
                Signable::Shelve {
                    alarm,
                    seconds,
                    reason,
                } => api
                    .shelve_alarm(*alarm, *seconds, reason, signature)
                    .await
                    .map(|()| None),
                Signable::FlowRun { id, input, .. } => api
                    .run_flow_now(id, input.clone(), signature)
                    .await
                    .map(|run| {
                        Some(match (run.ok, run.error) {
                            (true, _) => "ran".to_owned(),
                            (false, Some(error)) => format!("the run failed: {error}"),
                            (false, None) => "the run failed".to_owned(),
                        })
                    }),
                Signable::TagWrite {
                    tag,
                    value,
                    mode,
                    reason,
                } => match tag_api::write_request(*value, reason, *mode) {
                    Some(mut body) => {
                        body.signature = signature.cloned();
                        api.send_json::<_, tag_api::WriteAccepted>(
                            Method::POST,
                            &format!("/api/v1/tags/{tag}/write"),
                            &body,
                        )
                        .await
                        .map(|answer| Some(format!("command {}", answer.command_id)))
                    }
                    None => Ok(None),
                },
                Signable::Request { .. } => Ok(None),
            };
            let ask = result.as_ref().err().and_then(signature::ask);
            Rest::Signable {
                action,
                signed,
                result: result.map_err(|error| error.to_string()),
                ask,
            }
        });
    }

    fn write(&mut self, id: i64, value: f64, signature: Option<Signature>) {
        let Some(s) = self.session.as_mut() else {
            self.out.send(Event::Written {
                tag: id,
                result: Err("Not connected".into()),
                late: false,
            });
            return;
        };
        let Some(socket) = s.socket.as_ref() else {
            self.out.send(Event::Written {
                tag: id,
                result: Err("Not connected".into()),
                late: false,
            });
            return;
        };
        let command_id = s.writes.issue(id, value);
        let message = ClientMessage::TagWrite {
            tag_id: id.to_string(),
            value,
            command_id: Some(command_id.clone()),
            signature,
        };
        if socket.try_send(message).is_err() {
            s.writes.cancel(&command_id);
            self.out.send(Event::Written {
                tag: id,
                result: Err("The connection is busy; try again".into()),
                late: false,
            });
        } else {
            // The server answers every write, a refusal included; the timeout covers a
            // connection that dropped the answer.
            schedule(
                &self.inputs,
                WRITE_TIMEOUT,
                Input::WriteTimeout(s.id, command_id),
            );
        }
    }

    fn write_timeout(&mut self, session: u64, id: &str) {
        let Some(s) = self.session.as_mut().filter(|s| s.id == session) else {
            return;
        };
        if let Some(tag) = s.writes.time_out(id) {
            self.out.send(Event::Written {
                tag,
                result: Err("No answer from the server for the write.".into()),
                late: false,
            });
        }
    }

    /// A scheduled renewal: only the latest schedule of the session renews.
    fn renew(&mut self, session: u64, renewal: u64) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.id == session && s.renewal == renewal)
        {
            self.start_renewal();
        }
    }

    /// Renew the session's tokens, unless a renewal is already on its way
    /// (it then serves this one too).
    fn start_renewal(&mut self) {
        let Some(s) = self.session.as_mut().filter(|s| !s.renewing) else {
            return;
        };
        s.renewing = true;
        let task = renew_tokens(s.api.clone());
        spawn_rest(&self.inputs, s.id, async move { Rest::Renewed(task.await) });
    }

    fn retry(&mut self, generation: u64) {
        let Some(s) = self
            .session
            .as_mut()
            .filter(|s| s.generation == generation && s.socket.is_none())
        else {
            return;
        };
        // The token may have expired while the socket was down: renew,
        // then reopen.
        s.reopen = Some(generation);
        self.start_renewal();
    }

    /// A REST answer for the current session.
    fn rest(&mut self, rest: Rest) {
        match rest {
            Rest::Tags(Ok(tags)) => self.out.send(Event::Tags(tags)),
            Rest::Tags(Err(error)) => self.out.send(Event::Done {
                action: "Load tags".into(),
                result: Err(error),
            }),
            Rest::Alarms(result) => {
                if let Some(s) = self.session.as_mut()
                    && s.alarms.finish()
                {
                    fetch_alarms(&self.inputs, s);
                }
                self.out.send(match result {
                    Ok((alarms, capped)) => Event::Alarms { alarms, capped },
                    Err(error) => Event::AlarmsFailed(error),
                });
            }
            Rest::History { range, result } => self.out.send(match result {
                Ok(series) => Event::History { range, series },
                Err(error) => Event::Done {
                    action: format!("Load {range} of history"),
                    result: Err(error),
                },
            }),
            Rest::Action { action, result } => {
                self.out.send(Event::Done { action, result });
                self.refresh_alarms();
            }
            Rest::Signable {
                action,
                signed,
                result,
                ask,
            } => {
                self.out.send(match (ask, signed) {
                    (Some(ask), _) => Event::SignatureNeeded { action, ask },
                    (None, true) => Event::Signed { action, result },
                    (None, false) => Event::Done {
                        action: action.describe(),
                        result: result.map(|_| ()),
                    },
                });
                self.refresh_alarms();
            }
            Rest::PasswordChanged(result) => {
                let mut release = false;
                if result.is_ok()
                    && let Some(s) = self.session.as_mut()
                {
                    // Changed: the password is not needed any more.
                    s.password = None;
                    release = s.held;
                }
                self.out.send(Event::PasswordChanged(result));
                if release {
                    self.open_feed();
                }
            }
            Rest::Renewed(result) => self.renewed(result),
            // Not taken (the link dropped, a renewal raced it): the next
            // input reports again instead of waiting out the interval. A
            // session the server ended is refused at its next renewal,
            // which says why.
            Rest::Activity { at, ok } => {
                if !ok
                    && let Some(s) = self.session.as_mut()
                    && s.activity == Some(at)
                {
                    s.activity = None;
                }
            }
            Rest::Reply { key, reply } => self.out.send(Event::Reply { key, reply }),
        }
    }

    /// A renewal ended: keep both new tokens (the server revoked the
    /// refresh token it was sent), schedule the next, and reopen the socket
    /// that waited for it.
    fn renewed(&mut self, result: Result<Tokens, SignInError>) {
        if let Err(error) = &result
            && (error.refused || error.end.is_some())
        {
            self.refuse_for(&error.message, error.end);
            return;
        }
        let generation = self.next_id();
        let Some(s) = self.session.as_mut() else {
            return;
        };
        s.renewing = false;
        s.renewal += 1;
        // Requests refused with 401 retry with the new token, or fail.
        let fresh = result.as_ref().ok().map(|tokens| tokens.token.clone());
        for waiter in s.renew_waiters.drain(..) {
            let _ = waiter.send(fresh.clone());
        }
        let reopen = s
            .reopen
            .take()
            .filter(|socket| *socket == s.generation && s.socket.is_none());
        match result {
            Ok(tokens) => {
                s.api.token = Some(tokens.token.clone());
                s.api.refresh = Some(tokens.refresh);
                s.api.token_ttl = tokens.ttl;
                schedule(
                    &self.inputs,
                    renew_after(tokens.ttl),
                    Input::Renew(s.id, s.renewal),
                );
                if reopen.is_some() {
                    s.generation = generation;
                    // Replaces (and so aborts) the previous socket's task.
                    s.reader = spawn_socket(
                        self.inputs.clone(),
                        generation,
                        ws_url(&s.api.base),
                        tokens.token,
                        self.heartbeat,
                    );
                }
            }
            Err(error) => {
                // The old token may serve a little longer.
                let retry = RENEW_RETRY.min(renew_after(s.api.token_ttl));
                schedule(&self.inputs, retry, Input::Renew(s.id, s.renewal));
                if let Some(socket) = reopen {
                    s.failures += 1;
                    let wait = backoff(s.failures);
                    self.out.send(Event::Link(Link::Reconnecting {
                        attempt: s.failures,
                        retry_in_secs: wait.as_secs(),
                        reason: format!("Renewing the session failed: {}", error.message),
                    }));
                    schedule(&self.inputs, wait, Input::Retry(socket));
                }
            }
        }
    }

    fn socket(&mut self, socket: Socket) {
        match socket {
            Socket::Open(generation, sender) => {
                let Some(s) = self.session.as_mut().filter(|s| s.generation == generation) else {
                    return;
                };
                let reconnected = s.failures > 0;
                s.failures = 0;
                if !self.subscribed.is_empty() {
                    let _ = sender.try_send(ClientMessage::Subscribe {
                        tag_ids: self.subscribed.clone(),
                    });
                }
                s.socket = Some(sender);
                self.out.send(Event::Link(Link::Live));
                // Tags may have been added, changed or removed, and alarms
                // raised or cleared, while the link was down.
                if reconnected {
                    self.load();
                }
            }
            Socket::Message(generation, message) => {
                if self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
                {
                    self.message(message);
                }
            }
            Socket::Closed(generation, reason) => {
                let Some(s) = self.session.as_mut().filter(|s| s.generation == generation) else {
                    return;
                };
                s.socket = None;
                s.failures += 1;
                for tag in s.writes.abandon() {
                    self.out.send(Event::Written {
                        tag,
                        result: Err("The connection dropped before the device answered".into()),
                        late: false,
                    });
                }
                let wait = backoff(s.failures);
                self.out.send(Event::Link(Link::Reconnecting {
                    attempt: s.failures,
                    retry_in_secs: wait.as_secs(),
                    reason,
                }));
                schedule(&self.inputs, wait, Input::Retry(generation));
            }
        }
    }

    /// A message from the current socket.
    fn message(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::TagUpdate {
                tag_id,
                value,
                quality,
                ts,
                simulated,
                data_quality,
            } => self.out.send(Event::Updates(vec![TagUpdateEntry {
                tag_id,
                value,
                quality,
                ts,
                simulated,
                data_quality,
            }])),
            ServerMessage::TagUpdateBatch { updates } => self.out.send(Event::Updates(updates)),
            ServerMessage::Alarm {
                alarm_id,
                tag_id,
                severity,
                message,
                value,
                ts,
            } => {
                self.out.send(Event::AlarmRaised(RaisedAlarm {
                    alarm_id,
                    tag_id,
                    severity,
                    message,
                    value,
                    ts,
                }));
                self.refresh_alarms();
            }
            // Another operator acknowledged, shelved or unshelved an alarm, or
            // it cleared: fetch the lists again.
            ServerMessage::AlarmUpdate { .. } => self.refresh_alarms(),
            ServerMessage::CommandAck {
                command_id,
                status,
                device_response,
                latency_ms,
                signature_required,
            } => {
                let Some((tag, value, late)) = self
                    .session
                    .as_mut()
                    .and_then(|s| s.writes.acknowledge(&command_id))
                else {
                    return;
                };
                // The server wants the write signed: ask, unless the user
                // has moved on since it timed out.
                if let Some(ask) = signature::ask_of_ack(
                    &status,
                    device_response.as_deref(),
                    signature_required.as_ref(),
                ) && !late
                {
                    self.out.send(Event::SignatureNeeded {
                        action: Signable::TagWrite {
                            tag,
                            value,
                            mode: WriteMode::Direct,
                            reason: String::new(),
                        },
                        ask,
                    });
                    return;
                }
                let ok = matches!(
                    status.as_str(),
                    "ok" | "success" | "acked" | "confirmed" | "written"
                );
                let detail = match (device_response, latency_ms) {
                    (Some(response), Some(ms)) => format!("{status}: {response} ({ms} ms)"),
                    (Some(response), None) => format!("{status}: {response}"),
                    (None, Some(ms)) => format!("{status} ({ms} ms)"),
                    (None, None) => status.clone(),
                };
                self.out.send(Event::Written {
                    tag,
                    result: if ok { Ok(detail) } else { Err(detail) },
                    late,
                });
            }
            // The socket's token was refused: reconnecting with it would
            // fail the same way.
            ServerMessage::AuthError { message } => self.refuse(&message),
            ServerMessage::DeviceStatus {
                device_id,
                online,
                latency_ms,
            } => self.out.send(Event::DeviceStatus {
                device_id,
                online,
                latency_ms,
            }),
            ServerMessage::AuthOk { .. } | ServerMessage::Pong | ServerMessage::HaStatus { .. } => {
            }
            design @ (ServerMessage::DesignJoined { .. }
            | ServerMessage::DesignSync { .. }
            | ServerMessage::DesignAwareness { .. }
            | ServerMessage::DesignError { .. }
            | ServerMessage::DesignRejected { .. }
            | ServerMessage::DesignFlushed { .. }
            | ServerMessage::DesignSessions { .. }
            | ServerMessage::DesignComment { .. }) => self.out.send(Event::Design(design)),
        }
    }
}

/// A task that is aborted when this handle is dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Batches the window has not taken yet beyond which the stress feed skips
/// a tick rather than queue without bound: a console that cannot keep up
/// shows it as a lower applied rate, not as growing memory.
const STRESS_BACKLOG: usize = 64;

/// The user and server a stress test signs in as.
pub const STRESS_USER: &str = "stress";
pub const STRESS_SERVER: &str = "stress://synthetic-plant";

/// Act out a session with a synthetic plant: signed in, live, its tag list,
/// then a batch of updates every [`stress::TICK`] until dropped.
fn spawn_stress(out: Out, options: StressOptions) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(async move {
        let mut feed = StressFeed::new(options);
        out.send(Event::SignedIn {
            username: STRESS_USER.into(),
            role: "admin".into(),
            server: STRESS_SERVER.into(),
            must_change_password: false,
            password_expired: false,
        });
        out.send(Event::Link(Link::Live));
        out.send(Event::Tags(feed.tags()));
        out.send(Event::Alarms {
            alarms: Vec::new(),
            capped: false,
        });
        let mut ticker = tokio::time::interval(stress::TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if out.backlog() > STRESS_BACKLOG {
                continue;
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
                });
            out.send(Event::Updates(feed.next_batch(now)));
        }
    }))
}

/// Connect, authenticate, then forward every server message tagged with
/// `generation` until the socket closes, falls silent for longer than the
/// heartbeat allows, or the returned handle is dropped.
fn spawn_socket(
    inputs: mpsc::UnboundedSender<Input>,
    generation: u64,
    url: String,
    token: String,
    heartbeat: Heartbeat,
) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(async move {
        let connected = tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            None,
            false,
            crate::tls::ws_connector(),
        )
        .await;
        let reason = match connected {
            Err(error) => format!("Cannot reach {url}: {error}"),
            Ok((socket, _)) => {
                let (mut sink, mut stream) = socket.split();
                let Ok(auth) = rmp_serde::to_vec_named(&ClientMessage::Auth { token }) else {
                    let _ = inputs.send(Input::Socket(Socket::Closed(
                        generation,
                        "Cannot encode sign-in".into(),
                    )));
                    return;
                };
                if sink.send(Message::Binary(auth.into())).await.is_err() {
                    "The server closed the connection".to_owned()
                } else {
                    let (sender, mut queue) = mpsc::channel::<ClientMessage>(64);
                    let _ = inputs.send(Input::Socket(Socket::Open(generation, sender)));
                    // Stops with the reader, also when the reader is aborted.
                    // Pings while idle, so a live server always has
                    // something to answer.
                    let writer = AbortOnDrop(tokio::spawn(async move {
                        let mut ping = tokio::time::interval_at(
                            tokio::time::Instant::now() + heartbeat.ping,
                            heartbeat.ping,
                        );
                        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        loop {
                            let frame = tokio::select! {
                                message = queue.recv() => {
                                    let Some(message) = message else { break };
                                    // Named maps: the encoding the server itself sends.
                                    let Ok(bytes) = rmp_serde::to_vec_named(&message) else {
                                        continue;
                                    };
                                    Message::Binary(bytes.into())
                                }
                                _ = ping.tick() => Message::Ping(Vec::new().into()),
                            };
                            if sink.send(frame).await.is_err() {
                                break;
                            }
                        }
                    }));
                    let mut reason = "The server closed the connection".to_owned();
                    loop {
                        let Ok(frame) = tokio::time::timeout(heartbeat.silent, stream.next()).await
                        else {
                            reason = format!(
                                "No answer from the server for {} s",
                                heartbeat.silent.as_secs_f32().round()
                            );
                            break;
                        };
                        let Some(frame) = frame else {
                            break;
                        };
                        match frame {
                            Ok(Message::Binary(data)) => {
                                if let Ok(message) = rmp_serde::from_slice::<ServerMessage>(&data)
                                    && inputs
                                        .send(Input::Socket(Socket::Message(generation, message)))
                                        .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(Message::Close(_)) => break,
                            Err(error) => {
                                reason = error.to_string();
                                break;
                            }
                            // Pongs and other frames only show the link lives.
                            Ok(_) => {}
                        }
                    }
                    drop(writer);
                    reason
                }
            }
        };
        let _ = inputs.send(Input::Socket(Socket::Closed(generation, reason)));
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The actor with a session against a closed port: nothing it spawns
    /// answers, so every answer is one the test feeds in.
    struct Harness {
        runtime: tokio::runtime::Runtime,
        actor: Actor,
        events: async_channel::Receiver<Event>,
        inputs: mpsc::UnboundedReceiver<Input>,
    }

    impl Harness {
        fn new() -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            let (out, events) = async_channel::unbounded();
            let (inputs, receiver) = mpsc::unbounded_channel();
            Self {
                runtime,
                actor: Actor::new(Out(out), inputs),
                events,
                inputs: receiver,
            }
        }

        fn sign_in(&mut self) -> u64 {
            self.sign_in_at("http://127.0.0.1:9")
        }

        fn sign_in_at(&mut self, url: &str) -> u64 {
            let mut api = VoltrusApi::new(url);
            api.token = Some("token".into());
            let _entered = self.runtime.enter();
            api.refresh = Some("refresh".into());
            self.actor.begin(api, None, SessionPolicy::default());
            self.session().id
        }

        /// Let the spawned tasks run for a while.
        fn run_for(&self, duration: Duration) {
            // The timer must be made inside the runtime.
            self.runtime
                .block_on(async move { tokio::time::sleep(duration).await });
        }

        fn session(&self) -> &Session {
            self.actor.session.as_ref().expect("a session")
        }

        fn feed(&mut self, input: Input) {
            self.runtime.block_on(self.actor.handle(input));
        }

        fn socket(&mut self, socket: Socket) {
            self.feed(Input::Socket(socket));
        }

        fn events(&self) -> Vec<Event> {
            std::iter::from_fn(|| self.events.try_recv().ok()).collect()
        }
    }

    fn refused(message: &str) -> SignInError {
        SignInError {
            message: message.into(),
            refused: true,
            end: None,
        }
    }

    fn unreachable() -> SignInError {
        SignInError {
            message: "connect failed".into(),
            refused: false,
            end: None,
        }
    }

    fn is_failed(event: Option<&Event>, text: &str) -> bool {
        matches!(event, Some(Event::Link(Link::Failed(reason))) if reason.contains(text))
    }

    #[test]
    fn websocket_url_follows_the_http_scheme() {
        assert_eq!(ws_url("http://plant:3100/"), "ws://plant:3100/api/v1/ws");
        assert_eq!(
            ws_url("https://scada.example"),
            "wss://scada.example/api/v1/ws"
        );
    }

    #[test]
    fn reconnects_back_off_and_cap() {
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(9), Duration::from_secs(10));
    }

    #[test]
    fn open_alarms_drop_resolved_and_repeats() {
        let alarm = |id: i64, state: &str, resolved_at: Option<i64>| Alarm {
            id,
            state: state.into(),
            resolved_at,
            ..Alarm::default()
        };
        let open = open_alarms([
            vec![alarm(1, "active", None)],
            vec![
                alarm(2, "acknowledged", None),
                alarm(3, "resolved", Some(9)),
            ],
            vec![alarm(4, "shelved", None), alarm(1, "active", None)],
        ]);
        let ids: Vec<i64> = open.iter().map(|alarm| alarm.id).collect();
        assert_eq!(ids, [1, 2, 4]);
    }

    #[test]
    fn answers_for_an_ended_session_are_dropped() {
        let mut h = Harness::new();
        let first = h.sign_in();
        h.feed(Input::Command(Command::SignOut));
        let second = h.sign_in();
        assert_ne!(first, second);
        h.events();
        h.feed(Input::Rest(
            first,
            Rest::Tags(Ok(vec![DataSource::default()])),
        ));
        h.feed(Input::Rest(
            first,
            Rest::Alarms(Ok((vec![Alarm::default()], false))),
        ));
        h.feed(Input::Rest(
            first,
            Rest::Action {
                action: "Acknowledge alarm 1".into(),
                result: Ok(()),
            },
        ));
        assert!(
            h.events().is_empty(),
            "the old session's answers are dropped"
        );
        assert_eq!(
            h.session().alarms,
            Refresh {
                running: true,
                dirty: false
            },
            "the old session's fetch does not hold up the new one's"
        );
        h.feed(Input::Rest(
            second,
            Rest::Tags(Ok(vec![DataSource::default()])),
        ));
        assert!(matches!(h.events().as_slice(), [Event::Tags(tags)] if tags.len() == 1));
    }

    /// Accepts connections until the WebSocket upgrade request arrives, then
    /// waits up to five seconds for the console to close that connection.
    /// Never answers, so the console's socket task waits on it forever.
    fn websocket_closed(listener: &std::net::TcpListener) -> bool {
        use std::io::Read;
        let mut others = Vec::new();
        loop {
            let Ok((mut connection, _)) = listener.accept() else {
                return false;
            };
            if connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .is_err()
            {
                return false;
            }
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match connection.read(&mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => return false,
                }
            }
            if head.starts_with(b"GET /api/v1/ws ") {
                // Ok only at end of stream; a timeout is an error.
                return connection.read_to_end(&mut Vec::new()).is_ok();
            }
            // A REST request: keep it open, unanswered.
            others.push(connection);
        }
    }

    #[test]
    fn signing_out_closes_the_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (report, closed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = report.send(websocket_closed(&listener));
        });
        let mut h = Harness::new();
        h.sign_in_at(&url);
        // The socket task connects and waits for the upgrade answer.
        h.run_for(Duration::from_millis(300));
        h.feed(Input::Command(Command::SignOut));
        h.run_for(Duration::from_millis(300));
        assert_eq!(
            closed.recv_timeout(Duration::from_secs(10)),
            Ok(true),
            "signing out aborts the socket task, which closes the connection"
        );
    }

    #[test]
    fn messages_from_an_older_socket_are_ignored() {
        let mut h = Harness::new();
        let id = h.sign_in();
        let old = h.session().generation;
        let (sender, _queue) = mpsc::channel(4);
        h.socket(Socket::Open(old, sender));
        h.socket(Socket::Closed(old, "gone".into()));
        h.feed(Input::Retry(old));
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("fresh", "r2")))));
        let current = h.session().generation;
        assert_ne!(old, current);
        assert_eq!(h.session().api.token.as_deref(), Some("fresh"));
        h.events();
        let batch = || ServerMessage::TagUpdateBatch {
            updates: Vec::new(),
        };
        h.socket(Socket::Message(old, batch()));
        h.socket(Socket::Closed(old, "late close".into()));
        assert!(h.events().is_empty());
        h.socket(Socket::Message(current, batch()));
        assert!(matches!(h.events().as_slice(), [Event::Updates(_)]));
    }

    #[test]
    fn a_full_alarm_list_is_cut_and_reported() {
        let alarms = |count: i64, from: i64| -> Vec<Alarm> {
            (from..from + count)
                .map(|id| Alarm {
                    id,
                    ..Alarm::default()
                })
                .collect()
        };
        let limit = OPEN_ALARMS_LIMIT as i64;
        let (lists, capped) = cap_lists([alarms(limit + 1, 0), alarms(3, 1000), Vec::new()]);
        assert!(capped, "one more than the limit came back");
        assert_eq!(lists[0].len(), OPEN_ALARMS_LIMIT);
        assert_eq!(lists[1].len(), 3);
        let (_, capped) = cap_lists([alarms(limit, 0), Vec::new(), Vec::new()]);
        assert!(!capped, "exactly the limit is all of them");
    }

    #[test]
    fn a_refresh_asked_for_during_a_fetch_runs_after_it() {
        let mut refresh = Refresh::default();
        assert!(refresh.request());
        assert!(!refresh.request());
        assert!(!refresh.request());
        assert!(
            refresh.finish(),
            "one more fetch for the requests meanwhile"
        );
        assert!(!refresh.finish());
        assert_eq!(refresh, Refresh::default());
    }

    #[test]
    fn the_actor_fetches_again_and_reports_a_failed_fetch() {
        let mut h = Harness::new();
        let id = h.sign_in();
        assert!(h.session().alarms.running, "signing in fetches the alarms");
        h.feed(Input::Command(Command::RefreshAlarms));
        assert!(h.session().alarms.dirty);
        h.feed(Input::Rest(id, Rest::Alarms(Ok((Vec::new(), false)))));
        assert_eq!(
            h.session().alarms,
            Refresh {
                running: true,
                dirty: false
            }
        );
        h.feed(Input::Rest(id, Rest::Alarms(Err("HTTP 502".into()))));
        assert_eq!(h.session().alarms, Refresh::default());
        assert!(matches!(
            h.events().as_slice(),
            [Event::Alarms { .. }, Event::AlarmsFailed(error)] if error == "HTTP 502"
        ));
    }

    #[test]
    fn writes_match_only_their_own_acks_even_late_ones() {
        let mut writes = Writes::new("abc".into());
        let first = writes.issue(11, 1.0);
        let second = writes.issue(12, 2.0);
        assert_ne!(first, second);
        assert!(first.starts_with("native-abc-"));
        assert_eq!(writes.acknowledge("native-other-1"), None);
        assert_eq!(writes.time_out(&first), Some(11));
        assert_eq!(writes.time_out(&first), None, "reported once");
        assert_eq!(writes.acknowledge(&first), Some((11, 1.0, true)));
        assert_eq!(writes.acknowledge(&first), None);
        assert_eq!(writes.abandon(), [12]);
        assert_eq!(writes.acknowledge(&second), None);
        assert_ne!(nonce(), nonce());
    }

    #[test]
    fn a_write_goes_out_on_the_socket_and_a_late_ack_corrects_its_timeout() {
        let mut h = Harness::new();
        let id = h.sign_in();
        let write = || Input::Command(Command::Write { id: 7, value: 1.5 });
        h.feed(write());
        let (sender, mut queue) = mpsc::channel(4);
        let generation = h.session().generation;
        h.socket(Socket::Open(generation, sender));
        h.feed(write());
        let Ok(ClientMessage::TagWrite {
            tag_id,
            value,
            command_id: Some(command_id),
            signature: None,
        }) = queue.try_recv()
        else {
            panic!("expected a tag write on the socket");
        };
        assert_eq!((tag_id.as_str(), value), ("7", 1.5));
        assert!(command_id.starts_with(&format!("native-{}-", h.session().writes.nonce)));
        h.feed(Input::WriteTimeout(id, command_id.clone()));
        h.socket(Socket::Message(
            generation,
            ServerMessage::CommandAck {
                command_id,
                status: "ok".into(),
                device_response: None,
                latency_ms: Some(12),
                signature_required: None,
            },
        ));
        let events = h.events();
        assert!(matches!(
            events.as_slice(),
            [
                Event::Written { result: Err(not_connected), late: false, .. },
                Event::Link(Link::Live),
                Event::Written { result: Err(_), late: false, .. },
                Event::Written { tag, result: Ok(detail), late: true },
            ] if not_connected == "Not connected" && *tag == 7 && detail == "ok (12 ms)"
        ));
    }

    /// The server wants a direct write signed: the console is asked, and
    /// the signed write goes out on the socket with the same value.
    #[test]
    fn a_direct_write_asks_for_a_signature_and_sends_it() {
        let mut h = Harness::new();
        h.sign_in();
        let (sender, mut queue) = mpsc::channel(4);
        let generation = h.session().generation;
        h.socket(Socket::Open(generation, sender));
        h.events();
        h.feed(Input::Command(Command::Write { id: 7, value: 1.5 }));
        let Ok(ClientMessage::TagWrite {
            command_id: Some(command_id),
            ..
        }) = queue.try_recv()
        else {
            panic!("expected a tag write on the socket");
        };
        let required = crate::signature::SignatureRequired {
            action: "tag_write".into(),
            meaning: "I approve".into(),
        };
        h.socket(Socket::Message(
            generation,
            ServerMessage::CommandAck {
                command_id,
                status: "signature_required".into(),
                device_response: None,
                latency_ms: None,
                signature_required: Some(required.clone()),
            },
        ));
        let events = h.events();
        let [Event::SignatureNeeded { action, ask }] = events.as_slice() else {
            panic!("expected a request for a signature: {events:?}");
        };
        assert_eq!(ask.request, required);
        assert_eq!(
            *action,
            Signable::TagWrite {
                tag: 7,
                value: 1.5,
                mode: WriteMode::Direct,
                reason: String::new()
            }
        );
        let signature = crate::signature::signature(&ask.request, "secret", "batch 7").unwrap();
        h.feed(Input::Command(Command::Sign {
            action: action.clone(),
            signature: signature.clone(),
        }));
        let Ok(ClientMessage::TagWrite {
            tag_id,
            value,
            signature: Some(sent),
            ..
        }) = queue.try_recv()
        else {
            panic!("expected the signed write on the socket");
        };
        assert_eq!((tag_id.as_str(), value), ("7", 1.5));
        assert_eq!(sent, signature);
    }

    fn tokens(token: &str, refresh: &str) -> Tokens {
        Tokens {
            token: token.into(),
            refresh: refresh.into(),
            ttl: None,
        }
    }

    #[test]
    fn a_refused_reconnect_ends_the_session_for_good() {
        let mut h = Harness::new();
        let id = h.sign_in();
        let generation = h.session().generation;
        h.socket(Socket::Closed(generation, "gone".into()));
        h.feed(Input::Retry(generation));
        assert!(h.session().renewing, "a reconnect renews the token first");
        // A server that is merely unreachable is tried again.
        h.feed(Input::Rest(id, Rest::Renewed(Err(unreachable()))));
        assert!(h.actor.session.is_some());
        assert!(matches!(
            h.events().last(),
            Some(Event::Link(Link::Reconnecting { .. }))
        ));
        h.feed(Input::Retry(generation));
        h.feed(Input::Rest(
            id,
            Rest::Renewed(Err(refused("Invalid credentials"))),
        ));
        assert!(h.actor.session.is_none(), "no more renewals");
        h.socket(Socket::Closed(generation, "gone".into()));
        h.feed(Input::Retry(generation));
        let events = h.events();
        assert!(is_failed(
            events.last(),
            "Your session ended (Invalid credentials)"
        ));
    }

    #[test]
    fn a_refused_renewal_or_socket_token_ends_the_session() {
        let mut h = Harness::new();
        let id = h.sign_in();
        h.feed(Input::Rest(id, Rest::Renewed(Err(unreachable()))));
        assert!(h.actor.session.is_some(), "a missed renewal is tried again");
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("renewed", "r2")))));
        assert_eq!(h.session().api.token.as_deref(), Some("renewed"));
        h.feed(Input::Rest(
            id,
            Rest::Renewed(Err(refused("Account locked. Try again later."))),
        ));
        assert!(h.actor.session.is_none());
        assert!(is_failed(
            h.events().last(),
            "Your session ended (Account locked. Try again later). Please sign in again."
        ));

        h.sign_in();
        let generation = h.session().generation;
        let (sender, _queue) = mpsc::channel(4);
        h.socket(Socket::Open(generation, sender));
        h.socket(Socket::Message(
            generation,
            ServerMessage::AuthError {
                message: "Invalid token".into(),
            },
        ));
        h.socket(Socket::Closed(generation, "closed".into()));
        assert!(h.actor.session.is_none());
        assert!(
            is_failed(h.events().last(), "Invalid token"),
            "not overwritten by the close"
        );
    }

    #[test]
    fn renewals_come_at_two_thirds_of_the_token_lifetime() {
        assert_eq!(renew_after(None), RENEW_EVERY);
        assert_eq!(
            renew_after(Some(Duration::from_secs(15 * 60))),
            Duration::from_secs(10 * 60)
        );
        // An edition's 5-minute idle timeout shortens the token.
        assert_eq!(
            renew_after(Some(Duration::from_secs(300))),
            Duration::from_secs(200)
        );
        assert_eq!(
            renew_after(Some(Duration::from_millis(900))),
            Duration::from_secs(1)
        );
    }

    fn sign_in_with(h: &mut Harness, policy: SessionPolicy) -> u64 {
        let mut api = VoltrusApi::new("http://127.0.0.1:9");
        api.token = Some("token".into());
        api.refresh = Some("refresh".into());
        let _entered = h.runtime.enter();
        h.actor.begin(api, None, policy);
        h.session().id
    }

    #[test]
    fn user_input_is_reported_throttled_only_with_an_idle_timeout() {
        let mut h = Harness::new();
        h.sign_in();
        let start = Instant::now();
        {
            let _entered = h.runtime.enter();
            h.actor.activity(start);
        }
        assert_eq!(h.session().activity, None, "no idle timeout, no reports");

        let mut h = Harness::new();
        sign_in_with(
            &mut h,
            SessionPolicy {
                idle_timeout_secs: Some(120),
                absolute_timeout_secs: None,
            },
        );
        let _entered = h.runtime.enter();
        h.actor.activity(start);
        assert_eq!(h.session().activity, Some(start));
        // Within a third of the timeout: not again.
        h.actor.activity(start + Duration::from_secs(39));
        assert_eq!(h.session().activity, Some(start));
        h.actor.activity(start + Duration::from_secs(40));
        let sent = start + Duration::from_secs(40);
        assert_eq!(h.session().activity, Some(sent));
        drop(_entered);
        // A report the server did not take does not count: the next
        // input reports again.
        let id = h.session().id;
        h.feed(Input::Rest(
            id,
            Rest::Activity {
                at: start,
                ok: false,
            },
        ));
        assert_eq!(h.session().activity, Some(sent), "an older report");
        h.feed(Input::Rest(id, Rest::Activity { at: sent, ok: true }));
        assert_eq!(h.session().activity, Some(sent));
        h.feed(Input::Rest(
            id,
            Rest::Activity {
                at: sent,
                ok: false,
            },
        ));
        assert_eq!(h.session().activity, None);
    }

    #[test]
    fn a_session_the_server_ended_says_why_in_the_web_clients_words() {
        let mut h = Harness::new();
        let id = sign_in_with(
            &mut h,
            SessionPolicy {
                idle_timeout_secs: Some(15 * 60),
                absolute_timeout_secs: None,
            },
        );
        h.feed(Input::Rest(
            id,
            Rest::Renewed(Err(SignInError {
                message: "Signed out after a period of inactivity".into(),
                refused: true,
                end: Some(SessionEnd::Idle),
            })),
        ));
        assert!(h.actor.session.is_none());
        assert!(is_failed(
            h.events().last(),
            "You were signed out after 15 minutes of inactivity."
        ));

        let id = h.sign_in();
        h.feed(Input::Rest(
            id,
            Rest::Renewed(Err(SignInError {
                message: "The session reached its maximum length; sign in again".into(),
                refused: true,
                end: Some(SessionEnd::Expired),
            })),
        ));
        assert!(is_failed(
            h.events().last(),
            "Your session reached its maximum length. Please sign in again."
        ));
    }

    #[test]
    fn a_refused_request_waits_for_one_renewal_and_gets_its_token() {
        let mut h = Harness::new();
        let id = h.sign_in();
        // Renewed since the request went out: the current token at once.
        let (answer, mut early) = oneshot::channel();
        h.feed(Input::Hook(
            id,
            HookRequest::Renew {
                stale: "older".into(),
                answer,
            },
        ));
        assert_eq!(early.try_recv(), Ok(Some("token".into())));
        assert!(!h.session().renewing);

        // Still the token refused: one renewal for both waiters.
        let (first, mut one) = oneshot::channel();
        let (second, mut two) = oneshot::channel();
        for answer in [first, second] {
            h.feed(Input::Hook(
                id,
                HookRequest::Renew {
                    stale: "token".into(),
                    answer,
                },
            ));
        }
        assert!(h.session().renewing);
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("fresh", "r2")))));
        assert_eq!(one.try_recv(), Ok(Some("fresh".into())));
        assert_eq!(two.try_recv(), Ok(Some("fresh".into())));

        // A renewal that fails answers `None`: the request fails as it was.
        let (answer, mut failed) = oneshot::channel();
        h.feed(Input::Hook(
            id,
            HookRequest::Renew {
                stale: "fresh".into(),
                answer,
            },
        ));
        h.feed(Input::Rest(id, Rest::Renewed(Err(unreachable()))));
        assert_eq!(failed.try_recv(), Ok(None));
    }

    #[test]
    fn a_request_waiting_for_a_signature_gets_it_or_is_declined() {
        let mut h = Harness::new();
        let id = h.sign_in();
        h.events();
        let ask = Ask {
            request: crate::ws_types::SignatureRequired {
                action: "recipe_load".into(),
                meaning: "I approve".into(),
            },
            error: None,
        };
        let (answer, mut signed) = oneshot::channel();
        h.feed(Input::Hook(
            id,
            HookRequest::Sign {
                id: 41,
                what: "Load recipe 4".into(),
                ask: ask.clone(),
                answer,
            },
        ));
        let action = Signable::Request {
            id: 41,
            what: "Load recipe 4".into(),
        };
        assert!(matches!(
            h.events().as_slice(),
            [Event::SignatureNeeded { action: asked, .. }] if *asked == action
        ));
        let signature = signature::signature(&ask.request, "secret", "batch").unwrap();
        h.feed(Input::Command(Command::Sign {
            action: action.clone(),
            signature: signature.clone(),
        }));
        assert_eq!(signed.try_recv(), Ok(Some(signature)));
        h.feed(Input::Hook(
            id,
            HookRequest::Signed {
                id: 41,
                what: "Load recipe 4".into(),
                result: Ok(()),
            },
        ));
        assert!(matches!(
            h.events().as_slice(),
            [Event::Signed {
                result: Ok(None),
                ..
            }]
        ));

        let (answer, mut declined) = oneshot::channel();
        h.feed(Input::Hook(
            id,
            HookRequest::Sign {
                id: 42,
                what: "Stop flow f".into(),
                ask,
                answer,
            },
        ));
        h.feed(Input::Command(Command::DeclineSign(Signable::Request {
            id: 42,
            what: "Stop flow f".into(),
        })));
        assert_eq!(declined.try_recv(), Ok(None));
    }

    #[test]
    fn a_reconnect_after_a_drop_loads_the_tags_and_alarms_again() {
        // A server that reports each request's first line and never
        // answers: the fetch is seen as it starts. (Waiting for a fetch to
        // fail against a closed port instead depends on the system: Linux
        // refuses at once, Windows retries the connection for about two
        // seconds.)
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (report, requests) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut open = Vec::new();
            for connection in listener.incoming() {
                let Ok(mut connection) = connection else {
                    return;
                };
                let mut head = Vec::new();
                let mut byte = [0_u8; 1];
                while !head.ends_with(b"\r\n") {
                    match connection.read(&mut byte) {
                        Ok(1) => head.push(byte[0]),
                        _ => break,
                    }
                }
                if report
                    .send(String::from_utf8_lossy(&head).trim().to_owned())
                    .is_err()
                {
                    return;
                }
                open.push(connection);
            }
        });
        let tag_fetches = |wait: Duration| {
            let until = Instant::now() + wait;
            let mut count = 0;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match requests.recv_timeout(left) {
                    Ok(line) if line.starts_with("GET /api/v1/data-sources ") => count += 1,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            count
        };

        let mut h = Harness::new();
        let id = h.sign_in_at(&url);
        h.run_for(Duration::from_millis(300));
        assert_eq!(tag_fetches(Duration::from_millis(500)), 1, "the first load");
        let generation = h.session().generation;
        let (sender, _queue) = mpsc::channel(4);
        h.socket(Socket::Open(generation, sender));
        h.run_for(Duration::from_millis(100));
        assert_eq!(
            tag_fetches(Duration::from_millis(300)),
            0,
            "a first open loads nothing more"
        );
        h.feed(Input::Rest(id, Rest::Alarms(Ok((Vec::new(), false)))));
        assert!(!h.session().alarms.running);
        h.socket(Socket::Closed(generation, "gone".into()));
        h.feed(Input::Retry(generation));
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("fresh", "r2")))));
        let current = h.session().generation;
        let (sender, _queue) = mpsc::channel(4);
        h.socket(Socket::Open(current, sender));
        h.run_for(Duration::from_millis(300));
        assert_eq!(
            tag_fetches(Duration::from_secs(2)),
            1,
            "the tag list is fetched again"
        );
        assert!(h.session().alarms.running, "and the alarms");
    }

    /// A WebSocket server on 127.0.0.1 that completes the handshake and
    /// then reads (answering pings) or not.
    fn websocket_server(h: &Harness, reads: bool) -> String {
        let listener = h.runtime.block_on(async {
            tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("listener")
        });
        let url = format!("http://{}", listener.local_addr().expect("address"));
        h.runtime.spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                return;
            };
            if reads {
                while let Some(Ok(_)) = socket.next().await {}
            } else {
                tokio::time::sleep(Duration::from_secs(30)).await;
                drop(socket);
            }
        });
        url
    }

    fn closed_reason(h: &mut Harness) -> Option<String> {
        std::iter::from_fn(|| h.inputs.try_recv().ok()).find_map(|input| match input {
            Input::Socket(Socket::Closed(_, reason)) => Some(reason),
            _ => None,
        })
    }

    #[test]
    fn a_silent_socket_is_closed_and_a_pinged_one_stays() {
        let mut h = Harness::new();
        h.actor.heartbeat = Heartbeat {
            ping: Duration::from_millis(50),
            silent: Duration::from_millis(250),
        };
        let url = websocket_server(&h, false);
        h.sign_in_at(&url);
        h.run_for(Duration::from_millis(800));
        let reason = closed_reason(&mut h).expect("the silent socket closes");
        assert!(reason.contains("No answer from the server"), "{reason}");

        let mut h = Harness::new();
        h.actor.heartbeat = Heartbeat {
            ping: Duration::from_millis(50),
            silent: Duration::from_millis(250),
        };
        let url = websocket_server(&h, true);
        h.sign_in_at(&url);
        h.run_for(Duration::from_millis(800));
        assert_eq!(closed_reason(&mut h), None, "pongs keep it open");
    }

    #[test]
    fn a_closed_socket_leaves_live() {
        let mut h = Harness::new();
        h.sign_in();
        let generation = h.session().generation;
        let (sender, _queue) = mpsc::channel(4);
        h.socket(Socket::Open(generation, sender));
        h.socket(Socket::Closed(
            generation,
            "No answer from the server for 30 s".into(),
        ));
        assert!(matches!(
            h.events().last(),
            Some(Event::Link(Link::Reconnecting { reason, .. })) if reason.contains("No answer")
        ));
    }

    #[test]
    fn a_session_held_for_a_password_change_opens_its_feed_once_changed() {
        let mut h = Harness::new();
        let mut api = VoltrusApi::new("http://127.0.0.1:9");
        api.token = Some("token".into());
        api.refresh = Some("refresh".into());
        {
            let _entered = h.runtime.enter();
            h.actor
                .begin(api, Some("generated".into()), SessionPolicy::default());
        }
        let id = h.session().id;
        let generation = h.session().generation;
        assert!(h.session().held);
        // Nothing asks the server for data the session may not have yet.
        h.feed(Input::Command(Command::RefreshAlarms));
        h.run_for(Duration::from_millis(50));
        assert!(
            std::iter::from_fn(|| h.inputs.try_recv().ok())
                .all(|input| !matches!(input, Input::Rest(_, Rest::Tags(_) | Rest::Alarms(_)))),
            "no tags or alarms loaded while held"
        );

        h.feed(Input::Rest(
            id,
            Rest::PasswordChanged(Err("Current password is incorrect".into())),
        ));
        assert!(h.session().held, "still held after a failed change");
        h.feed(Input::Rest(id, Rest::PasswordChanged(Ok(()))));
        assert!(!h.session().held);
        assert_ne!(h.session().generation, generation, "the socket opened");
    }

    #[test]
    fn a_password_change_required_mid_session_says_so() {
        let mut h = Harness::new();
        h.sign_in();
        let generation = h.session().generation;
        h.socket(Socket::Message(
            generation,
            ServerMessage::AuthError {
                message: "password_change_required: Change your password before you continue"
                    .into(),
            },
        ));
        assert!(h.actor.session.is_none());
        assert!(is_failed(
            h.events().last(),
            "Your password must be changed. Sign in again to change it."
        ));
    }

    #[test]
    fn a_renewal_keeps_the_new_refresh_token_for_the_sign_out() {
        let mut h = Harness::new();
        let id = h.sign_in();
        assert_eq!(h.session().api.refresh.as_deref(), Some("refresh"));
        h.feed(Input::Renew(id, 0));
        assert!(h.session().renewing);
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("t2", "r2")))));
        let s = h.session();
        assert_eq!(s.api.token.as_deref(), Some("t2"));
        assert_eq!(
            s.api.refresh.as_deref(),
            Some("r2"),
            "the server revoked the first refresh token; sign-out sends this one"
        );
        assert!(!s.renewing);
        assert_eq!(s.renewal, 1);
    }

    #[test]
    fn one_renewal_at_a_time_and_only_the_latest_schedule() {
        let mut h = Harness::new();
        let id = h.sign_in();
        let generation = h.session().generation;
        h.feed(Input::Renew(id, 0));
        // The socket drops while the renewal is on its way: the reconnect
        // waits for it rather than sending the same refresh token again.
        h.socket(Socket::Closed(generation, "gone".into()));
        h.feed(Input::Retry(generation));
        assert_eq!(h.session().reopen, Some(generation));
        h.feed(Input::Rest(id, Rest::Renewed(Ok(tokens("t2", "r2")))));
        assert_ne!(h.session().generation, generation, "the socket reopened");
        assert_eq!(h.session().reopen, None);
        // The schedule from before the renewal is stale.
        h.feed(Input::Renew(id, 0));
        assert!(!h.session().renewing);
        h.feed(Input::Renew(id, 1));
        assert!(h.session().renewing);
    }

    #[test]
    fn the_password_is_kept_only_until_the_wanted_change() {
        assert_eq!(
            current_password(String::new(), Some("signed-in")).as_deref(),
            Some("signed-in")
        );
        assert_eq!(
            current_password("typed".into(), None).as_deref(),
            Some("typed")
        );
        assert_eq!(current_password(String::new(), None), None);
        let mut h = Harness::new();
        let id = h.sign_in();
        assert_eq!(h.session().password, None, "renewals do not need it");
        h.feed(Input::Command(Command::ChangePassword {
            current: String::new(),
            new: "n3w-secret".into(),
        }));
        assert!(matches!(
            h.events().as_slice(),
            [Event::PasswordChanged(Err(error))] if error == "Enter the current password"
        ));

        h.actor.session.as_mut().expect("a session").password = Some("secret".into());
        h.feed(Input::Rest(
            id,
            Rest::PasswordChanged(Err("Current password is incorrect".into())),
        ));
        assert_eq!(h.session().password.as_deref(), Some("secret"));
        h.feed(Input::Rest(id, Rest::PasswordChanged(Ok(()))));
        assert_eq!(h.session().password, None, "not kept once changed");
        assert!(matches!(
            h.events().as_slice(),
            [
                Event::PasswordChanged(Err(_)),
                Event::PasswordChanged(Ok(()))
            ]
        ));
    }

    /// Accepts connections until `POST /api/v1/auth/logout` arrives; its
    /// request head.
    fn logout_request(listener: &std::net::TcpListener) -> Option<String> {
        use std::io::{Read, Write};
        let mut others = Vec::new();
        loop {
            let (mut connection, _) = listener.accept().ok()?;
            connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .ok()?;
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match connection.read(&mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => return None,
                }
            }
            if head.starts_with(b"POST /api/v1/auth/logout ") {
                let _ = connection.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                );
                return Some(String::from_utf8_lossy(&head).into_owned());
            }
            others.push(connection);
        }
    }

    /// A session against a server that records its sign-out, ended by
    /// `command`: the sign-out's request head, if one came.
    fn sign_out_by(command: Command) -> Option<String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (report, logout) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = report.send(logout_request(&listener));
        });
        let mut h = Harness::new();
        h.sign_in_at(&url);
        h.run_for(Duration::from_millis(100));
        h.feed(Input::Command(command));
        h.run_for(Duration::from_millis(300));
        logout.recv_timeout(Duration::from_secs(10)).ok().flatten()
    }

    #[test]
    fn quitting_and_a_stress_run_sign_the_session_out() {
        for command in [
            Command::Shutdown,
            Command::Stress(StressOptions::default()),
            Command::SignOut,
        ] {
            let name = format!("{command:?}");
            let head = sign_out_by(command)
                .unwrap_or_else(|| panic!("{name} did not sign the session out"));
            assert!(
                head.contains("voltrus_refresh=refresh"),
                "{name} revokes the refresh token: {head}"
            );
        }
    }

    #[test]
    fn commands_keep_passwords_out_of_debug_output() {
        let sign_in = Command::SignIn {
            url: "http://plant".into(),
            username: "admin".into(),
            password: "hunter22".into(),
            code: Some("hunter44".into()),
        };
        let change = Command::ChangePassword {
            current: "hunter22".into(),
            new: "hunter33".into(),
        };
        let text = format!("{sign_in:?} {change:?}");
        assert!(text.contains("admin"));
        assert!(!text.contains("hunter"));
    }

    /// The answer a spawned REST task sent back to the actor, if one did
    /// within a second.
    fn spawned_reply(h: &mut Harness) -> Option<(u64, CallKey, Reply)> {
        for _ in 0..100 {
            h.run_for(Duration::from_millis(10));
            while let Ok(input) = h.inputs.try_recv() {
                if let Input::Rest(session, Rest::Reply { key, reply }) = input {
                    return Some((session, key, reply));
                }
            }
        }
        None
    }

    #[test]
    fn a_generic_call_runs_with_the_session_and_answers_under_its_key() {
        let mut h = Harness::new();
        let id = h.sign_in();
        let key = CallKey::new("alarms.summary").with(3);
        assert_eq!(key.scope(), "alarms");
        h.feed(Input::Command(Command::Call {
            key,
            call: Call::new(|api| async move { Ok(format!("{} answered", api.base)) }),
        }));
        let (session, answered, reply) = spawned_reply(&mut h).expect("the call ran");
        assert_eq!((session, answered), (id, key));
        h.events();
        h.feed(Input::Rest(session, Rest::Reply { key, reply }));
        let Some(Event::Reply { key: got, reply }) = h.events().pop() else {
            panic!("expected the reply as an event");
        };
        assert_eq!(got, key);
        assert_eq!(
            reply.take::<String>().as_deref(),
            Ok("http://127.0.0.1:9 answered")
        );

        // A reply decoded as another type says so instead of panicking.
        let wrong = Reply::ok(5_i64).take::<String>();
        assert!(wrong.is_err_and(|error| error.contains("String")));
    }

    #[test]
    fn calls_need_a_session_and_an_ended_sessions_replies_are_dropped() {
        let mut h = Harness::new();
        let key = CallKey::new("commands.list");
        h.feed(Input::Command(Command::Call {
            key,
            call: Call::get::<serde_json::Value>("/api/v1/commands"),
        }));
        let Some(Event::Reply { reply, .. }) = h.events().pop() else {
            panic!("expected a failed reply");
        };
        assert_eq!(reply.error(), Some("Not signed in"));

        let old = h.sign_in();
        h.feed(Input::Command(Command::SignOut));
        h.sign_in();
        h.events();
        h.feed(Input::Rest(
            old,
            Rest::Reply {
                key,
                reply: Reply::ok(1_i64),
            },
        ));
        assert!(
            h.events().is_empty(),
            "the signed-out session's answer is dropped"
        );
    }

    #[test]
    fn device_status_messages_become_events() {
        let mut h = Harness::new();
        h.sign_in();
        let generation = h.session().generation;
        h.events();
        h.socket(Socket::Message(
            generation,
            ServerMessage::DeviceStatus {
                device_id: "inverter-2".into(),
                online: false,
                latency_ms: Some(40),
            },
        ));
        assert!(matches!(
            h.events().as_slice(),
            [Event::DeviceStatus { device_id, online: false, latency_ms: Some(40) }]
                if device_id == "inverter-2"
        ));
    }

    #[test]
    fn a_stress_test_acts_out_a_session_until_signed_out() {
        let mut h = Harness::new();
        h.sign_in();
        let options = StressOptions {
            tags: 50,
            rate: 5_000,
            seed: 1,
            ..StressOptions::default()
        };
        // `feed` runs inside the runtime, so the feed task spawns there.
        h.feed(Input::Command(Command::Stress(options)));
        assert!(
            h.actor.session.is_none(),
            "the stress test replaces the session"
        );
        h.run_for(Duration::from_millis(200));
        let events = h.events();
        assert!(matches!(
            &events[..4],
            [
                Event::SignedIn { username, server, .. },
                Event::Link(Link::Live),
                Event::Tags(tags),
                Event::Alarms { alarms, capped: false },
            ] if username == STRESS_USER && server == STRESS_SERVER && tags.len() == 50 && alarms.is_empty()
        ));
        let updates: usize = events[4..]
            .iter()
            .map(|event| match event {
                Event::Updates(batch) => batch.len(),
                _ => 0,
            })
            .sum();
        assert!(updates >= 50, "batches of 50 every 10 ms, got {updates}");

        h.feed(Input::Command(Command::SignOut));
        h.run_for(Duration::from_millis(50));
        h.events();
        h.run_for(Duration::from_millis(100));
        assert!(h.events().is_empty(), "signing out stops the feed");
    }

    #[test]
    fn a_public_call_answers_without_a_session() {
        let mut h = Harness::new();
        let key = CallKey::new("shell.providers");
        h.feed(Input::Command(Command::Public {
            base: "http://plant.local:3000/".into(),
            key,
            call: Call::new(|api| async move { Ok((api.base.clone(), api.token.is_none())) }),
        }));
        let mut answer = None;
        for _ in 0..100 {
            h.run_for(Duration::from_millis(10));
            if let Some(Event::PublicReply { key: got, reply }) = h.events().pop() {
                answer = Some((got, reply));
                break;
            }
        }
        let (got, reply) = answer.expect("the public call answered");
        assert_eq!(got, key);
        assert_eq!(
            reply.take::<(String, bool)>(),
            Ok(("http://plant.local:3000".to_owned(), true)),
            "the server's base without a trailing slash, and no token"
        );
        assert!(h.actor.session.is_none(), "no session was started");
    }
}
