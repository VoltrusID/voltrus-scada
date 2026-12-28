//! Driver isolation: protocol drivers in child processes the server supervises.
//!
//! A driver that panics in a way that aborts, overflows its stack, runs out of
//! memory or spins on a runtime thread could take the whole server with it. With
//! `driver_isolation.protocols` listing a protocol, the devices of that protocol
//! are polled by a child process (`voltrus driver-host`, the same executable),
//! one per protocol, each supervised and restarted by the server:
//!
//! * The server sends the child `start` and `stop` lines (JSON) on its stdin;
//!   the child runs the same poller as in-process against a cache of its own and
//!   sends every device snapshot back as a JSON line on stdout, a line when a
//!   device stops answering or answers again, plus a heartbeat every second. The
//!   server puts each snapshot in its cache ([`DeviceCache::replace_snapshot`])
//!   and each link change ([`DeviceCache::set_status`]); everything after that
//!   (live screens, history, alarms) is as before.
//! * **Supervision:** when the child exits, crashes or sends nothing for
//!   [`HANG_TIMEOUT`], it is killed if needed, its devices go offline (bad
//!   quality), and it is started again after a backoff (0.5 s doubling to 30 s,
//!   back to 0.5 s after a minute of good running) with the same devices.
//! * The child exits when its stdin closes, so it never outlives the server.
//!
//! Isolated today: Modbus TCP and OPC UA polling. Writes to devices (command
//! queue) still run in the server process, as does the per-device traffic view
//! (not recorded for isolated devices). Simulated devices run in-process.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::cache::{DeviceCache, DeviceChange};
use crate::models::{DeviceSnapshot, DeviceStatus};

/// A child that sends nothing (not even its heartbeat) for this long is hung.
pub const HANG_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// `driver_isolation` in config.yaml.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DriverIsolationConfig {
    /// Protocols whose devices are polled in a child process: `modbus`,
    /// `opcua`, `s7`, `ethernet_ip`, `dnp3`, `iec104`, `bacnet`, `voltrus_plc`.
    #[serde(default)]
    pub protocols: Vec<String>,
    /// The executable to run as `<exe> driver-host`; default this server's own.
    #[serde(default)]
    pub executable: Option<String>,
}

/// Server to child.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ToChild {
    #[cfg(feature = "modbus")]
    StartModbus {
        config: crate::models::DeviceConfig,
    },
    #[cfg(feature = "opcua")]
    StartOpcua {
        config: crate::models::OpcUaDeviceConfig,
    },
    #[cfg(feature = "s7")]
    StartS7 {
        config: crate::s7::S7DeviceConfig,
    },
    #[cfg(feature = "ethernet-ip")]
    StartEnip {
        config: crate::ethernet_ip::EnipDeviceRuntimeConfig,
    },
    #[cfg(feature = "dnp3")]
    StartDnp3 {
        config: crate::models::Dnp3DeviceConfig,
    },
    #[cfg(feature = "iec104")]
    StartIec104 {
        id: String,
        station: crate::models::Iec104Station,
    },
    #[cfg(feature = "bacnet")]
    StartBacnet {
        config: crate::models::BacnetDeviceConfig,
    },
    StartVoltrusPlc {
        config: crate::voltrus_plc::VoltrusPlcDeviceConfig,
    },
    /// The node's role in a redundant pair (`crate::node_role`), sent at
    /// start and on every change: IEC 104 starts or stops data transfer by
    /// it, and drivers refuse controls on a passive node.
    Role {
        active: bool,
        passive_polling: bool,
    },
    Stop {
        id: String,
    },
    /// Write one value to a device; answered by [`FromChild::Wrote`].
    Write {
        req: u64,
        write: WriteOp,
    },
}

/// A device write the child carries out, with everything it needs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum WriteOp {
    #[cfg(feature = "modbus")]
    Modbus {
        config: crate::models::DeviceConfig,
        register: crate::models::RegisterConfig,
        value: f64,
    },
    #[cfg(feature = "s7")]
    S7 {
        url: String,
        rack: u8,
        slot: u8,
        tag: crate::s7::S7Tag,
        value: f64,
    },
    /// On the poller's own session in the child (keyed like its cache entry).
    #[cfg(feature = "opcua")]
    Opcua {
        session: String,
        node_id: String,
        value: f64,
    },
    #[cfg(feature = "ethernet-ip")]
    Enip {
        addr: String,
        tag_name: String,
        data_type: String,
        value: f64,
    },
    /// A control on the poller's session in the child, else a session of its own.
    #[cfg(feature = "dnp3")]
    Dnp3 {
        device_key: String,
        source_config: String,
        value: f64,
        endpoint: Option<crate::dnp3::commands::Endpoint>,
    },
    /// An integrity poll on the poller's session (answer: points reported).
    #[cfg(feature = "dnp3")]
    Dnp3Integrity { device_key: String },
    #[cfg(feature = "bacnet")]
    Bacnet {
        ip: String,
        port: u16,
        object_type: String,
        object_instance: u32,
        property: String,
        value: f64,
        priority: u8,
    },
    VoltrusPlc {
        url: String,
        transport: String,
        variable: String,
        value: f64,
    },
    /// A command on the station's connection in the child.
    #[cfg(feature = "iec104")]
    Iec104 {
        cache_id: String,
        source_config: String,
        value: f64,
    },
}

/// A write's outcome on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireWriteResult {
    pub success: bool,
    pub device_response: Option<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

impl From<crate::models::WriteResult> for WireWriteResult {
    fn from(r: crate::models::WriteResult) -> Self {
        Self {
            success: r.success,
            device_response: r.device_response,
            error: r.error,
            latency_ms: r.latency_ms,
        }
    }
}

impl From<WireWriteResult> for crate::models::WriteResult {
    fn from(r: WireWriteResult) -> Self {
        Self {
            success: r.success,
            device_response: r.device_response,
            error: r.error,
            latency_ms: r.latency_ms,
        }
    }
}

impl ToChild {
    fn device_id(&self) -> &str {
        match self {
            #[cfg(feature = "modbus")]
            ToChild::StartModbus { config } => &config.id,
            #[cfg(feature = "opcua")]
            ToChild::StartOpcua { config } => &config.id,
            #[cfg(feature = "s7")]
            ToChild::StartS7 { config } => &config.id,
            #[cfg(feature = "ethernet-ip")]
            ToChild::StartEnip { config } => &config.id,
            #[cfg(feature = "dnp3")]
            ToChild::StartDnp3 { config } => &config.id,
            #[cfg(feature = "iec104")]
            ToChild::StartIec104 { id, .. } => id,
            #[cfg(feature = "bacnet")]
            ToChild::StartBacnet { config } => &config.id,
            ToChild::StartVoltrusPlc { config } => &config.id,
            ToChild::Stop { id } => id,
            ToChild::Write { .. } | ToChild::Role { .. } => "",
        }
    }
}

/// Child to server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // one per line, never stored
pub enum FromChild {
    Snap {
        snap: DeviceSnapshot,
    },
    /// The device answers or not, as its driver noted it.
    Link {
        id: String,
        status: DeviceStatus,
    },
    Hb,
    Wrote {
        req: u64,
        result: WireWriteResult,
    },
    /// Sequence-of-events records (`crate::events`) the drivers recorded.
    Events {
        events: Vec<crate::events::EventRecord>,
    },
}

// ── Server side ──

static RESTARTS: AtomicU64 = AtomicU64::new(0);
static PIDS: Mutex<Vec<(&'static str, u32)>> = Mutex::new(Vec::new());

/// The running driver processes: protocol and pid.
pub fn processes() -> Vec<(&'static str, u32)> {
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_pid(protocol: &'static str, pid: Option<u32>) {
    let mut pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
    pids.retain(|(p, _)| *p != protocol);
    if let Some(pid) = pid {
        pids.push((protocol, pid));
    }
}

/// Restarts of driver processes since start, for the readiness probe.
pub fn restarts() -> u64 {
    RESTARTS.load(Ordering::Relaxed)
}

static RESTARTS_OF: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

/// Restarts of the driver process of `protocol` since start.
pub fn restarts_of(protocol: &str) -> u64 {
    RESTARTS_OF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(p, _)| *p == protocol)
        .map_or(0, |(_, n)| *n)
}

enum Cmd {
    Start(ToChild),
    Stop(String),
    Write(u64, WriteOp),
}

type Pending = Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<WireWriteResult>>>>;
static NEXT_REQ: AtomicU64 = AtomicU64::new(1);

/// One supervised child process, for the devices of one protocol.
pub struct Host {
    protocol: &'static str,
    tx: mpsc::UnboundedSender<Cmd>,
    /// The devices the child should poll, by id, with their start line.
    wanted: Arc<Mutex<HashMap<String, ToChild>>>,
    /// Writes sent to the child and not answered yet.
    pending: Pending,
}

/// Keeps one device in its host's child; dropping it (the poller task was
/// aborted) stops the device there.
pub struct Lease {
    host: Arc<Host>,
    id: String,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Removed first, so a snapshot already on its way is dropped.
        self.host
            .wanted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
        let _ = self.host.tx.send(Cmd::Stop(self.id.clone()));
    }
}

impl Host {
    fn start(
        protocol: &'static str,
        cache: DeviceCache,
        executable: std::path::PathBuf,
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let host = Arc::new(Self {
            protocol,
            tx,
            wanted: Arc::new(Mutex::new(HashMap::new())),
            pending: Arc::new(Mutex::new(HashMap::new())),
        });
        tokio::spawn(supervise(
            protocol,
            cache,
            executable,
            host.wanted.clone(),
            host.pending.clone(),
            rx,
        ));
        host
    }

    /// Carry out `op` in the child. A child that dies or is restarted fails
    /// the write; one that does not answer is cut off by the caller's
    /// timeout (the command queue's write timeout). The server never blocks.
    pub async fn write(&self, op: WriteOp) -> crate::models::WriteResult {
        if !crate::node_role::is_active() {
            return crate::models::WriteResult::refused_passive();
        }
        let req = NEXT_REQ.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req, tx);
        let _ = self.tx.send(Cmd::Write(req, op));
        let started = Instant::now();
        let result = match rx.await {
            Ok(r) => r.into(),
            Err(_) => crate::models::WriteResult {
                success: false,
                device_response: None,
                error: Some(format!(
                    "the {} driver process ended before answering the write",
                    self.protocol
                )),
                latency_ms: started.elapsed().as_millis() as u64,
            },
        };
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&req);
        result
    }

    /// Poll a device in the child until the lease is dropped.
    pub fn lease(self: &Arc<Self>, start: ToChild) -> Lease {
        let id = start.device_id().to_string();
        self.wanted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), start.clone());
        let _ = self.tx.send(Cmd::Start(start));
        Lease {
            host: self.clone(),
            id,
        }
    }

    pub fn protocol(&self) -> &'static str {
        self.protocol
    }
}

static CURRENT: Mutex<Option<Isolation>> = Mutex::new(None);

/// The host of `protocol` when this server isolates it (the command queue's
/// writes go there).
pub fn host_for(protocol: &'static str) -> Option<Arc<Host>> {
    let current = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    current.and_then(|i| i.host(protocol))
}

/// The isolated protocols of this server and their hosts (started lazily).
#[derive(Clone)]
pub struct Isolation {
    protocols: Vec<String>,
    executable: std::path::PathBuf,
    cache: DeviceCache,
    hosts: Arc<Mutex<HashMap<&'static str, Arc<Host>>>>,
}

impl Isolation {
    /// `None` when no protocol is isolated or the executable is unknown.
    pub fn new(config: &DriverIsolationConfig, cache: DeviceCache) -> Option<Self> {
        if config.protocols.is_empty() {
            return None;
        }
        let executable = match &config.executable {
            Some(p) => std::path::PathBuf::from(p),
            None => match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    tracing::error!(
                        "Driver isolation is off: this executable's path is unknown ({e})"
                    );
                    return None;
                }
            },
        };
        tracing::info!(
            "Driver isolation: {} polled in child processes of {}",
            config.protocols.join(", "),
            executable.display()
        );
        let isolation = Self {
            protocols: config.protocols.iter().map(|p| p.to_lowercase()).collect(),
            executable,
            cache,
            hosts: Arc::new(Mutex::new(HashMap::new())),
        };
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(isolation.clone());
        Some(isolation)
    }

    /// The host of `protocol` when it is isolated.
    pub fn host(&self, protocol: &'static str) -> Option<Arc<Host>> {
        if !self.protocols.iter().any(|p| p == protocol) {
            return None;
        }
        let mut hosts = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            hosts
                .entry(protocol)
                .or_insert_with(|| {
                    Host::start(protocol, self.cache.clone(), self.executable.clone())
                })
                .clone(),
        )
    }
}

/// Run the child for `protocol`, restart it when it dies or hangs.
async fn supervise(
    protocol: &'static str,
    cache: DeviceCache,
    executable: std::path::PathBuf,
    wanted: Arc<Mutex<HashMap<String, ToChild>>>,
    pending: Pending,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
) {
    let mut backoff = Duration::from_millis(500);
    loop {
        let started = Instant::now();
        let why = run_child(protocol, &cache, &executable, &wanted, &pending, &mut rx).await;
        set_pid(protocol, None);
        // Writes the dead child never answered fail now (their senders drop).
        pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let Some(why) = why else {
            return; // the server is shutting down (no more commands can come)
        };
        let ids: Vec<String> = wanted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in &ids {
            cache.set_status(id, DeviceStatus::Offline).await;
        }
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_millis(500);
        }
        RESTARTS.fetch_add(1, Ordering::Relaxed);
        {
            let mut r = RESTARTS_OF.lock().unwrap_or_else(|e| e.into_inner());
            match r.iter_mut().find(|(p, _)| *p == protocol) {
                Some((_, n)) => *n += 1,
                None => r.push((protocol, 1)),
            }
        }
        tracing::error!(
            "Driver process for {protocol} {why}; its {} device(s) are offline; restarting in {} ms",
            ids.len(),
            backoff.as_millis()
        );
        // Commands that arrive meanwhile only change `wanted` (already done by
        // the lease); the restart sends the whole set.
        let sleep = tokio::time::sleep(backoff);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                cmd = rx.recv() => match cmd {
                    None => return,
                    // No child to carry it out: fail at once.
                    Some(Cmd::Write(req, _)) => {
                        pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&req);
                    }
                    Some(_) => {}
                },
            }
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One life of the child. `None` when the command channel closed.
async fn run_child(
    protocol: &'static str,
    cache: &DeviceCache,
    executable: &std::path::Path,
    wanted: &Mutex<HashMap<String, ToChild>>,
    pending: &Pending,
    rx: &mut mpsc::UnboundedReceiver<Cmd>,
) -> Option<String> {
    let mut child = match tokio::process::Command::new(executable)
        .arg("driver-host")
        .arg(protocol)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Some(format!("could not start ({e})")),
    };
    let pid = child.id().unwrap_or(0);
    set_pid(protocol, Some(pid));
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
    let starts: Vec<ToChild> = wanted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    tracing::info!(
        "Driver process for {protocol} started (pid {pid}, {} device(s))",
        starts.len()
    );
    // The role first, so a driver never starts as active on a passive node.
    let role = |_: ()| ToChild::Role {
        active: crate::node_role::is_active(),
        passive_polling: crate::node_role::polls_devices() && !crate::node_role::is_active(),
    };
    let mut role_gen = crate::node_role::generation();
    if send(&mut stdin, &role(())).await.is_err() {
        let _ = child.kill().await;
        return Some("closed its input at start".into());
    }
    for s in &starts {
        if send(&mut stdin, s).await.is_err() {
            let _ = child.kill().await;
            return Some("closed its input at start".into());
        }
    }
    let mut role_check = tokio::time::interval(Duration::from_millis(100));
    let mut last_heard = Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    last_heard = Instant::now();
                    match serde_json::from_str::<FromChild>(&line) {
                        Ok(FromChild::Snap { snap }) => {
                            let current = wanted
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .contains_key(&snap.device_id);
                            if current {
                                cache.replace_snapshot(snap).await;
                            }
                        }
                        Ok(FromChild::Link { id, status }) => {
                            let current = wanted
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .contains_key(&id);
                            if current {
                                cache.set_status(&id, status).await;
                            }
                        }
                        Ok(FromChild::Hb) => {}
                        Ok(FromChild::Events { events }) => {
                            crate::events::record(events);
                        }
                        Ok(FromChild::Wrote { req, result }) => {
                            let tx = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&req);
                            if let Some(tx) = tx {
                                let _ = tx.send(result);
                            }
                        }
                        Err(e) => tracing::warn!("Driver process for {protocol}: bad line ({e})"),
                    }
                }
                Ok(None) | Err(_) => {
                    let status = child.wait().await.ok();
                    return Some(match status {
                        Some(s) => format!("exited ({s})"),
                        None => "exited".into(),
                    });
                }
            },
            cmd = rx.recv() => {
                let msg = match cmd {
                    None => {
                        let _ = child.kill().await;
                        return None;
                    }
                    Some(Cmd::Start(s)) => s,
                    Some(Cmd::Stop(id)) => ToChild::Stop { id },
                    Some(Cmd::Write(req, op)) => ToChild::Write { req, write: op },
                };
                if send(&mut stdin, &msg).await.is_err() {
                    let _ = child.kill().await;
                    return Some("stopped reading its input".into());
                }
            }
            _ = role_check.tick() => {
                let generation = crate::node_role::generation();
                if generation != role_gen {
                    role_gen = generation;
                    if send(&mut stdin, &role(())).await.is_err() {
                        let _ = child.kill().await;
                        return Some("stopped reading its input".into());
                    }
                }
            }
            _ = check.tick() => {
                if last_heard.elapsed() > HANG_TIMEOUT {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Some(format!("sent nothing for {} s (hung), killed", HANG_TIMEOUT.as_secs()));
                }
            }
        }
    }
}

async fn send(stdin: &mut tokio::process::ChildStdin, msg: &ToChild) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    line.push(b'\n');
    stdin.write_all(&line).await?;
    stdin.flush().await
}

// ── Child side: `voltrus driver-host <protocol>` ──

/// Run as a driver child: read commands on stdin, send snapshots on stdout.
/// Returns when stdin closes (the server is gone).
pub async fn run_child_process() {
    let cache = DeviceCache::new();
    let mut handles: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let out = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));

    // Values and link changes out, as they happen.
    {
        let mut changes = cache.subscribe_changes();
        let out = out.clone();
        let cache = cache.clone();
        tokio::spawn(async move {
            let mut buf = Vec::with_capacity(4096);
            loop {
                let changes: Vec<DeviceChange> = match changes.recv().await {
                    Ok(c) => vec![c],
                    // Missed some: send how every device is now.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => cache
                        .get_all_shared()
                        .await
                        .0
                        .into_iter()
                        .map(|snap| match snap.status {
                            DeviceStatus::Online => DeviceChange::Values(snap),
                            DeviceStatus::Offline => DeviceChange::Link {
                                device_id: snap.device_id.clone(),
                                status: DeviceStatus::Offline,
                            },
                        })
                        .collect(),
                    Err(_) => return,
                };
                let mut o = out.lock().await;
                for change in changes {
                    buf.clear();
                    let msg = match change {
                        DeviceChange::Values(snap) => FromChild::Snap {
                            snap: (*snap).clone(),
                        },
                        DeviceChange::Link { device_id, status } => FromChild::Link {
                            id: device_id,
                            status,
                        },
                    };
                    if serde_json::to_writer(&mut buf, &msg).is_err() {
                        continue;
                    }
                    buf.push(b'\n');
                    if o.write_all(&buf).await.is_err() {
                        std::process::exit(0);
                    }
                }
                let _ = o.flush().await;
            }
        });
    }
    // Heartbeat.
    {
        let out = out.clone();
        tokio::spawn(async move {
            let line = b"{\"t\":\"hb\"}\n";
            loop {
                tokio::time::sleep(HEARTBEAT).await;
                let mut o = out.lock().await;
                if o.write_all(line).await.is_err() || o.flush().await.is_err() {
                    std::process::exit(0);
                }
            }
        });
    }

    // Events the drivers record go to the server, in batches.
    {
        let (tx, mut rx) =
            mpsc::channel::<crate::events::EventRecord>(crate::events::QUEUE_CAPACITY);
        crate::events::forward_to(tx);
        let out = out.clone();
        tokio::spawn(async move {
            let mut batch = Vec::with_capacity(1000);
            while rx.recv_many(&mut batch, 1000).await > 0 {
                let mut line = serde_json::to_vec(&FromChild::Events {
                    events: std::mem::take(&mut batch),
                })
                .unwrap_or_default();
                line.push(b'\n');
                let mut o = out.lock().await;
                if o.write_all(&line).await.is_err() || o.flush().await.is_err() {
                    std::process::exit(0);
                }
            }
        });
    }

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let msg = match serde_json::from_str::<ToChild>(&line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("driver-host: bad command ({e})");
                continue;
            }
        };
        if let ToChild::Role {
            active,
            passive_polling,
        } = msg
        {
            crate::node_role::set(active, passive_polling);
            continue;
        }
        if let ToChild::Write { req, write: op } = msg {
            let out = out.clone();
            tokio::spawn(async move {
                let result: WireWriteResult = run_write(op).await.into();
                let mut line =
                    serde_json::to_vec(&FromChild::Wrote { req, result }).unwrap_or_default();
                line.push(b'\n');
                let mut o = out.lock().await;
                if o.write_all(&line).await.is_err() || o.flush().await.is_err() {
                    std::process::exit(0);
                }
            });
            continue;
        }
        let id = msg.device_id().to_string();
        if let Some(h) = handles.remove(&id) {
            h.abort();
            let _ = h.await;
        }
        let cache = cache.clone();
        match msg {
            #[cfg(feature = "modbus")]
            ToChild::StartModbus { config } => {
                cache.register_protocol(&id, "modbus").await;
                cache.register_poll_interval(&id, config.interval_ms).await;
                let pool = Arc::new(crate::modbus::ModbusPool::new());
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::modbus::poll_device(config, cache, pool, None, None).await;
                    }),
                );
            }
            #[cfg(feature = "opcua")]
            ToChild::StartOpcua { config } => {
                cache.register_protocol(&id, "opcua").await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::opcua::poll_opcua_device(config, cache).await;
                    }),
                );
            }
            #[cfg(feature = "s7")]
            ToChild::StartS7 { config } => {
                cache.register_protocol(&id, "s7").await;
                cache.register_poll_interval(&id, config.interval_ms).await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::s7::poll_s7_device(config, cache).await;
                    }),
                );
            }
            #[cfg(feature = "ethernet-ip")]
            ToChild::StartEnip { config } => {
                cache.register_protocol(&id, "ethernet_ip").await;
                cache.register_poll_interval(&id, config.interval_ms).await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::ethernet_ip::poll_enip_device(config, cache).await;
                    }),
                );
            }
            ToChild::Stop { .. } => {
                cache.remove(&id).await;
            }
            #[cfg(feature = "dnp3")]
            ToChild::StartDnp3 { config } => {
                cache.register_protocol(&id, "dnp3").await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::dnp3::poll_dnp3_device(config, cache).await;
                    }),
                );
            }
            #[cfg(feature = "iec104")]
            ToChild::StartIec104 { station, .. } => {
                cache.register_protocol(&id, "iec104").await;
                let cid = id.clone();
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::iec104::poll_iec104_device(cid, station, cache).await;
                    }),
                );
            }
            #[cfg(feature = "bacnet")]
            ToChild::StartBacnet { config } => {
                cache.register_protocol(&id, "bacnet").await;
                cache.register_poll_interval(&id, config.interval_ms).await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::bacnet::poll_bacnet_device(config, cache).await;
                    }),
                );
            }
            ToChild::StartVoltrusPlc { config } => {
                cache.register_protocol(&id, "voltrus_plc").await;
                cache.register_poll_interval(&id, config.interval_ms).await;
                handles.insert(
                    id,
                    tokio::spawn(async move {
                        crate::voltrus_plc::poll_voltrus_plc_device(config, cache).await;
                    }),
                );
            }
            ToChild::Write { .. } | ToChild::Role { .. } => unreachable!("handled above"),
        }
    }
    // The server closed our input: it is gone or stopping us.
}

/// Carry out a write in the child, with the same code the server uses.
async fn run_write(op: WriteOp) -> crate::models::WriteResult {
    match op {
        #[cfg(feature = "modbus")]
        WriteOp::Modbus {
            config,
            register,
            value,
        } => {
            static POOL: std::sync::OnceLock<Arc<crate::modbus::ModbusPool>> =
                std::sync::OnceLock::new();
            let pool = POOL.get_or_init(|| Arc::new(crate::modbus::ModbusPool::new()));
            crate::modbus::write_tag(pool, &config, &register, value).await
        }
        #[cfg(feature = "s7")]
        WriteOp::S7 {
            url,
            rack,
            slot,
            tag,
            value,
        } => crate::s7::write_tag(&url, rack, slot, &tag, value).await,
        #[cfg(feature = "opcua")]
        WriteOp::Opcua {
            session,
            node_id,
            value,
        } => crate::opcua::write_tag(&session, &node_id, value).await,
        #[cfg(feature = "ethernet-ip")]
        WriteOp::Enip {
            addr,
            tag_name,
            data_type,
            value,
        } => crate::ethernet_ip::write_tag(&addr, &tag_name, &data_type, value).await,
        #[cfg(feature = "dnp3")]
        WriteOp::Dnp3 {
            device_key,
            source_config,
            value,
            endpoint,
        } => crate::dnp3::commands::write_value(&device_key, &source_config, value, endpoint).await,
        #[cfg(feature = "dnp3")]
        WriteOp::Dnp3Integrity { device_key } => {
            match crate::dnp3::commands::integrity_via_poller(&device_key).await {
                Some(Ok(n)) => crate::models::WriteResult {
                    success: true,
                    device_response: Some(n.to_string()),
                    error: None,
                    latency_ms: 0,
                },
                Some(Err(e)) => crate::models::WriteResult {
                    success: false,
                    device_response: None,
                    error: Some(e),
                    latency_ms: 0,
                },
                None => crate::models::WriteResult {
                    success: false,
                    device_response: Some("not connected".into()),
                    error: Some("no DNP3 session for this device".into()),
                    latency_ms: 0,
                },
            }
        }
        #[cfg(feature = "iec104")]
        WriteOp::Iec104 {
            cache_id,
            source_config,
            value,
        } => crate::iec104::commands::execute(&cache_id, &source_config, value).await,
        WriteOp::VoltrusPlc {
            url,
            transport,
            variable,
            value,
        } => crate::voltrus_plc::write_tag(&url, &transport, &variable, value).await,
        #[cfg(feature = "bacnet")]
        WriteOp::Bacnet {
            ip,
            port,
            object_type,
            object_instance,
            property,
            value,
            priority,
        } => {
            crate::bacnet::write_property(
                &ip,
                port,
                &object_type,
                object_instance,
                &property,
                value,
                priority,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        let snap = DeviceSnapshot {
            device_id: "plc".into(),
            status: DeviceStatus::Online,
            timestamp: 1,
            metrics: [("a".to_string(), 1.5)].into(),
            simulated: false,
            protocol: Some("modbus".into()),
            ts_ms: 1000,
            quality: [("a".to_string(), crate::quality::Quality::UncertainStale)].into(),
            metric_ts_ms: [("a".to_string(), 999)].into(),
            quality_detail: HashMap::new(),
        };
        let line = serde_json::to_string(&FromChild::Snap { snap }).unwrap();
        match serde_json::from_str::<FromChild>(&line).unwrap() {
            FromChild::Snap { snap } => {
                assert_eq!(snap.metrics["a"], 1.5);
                assert_eq!(snap.quality["a"], crate::quality::Quality::UncertainStale);
                assert_eq!(snap.metric_ts_ms["a"], 999);
            }
            other => panic!("{other:?}"),
        }
        #[cfg(feature = "opcua")]
        {
            let start = ToChild::StartOpcua {
                config: crate::models::OpcUaDeviceConfig {
                    id: "ua".into(),
                    url: "opc.tcp://127.0.0.1:4840".into(),
                    security_policy: Default::default(),
                    security_mode: Default::default(),
                    username: Some("u".into()),
                    password: Some("p".into()),
                    interval_ms: 500,
                    nodes: vec![crate::models::OpcUaNodeConfig {
                        node_id: "ns=2;s=T".into(),
                        name: "t".into(),
                        display_name: String::new(),
                        data_type: "Double".into(),
                    }],
                },
            };
            let line = serde_json::to_string(&start).unwrap();
            match serde_json::from_str::<ToChild>(&line).unwrap() {
                ToChild::StartOpcua { config } => {
                    assert_eq!(config.nodes[0].node_id, "ns=2;s=T");
                    assert_eq!(config.password.as_deref(), Some("p"));
                }
                other => panic!("{other:?}"),
            }
        }
        #[cfg(feature = "ethernet-ip")]
        {
            let start = ToChild::StartEnip {
                config: crate::ethernet_ip::EnipDeviceRuntimeConfig {
                    id: "enip".into(),
                    url: "10.0.0.9:44818".into(),
                    slot: 0,
                    interval_ms: 250,
                    tags: vec![crate::ethernet_ip::EnipTagConfig {
                        tag_name: "Motor.Speed".into(),
                        name: "speed".into(),
                        data_type: "REAL".into(),
                        assembly_offset: 0,
                        assembly_length: 0,
                    }],
                },
            };
            let line = serde_json::to_string(&start).unwrap();
            match serde_json::from_str::<ToChild>(&line).unwrap() {
                ToChild::StartEnip { config } => assert_eq!(config.tags[0].tag_name, "Motor.Speed"),
                other => panic!("{other:?}"),
            }
        }
        let stop = serde_json::to_string(&ToChild::Stop { id: "x".into() }).unwrap();
        assert_eq!(stop, r#"{"op":"stop","id":"x"}"#);
    }
}
