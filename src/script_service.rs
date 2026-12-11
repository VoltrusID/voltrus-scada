//! Scripts that run as services: an enabled script whose source calls
//! `tags.subscribe` runs its top level once and then stays loaded, its
//! callbacks called with every change of the tags it subscribed to
//! (docs/scripting.md#subscriptions). The CPU limit applies to the top level
//! and to each batch of callbacks; the memory limit to the script's lifetime.
//!
//! Each service has a thread (QuickJS runtimes are not `Send`) and a task that
//! diffs the published tag snapshot per subscription ([`crate::tag_api::TagSub`])
//! and hands the changes to the thread. While the thread runs callbacks the
//! task waits; values that change meanwhile go out once, at their newest value.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::tag_api::host::{AppTagHost, SubSpec};
use crate::tag_api::{TagSnapshot, TagSub};

/// How often the script list is read again (an edit also wakes it).
const RELOAD_EVERY: Duration = Duration::from_secs(10);
/// How often values held back by `min_interval_ms` are looked at again.
const FLUSH_TICK: Duration = Duration::from_millis(100);
/// Tags one service may subscribe to, all its subscriptions together.
pub const MAX_TAGS: usize = 20_000;
/// Latency samples kept per service.
const SAMPLES: usize = 2048;

/// What `GET /api/v1/scripts/services` shows of one service.
#[derive(Debug, Default, Clone, Serialize)]
pub struct ServiceStatus {
    pub script_id: i64,
    pub name: String,
    pub state: String,
    pub subscriptions: usize,
    pub tags: usize,
    pub dispatches: u64,
    pub changes: u64,
    pub callback_micros_total: u64,
    pub last_error: Option<String>,
    pub errors: u64,
    /// Snapshot built to callbacks done, microseconds (last samples).
    #[serde(skip)]
    pub latency_us: VecDeque<u64>,
    pub latency_ms: Option<Value>,
}

type Registry = Arc<Mutex<HashMap<i64, ServiceStatus>>>;

static REGISTRY: std::sync::LazyLock<Registry> = std::sync::LazyLock::new(Default::default);
static WAKE: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Read the script list again now (after a script was saved or deleted).
pub fn scripts_changed() {
    WAKE.notify_one();
}

/// The services and their counters.
pub fn status() -> Vec<ServiceStatus> {
    let reg = REGISTRY.lock().unwrap();
    let mut out: Vec<ServiceStatus> = reg
        .values()
        .map(|s| {
            let mut s = s.clone();
            let mut v: Vec<u64> = s.latency_us.iter().copied().collect();
            v.sort_unstable();
            let pct = |p: f64| {
                v.get(((v.len() as f64 * p) as usize).min(v.len().saturating_sub(1)))
                    .map(|x| *x as f64 / 1000.0)
            };
            if !v.is_empty() {
                s.latency_ms = Some(
                    json!({"p50": pct(0.5), "p95": pct(0.95), "p99": pct(0.99), "n": v.len()}),
                );
            }
            s
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Whether a script runs as a service.
pub fn is_service(script: &crate::models::Script) -> bool {
    script.enabled && script.syntax_error.is_none() && script.source.contains("tags.subscribe")
}

/// Start the manager: services follow the script list from now on.
pub fn spawn(
    storage: crate::storage::Storage,
    cache: crate::cache::DeviceCache,
    ws: Arc<crate::ws_manager::WsManager>,
) {
    #[cfg(feature = "scripts")]
    tokio::spawn(async move {
        // script id -> (updated_at it runs, stop)
        let mut running: HashMap<i64, (i64, tokio::sync::oneshot::Sender<()>)> = HashMap::new();
        loop {
            if let Ok(scripts) = storage.list_scripts().await {
                let wanted: HashMap<i64, &crate::models::Script> = scripts
                    .iter()
                    .filter(|s| is_service(s))
                    .map(|s| (s.id, s))
                    .collect();
                running.retain(|id, (at, _)| wanted.get(id).is_some_and(|s| s.updated_at == *at));
                REGISTRY
                    .lock()
                    .unwrap()
                    .retain(|id, _| running.contains_key(id) || wanted.contains_key(id));
                for (id, script) in wanted {
                    if running.contains_key(&id) {
                        continue;
                    }
                    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
                    running.insert(id, (script.updated_at, stop_tx));
                    tokio::spawn(run(
                        script.clone(),
                        storage.clone(),
                        cache.clone(),
                        ws.clone(),
                        stop_rx,
                    ));
                }
            }
            tokio::select! {
                _ = WAKE.notified() => {}
                _ = tokio::time::sleep(RELOAD_EVERY) => {}
            }
        }
    });
    #[cfg(not(feature = "scripts"))]
    let _ = (storage, cache, ws);
}

fn set(id: i64, f: impl FnOnce(&mut ServiceStatus)) {
    if let Some(s) = REGISTRY.lock().unwrap().get_mut(&id) {
        f(s);
    }
}

/// The tag keys of a subscription.
async fn keys_of(
    storage: &crate::storage::Storage,
    snap: &TagSnapshot,
    spec: &SubSpec,
) -> anyhow::Result<Vec<String>> {
    if let Some(keys) = &spec.keys {
        return Ok(keys.clone());
    }
    let q = spec.query.clone().unwrap_or_default();
    let found = crate::tag_api::find(storage, Some(snap), &q).await?;
    Ok(found
        .iter()
        .filter_map(|t| t["key"].as_str().map(str::to_string))
        .collect())
}

#[cfg(feature = "scripts")]
async fn run(
    script: crate::models::Script,
    storage: crate::storage::Storage,
    cache: crate::cache::DeviceCache,
    ws: Arc<crate::ws_manager::WsManager>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    use crate::script_engine::{ServiceEvent, ServiceMsg};
    let id = script.id;
    REGISTRY.lock().unwrap().insert(
        id,
        ServiceStatus {
            script_id: id,
            name: script.name.clone(),
            state: "starting".into(),
            ..Default::default()
        },
    );
    // Counted in first, so the broadcaster keeps the snapshot fresh.
    let _consumer = ws.tag_consumer();
    let mut live = ws.tag_receiver();
    if live
        .borrow()
        .built_at
        .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
        && let Ok(snap) = crate::tag_api::snapshot_now(&storage, &cache).await
    {
        ws.publish_tags(snap);
    }
    let mut host = AppTagHost::new(
        storage.clone(),
        cache.clone(),
        Some(ws.tag_receiver()),
        tokio::runtime::Handle::current(),
        script.name.clone(),
    );
    host.subscriptions = Some(Mutex::new(Vec::new()));
    let host = Arc::new(host);
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let service = crate::script_engine::start_service(
        script.source.clone(),
        script.cpu_limit_ms,
        script.memory_limit_bytes,
        host.clone(),
        ev_tx,
    );
    match ev_rx.recv().await {
        Some(ServiceEvent::Started(Ok(()))) => {}
        Some(ServiceEvent::Started(Err(e))) => {
            tracing::warn!("script {} did not start as a service: {e}", script.name);
            set(id, |s| {
                s.state = "failed".into();
                s.last_error = Some(e);
                s.errors += 1;
            });
            return;
        }
        _ => return,
    }
    let specs = host
        .subscriptions
        .as_ref()
        .map(|m| m.lock().unwrap().clone())
        .unwrap_or_default();
    let snap = live.borrow_and_update().clone();
    let mut subs: Vec<(u32, TagSub)> = Vec::new();
    let mut total = 0;
    for spec in &specs {
        let keys = match keys_of(&storage, &snap, spec).await {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(
                    "script {}: subscription {} failed: {e}",
                    script.name,
                    spec.id
                );
                continue;
            }
        };
        let sub = TagSub::new(keys, spec.opts.deadband, spec.opts.min_interval_ms);
        total += sub.tag_count();
        subs.push((spec.id, sub));
    }
    if total > MAX_TAGS {
        let e = format!("subscribes to {total} tags; at most {MAX_TAGS}");
        tracing::warn!("script {}: {e}", script.name);
        set(id, |s| {
            s.state = "failed".into();
            s.last_error = Some(e);
        });
        let _ = service.tx.send(ServiceMsg::Stop);
        return;
    }
    tracing::info!(
        "script {} runs as a service: {} subscriptions, {total} tags",
        script.name,
        subs.len()
    );
    set(id, |s| {
        s.state = "running".into();
        s.subscriptions = subs.len();
        s.tags = total;
    });

    // The first dispatch: every subscribed tag's current value (dpConnect's answer).
    let now = Instant::now();
    let mut items = Vec::new();
    for (sid, sub) in subs.iter_mut() {
        let (values, unknown) = sub.snapshot(&snap, now);
        for k in unknown {
            host_log(&script.name, &format!("tags.subscribe: no tag {k}"));
        }
        for (k, v) in values {
            items.push(json!([sid, k, v]));
        }
    }
    let mut busy = false;
    let mut busy_since: Option<std::time::Instant> = None;
    if !items.is_empty() {
        busy = service
            .tx
            .send(ServiceMsg::Dispatch(Value::Array(items).to_string()))
            .is_ok();
        busy_since = snap.built_at;
    }
    let mut flush = tokio::time::interval(FLUSH_TICK);
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let pending = subs.iter().any(|(_, s)| s.pending);
        let changed = tokio::select! {
            _ = &mut stop => break,
            ev = ev_rx.recv() => {
                match ev {
                    Some(ServiceEvent::Done { micros, error }) => {
                        busy = false;
                        let lat = busy_since.take().map(|t| t.elapsed().as_micros() as u64);
                        set(id, |s| {
                            s.callback_micros_total += micros;
                            if let Some(l) = lat {
                                if s.latency_us.len() == SAMPLES { s.latency_us.pop_front(); }
                                s.latency_us.push_back(l);
                            }
                            if let Some(e) = &error { s.errors += 1; s.last_error = Some(e.clone()); }
                        });
                        if let Some(e) = error {
                            tracing::warn!("script {}: {e}", script.name);
                        }
                    }
                    _ => break,
                }
                false
            }
            r = live.changed(), if !busy => { if r.is_err() { break; } true }
            _ = flush.tick(), if !busy && pending => true,
        };
        if !changed {
            continue;
        }
        let snap = live.borrow_and_update().clone();
        let now = Instant::now();
        let mut items = Vec::new();
        for (sid, sub) in subs.iter_mut() {
            for (k, v) in sub.changes(&snap, now) {
                items.push(json!([sid, k, v]));
            }
        }
        if items.is_empty() {
            continue;
        }
        let n = items.len() as u64;
        if service
            .tx
            .send(ServiceMsg::Dispatch(Value::Array(items).to_string()))
            .is_err()
        {
            break;
        }
        busy = true;
        busy_since = snap.built_at;
        set(id, |s| {
            s.dispatches += 1;
            s.changes += n;
        });
    }
    let _ = service.tx.send(ServiceMsg::Stop);
    set(id, |s| s.state = "stopped".into());
}

fn host_log(script: &str, line: &str) {
    tracing::info!(target: "voltrus::script", "script {script}: {line}");
}
