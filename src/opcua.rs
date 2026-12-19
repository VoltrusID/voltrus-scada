use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::Result;
use opcua::client::{
    ClientBuilder, IdentityToken, MonitoredItemMap, OnSubscriptionNotificationCore, Session,
};
use opcua::types::{
    AttributeId, DataChangeNotification, DataValue, MessageSecurityMode, MonitoringMode,
    MonitoringParameters, NodeId, NotificationMessage, NumericRange, ReadValueId, StatusCode,
    TimestampsToReturn, VariableId, Variant, WriteValue,
};

use crate::cache::DeviceCache;
use crate::models::*;
use crate::quality::Quality;

mod connect;

/// Main entry point for OPC-UA device polling.
///
/// Spawned as `tokio::spawn(opcua::poll_opcua_device(config, cache))`.
/// Runs an infinite loop with exponential backoff on connection failure.
pub async fn poll_opcua_device(config: OpcUaDeviceConfig, cache: DeviceCache) {
    bench::start_stats_log();
    let device_id = config.id.clone();
    let mut backoff = Backoff::new();

    loop {
        let started = std::time::Instant::now();
        match try_connect_and_subscribe(&config, &cache).await {
            Ok(()) => {
                // Only a session that stayed up a while resets the backoff: a
                // server that accepts and drops at once must not be hammered.
                if started.elapsed() >= STABLE_SESSION {
                    backoff.reset();
                }
                tracing::warn!("OPC-UA device {} connection lost, reconnecting", device_id);
            }
            Err(e) => {
                tracing::warn!("OPC-UA device {} error: {e}", device_id);
            }
        }
        cache.set_status(&device_id, DeviceStatus::Offline).await;
        let delay = backoff.next();
        tracing::info!("OPC-UA device {} retrying in {delay}ms", device_id);
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

/// Data changes received from servers, all OPC UA devices since start.
pub static VALUES_DELIVERED: AtomicU64 = AtomicU64::new(0);
/// Data changes replaced by a newer value of the same tag before the cache
/// took them (the cache writer was behind). Nothing else is ever dropped.
pub static VALUES_SUPERSEDED: AtomicU64 = AtomicU64::new(0);

/// Monitored items per CreateMonitoredItems call, unless the server allows
/// fewer: a common server default, and requests that stay far below the
/// default message size limit (about 60 bytes per item).
const ITEMS_PER_CALL: usize = 1000;

/// Values per publish response asked of the server; it sends the rest in the
/// next responses, one round trip each. At 1000, a device of 50,000 tags all
/// changing every second got 38 % of the changes from async-opcua's server
/// (which queues 20 notification messages per subscription by default). 5000 Double values with
/// their source time are ~125 kB, well inside the default 320 kB message
/// limit. The client must decode arrays that long: see [`MAX_ARRAY_LENGTH`].
const MAX_NOTIFICATIONS_PER_PUBLISH: u32 = 5000;

/// Longest array the client decodes. async-opcua's default, 1000, made the
/// session drop on the first publish response with more values (a device
/// with more than 1000 tags never stayed connected), and the same on the
/// first value of an array tag longer than the limit. Responses are bounded
/// by [`MAX_MESSAGE_SIZE`] anyway.
const MAX_ARRAY_LENGTH: usize = 1 << 20;

/// Hooks for `scenarios/opcua-bench`, off unless their environment variables
/// are set.
mod bench {
    use super::*;

    /// `VOLTRUS_BENCH_LATENCY_TAG`: the tag (its name in Voltrus) whose value
    /// is the simulator's send time in Unix ms. Each time it reaches the cache
    /// the delay is logged as `opcua_bench latency_ms=...`.
    pub(super) static LATENCY_TAG: LazyLock<Option<String>> =
        LazyLock::new(|| std::env::var("VOLTRUS_BENCH_LATENCY_TAG").ok());

    pub(super) fn record_latency(sent_ms: f64) {
        let now = crate::timeutil::now_millis() as f64;
        tracing::info!("opcua_bench latency_ms={:.1}", now - sent_ms);
    }

    /// `VOLTRUS_BENCH_STATS=1`: log the counters once a second, as
    /// `opcua_bench delivered=... superseded=... allocs=...`.
    pub(super) fn start_stats_log() {
        static STARTED: std::sync::Once = std::sync::Once::new();
        if std::env::var_os("VOLTRUS_BENCH_STATS").is_none() {
            return;
        }
        STARTED.call_once(|| {
            tokio::spawn(async {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tick.tick().await;
                    tracing::info!(
                        "opcua_bench delivered={} superseded={} allocs={}",
                        VALUES_DELIVERED.load(Ordering::Relaxed),
                        VALUES_SUPERSEDED.load(Ordering::Relaxed),
                        crate::alloc_count::allocations().unwrap_or(0)
                    );
                    if let Some(seq) = SEQ.as_ref() {
                        seq.lock().unwrap_or_else(|e| e.into_inner()).log_closed();
                    }
                }
            });
        });
    }

    /// `VOLTRUS_BENCH_SEQ=1`: count every change of the simulator once, by
    /// the tick it was made in. `opcua-sim --tags` writes tick `n` to tag `k`
    /// as `n + k * 1e-6`, so the whole part of a value names its tick. Per tag
    /// the check keeps the last tick it saw, at two points: received from the
    /// server (the subscription callback) and written to the cache (after the
    /// feed kept only each tag's newest change). A tick is logged once it is
    /// [`SEQ_CLOSE_AFTER`] ticks old, as
    /// `opcua_bench seq tick=N received=R cached=C repeated=D reordered=O`:
    /// distinct changes received, those that reached the cache, changes seen
    /// again (same tag, same tick) and changes older than one already seen.
    /// The benchmark compares `received` with the changes the simulator made
    /// in each tick, which it knows exactly, so the count does not depend on
    /// where a time window starts or ends.
    pub(super) static SEQ: LazyLock<Option<Mutex<SeqCounts>>> = LazyLock::new(|| {
        std::env::var_os("VOLTRUS_BENCH_SEQ").map(|_| Mutex::new(SeqCounts::default()))
    });

    /// Ticks this much older than the newest seen are complete and logged.
    const SEQ_CLOSE_AFTER: u64 = 10;

    /// The tick a benchmark value was made in: `None` for the initial 0 and
    /// for `SendTime` (Unix ms, far above any tick count).
    pub(super) fn tick_of(value: f64) -> Option<u64> {
        (value.is_finite() && (1.0..1e9).contains(&value)).then_some(value as u64)
    }

    /// Counts per tick: received, cached, repeated, reordered.
    #[derive(Default)]
    pub(super) struct SeqCounts {
        ticks: std::collections::BTreeMap<u64, [u64; 4]>,
        newest: u64,
        /// Ticks up to this one have been logged.
        logged: u64,
    }

    impl SeqCounts {
        fn log_closed(&mut self) {
            let close = self.newest.saturating_sub(SEQ_CLOSE_AFTER);
            while let Some(entry) = self.ticks.first_entry() {
                if *entry.key() > close {
                    break;
                }
                let (tick, [received, cached, repeated, reordered]) = entry.remove_entry();
                tracing::info!(
                    "opcua_bench seq tick={tick} received={received} cached={cached} repeated={repeated} reordered={reordered}"
                );
                self.logged = tick;
            }
        }
    }

    /// One tag stage of the check (received or cached): the last tick per
    /// tag index, and what one batch added, merged into [`SEQ`] at the end.
    pub(super) struct SeqStage {
        last: Vec<u64>,
        /// 0 = received, 1 = cached.
        stage: usize,
        batch: Vec<(u64, [u64; 4])>,
    }

    impl SeqStage {
        pub(super) fn new(tags: usize, stage: usize) -> Option<Self> {
            SEQ.as_ref().map(|_| Self {
                last: vec![0; tags],
                stage,
                batch: Vec::new(),
            })
        }

        pub(super) fn see(&mut self, index: u32, value: f64) {
            let (Some(tick), Some(last)) = (tick_of(value), self.last.get_mut(index as usize))
            else {
                return;
            };
            let slot = if tick > *last {
                *last = tick;
                self.stage
            } else if tick == *last {
                2
            } else {
                3
            };
            match self.batch.iter_mut().find(|(t, _)| *t == tick) {
                Some((_, counts)) => counts[slot] += 1,
                None => {
                    let mut counts = [0; 4];
                    counts[slot] = 1;
                    self.batch.push((tick, counts));
                }
            }
        }

        pub(super) fn flush(&mut self) {
            if self.batch.is_empty() {
                return;
            }
            let Some(seq) = SEQ.as_ref() else { return };
            let mut seq = seq.lock().unwrap_or_else(|e| e.into_inner());
            for (tick, counts) in self.batch.drain(..) {
                // A tick already logged is not reopened: the late change is
                // missing from its line, the conservative error.
                if tick <= seq.logged {
                    continue;
                }
                seq.newest = seq.newest.max(tick);
                let entry = seq.ticks.entry(tick).or_default();
                for (sum, n) in entry.iter_mut().zip(counts) {
                    *sum += n;
                }
            }
        }
    }
}

/// A session that lasted this long counts as a working connection.
const STABLE_SESSION: Duration = Duration::from_secs(60);

/// Where the OPC UA client keeps its own certificate and the server
/// certificates it trusts (`trusted/`) or refused (`rejected/`), relative to
/// the working directory. The poller and browse share it.
pub(crate) const PKI_DIR: &str = "pki";

/// One OPC UA server and how to log on to it: what the poller and browse both
/// connect with, so both apply the same certificate trust.
pub(crate) struct ServerTarget<'a> {
    pub url: &'a str,
    pub security_policy: &'a OpcUaSecurityPolicy,
    pub security_mode: &'a OpcUaSecurityMode,
    pub username: Option<&'a str>,
    pub password: Option<&'a str>,
}

impl<'a> From<&'a OpcUaDeviceConfig> for ServerTarget<'a> {
    fn from(config: &'a OpcUaDeviceConfig) -> Self {
        Self {
            url: &config.url,
            security_policy: &config.security_policy,
            security_mode: &config.security_mode,
            username: config.username.as_deref(),
            password: config.password.as_deref(),
        }
    }
}

impl<'a> From<&'a OpcUaDevice> for ServerTarget<'a> {
    fn from(device: &'a OpcUaDevice) -> Self {
        Self {
            url: &device.url,
            security_policy: &device.security_policy,
            security_mode: &device.security_mode,
            username: device.username.as_deref(),
            password: device.password.as_deref(),
        }
    }
}

/// Owns a connected session and its event loop. However the attempt ends,
/// an error, the loop ending, or the poller task being aborted, dropping
/// this closes the session and stops the event loop, so neither outlives
/// the poller. [`SessionGuard::close`] does the same and waits for it.
pub(crate) struct SessionGuard {
    session: Arc<Session>,
    event_loop: tokio::task::JoinHandle<StatusCode>,
    /// Unix ms of the last publish response (data or keep-alive), 0 before
    /// the first; see [`drive_session`].
    last_publish: Arc<AtomicI64>,
    closed: bool,
}

/// How long closing a session may take before the event loop is stopped anyway.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the secure channel, CreateSession and ActivateSession may take
/// together once the server's endpoints are known.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// Largest response the client accepts, in any number of chunks.
/// async-opcua's default (5 chunks of 64 KiB, 320 KiB) is smaller than a
/// publish or read with a few large arrays or structures: the server then
/// sends nothing at all and the request times out, or (for a too long
/// array) the session drops on every first publish.
const MAX_MESSAGE_SIZE: usize = 64 * 1024 * 1024;

/// Longest string or byte string the client decodes (async-opcua's default
/// is 64 KiB; a longer one dropped the whole session).
const MAX_STRING_LENGTH: usize = 16 * 1024 * 1024;

impl SessionGuard {
    pub(crate) fn session(&self) -> &Arc<Session> {
        &self.session
    }

    /// Close the session now and wait (bounded) until the server has been told.
    pub(crate) async fn close(mut self) {
        self.closed = true;
        let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, self.session.disconnect()).await;
        self.event_loop.abort();
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let session = self.session.clone();
        let event_loop = self.event_loop.abort_handle();
        match tokio::runtime::Handle::try_current() {
            // Disconnecting needs the event loop running, so it is stopped
            // after the (bounded) disconnect.
            Ok(rt) => {
                rt.spawn(async move {
                    let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, session.disconnect()).await;
                    event_loop.abort();
                });
            }
            Err(_) => event_loop.abort(),
        }
    }
}

/// Run a session's event loop until the connection is lost, and return why.
///
/// The stack would reconnect by itself and move or recreate the
/// subscriptions, but async-opcua 0.18 starts its new publish loop before
/// that and the loop then never publishes: values froze while still Good and
/// the device stayed Online. So a lost connection ends the session here; the
/// poller marks the device offline (values BadCommFailure) and starts a new
/// session with new subscriptions. The first connect also ends on its first
/// refusal (the stack retries nothing: `session_retry_limit(0)`).
async fn drive_session<T>(
    event_loop: opcua::client::SessionEventLoop<T>,
    last_publish: Arc<AtomicI64>,
) -> StatusCode
where
    T: opcua::client::transport::Connector + Send + Sync + 'static,
{
    use futures_util::TryStreamExt;
    use opcua::client::{SessionPollResult, SubscriptionActivity};
    let stream = event_loop.enter();
    futures_util::pin_mut!(stream);
    loop {
        match stream.try_next().await {
            Ok(None) => return StatusCode::Good,
            Err(status) => return status,
            Ok(Some(SessionPollResult::ConnectionLost(status)))
            | Ok(Some(SessionPollResult::ReconnectFailed(status))) => return status,
            Ok(Some(SessionPollResult::Subscription(SubscriptionActivity::Publish))) => {
                last_publish.store(crate::timeutil::now_millis(), Ordering::Relaxed);
            }
            Ok(Some(SessionPollResult::Subscription(SubscriptionActivity::FatalFailure(
                status,
            )))) => {
                // The stack closes the connection next, which ends this loop
                // (also how a session being closed on purpose ends).
                tracing::debug!("OPC-UA subscription failed for good ({status})");
            }
            Ok(Some(_)) => {}
        }
    }
}

/// The OPC UA security policy URI of ours.
fn policy_uri(policy: &OpcUaSecurityPolicy) -> &'static str {
    security_policy_to_str(policy)
}

/// With message security, the server certificate is what proves the server
/// is the right one, so it must be in `<pki_dir>/trusted` (an administrator
/// put it there). An unknown one is saved to `<pki_dir>/rejected` and the
/// connect stops here, before any session. A certificate both trusted and
/// still in rejected is taken as trusted (async-opcua refuses anything in
/// rejected, so the stale copy is removed).
fn check_server_certificate(
    endpoint: &opcua::types::EndpointDescription,
    pki_dir: &std::path::Path,
) -> Result<()> {
    use opcua::crypto::{CertificateStore, X509};
    if endpoint.server_certificate.is_null_or_empty() {
        // Nothing to check up front; the stack refuses it while connecting.
        return Ok(());
    }
    let Ok(cert) = X509::from_byte_string(&endpoint.server_certificate) else {
        return Ok(());
    };
    let store = CertificateStore::new(pki_dir);
    store.ensure_pki_path().map_err(anyhow::Error::msg)?;
    let file = CertificateStore::cert_file_name(&cert);
    let trusted = store.trusted_certs_dir();
    let rejected = store.rejected_certs_dir();
    if trusted.join(&file).exists() {
        let stale = rejected.join(&file);
        if stale.exists() {
            let _ = std::fs::remove_file(&stale);
        }
        return Ok(());
    }
    let _ = store.store_rejected_cert(&cert);
    anyhow::bail!(
        "OPC-UA connection refused: the server certificate is not trusted \
         (BadCertificateUntrusted). It was saved to {}; check that it is this server's \
         certificate, move it to {} and try again",
        rejected.join(&file).display(),
        trusted.display()
    )
}

/// The server's endpoints, from GetEndpoints at `reached`. When a URL without
/// a path gets discovery endpoints only (Prosys Simulation Server at
/// opc.tcp://host:53530), FindServers names the server's path and the
/// endpoints come from there, with that path in the returned URL.
async fn server_endpoints(
    client: &opcua::client::Client,
    reached: &connect::OpcUrl,
) -> Result<(Vec<opcua::types::EndpointDescription>, connect::OpcUrl)> {
    let endpoints = client
        .get_server_endpoints_from_url(reached.to_url().as_str())
        .await
        .map_err(|e| anyhow::anyhow!(connect::discovery_failed(reached, &e.to_string())))?;
    if !reached.path.is_empty() || !connect::discovery_only(&endpoints) {
        return Ok((endpoints, reached.clone()));
    }
    let path = match client
        .find_servers(reached.to_url().as_str(), None, None)
        .await
    {
        Ok(servers) => connect::server_path(&servers, reached.port),
        Err(_) => None,
    };
    let Some(path) = path else {
        return Ok((endpoints, reached.clone()));
    };
    let full = connect::OpcUrl {
        path,
        ..reached.clone()
    };
    match client
        .get_server_endpoints_from_url(full.to_url().as_str())
        .await
    {
        Ok(found) if !found.is_empty() => Ok((found, full)),
        _ => Ok((endpoints, reached.clone())),
    }
}

/// Connect to an OPC UA server and wait until the session is up.
///
/// GetEndpoints runs at the configured address, and the session goes to the
/// server's endpoint with the configured security at that same host and port
/// (servers advertise a computer name this host often cannot resolve).
///
/// Without message security the server certificate protects nothing, so any
/// is accepted. With Sign or SignAndEncrypt it must already be in
/// `<pki_dir>/trusted`: see [`check_server_certificate`]. Its host names are
/// not checked against the address (a certificate names the server's
/// computer, so every connection by IP or through NAT would fail); the trust
/// list pins the exact certificate.
///
/// One attempt: a refusal ends it at once with its status, in plain words.
/// The poller retries with backoff.
pub(crate) async fn connect(
    target: &ServerTarget<'_>,
    application_name: &str,
    pki_dir: &std::path::Path,
) -> Result<SessionGuard> {
    let secure = !matches!(target.security_mode, OpcUaSecurityMode::None);
    let typed = connect::OpcUrl::parse(target.url).map_err(anyhow::Error::msg)?;
    let reached = connect::reach(&typed).await.map_err(anyhow::Error::msg)?;
    let mut client = ClientBuilder::new()
        .application_name(application_name)
        .application_uri("urn:voltrus-lite")
        .pki_dir(pki_dir)
        .trust_server_certs(!secure)
        .verify_server_certs(false)
        .create_sample_keypair(true)
        .session_retry_limit(0)
        // A server that stops answering without closing the connection
        // (a cable pulled, a VM paused) counts as lost after 3 keep-alives.
        .max_failed_keep_alive_count(3)
        .max_array_length(MAX_ARRAY_LENGTH)
        .max_string_length(MAX_STRING_LENGTH)
        .max_byte_string_length(MAX_STRING_LENGTH)
        .max_message_size(MAX_MESSAGE_SIZE)
        .max_chunk_count(0)
        .client()
        .map_err(|e| anyhow::anyhow!("Client build errors: {:?}", e))?;

    let user_name = target.username.is_some_and(|u| !u.is_empty()) && target.password.is_some();
    let (endpoints, reached) = server_endpoints(&client, &reached).await?;
    let endpoint = connect::select_endpoint(
        &endpoints,
        &reached,
        policy_uri(target.security_policy),
        security_mode_to_opcua(target.security_mode),
    )
    .map_err(anyhow::Error::msg)?;
    connect::check_login(&endpoint, user_name).map_err(anyhow::Error::msg)?;
    if secure {
        check_server_certificate(&endpoint, pki_dir)?;
    }

    let identity_token = match (target.username, target.password) {
        (Some(user), Some(pass)) if user_name => IdentityToken::new_user_name(user, pass),
        _ => IdentityToken::Anonymous,
    };
    let (session, event_loop) = client
        .connect_to_endpoint_directly(endpoint, identity_token)
        .map_err(|e| anyhow::anyhow!("OPC-UA connection failed: {e}"))?;

    let last_publish = Arc::new(AtomicI64::new(0));
    let mut guard = SessionGuard {
        session: session.clone(),
        event_loop: tokio::spawn(drive_session(event_loop, last_publish.clone())),
        last_publish,
        closed: false,
    };
    let address = reached.host_port();
    let attempt = connect::Attempt {
        address: &address,
        secure,
        user_name,
        pki_dir,
        server_trusted: true,
    };

    // A refusal ends the event loop with its status, so the wait ends with
    // it instead of running into the timeout.
    let outcome = tokio::time::timeout(CONNECT_WAIT, async {
        tokio::select! {
            connected = session.wait_for_connection() => Ok(connected),
            ended = &mut guard.event_loop => Err(ended.unwrap_or(StatusCode::BadUnexpectedError)),
        }
    })
    .await;
    match outcome {
        Ok(Ok(true)) => Ok(guard),
        Ok(Ok(false)) => {
            let status =
                match tokio::time::timeout(Duration::from_secs(1), &mut guard.event_loop).await {
                    Ok(Ok(status)) if !status.is_good() => status,
                    _ => StatusCode::BadConnectionClosed,
                };
            Err(anyhow::anyhow!(connect::explain(status, &attempt)))
        }
        Ok(Err(status)) => {
            // The loop has ended: nothing to disconnect.
            guard.closed = true;
            Err(anyhow::anyhow!(connect::explain(status, &attempt)))
        }
        Err(_) => Err(anyhow::anyhow!(
            "OPC-UA connection failed: {address} took the connection but did not open a session \
             within {} s. The server may be overloaded, or (on a secure connection) waiting for \
             someone to trust the Voltrus client certificate",
            CONNECT_WAIT.as_secs()
        )),
    }
}

// ── Node ids ──

/// A Guid as the standard text other OPC UA tools show. On the wire its first
/// three fields are little-endian; async-opcua 0.18 reads and writes all 16
/// bytes in text order, so a GUID node id typed from the server's own list
/// named another node (BadNodeIdUnknown) and browsed ones showed byte-swapped.
fn swap_guid_fields(mut bytes: [u8; 16]) -> [u8; 16] {
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    bytes
}

fn swapped_guid(id: &NodeId) -> Option<NodeId> {
    match &id.identifier {
        opcua::types::Identifier::Guid(guid) => Some(NodeId::new(
            id.namespace,
            opcua::types::Guid::from_bytes(swap_guid_fields(*guid.as_bytes())),
        )),
        _ => None,
    }
}

/// Parse a node id as servers and other tools print it (`ns=2;s=Temp`,
/// `ns=1;g=72962b91-fa75-4ae6-8d28-b404dc7daf63`), for the wire.
pub(crate) fn parse_node_id(text: &str) -> Result<NodeId, String> {
    let id = NodeId::from_str(text.trim())
        .map_err(|e| format!("Invalid OPC UA node id '{text}': {e:?}"))?;
    Ok(swapped_guid(&id).unwrap_or(id))
}

/// A node id from the wire as servers and other tools print it.
pub(crate) fn node_id_text(id: &NodeId) -> String {
    swapped_guid(id).unwrap_or_else(|| id.clone()).to_string()
}

/// How a node id configured before v0.74 (copied from a browse that showed
/// GUIDs byte-swapped) reaches the wire: the text's bytes as they are.
fn legacy_node_id(text: &str) -> Option<NodeId> {
    let id = NodeId::from_str(text.trim()).ok()?;
    swapped_guid(&id).map(|_| id)
}

// ── Browse ──

/// A variable found by [`browse_objects`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowsedNode {
    pub node_id: String,
    /// The node's own browse name as the server has it (`3:Counter`).
    pub browse_name: String,
    pub display_name: String,
    pub node_class: &'static str,
    /// Browse names from under Objects down to the node, `/`-separated,
    /// without namespace prefixes (`Simulation/Counter`).
    pub path: String,
    /// The built-in type of its value (`Double`, `Int32`, ...), `""` when
    /// not a built-in one.
    pub data_type: String,
}

/// What [`browse_objects`] found.
#[derive(Debug, Clone, Default)]
pub(crate) struct Browsed {
    pub nodes: Vec<BrowsedNode>,
    /// More variables or levels were there than are listed.
    pub truncated: bool,
}

/// Folder and object levels below Objects that browse looks into.
const BROWSE_DEPTH: usize = 8;
/// The most variables browse lists.
const BROWSE_LIMIT: usize = 20_000;
/// Nodes per Browse call. Each node may leave a continuation point on the
/// server, and servers allow only a few per session, so they are followed
/// (BrowseNext) before the next call.
const BROWSE_NODES_PER_CALL: usize = 10;
/// Nodes per Read of data types.
const READS_PER_CALL: usize = 1000;

/// Connect once (same certificate trust as the poller), list the variables
/// under the Objects folder, also inside folders and objects (breadth first,
/// [`BROWSE_DEPTH`] levels, [`BROWSE_LIMIT`] variables, standard ns=0 objects
/// and the properties of variables left out), and close the session again,
/// whether the browse worked or not.
pub(crate) async fn browse_objects(
    target: &ServerTarget<'_>,
    pki_dir: &std::path::Path,
) -> Result<Browsed> {
    let guard = connect(target, "Voltrus Browse", pki_dir).await?;
    let result = browse_tree(guard.session()).await;
    guard.close().await;
    result
}

/// Every reference of each node, also past a server's per-node limit
/// (BrowseNext).
async fn browse_all(
    session: &Session,
    nodes: &[NodeId],
) -> Result<Vec<Vec<opcua::types::ReferenceDescription>>> {
    use opcua::types::{
        BrowseDescription, BrowseDirection, BrowseResultMask, NodeClassMask, ReferenceTypeId,
    };
    let mut out = Vec::with_capacity(nodes.len());
    for chunk in nodes.chunks(BROWSE_NODES_PER_CALL) {
        let descriptions: Vec<BrowseDescription> = chunk
            .iter()
            .map(|node_id| BrowseDescription {
                node_id: node_id.clone(),
                browse_direction: BrowseDirection::Forward,
                reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
                include_subtypes: true,
                node_class_mask: (NodeClassMask::OBJECT | NodeClassMask::VARIABLE).bits(),
                result_mask: BrowseResultMask::All as u32,
            })
            .collect();
        let results = session
            .browse(&descriptions, 1000, None)
            .await
            .map_err(|e| anyhow::anyhow!("Browse request failed: {e}"))?;
        for result in results {
            let mut references = if result.status_code.is_good() {
                result.references.unwrap_or_default()
            } else {
                Vec::new()
            };
            let mut point = result.continuation_point;
            while !point.is_null_or_empty() {
                let next = session
                    .browse_next(false, std::slice::from_ref(&point))
                    .await
                    .map_err(|e| anyhow::anyhow!("BrowseNext request failed: {e}"))?;
                let Some(next) = next.into_iter().next() else {
                    break;
                };
                references.extend(next.references.unwrap_or_default());
                point = next.continuation_point;
            }
            out.push(references);
        }
    }
    Ok(out)
}

async fn browse_tree(session: &Session) -> Result<Browsed> {
    use opcua::types::NodeClass;
    let mut browsed = Browsed::default();
    let mut found: Vec<(NodeId, opcua::types::ReferenceDescription, String)> = Vec::new();
    let mut seen = std::collections::HashSet::<NodeId>::new();
    let mut frontier: Vec<(NodeId, String)> = vec![(NodeId::objects_folder_id(), String::new())];
    for depth in 0..BROWSE_DEPTH {
        if frontier.is_empty() {
            break;
        }
        let ids: Vec<NodeId> = frontier.iter().map(|(id, _)| id.clone()).collect();
        let results = match browse_all(session, &ids).await {
            Ok(results) => results,
            Err(e) if depth == 0 => return Err(e),
            // A failure further down keeps what was found so far.
            Err(e) => {
                tracing::warn!("OPC-UA browse stopped at level {depth}: {e}");
                browsed.truncated = true;
                break;
            }
        };
        let mut next = Vec::new();
        for ((_, parent_path), references) in frontier.iter().zip(results) {
            for reference in references {
                // A node on another server cannot be read through this session.
                if reference.node_id.server_index != 0 {
                    continue;
                }
                let node_id = reference.node_id.node_id.clone();
                if node_id.is_null() || !seen.insert(node_id.clone()) {
                    continue;
                }
                let name = reference.browse_name.name.as_ref().to_string();
                let path = if parent_path.is_empty() {
                    name
                } else {
                    format!("{parent_path}/{name}")
                };
                match reference.node_class {
                    NodeClass::Variable => {
                        if found.len() < BROWSE_LIMIT {
                            found.push((node_id, reference, path));
                        } else {
                            browsed.truncated = true;
                        }
                    }
                    // Standard objects (Server, its diagnostics) are not plant data.
                    NodeClass::Object if node_id.namespace != 0 => next.push((node_id, path)),
                    _ => {}
                }
            }
        }
        if depth + 1 == BROWSE_DEPTH && !next.is_empty() {
            browsed.truncated = true;
        }
        frontier = next;
    }

    // The data types, in reads of many nodes each.
    let reads: Vec<ReadValueId> = found
        .iter()
        .map(|(node_id, _, _)| ReadValueId {
            node_id: node_id.clone(),
            attribute_id: AttributeId::DataType as u32,
            index_range: NumericRange::None,
            data_encoding: opcua::types::QualifiedName::null(),
        })
        .collect();
    let mut types = Vec::with_capacity(reads.len());
    for chunk in reads.chunks(READS_PER_CALL) {
        match session.read(chunk, TimestampsToReturn::Neither, 0.0).await {
            Ok(values) => types.extend(values),
            Err(_) => break,
        }
    }

    browsed.nodes = found
        .into_iter()
        .enumerate()
        .map(|(i, (node_id, reference, path))| {
            let data_type = types
                .get(i)
                .and_then(|dv| match &dv.value {
                    Some(Variant::NodeId(id)) => Some(data_type_name(id)),
                    _ => None,
                })
                .unwrap_or("");
            BrowsedNode {
                // The plain node id (`ns=2;s=Temp`), as the poller parses it;
                // the expanded id would carry a `svr=0;` prefix it refuses.
                node_id: node_id_text(&node_id),
                browse_name: reference.browse_name.to_string(),
                display_name: reference.display_name.to_string(),
                node_class: "Variable",
                path,
                data_type: data_type.to_string(),
            }
        })
        .collect();
    Ok(browsed)
}

/// The name of a built-in data type (namespace 0), `""` for others.
fn data_type_name(id: &NodeId) -> &'static str {
    if id.namespace != 0 {
        return "";
    }
    match id.as_u32() {
        Some(1) => "Boolean",
        Some(2) => "SByte",
        Some(3) => "Byte",
        Some(4) => "Int16",
        Some(5) => "UInt16",
        Some(6) => "Int32",
        Some(7) => "UInt32",
        Some(8) => "Int64",
        Some(9) => "UInt64",
        Some(10) => "Float",
        Some(11) => "Double",
        Some(12) => "String",
        Some(13) => "DateTime",
        Some(14) => "Guid",
        Some(15) => "ByteString",
        Some(16) => "XmlElement",
        Some(17) => "NodeId",
        Some(19) => "StatusCode",
        Some(20) => "QualifiedName",
        Some(21) => "LocalizedText",
        Some(22) => "Structure",
        Some(24) => "BaseDataType",
        Some(26) => "Number",
        Some(27) => "Integer",
        Some(28) => "UInteger",
        Some(29) => "Enumeration",
        _ => "",
    }
}

/// Attempts to connect to the OPC-UA server, create a subscription,
/// and monitor nodes. Returns Ok(()) when the session ends (connection lost,
/// or the subscription went silent), or Err on setup failure.
async fn try_connect_and_subscribe(config: &OpcUaDeviceConfig, cache: &DeviceCache) -> Result<()> {
    let device_id = config.id.clone();
    let mut guard = connect(
        &ServerTarget::from(config),
        "Voltrus",
        std::path::Path::new(PKI_DIR),
    )
    .await?;
    let session = guard.session().clone();

    tracing::info!("OPC-UA device {} connected to {}", device_id, config.url);

    // Queued writes go through this session while it lives.
    let registration = SessionRegistration::register(&device_id, session.clone());

    // --- Tags: tag i is monitored with client handle i + 1 ---
    let tags: Vec<(NodeId, &OpcUaNodeConfig)> = config
        .nodes
        .iter()
        .filter_map(|node| match parse_node_id(&node.node_id) {
            Ok(id) => Some((id, node)),
            Err(e) => {
                tracing::warn!("OPC-UA device {device_id} tag {}: {e}", node.name);
                None
            }
        })
        .collect();
    if tags.is_empty() {
        anyhow::bail!("no valid node ids to monitor");
    }
    let names: Arc<[String]> = tags.iter().map(|(_, node)| node.name.clone()).collect();
    let feed = Arc::new(Feed::new(names.len()));
    tokio::spawn(write_to_cache(
        device_id.clone(),
        cache.clone(),
        feed.clone(),
        names.clone(),
    ));

    // --- Create subscription ---
    let interval_ms = config.interval_ms.max(100);
    let subscription_id = session
        .create_subscription(
            Duration::from_millis(interval_ms),
            LIFETIME_COUNT,
            30, // max_keep_alive_count
            MAX_NOTIFICATIONS_PER_PUBLISH,
            0,    // priority
            true, // publishing_enabled
            Notifier::new(feed, names.clone(), &device_id),
        )
        .await
        .map_err(|e| anyhow::anyhow!("Failed to create subscription: {:?}", e))?;

    tracing::info!(
        "OPC-UA device {} subscription created (id={})",
        device_id,
        subscription_id
    );

    // --- Create monitored items, in calls the server accepts ---
    let per_call = items_per_call(&session).await;
    let item = |index: usize, node_id: &NodeId| opcua::types::MonitoredItemCreateRequest {
        item_to_monitor: ReadValueId {
            node_id: node_id.clone(),
            attribute_id: AttributeId::Value as u32,
            index_range: NumericRange::None,
            data_encoding: opcua::types::QualifiedName::null(),
        },
        monitoring_mode: MonitoringMode::Reporting,
        requested_parameters: MonitoringParameters {
            client_handle: (index + 1) as u32,
            sampling_interval: interval_ms as f64,
            // As before. Queue size 1 let async-opcua's server send a third
            // fewer values at 100 ms with no clear latency cost
            // (docs/footprint.md), but has not been tried against other servers.
            queue_size: 10,
            discard_oldest: true,
            filter: opcua::types::ExtensionObject::null(),
        },
    };
    let mut success_count = 0;
    // Tags the server refused: (index, status).
    let mut refused: Vec<(usize, StatusCode)> = Vec::new();
    for (chunk_index, chunk) in tags.chunks(per_call).enumerate() {
        let first = chunk_index * per_call;
        let items_to_create: Vec<_> = chunk
            .iter()
            .enumerate()
            .map(|(j, (node_id, _))| item(first + j, node_id))
            .collect();
        let results = session
            .create_monitored_items(subscription_id, TimestampsToReturn::Source, items_to_create)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create monitored items: {:?}", e))?;
        for (j, result) in results.iter().enumerate() {
            if result.result.status_code.is_good() {
                success_count += 1;
            } else {
                refused.push((first + j, result.result.status_code));
            }
        }
    }

    // A GUID node id saved by an earlier version (from a browse that showed
    // GUIDs byte-swapped) still reaches its node, the old way.
    let legacy: Vec<(usize, NodeId)> = refused
        .iter()
        .filter(|(_, status)| status.sub_code() == StatusCode::BadNodeIdUnknown.sub_code())
        .filter_map(|(i, _)| legacy_node_id(&tags[*i].1.node_id).map(|id| (*i, id)))
        .collect();
    if !legacy.is_empty() {
        let items_to_create: Vec<_> = legacy.iter().map(|(i, id)| item(*i, id)).collect();
        if let Ok(results) = session
            .create_monitored_items(subscription_id, TimestampsToReturn::Source, items_to_create)
            .await
        {
            for ((i, id), result) in legacy.iter().zip(results.iter()) {
                if result.result.status_code.is_good() {
                    success_count += 1;
                    refused.retain(|(r, _)| r != i);
                    let text = &tags[*i].1.node_id;
                    tracing::warn!(
                        "OPC-UA device {device_id} tag {}: node id {text} was saved with its GUID \
                         byte-swapped by an earlier version; it still works, but browse and add \
                         the node again to store its standard form",
                        tags[*i].1.name
                    );
                    registration.resolve(text, id.clone());
                }
            }
        }
    }

    // A tag the server refused shows why instead of no value at all.
    for (i, status) in &refused {
        tracing::warn!(
            "OPC-UA device {} tag {} ({}): monitored item refused: {status}",
            device_id,
            tags[*i].1.name,
            tags[*i].1.node_id
        );
    }
    if !refused.is_empty() {
        cache
            .merge_readings(
                &device_id,
                refused.iter().map(|(i, status)| {
                    (
                        tags[*i].1.name.as_str(),
                        f64::NAN,
                        match status_quality(*status) {
                            Quality::Bad => Quality::BadConfigError,
                            quality => quality,
                        },
                        None,
                    )
                }),
            )
            .await;
    }

    tracing::info!(
        "OPC-UA device {} created {}/{} monitored items",
        device_id,
        success_count,
        tags.len()
    );

    cache.set_status(&device_id, DeviceStatus::Online).await;

    // Wait for the event loop to end (connection lost, error, etc.), or for
    // the subscription to go silent: the server sends at least a keep-alive
    // every 30 intervals, and drops a subscription after LIFETIME_COUNT
    // intervals without a publish request. Values that stopped arriving must
    // not stay Good.
    let silence_limit =
        Duration::from_millis(interval_ms * u64::from(LIFETIME_COUNT)).max(Duration::from_secs(30));
    guard
        .last_publish
        .store(crate::timeutil::now_millis(), Ordering::Relaxed);
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            status = &mut guard.event_loop => {
                let status = status.unwrap_or(StatusCode::BadUnexpectedError);
                tracing::warn!("OPC-UA device {device_id} session ended: {status}");
                break;
            }
            _ = check.tick() => {
                let last = guard.last_publish.load(Ordering::Relaxed);
                let silent_ms = crate::timeutil::now_millis().saturating_sub(last);
                if silent_ms > silence_limit.as_millis() as i64 {
                    tracing::warn!(
                        "OPC-UA device {device_id}: no publish response for {} s, reconnecting",
                        silent_ms / 1000
                    );
                    break;
                }
            }
        }
    }

    Ok(())
}

/// Publishing intervals without a publish request after which the server
/// drops the subscription (3 × the keep-alive count, per the OPC UA spec).
const LIFETIME_COUNT: u32 = 90;

/// How many monitored items to create per call: the server's
/// MaxMonitoredItemsPerCall when it announces one, at most [`ITEMS_PER_CALL`].
async fn items_per_call(session: &Session) -> usize {
    let limit = ReadValueId {
        node_id: VariableId::Server_ServerCapabilities_OperationLimits_MaxMonitoredItemsPerCall
            .into(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        data_encoding: opcua::types::QualifiedName::null(),
    };
    let announced = session
        .read(&[limit], TimestampsToReturn::Neither, 0.0)
        .await
        .ok()
        .and_then(|values| values.into_iter().next())
        .and_then(|value| match value.value {
            Some(Variant::UInt32(n)) if n > 0 => Some(n as usize),
            _ => None,
        });
    announced.map_or(ITEMS_PER_CALL, |n| n.min(ITEMS_PER_CALL))
}

/// One tag's latest change not yet in the cache.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Change {
    value: f64,
    quality: Quality,
    /// The server's source timestamp in Unix ms.
    source_ms: Option<i64>,
}

/// The changes of one device's tags between the subscription callback and the
/// task that writes them to the cache: at most one per tag, so it is bounded
/// by the tag count and never drops a tag's latest value. A tag that changes
/// again before the cache took its last change keeps the newer one (counted in
/// [`VALUES_SUPERSEDED`]).
struct Feed {
    pending: Mutex<Pending>,
    wake: tokio::sync::Notify,
    /// The subscription is gone: the writer stops once it has written the rest.
    closed: AtomicBool,
}

#[derive(Default)]
struct Pending {
    /// By tag index; `Some` while waiting for the cache.
    slots: Vec<Option<Change>>,
    /// Tags with a change waiting, in the order they first changed.
    waiting: Vec<u32>,
    /// `VOLTRUS_BENCH_SEQ`: what the subscription received, per tick.
    seq: Option<bench::SeqStage>,
}

impl Pending {
    /// Store the change of the tag with `client_handle` (index + 1). Returns
    /// whether it replaced one the cache had not taken yet, `None` for a
    /// handle that is not ours.
    fn set(&mut self, client_handle: u32, change: Change) -> Option<bool> {
        let index = client_handle.checked_sub(1)?;
        let slot = self.slots.get_mut(index as usize)?;
        let superseded = slot.replace(change).is_some();
        if !superseded {
            self.waiting.push(index);
        }
        Some(superseded)
    }

    /// Move every waiting change into `out` as `(tag index, change)`.
    fn take(&mut self, out: &mut Vec<(u32, Change)>) {
        for index in self.waiting.drain(..) {
            if let Some(change) = self.slots.get_mut(index as usize).and_then(Option::take) {
                out.push((index, change));
            }
        }
    }
}

impl Feed {
    fn new(tags: usize) -> Self {
        Self {
            pending: Mutex::new(Pending {
                slots: vec![None; tags],
                waiting: Vec::new(),
                seq: bench::SeqStage::new(tags, 0),
            }),
            wake: tokio::sync::Notify::new(),
            closed: AtomicBool::new(false),
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The subscription callback: takes each publish response whole and files its
/// data changes into the device's [`Feed`] by client handle, with no lookup by
/// node id and no allocation per value.
struct Notifier {
    feed: Arc<Feed>,
    /// Tag names by index, for the warnings below.
    names: Arc<[String]>,
    device_id: String,
    /// Tags already warned about holding a value that is not a number.
    warned: Vec<bool>,
}

impl OnSubscriptionNotificationCore for Notifier {
    fn on_subscription_notification(
        &mut self,
        notification: NotificationMessage,
        _items: MonitoredItemMap<'_>,
    ) {
        self.file(notification);
    }
}

impl Notifier {
    fn new(feed: Arc<Feed>, names: Arc<[String]>, device_id: &str) -> Self {
        Self {
            warned: vec![false; names.len()],
            feed,
            names,
            device_id: device_id.to_string(),
        }
    }

    /// Say once per tag why it shows BadConfigError: its node holds a string,
    /// an array, a structure or no value at all, and a tag is one number.
    fn warn_not_a_number(&mut self, client_handle: u32, value: Option<&Variant>) {
        let index = client_handle.wrapping_sub(1) as usize;
        let Some(warned) = self.warned.get_mut(index) else {
            return;
        };
        if std::mem::replace(warned, true) {
            return;
        }
        let held = match value {
            None | Some(Variant::Empty) => "no value".to_string(),
            Some(Variant::Array(array)) => format!(
                "an array of {} {:?} values",
                array.values.len(),
                array.value_type
            ),
            Some(other) => match other.scalar_type_id() {
                Some(t) => format!("a {t:?} value"),
                None => "a value of another type".to_string(),
            },
        };
        tracing::warn!(
            "OPC-UA device {} tag {}: the node holds {held}, not a number or boolean; the tag \
             shows BadConfigError (a tag takes one numeric or boolean value)",
            self.device_id,
            self.names.get(index).map_or("?", String::as_str),
        );
    }

    fn file(&mut self, notification: NotificationMessage) {
        let Some(data) = notification.notification_data else {
            return;
        };
        let (mut received, mut superseded) = (0u64, 0u64);
        let feed = self.feed.clone();
        {
            let mut pending = feed.pending();
            for object in data {
                let Some(changes) = object.into_inner_as::<DataChangeNotification>() else {
                    continue;
                };
                for item in changes.monitored_items.into_iter().flatten() {
                    let (value, quality) = match reading_of(&item.value) {
                        Some(reading) => reading,
                        None => {
                            self.warn_not_a_number(item.client_handle, item.value.value.as_ref());
                            (f64::NAN, Quality::BadConfigError)
                        }
                    };
                    let change = Change {
                        value,
                        quality,
                        source_ms: item
                            .value
                            .source_timestamp
                            .map(|t| t.as_chrono().timestamp_millis()),
                    };
                    if let Some(seq) = pending.seq.as_mut() {
                        seq.see(item.client_handle.wrapping_sub(1), value);
                    }
                    match pending.set(item.client_handle, change) {
                        Some(replaced) => {
                            received += 1;
                            superseded += u64::from(replaced);
                        }
                        None => tracing::debug!(
                            "OPC-UA data change for unknown client handle {}",
                            item.client_handle
                        ),
                    }
                }
            }
            if let Some(seq) = pending.seq.as_mut() {
                seq.flush();
            }
        }
        if received > 0 {
            VALUES_DELIVERED.fetch_add(received, Ordering::Relaxed);
            if superseded > 0 {
                VALUES_SUPERSEDED.fetch_add(superseded, Ordering::Relaxed);
            }
            self.feed.wake.notify_one();
        }
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        self.feed.closed.store(true, Ordering::Release);
        self.feed.wake.notify_one();
    }
}

/// Writes a device's changes to the cache as they come, one merge for all the
/// changes waiting, until its subscription is gone.
async fn write_to_cache(
    device_id: String,
    cache: DeviceCache,
    feed: Arc<Feed>,
    names: Arc<[String]>,
) {
    let latency_tag = bench::LATENCY_TAG
        .as_deref()
        .and_then(|tag| names.iter().position(|name| name == tag));
    let mut batch: Vec<(u32, Change)> = Vec::new();
    let mut seq = bench::SeqStage::new(names.len(), 1);
    loop {
        feed.wake.notified().await;
        // Read before taking: a change filed after this is still taken now or
        // on the wake-up it sent.
        let closed = feed.closed.load(Ordering::Acquire);
        feed.pending().take(&mut batch);
        if !batch.is_empty() {
            // A subscription only reports changes: merge, so the tags that
            // did not change keep their value.
            cache
                .merge_readings(
                    &device_id,
                    batch.iter().filter_map(|(index, change)| {
                        let name = names.get(*index as usize)?;
                        Some((
                            name.as_str(),
                            change.value,
                            change.quality,
                            change.source_ms,
                        ))
                    }),
                )
                .await;
            if let Some(tag) = latency_tag
                && let Some((_, change)) = batch.iter().find(|(index, _)| *index as usize == tag)
            {
                bench::record_latency(change.value);
            }
            if let Some(seq) = seq.as_mut() {
                for (index, change) in &batch {
                    seq.see(*index, change.value);
                }
                seq.flush();
            }
            batch.clear();
        }
        if closed {
            break;
        }
    }
}

/// The value and quality a data change carries. A bad status yields NaN
/// whatever value came with it (servers often repeat the last one); a value
/// we cannot turn into a number is skipped unless the status already says bad.
fn reading_of(data_value: &DataValue) -> Option<(f64, Quality)> {
    let quality = data_value
        .status
        .map(status_quality)
        .unwrap_or(Quality::Good);
    if quality.is_bad() {
        return Some((f64::NAN, quality));
    }
    let value = data_value.value.as_ref().and_then(variant_to_f64)?;
    Some((value, quality))
}

/// Map an OPC UA status code to our quality, keeping the reasons we act on.
fn status_quality(status: StatusCode) -> Quality {
    if status.is_good() {
        return Quality::Good;
    }
    if status.is_uncertain() {
        return if status.sub_code() == StatusCode::UncertainLastUsableValue.sub_code() {
            Quality::UncertainStale
        } else {
            Quality::Uncertain
        };
    }
    let sub = status.sub_code();
    let is = |code: StatusCode| sub == code.sub_code();
    if is(StatusCode::BadCommunicationError)
        || is(StatusCode::BadNoCommunication)
        || is(StatusCode::BadTimeout)
        || is(StatusCode::BadServerNotConnected)
        || is(StatusCode::BadWaitingForInitialData)
    {
        Quality::BadCommFailure
    } else if is(StatusCode::BadConfigurationError)
        || is(StatusCode::BadNodeIdUnknown)
        || is(StatusCode::BadNotConnected)
    {
        Quality::BadConfigError
    } else if is(StatusCode::BadDeviceFailure)
        || is(StatusCode::BadSensorFailure)
        || is(StatusCode::BadOutOfService)
    {
        Quality::BadDeviceError
    } else {
        Quality::Bad
    }
}

/// Extract an f64 from an OPC-UA Variant.
///
/// - Boolean -> 0.0 or 1.0
/// - Integer types (SByte, Int16, Int32, Int64, Byte, UInt16, UInt32, UInt64) -> f64
/// - Float / Double -> f64
/// - String and other types -> None (skip)
fn variant_to_f64(variant: &Variant) -> Option<f64> {
    match variant {
        Variant::Boolean(b) => Some(if *b { 1.0 } else { 0.0 }),
        Variant::SByte(v) => Some(*v as f64),
        Variant::Byte(v) => Some(*v as f64),
        Variant::Int16(v) => Some(*v as f64),
        Variant::UInt16(v) => Some(*v as f64),
        Variant::Int32(v) => Some(*v as f64),
        Variant::UInt32(v) => Some(*v as f64),
        Variant::Int64(v) => Some(*v as f64),
        Variant::UInt64(v) => Some(*v as f64),
        Variant::Float(v) => Some(*v as f64),
        Variant::Double(v) => Some(*v),
        // Skip non-numeric types -- use a catch-all since Variant is non-exhaustive
        _ => None,
    }
}

/// Convert our `OpcUaSecurityPolicy` to the string expected by
/// `EndpointDescription`'s From impl (security policy URI).
pub(crate) fn security_policy_to_str(policy: &OpcUaSecurityPolicy) -> &'static str {
    match policy {
        OpcUaSecurityPolicy::None => "http://opcfoundation.org/UA/SecurityPolicy#None",
        OpcUaSecurityPolicy::Basic256Sha256 => {
            "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256"
        }
    }
}

/// Convert our `OpcUaSecurityMode` to the OPC-UA `MessageSecurityMode`.
pub(crate) fn security_mode_to_opcua(mode: &OpcUaSecurityMode) -> MessageSecurityMode {
    match mode {
        OpcUaSecurityMode::None => MessageSecurityMode::None,
        OpcUaSecurityMode::Sign => MessageSecurityMode::Sign,
        OpcUaSecurityMode::SignAndEncrypt => MessageSecurityMode::SignAndEncrypt,
    }
}

// ── Writes through the poller's session ──

/// A connected device's session, shared by its poller (subscriptions) and
/// queued writes, with the data type of each node written so far.
struct LiveSession {
    session: Arc<Session>,
    data_types: tokio::sync::Mutex<HashMap<NodeId, ScalarType>>,
    /// Configured node ids that reach their node another way than
    /// [`parse_node_id`] reads them (legacy GUID ids): text to wire id.
    resolved: Mutex<HashMap<String, NodeId>>,
}

impl LiveSession {
    fn node_id(&self, text: &str) -> Result<NodeId, String> {
        if let Some(id) = self
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(text)
        {
            return Ok(id.clone());
        }
        parse_node_id(text)
    }
}

/// Live sessions by poller device id (`opcua_<id>`).
static SESSIONS: LazyLock<Mutex<HashMap<String, Arc<LiveSession>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Keeps a session in [`SESSIONS`] for as long as its poller holds it. Dropped
/// when the connection ends or the poller task is stopped, it removes the entry
/// unless a newer session has replaced it.
struct SessionRegistration {
    device_id: String,
    live: Arc<LiveSession>,
}

impl SessionRegistration {
    fn register(device_id: &str, session: Arc<Session>) -> Self {
        let live = Arc::new(LiveSession {
            session,
            data_types: tokio::sync::Mutex::new(HashMap::new()),
            resolved: Mutex::new(HashMap::new()),
        });
        SESSIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_string(), live.clone());
        Self {
            device_id: device_id.to_string(),
            live,
        }
    }
}

impl SessionRegistration {
    /// Writes to `text` go to `id`.
    fn resolve(&self, text: &str, id: NodeId) {
        self.live
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(text.to_string(), id);
    }
}

impl Drop for SessionRegistration {
    fn drop(&mut self) {
        let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if sessions
            .get(&self.device_id)
            .is_some_and(|live| Arc::ptr_eq(live, &self.live))
        {
            sessions.remove(&self.device_id);
        }
    }
}

/// The scalar types a numeric value can be written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarType {
    Boolean,
    SByte,
    Byte,
    Int16,
    UInt16,
    Int32,
    UInt32,
    Int64,
    UInt64,
    Float,
    Double,
}

impl ScalarType {
    /// The type for a node's DataType attribute, for the built-in numeric
    /// types (namespace 0, i=1 to i=11) and enumerations (written as Int32).
    fn from_data_type(data_type: &NodeId) -> Option<Self> {
        if data_type.namespace != 0 {
            return None;
        }
        Some(match data_type.as_u32()? {
            1 => Self::Boolean,
            2 => Self::SByte,
            3 => Self::Byte,
            4 => Self::Int16,
            5 => Self::UInt16,
            6 => Self::Int32,
            7 => Self::UInt32,
            8 => Self::Int64,
            9 => Self::UInt64,
            10 => Self::Float,
            11 => Self::Double,
            29 => Self::Int32,
            _ => return None,
        })
    }

    /// The type of a value a node holds now, for nodes whose DataType is not a
    /// built-in one (a vendor subtype of Double, say).
    fn from_variant(value: &Variant) -> Option<Self> {
        Some(match value {
            Variant::Boolean(_) => Self::Boolean,
            Variant::SByte(_) => Self::SByte,
            Variant::Byte(_) => Self::Byte,
            Variant::Int16(_) => Self::Int16,
            Variant::UInt16(_) => Self::UInt16,
            Variant::Int32(_) => Self::Int32,
            Variant::UInt32(_) => Self::UInt32,
            Variant::Int64(_) => Self::Int64,
            Variant::UInt64(_) => Self::UInt64,
            Variant::Float(_) => Self::Float,
            Variant::Double(_) => Self::Double,
            _ => return None,
        })
    }

    /// `value` as this type. A server refuses a Value whose type differs from
    /// the node's (BadTypeMismatch), and an integer out of range must fail here
    /// rather than wrap.
    pub(crate) fn variant_for(self, value: f64) -> Result<Variant, String> {
        if !value.is_finite() {
            return Err(format!("Value {value} is not a finite number"));
        }
        let integer = |min: f64, max: f64| -> Result<f64, String> {
            let rounded = value.round();
            if rounded < min || rounded > max {
                Err(format!(
                    "Value {value} is outside the {self:?} range {min}..={max}"
                ))
            } else {
                Ok(rounded)
            }
        };
        Ok(match self {
            Self::Boolean => Variant::Boolean(value != 0.0),
            Self::SByte => Variant::SByte(integer(i8::MIN as f64, i8::MAX as f64)? as i8),
            Self::Byte => Variant::Byte(integer(0.0, u8::MAX as f64)? as u8),
            Self::Int16 => Variant::Int16(integer(i16::MIN as f64, i16::MAX as f64)? as i16),
            Self::UInt16 => Variant::UInt16(integer(0.0, u16::MAX as f64)? as u16),
            Self::Int32 => Variant::Int32(integer(i32::MIN as f64, i32::MAX as f64)? as i32),
            Self::UInt32 => Variant::UInt32(integer(0.0, u32::MAX as f64)? as u32),
            // i64::MAX is not exact in f64; the bound is the largest f64 below 2^63.
            Self::Int64 => {
                Variant::Int64(integer(-(2f64.powi(63)), 2f64.powi(63) - 1024.0)? as i64)
            }
            Self::UInt64 => Variant::UInt64(integer(0.0, 2f64.powi(64) - 2048.0)? as u64),
            Self::Float => {
                if value.abs() > f32::MAX as f64 {
                    return Err(format!("Value {value} is outside the Float range"));
                }
                Variant::Float(value as f32)
            }
            Self::Double => Variant::Double(value),
        })
    }
}

impl LiveSession {
    /// The node's type, read once (DataType attribute, else the current Value)
    /// and remembered for the session's life.
    async fn scalar_type(&self, node_id: &NodeId) -> Result<ScalarType, String> {
        if let Some(t) = self.data_types.lock().await.get(node_id) {
            return Ok(*t);
        }
        let read = |attribute: AttributeId| ReadValueId {
            node_id: node_id.clone(),
            attribute_id: attribute as u32,
            index_range: NumericRange::None,
            data_encoding: opcua::types::QualifiedName::null(),
        };
        let results = self
            .session
            .read(
                &[read(AttributeId::DataType), read(AttributeId::Value)],
                TimestampsToReturn::Neither,
                0.0,
            )
            .await
            .map_err(|status| format!("OPC UA read of {node_id} failed: {status}"))?;
        let attribute_status = |dv: &DataValue| dv.status.unwrap_or(StatusCode::Good);
        if let Some(dv) = results.first()
            && attribute_status(dv).is_bad()
        {
            return Err(format!("OPC UA node {node_id}: {}", attribute_status(dv)));
        }
        let from_data_type = results.first().and_then(|dv| match &dv.value {
            Some(Variant::NodeId(id)) => ScalarType::from_data_type(id),
            _ => None,
        });
        let from_value = || {
            results
                .get(1)
                .and_then(|dv| dv.value.as_ref())
                .and_then(ScalarType::from_variant)
        };
        let scalar = from_data_type.or_else(from_value).ok_or_else(|| {
            format!("OPC UA node {node_id} does not hold a numeric or boolean value")
        })?;
        self.data_types.lock().await.insert(node_id.clone(), scalar);
        Ok(scalar)
    }
}

/// Write `value` to the Value attribute of `node_id` on the device whose
/// poller id is `device_id` (`opcua_<id>`), through the poller's session, in
/// the node's own data type.
pub async fn write_tag(device_id: &str, node_id: &str, value: f64) -> WriteResult {
    if !crate::node_role::is_active() {
        return WriteResult::refused_passive();
    }
    let start = std::time::Instant::now();
    let fail = |error: String| WriteResult {
        success: false,
        device_response: None,
        error: Some(error),
        latency_ms: start.elapsed().as_millis() as u64,
    };

    if let Err(e) = parse_node_id(node_id) {
        return fail(e);
    }
    let live = SESSIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(device_id)
        .cloned();
    let Some(live) = live else {
        return fail("device not connected".into());
    };
    let node = match live.node_id(node_id) {
        Ok(n) => n,
        Err(e) => return fail(e),
    };

    let scalar = match live.scalar_type(&node).await {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let variant = match scalar.variant_for(value) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };

    let write = WriteValue {
        node_id: node.clone(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        value: DataValue::value_only(variant),
    };
    match live.session.write(&[write]).await {
        Ok(results) => match results.first() {
            Some(status) if status.is_good() => WriteResult {
                success: true,
                device_response: Some(format!("{status} ({scalar:?})")),
                error: None,
                latency_ms: start.elapsed().as_millis() as u64,
            },
            Some(status) => {
                if *status == StatusCode::BadTypeMismatch {
                    // The server's type may have changed; read it again next time.
                    live.data_types.lock().await.remove(&node);
                }
                fail(format!("OPC UA write of {node_id} refused: {status}"))
            }
            None => fail("OPC UA write returned no result".into()),
        },
        Err(status) => fail(format!("OPC UA write of {node_id} failed: {status}")),
    }
}

/// Exponential backoff for connection retries.
struct Backoff {
    attempt: u32,
    max_delay_ms: u64,
}

impl Backoff {
    fn new() -> Self {
        Self {
            attempt: 0,
            max_delay_ms: 30_000,
        }
    }

    fn reset(&mut self) {
        self.attempt = 0;
    }

    fn next(&mut self) -> u64 {
        let attempt = self.attempt.min(30);
        let delay = 1000 * 2u64.pow(attempt);
        self.attempt = self.attempt.saturating_add(1);
        delay.min(self.max_delay_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_variant_to_f64_boolean() {
        assert_eq!(variant_to_f64(&Variant::Boolean(true)), Some(1.0));
        assert_eq!(variant_to_f64(&Variant::Boolean(false)), Some(0.0));
    }

    #[test]
    fn test_variant_to_f64_integers() {
        assert_eq!(variant_to_f64(&Variant::Int32(42)), Some(42.0));
        assert_eq!(variant_to_f64(&Variant::Int32(-5)), Some(-5.0));
        assert_eq!(variant_to_f64(&Variant::Int16(-100)), Some(-100.0));
        assert_eq!(variant_to_f64(&Variant::UInt32(300)), Some(300.0));
        assert_eq!(variant_to_f64(&Variant::Int64(999999)), Some(999999.0));
        assert_eq!(variant_to_f64(&Variant::SByte(-1)), Some(-1.0));
        assert_eq!(variant_to_f64(&Variant::Byte(255)), Some(255.0));
    }

    #[test]
    fn test_variant_to_f64_floats() {
        let val = variant_to_f64(&Variant::Double(3.14159));
        assert!((val.unwrap() - 3.14159).abs() < 1e-10);

        let val = variant_to_f64(&Variant::Float(2.5));
        assert!((val.unwrap() - 2.5_f32 as f64).abs() < 1e-5);
    }

    #[test]
    fn test_variant_to_f64_string_skipped() {
        assert_eq!(
            variant_to_f64(&Variant::String(opcua::types::UAString::from("hello"))),
            None
        );
    }

    #[test]
    fn test_variant_to_f64_empty_skipped() {
        assert_eq!(variant_to_f64(&Variant::Empty), None);
    }

    fn data_value(value: Option<Variant>, status: Option<StatusCode>) -> DataValue {
        DataValue {
            value,
            status,
            ..Default::default()
        }
    }

    #[test]
    fn status_codes_map_to_quality() {
        assert_eq!(status_quality(StatusCode::Good), Quality::Good);
        assert_eq!(status_quality(StatusCode::Uncertain), Quality::Uncertain);
        assert_eq!(
            status_quality(StatusCode::UncertainLastUsableValue),
            Quality::UncertainStale
        );
        assert_eq!(
            status_quality(StatusCode::BadCommunicationError),
            Quality::BadCommFailure
        );
        assert_eq!(
            status_quality(StatusCode::BadNodeIdUnknown),
            Quality::BadConfigError
        );
        assert_eq!(
            status_quality(StatusCode::BadSensorFailure),
            Quality::BadDeviceError
        );
        assert_eq!(status_quality(StatusCode::BadUnexpectedError), Quality::Bad);
    }

    #[test]
    fn a_bad_data_change_is_nan_whatever_value_it_carries() {
        let (v, q) = reading_of(&data_value(
            Some(Variant::Double(12.0)),
            Some(StatusCode::BadSensorFailure),
        ))
        .unwrap();
        assert!(v.is_nan());
        assert_eq!(q, Quality::BadDeviceError);
        // Bad with no value at all still reaches the cache.
        assert!(reading_of(&data_value(None, Some(StatusCode::BadTimeout))).is_some());
    }

    #[test]
    fn good_and_uncertain_data_changes_keep_their_value() {
        assert_eq!(
            reading_of(&data_value(Some(Variant::Int32(7)), None)),
            Some((7.0, Quality::Good))
        );
        assert_eq!(
            reading_of(&data_value(
                Some(Variant::Float(1.5)),
                Some(StatusCode::Uncertain)
            )),
            Some((1.5, Quality::Uncertain))
        );
        assert_eq!(reading_of(&data_value(None, None)), None);
    }

    #[test]
    fn test_security_policy_to_str() {
        assert_eq!(
            security_policy_to_str(&OpcUaSecurityPolicy::None),
            "http://opcfoundation.org/UA/SecurityPolicy#None"
        );
        assert_eq!(
            security_policy_to_str(&OpcUaSecurityPolicy::Basic256Sha256),
            "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256"
        );
    }

    #[test]
    fn test_security_mode_to_opcua() {
        assert_eq!(
            security_mode_to_opcua(&OpcUaSecurityMode::None),
            MessageSecurityMode::None
        );
        assert_eq!(
            security_mode_to_opcua(&OpcUaSecurityMode::Sign),
            MessageSecurityMode::Sign
        );
        assert_eq!(
            security_mode_to_opcua(&OpcUaSecurityMode::SignAndEncrypt),
            MessageSecurityMode::SignAndEncrypt
        );
    }

    #[test]
    fn test_scalar_type_from_data_type() {
        let t = |i: u32| ScalarType::from_data_type(&NodeId::new(0, i));
        assert_eq!(t(1), Some(ScalarType::Boolean));
        assert_eq!(t(4), Some(ScalarType::Int16));
        assert_eq!(t(7), Some(ScalarType::UInt32));
        assert_eq!(t(10), Some(ScalarType::Float));
        assert_eq!(t(11), Some(ScalarType::Double));
        assert_eq!(t(29), Some(ScalarType::Int32), "enumerations");
        assert_eq!(t(12), None, "String");
        assert_eq!(ScalarType::from_data_type(&NodeId::new(2, 11u32)), None);
    }

    #[test]
    fn test_scalar_type_from_variant() {
        assert_eq!(
            ScalarType::from_variant(&Variant::Float(1.0)),
            Some(ScalarType::Float)
        );
        assert_eq!(
            ScalarType::from_variant(&Variant::UInt64(1)),
            Some(ScalarType::UInt64)
        );
        assert_eq!(ScalarType::from_variant(&Variant::Empty), None);
    }

    #[test]
    fn test_variant_for_each_type() {
        let v = |t: ScalarType, x: f64| t.variant_for(x).unwrap();
        assert_eq!(v(ScalarType::Boolean, 3.0), Variant::Boolean(true));
        assert_eq!(v(ScalarType::Boolean, 0.0), Variant::Boolean(false));
        assert_eq!(v(ScalarType::SByte, -7.0), Variant::SByte(-7));
        assert_eq!(v(ScalarType::Byte, 254.6), Variant::Byte(255));
        assert_eq!(v(ScalarType::Int16, -300.0), Variant::Int16(-300));
        assert_eq!(v(ScalarType::UInt16, 65_535.0), Variant::UInt16(65_535));
        assert_eq!(v(ScalarType::Int32, -100_000.0), Variant::Int32(-100_000));
        assert_eq!(v(ScalarType::UInt32, 4e9), Variant::UInt32(4_000_000_000));
        assert_eq!(
            v(ScalarType::Int64, -5e12),
            Variant::Int64(-5_000_000_000_000)
        );
        assert_eq!(
            v(ScalarType::UInt64, 5e12),
            Variant::UInt64(5_000_000_000_000)
        );
        assert_eq!(v(ScalarType::Float, 12.5), Variant::Float(12.5));
        assert_eq!(v(ScalarType::Double, 0.1), Variant::Double(0.1));
    }

    #[test]
    fn test_variant_for_refuses_out_of_range() {
        assert!(ScalarType::Byte.variant_for(-1.0).is_err());
        assert!(ScalarType::SByte.variant_for(128.0).is_err());
        assert!(ScalarType::UInt16.variant_for(65_536.0).is_err());
        assert!(ScalarType::Int32.variant_for(3e9).is_err());
        assert!(ScalarType::UInt64.variant_for(-1.0).is_err());
        assert!(ScalarType::Int64.variant_for(1e19).is_err());
        assert!(ScalarType::Float.variant_for(1e39).is_err());
        assert!(ScalarType::Double.variant_for(f64::NAN).is_err());
    }

    #[tokio::test]
    async fn test_write_without_session_is_not_connected() {
        let r = write_tag("opcua_999999", "ns=2;s=X", 1.0).await;
        assert!(!r.success);
        assert_eq!(r.error.as_deref(), Some("device not connected"));
    }

    /// Writes through a poller's live session to an in-process server, read
    /// back from the server's address space.
    #[tokio::test]
    async fn test_writes_through_poller_session() {
        use opcua::crypto::SecurityPolicy;
        use opcua::nodes::AccessLevel;
        use opcua::server::address_space::{NodeType, Variable};
        use opcua::server::diagnostics::NamespaceMetadata;
        use opcua::server::node_manager::memory::{SimpleNodeManager, simple_node_manager};
        use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let pki = tempfile::tempdir().unwrap();
        let (server, handle) = ServerBuilder::new()
            .application_name("write test")
            .application_uri("urn:voltrus-write-test")
            .product_uri("urn:voltrus-write-test")
            .host("127.0.0.1")
            .port(port)
            .discovery_urls(vec![url.clone()])
            .create_sample_keypair(true)
            .pki_dir(pki.path())
            .add_endpoint(
                "none",
                (
                    "/",
                    SecurityPolicy::None,
                    MessageSecurityMode::None,
                    &[ANONYMOUS_USER_TOKEN_ID] as &[&str],
                ),
            )
            .trust_client_certs(true)
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: "urn:WriteTest".to_owned(),
                    ..Default::default()
                },
                "write-test",
            ))
            .build()
            .unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index("urn:WriteTest").unwrap();
        {
            let address_space = manager.address_space();
            let mut address_space = address_space.write();
            let writable = |mut v: Variable| {
                let rw = AccessLevel::CURRENT_READ | AccessLevel::CURRENT_WRITE;
                v.set_access_level(rw);
                v.set_user_access_level(rw);
                v
            };
            address_space.add_variables(
                vec![
                    writable(Variable::new(&NodeId::new(ns, "Sp"), "Sp", "Sp", 1.0f32)),
                    writable(Variable::new(
                        &NodeId::new(ns, "Count"),
                        "Count",
                        "Count",
                        0i16,
                    )),
                    writable(Variable::new(&NodeId::new(ns, "Run"), "Run", "Run", false)),
                    Variable::new(&NodeId::new(ns, "Fixed"), "Fixed", "Fixed", 5.0f64),
                ],
                &NodeId::objects_folder_id(),
            );
        }
        tokio::spawn(server.run_with(listener));

        let device_id = format!("opcua_test_{port}");
        let config = OpcUaDeviceConfig {
            id: device_id.clone(),
            url: url.clone(),
            security_policy: OpcUaSecurityPolicy::None,
            security_mode: OpcUaSecurityMode::None,
            username: None,
            password: None,
            interval_ms: 200,
            nodes: vec![OpcUaNodeConfig {
                node_id: format!("ns={ns};s=Sp"),
                name: "sp".into(),
                display_name: String::new(),
                data_type: String::new(),
            }],
        };
        let poller = tokio::spawn(poll_opcua_device(config, DeviceCache::new()));

        // The in-process server and the client handshake share the test runner's
        // threads with ~1000 other tests, so allow a slow first connect.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !SESSIONS.lock().unwrap().contains_key(&device_id) {
            assert!(
                std::time::Instant::now() < deadline,
                "poller never connected"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let node = |name: &str| format!("ns={ns};s={name}");
        let value_of = |name: &str| {
            let address_space = manager.address_space();
            let address_space = address_space.read();
            match address_space.find_node(&NodeId::new(ns, name)) {
                Some(NodeType::Variable(v)) => v
                    .value(
                        TimestampsToReturn::Neither,
                        &NumericRange::None,
                        &opcua::types::DataEncoding::Binary,
                        0.0,
                    )
                    .value
                    .unwrap(),
                _ => panic!("no variable {name}"),
            }
        };

        let r = write_tag(&device_id, &node("Sp"), 12.5).await;
        assert!(r.success, "{r:?}");
        assert_eq!(value_of("Sp"), Variant::Float(12.5));

        let r = write_tag(&device_id, &node("Count"), -300.0).await;
        assert!(r.success, "{r:?}");
        assert_eq!(value_of("Count"), Variant::Int16(-300));

        let r = write_tag(&device_id, &node("Run"), 1.0).await;
        assert!(r.success, "{r:?}");
        assert_eq!(value_of("Run"), Variant::Boolean(true));

        let r = write_tag(&device_id, &node("Count"), 40_000.0).await;
        assert!(!r.success);
        assert_eq!(value_of("Count"), Variant::Int16(-300));

        let r = write_tag(&device_id, &node("Fixed"), 1.0).await;
        assert!(!r.success, "a read-only node refuses: {r:?}");
        assert!(r.error.unwrap().contains("Bad"));

        poller.abort();
        let _ = poller.await;
        assert!(
            !SESSIONS.lock().unwrap().contains_key(&device_id),
            "stopping the poller unregisters its session"
        );
        let r = write_tag(&device_id, &node("Sp"), 1.0).await;
        assert_eq!(r.error.as_deref(), Some("device not connected"));

        // A device whose node ids all fail to parse is an error (retried with
        // backoff), and its session is closed rather than left behind.
        let bad = OpcUaDeviceConfig {
            id: format!("{device_id}_bad"),
            url,
            security_policy: OpcUaSecurityPolicy::None,
            security_mode: OpcUaSecurityMode::None,
            username: None,
            password: None,
            interval_ms: 200,
            nodes: vec![OpcUaNodeConfig {
                node_id: "not a node id".into(),
                name: "x".into(),
                display_name: String::new(),
                data_type: String::new(),
            }],
        };
        let err = tokio::time::timeout(
            Duration::from_secs(60),
            try_connect_and_subscribe(&bad, &DeviceCache::new()),
        )
        .await
        .expect("returns instead of waiting on the session")
        .unwrap_err();
        assert!(err.to_string().contains("no valid node ids"), "{err}");
        assert!(!SESSIONS.lock().unwrap().contains_key(&bad.id));
    }

    /// Browse trusts server certificates as the poller does: any on an
    /// unsecured endpoint, only those in `trusted` on a secure one (a refused
    /// one lands in `rejected` and the error says so). Every browse closes its
    /// session on the server, whether it worked or not.
    #[tokio::test]
    async fn test_browse_trusts_like_the_poller_and_closes_its_session() {
        use opcua::crypto::SecurityPolicy;
        use opcua::server::address_space::Variable;
        use opcua::server::diagnostics::NamespaceMetadata;
        use opcua::server::node_manager::memory::{SimpleNodeManager, simple_node_manager};
        use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder};
        use opcua::types::VariableId;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let server_pki = tempfile::tempdir().unwrap();
        let anonymous = &[ANONYMOUS_USER_TOKEN_ID] as &[&str];
        let (server, handle) = ServerBuilder::new()
            .application_name("browse test")
            .application_uri("urn:voltrus-browse-test")
            .product_uri("urn:voltrus-browse-test")
            .host("127.0.0.1")
            .port(port)
            .discovery_urls(vec![url.clone()])
            .create_sample_keypair(true)
            .pki_dir(server_pki.path())
            .diagnostics_enabled(true)
            .add_endpoint(
                "none",
                (
                    "/",
                    SecurityPolicy::None,
                    MessageSecurityMode::None,
                    anonymous,
                ),
            )
            .add_endpoint(
                "secure",
                (
                    "/",
                    SecurityPolicy::Basic256Sha256,
                    MessageSecurityMode::SignAndEncrypt,
                    anonymous,
                ),
            )
            .trust_client_certs(true)
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: "urn:BrowseTest".to_owned(),
                    ..Default::default()
                },
                "browse-test",
            ))
            .build()
            .unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index("urn:BrowseTest").unwrap();
        manager.address_space().write().add_variables(
            vec![Variable::new(
                &NodeId::new(ns, "Temp"),
                "Temp",
                "Temp",
                21.5f64,
            )],
            &NodeId::objects_folder_id(),
        );
        tokio::spawn(server.run_with(listener));

        let sessions = || {
            let value = handle
                .info()
                .diagnostics
                .get(VariableId::Server_ServerDiagnostics_ServerDiagnosticsSummary_CurrentSessionCount)
                .and_then(|v| v.value);
            match value {
                Some(Variant::UInt32(n)) => n,
                other => panic!("no session count: {other:?}"),
            }
        };
        let no_sessions_left = |stage: &'static str, allowed: u32| async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while sessions() > allowed {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{stage}: browse left {} session(s) open on the server",
                    sessions()
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };

        let client_pki = tempfile::tempdir().unwrap();
        let target = |mode: &'static OpcUaSecurityMode| ServerTarget {
            url: &url,
            security_policy: match mode {
                OpcUaSecurityMode::None => &OpcUaSecurityPolicy::None,
                _ => &OpcUaSecurityPolicy::Basic256Sha256,
            },
            security_mode: mode,
            username: None,
            password: None,
        };
        // The connect and handshake share the runner's threads with ~1000
        // other tests, so allow them time.
        let browse = |mode: &'static OpcUaSecurityMode| {
            let target = target(mode);
            let pki = client_pki.path().to_path_buf();
            async move {
                tokio::time::timeout(Duration::from_secs(60), browse_objects(&target, &pki))
                    .await
                    .expect("browse returns instead of hanging")
                    .map(|browsed| browsed.nodes)
            }
        };
        let temp = BrowsedNode {
            node_id: format!("ns={ns};s=Temp"),
            browse_name: "Temp".into(),
            display_name: "Temp".into(),
            node_class: "Variable",
            path: "Temp".into(),
            data_type: "Double".into(),
        };

        // Unsecured: any certificate, nothing to trust.
        let nodes = browse(&OpcUaSecurityMode::None).await.unwrap();
        assert!(nodes.contains(&temp), "{nodes:?}");
        for n in &nodes {
            NodeId::from_str(&n.node_id).expect("a browsed id is one the poller can monitor");
        }
        no_sessions_left("unsecured", 0).await;

        // Secure, server certificate unknown: refused, saved to rejected.
        let err = browse(&OpcUaSecurityMode::SignAndEncrypt)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("not trusted"), "{err}");
        assert!(err.contains("rejected"), "{err}");
        let rejected: Vec<_> = std::fs::read_dir(client_pki.path().join("rejected"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(rejected.len(), 1, "{rejected:?}");
        // The server certificate is checked against the trust list before any
        // session is made, so the refusal leaves none on the server.
        assert_eq!(sessions(), 0, "sessions after a refused browse");

        // Once an administrator trusts it, browse works; a copy (not a move)
        // to trusted counts too, the stale one in rejected is cleared.
        let cert = &rejected[0];
        std::fs::copy(
            cert,
            client_pki
                .path()
                .join("trusted")
                .join(cert.file_name().unwrap()),
        )
        .unwrap();
        let nodes = browse(&OpcUaSecurityMode::SignAndEncrypt).await.unwrap();
        assert!(nodes.contains(&temp), "{nodes:?}");
        assert!(!cert.exists(), "the trusted certificate stays in rejected");
        no_sessions_left("trusted", 0).await;

        handle.cancel();
    }

    #[test]
    fn test_backoff_sequence() {
        let mut b = Backoff::new();
        assert_eq!(b.next(), 1000);
        assert_eq!(b.next(), 2000);
        assert_eq!(b.next(), 4000);
    }

    #[test]
    fn test_backoff_resets() {
        let mut b = Backoff::new();
        b.next();
        b.next();
        b.reset();
        assert_eq!(b.next(), 1000);
    }

    #[test]
    fn test_backoff_max() {
        let mut b = Backoff::new();
        for _ in 0..20 {
            b.next();
        }
        assert_eq!(b.next(), 30_000);
    }

    fn change(value: f64) -> Change {
        Change {
            value,
            quality: Quality::Good,
            source_ms: None,
        }
    }

    #[test]
    fn pending_keeps_the_latest_change_per_tag_in_first_change_order() {
        let mut pending = Pending {
            slots: vec![None; 3],
            ..Default::default()
        };
        assert_eq!(pending.set(3, change(1.0)), Some(false));
        assert_eq!(pending.set(1, change(2.0)), Some(false));
        assert_eq!(pending.set(3, change(3.0)), Some(true), "superseded");
        assert_eq!(pending.set(0, change(9.0)), None, "handles start at 1");
        assert_eq!(pending.set(4, change(9.0)), None, "not one of ours");
        let mut out = Vec::new();
        pending.take(&mut out);
        assert_eq!(out, vec![(2, change(3.0)), (0, change(2.0))]);
        out.clear();
        pending.take(&mut out);
        assert!(out.is_empty(), "taken changes are gone");
        assert_eq!(pending.set(3, change(4.0)), Some(false), "a new change");
    }

    fn notification(items: Vec<(u32, DataValue)>) -> NotificationMessage {
        let changes = DataChangeNotification {
            monitored_items: Some(
                items
                    .into_iter()
                    .map(
                        |(client_handle, value)| opcua::types::MonitoredItemNotification {
                            client_handle,
                            value,
                        },
                    )
                    .collect(),
            ),
            diagnostic_infos: None,
        };
        NotificationMessage {
            sequence_number: 1,
            publish_time: opcua::types::DateTime::now(),
            notification_data: Some(vec![opcua::types::ExtensionObject::from_message(changes)]),
        }
    }

    /// The benchmark's per-tick check reads the tick from a value's whole
    /// part and ignores the initial 0 and the send time.
    #[test]
    fn bench_ticks_come_from_the_whole_part() {
        assert_eq!(bench::tick_of(17.000_042), Some(17));
        assert_eq!(bench::tick_of(1.0), Some(1));
        assert_eq!(bench::tick_of(0.0), None);
        assert_eq!(bench::tick_of(1_764_000_000_000.0), None);
        assert_eq!(bench::tick_of(f64::NAN), None);
    }

    /// Publish responses go through the feed to the cache by client handle,
    /// with the server's source time; the writer stops with the subscription.
    #[tokio::test]
    async fn notifications_reach_the_cache_by_client_handle() {
        let cache = DeviceCache::new();
        let names: Arc<[String]> = ["a".to_string(), "b".to_string(), "c".to_string()].into();
        let feed = Arc::new(Feed::new(names.len()));
        let writer = tokio::spawn(write_to_cache(
            "opcua_t".into(),
            cache.clone(),
            feed.clone(),
            names.clone(),
        ));
        let mut notifier = Notifier::new(feed, names, "opcua_t");
        let source = opcua::types::DateTime::now();
        let source_ms = source.as_chrono().timestamp_millis() - 60_000;
        let earlier = opcua::types::DateTime::from(
            opcua::types::DateTimeUtc::from_timestamp_millis(source_ms).unwrap(),
        );
        let items = vec![
            (2, DataValue::new_at(7.5f64, earlier)),
            (
                1,
                DataValue {
                    value: Some(Variant::Int32(3)),
                    status: Some(StatusCode::BadSensorFailure),
                    ..Default::default()
                },
            ),
            (9, DataValue::new_now(1.0f64)),
            // A string is not a number: the tag says so instead of no value.
            (3, DataValue::new_now(Variant::from("text"))),
        ];
        notifier.file(notification(items));
        drop(notifier);
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .expect("the writer stops once the subscription is gone")
            .unwrap();

        let b = cache.get_reading("opcua_t", "b").await.unwrap();
        assert_eq!(b.value, 7.5);
        assert_eq!(b.ts_ms, source_ms, "the server's source time is kept");
        let a = cache.get_reading("opcua_t", "a").await.unwrap();
        assert!(a.value.is_nan());
        assert_eq!(a.quality, Quality::BadDeviceError);
        let c = cache.get_reading("opcua_t", "c").await.unwrap();
        assert!(c.value.is_nan());
        assert_eq!(c.quality, Quality::BadConfigError);
    }

    #[test]
    fn guid_node_ids_go_on_the_wire_in_standard_order() {
        let text = "ns=1;g=72962b91-fa75-4ae6-8d28-b404dc7daf63";
        let id = parse_node_id(text).unwrap();
        // OPC UA encodes the first three fields little-endian.
        let mut wire = Vec::new();
        opcua::types::BinaryEncodable::encode(
            &id,
            &mut wire,
            &opcua::types::ContextOwned::default().context(),
        )
        .unwrap();
        assert_eq!(
            &wire[wire.len() - 16..],
            &[
                0x91, 0x2b, 0x96, 0x72, 0x75, 0xfa, 0xe6, 0x4a, 0x8d, 0x28, 0xb4, 0x04, 0xdc, 0x7d,
                0xaf, 0x63
            ]
        );
        assert_eq!(node_id_text(&id), text);
        // A node id saved with the GUID byte-swapped still has its old wire form.
        let legacy = legacy_node_id("ns=1;g=912b9672-75fa-e64a-8d28-b404dc7daf63").unwrap();
        assert_eq!(node_id_text(&legacy), text);
        assert!(legacy_node_id("ns=2;s=Temp").is_none());
        assert_eq!(
            parse_node_id("ns=2;s=Temp").unwrap(),
            NodeId::new(2, "Temp")
        );
    }

    /// More tags than the server takes in one CreateMonitoredItems call
    /// (async-opcua's default MaxMonitoredItemsPerCall is 1000): created in
    /// several calls, and every initial value reaches the cache, although
    /// there are more than one publish response may carry.
    #[tokio::test]
    async fn monitored_items_are_created_in_calls_the_server_accepts() {
        use opcua::crypto::SecurityPolicy;
        use opcua::server::address_space::Variable;
        use opcua::server::diagnostics::NamespaceMetadata;
        use opcua::server::node_manager::memory::{SimpleNodeManager, simple_node_manager};
        use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder};

        const TAGS: usize = 2500;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let pki = tempfile::tempdir().unwrap();
        let mut builder = ServerBuilder::new()
            .application_name("chunk test")
            .application_uri("urn:voltrus-chunk-test")
            .product_uri("urn:voltrus-chunk-test")
            .host("127.0.0.1")
            .port(port)
            .discovery_urls(vec![url.clone()])
            .create_sample_keypair(true)
            .pki_dir(pki.path())
            .add_endpoint(
                "none",
                (
                    "/",
                    SecurityPolicy::None,
                    MessageSecurityMode::None,
                    &[ANONYMOUS_USER_TOKEN_ID] as &[&str],
                ),
            )
            .trust_client_certs(true)
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: "urn:ChunkTest".to_owned(),
                    ..Default::default()
                },
                "chunk-test",
            ));
        builder
            .limits_mut()
            .subscriptions
            .max_monitored_items_per_sub = 0;
        let (server, handle) = builder.build().unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index("urn:ChunkTest").unwrap();
        {
            let address_space = manager.address_space();
            let mut address_space = address_space.write();
            let vars = (0..TAGS)
                .map(|k| {
                    let name = format!("T{k}");
                    Variable::new(&NodeId::new(ns, name.as_str()), name.as_str(), "", k as f64)
                })
                .collect();
            address_space.add_variables(vars, &NodeId::objects_folder_id());
        }
        tokio::spawn(server.run_with(listener));

        let device_id = format!("opcua_chunk_{port}");
        let config = OpcUaDeviceConfig {
            id: device_id.clone(),
            url,
            security_policy: OpcUaSecurityPolicy::None,
            security_mode: OpcUaSecurityMode::None,
            username: None,
            password: None,
            interval_ms: 200,
            nodes: (0..TAGS)
                .map(|k| OpcUaNodeConfig {
                    node_id: format!("ns={ns};s=T{k}"),
                    name: format!("t{k}"),
                    display_name: String::new(),
                    data_type: String::new(),
                })
                .collect(),
        };
        let cache = DeviceCache::new();
        let poller = tokio::spawn(poll_opcua_device(config, cache.clone()));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let count = cache
                .get_all()
                .await
                .iter()
                .find(|s| s.device_id == device_id)
                .map_or(0, |s| s.metrics.len());
            if count == TAGS {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{count} of {TAGS} tags reached the cache"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            cache.get_device_metric(&device_id, "t2499").await,
            Some(2499.0)
        );
        poller.abort();
    }

    /// An in-process async-opcua server for the tests below: endpoint None /
    /// None (anonymous) at `path`, filled by `fill` in its own namespace.
    fn spawn_test_server(
        listener: tokio::net::TcpListener,
        path: &str,
        fill: impl FnOnce(&mut opcua::server::address_space::AddressSpace, u16),
    ) -> opcua::server::ServerHandle {
        use opcua::crypto::SecurityPolicy;
        use opcua::server::diagnostics::NamespaceMetadata;
        use opcua::server::node_manager::memory::{SimpleNodeManager, simple_node_manager};
        use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder};

        let port = listener.local_addr().unwrap().port();
        let pki = tempfile::tempdir().unwrap().keep();
        let (server, handle) = ServerBuilder::new()
            .application_name("audit test")
            .application_uri("urn:voltrus-audit-test")
            .product_uri("urn:voltrus-audit-test")
            .host("127.0.0.1")
            .port(port)
            .discovery_urls(vec![format!("opc.tcp://127.0.0.1:{port}{path}")])
            .create_sample_keypair(true)
            .pki_dir(&pki)
            .add_endpoint(
                "none",
                (
                    path,
                    SecurityPolicy::None,
                    MessageSecurityMode::None,
                    &[ANONYMOUS_USER_TOKEN_ID] as &[&str],
                ),
            )
            .trust_client_certs(true)
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: "urn:AuditTest".to_owned(),
                    ..Default::default()
                },
                "audit-test",
            ))
            .build()
            .unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index("urn:AuditTest").unwrap();
        fill(&mut manager.address_space().write(), ns);
        tokio::spawn(server.run_with(listener));
        handle
    }

    async fn wait_for(what: &str, mut ok: impl AsyncFnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        while !ok().await {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Folders below Objects, and a folder with more children than one
    /// Browse returns (BrowseNext). (async-opcua's own server closes a
    /// connection whose Hello names a path it does not serve, so a URL
    /// without the path is tested against other servers.)
    #[tokio::test]
    async fn browse_finds_nested_variables_past_one_browse_call() {
        use opcua::server::address_space::Variable;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = spawn_test_server(listener, "/", |space, ns| {
            let objects = NodeId::objects_folder_id();
            let plant = NodeId::new(ns, "Plant");
            let line = NodeId::new(ns, "Plant.Line1");
            let wide = NodeId::new(ns, "Wide");
            space.add_folder(&plant, "Plant", "Plant", &objects);
            space.add_folder(&line, "Line1", "Line1", &plant);
            space.add_folder(&wide, "Wide", "Wide", &objects);
            space.add_variables(
                vec![Variable::new(
                    &NodeId::new(ns, "Speed"),
                    "Speed",
                    "Speed",
                    1.5f64,
                )],
                &line,
            );
            space.add_variables(
                (0..1500)
                    .map(|i| {
                        let name = format!("W{i:04}");
                        Variable::new(
                            &NodeId::new(ns, name.as_str()),
                            name.as_str(),
                            name.as_str(),
                            i,
                        )
                    })
                    .collect(),
                &wide,
            );
        });
        let ns = handle.get_namespace_index("urn:AuditTest").unwrap();
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let target = ServerTarget {
            url: &url,
            security_policy: &OpcUaSecurityPolicy::None,
            security_mode: &OpcUaSecurityMode::None,
            username: None,
            password: None,
        };
        let pki = tempfile::tempdir().unwrap();
        let browsed =
            tokio::time::timeout(Duration::from_secs(90), browse_objects(&target, pki.path()))
                .await
                .expect("browse returns")
                .unwrap();
        assert!(!browsed.truncated);
        let speed = browsed
            .nodes
            .iter()
            .find(|n| n.path == "Plant/Line1/Speed")
            .unwrap_or_else(|| panic!("no Plant/Line1/Speed in {:?}", &browsed.nodes[..3]));
        assert_eq!(speed.node_id, format!("ns={ns};s=Speed"));
        assert_eq!(speed.data_type, "Double");
        let wide = browsed
            .nodes
            .iter()
            .filter(|n| n.path.starts_with("Wide/"))
            .count();
        assert_eq!(wide, 1500, "every child, also past one Browse's 1000");
        assert!(
            browsed
                .nodes
                .iter()
                .any(|n| n.path == "Wide/W1499" && n.data_type == "Int32")
        );
        handle.cancel();
    }

    /// Values of a restarted server arrive again instead of freezing as Good;
    /// a string and an array longer than async-opcua's default limit show
    /// BadConfigError and keep the session (and the other tags) working.
    #[tokio::test]
    async fn values_resume_after_the_server_restarts() {
        use opcua::server::address_space::Variable;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let fill = |x: f64| {
            move |space: &mut opcua::server::address_space::AddressSpace, ns: u16| {
                // Longer than async-opcua's default array limit (1000), which
                // dropped the session on every first publish.
                let big: Vec<f64> = (0..20_000).map(f64::from).collect();
                space.add_variables(
                    vec![
                        Variable::new(&NodeId::new(ns, "X"), "X", "X", x),
                        Variable::new(&NodeId::new(ns, "S"), "S", "S", "text"),
                        Variable::new(&NodeId::new(ns, "Big"), "Big", "Big", big),
                    ],
                    &NodeId::objects_folder_id(),
                );
            }
        };
        let first = spawn_test_server(listener, "/", fill(1.0));
        let ns = first.get_namespace_index("urn:AuditTest").unwrap();
        let node = |name: &str, tag: &str| OpcUaNodeConfig {
            node_id: format!("ns={ns};s={name}"),
            name: tag.into(),
            display_name: String::new(),
            data_type: String::new(),
        };
        let device_id = format!("opcua_restart_{}", addr.port());
        let config = OpcUaDeviceConfig {
            id: device_id.clone(),
            url: format!("opc.tcp://{addr}"),
            security_policy: OpcUaSecurityPolicy::None,
            security_mode: OpcUaSecurityMode::None,
            username: None,
            password: None,
            interval_ms: 200,
            nodes: vec![node("X", "x"), node("S", "s"), node("Big", "big")],
        };
        let cache = DeviceCache::new();
        let poller = tokio::spawn(poll_opcua_device(config, cache.clone()));
        let reading = |tag: &'static str| {
            let cache = cache.clone();
            let device_id = device_id.clone();
            async move { cache.get_reading(&device_id, tag).await }
        };
        wait_for("x = 1 Good", async || {
            reading("x")
                .await
                .is_some_and(|r| r.value == 1.0 && r.quality.is_good())
        })
        .await;
        wait_for("s and big BadConfigError", async || {
            reading("s")
                .await
                .is_some_and(|r| r.quality == Quality::BadConfigError)
                && reading("big")
                    .await
                    .is_some_and(|r| r.quality == Quality::BadConfigError)
        })
        .await;

        first.cancel();
        wait_for("x no longer Good once the server is gone", async || {
            reading("x").await.is_some_and(|r| !r.quality.is_good())
        })
        .await;

        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        let second = spawn_test_server(listener, "/", fill(3.0));
        wait_for("x = 3 Good from the restarted server", async || {
            reading("x")
                .await
                .is_some_and(|r| r.value == 3.0 && r.quality.is_good())
        })
        .await;
        poller.abort();
        second.cancel();
    }
}
