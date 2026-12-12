//! MQTT publisher: tag values to an external broker (a unified namespace),
//! with store-and-forward on disk.
//!
//! * **What:** the tags whose key or `path` matches `include` (and not
//!   `exclude`), one topic each: `<topic_prefix>/<path>`, or
//!   `<topic_prefix>/<key>` for a tag without a path. Payload
//!   `{"v":value,"q":quality,"s":status,"ts":read time ms}`, retained by
//!   default. Report by exception (value, quality or status changed, with an
//!   optional `deadband`), plus every tag every `heartbeat_secs` when set.
//! * **Beside the live path:** it reads the tag snapshot the live data path
//!   already publishes for the tag API, after the WebSocket clients got it.
//! * **Store-and-forward:** every message is appended to a spool next to the
//!   database (`<db>.mqtt.spool`, see `crate::journal`) before it is sent.
//!   While the broker is away, messages wait there (at most
//!   `spool_max_messages`; past that the oldest go, counted) and are sent in
//!   order, oldest first, when it is back, also after a restart of Voltrus.
//!   QoS 1: a message leaves the spool only once the broker acknowledged it, so
//!   delivery is at least once (a message the broker received just before a
//!   cut may come again).
//! * Only the active node of a redundant pair produces messages.
//!
//! Configuration (`config.yaml`, read at start):
//!
//! ```yaml
//! mqtt_publisher:
//!   host: broker.example.com
//!   port: 1883              # 8883 with tls
//!   tls: false
//!   client_id: voltrus-line1
//!   username: voltrus       # password: here or VOLTRUS_MQTT_PUBLISHER_PASSWORD
//!   topic_prefix: plant1
//!   include: ["**"]         # globs on the tag key or path
//!   qos: 1
//!   retain: true
//!   heartbeat_secs: 0
//!   spool_max_messages: 100000
//! ```

pub mod packet;
mod session;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::journal::Journal;

#[derive(Debug, Clone, Deserialize)]
pub struct MqttPublisherConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub host: String,
    /// 1883, or 8883 with `tls`.
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub tls: bool,
    /// PEM file of the CA that signed the broker's certificate; the public web
    /// roots are trusted without it.
    #[serde(default)]
    pub ca_file: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default = "default_prefix")]
    pub topic_prefix: String,
    #[serde(default = "default_include")]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// 0 (fire and forget) or 1 (acknowledged; required for store-and-forward
    /// to mean anything).
    #[serde(default = "one")]
    pub qos: u8,
    #[serde(default = "yes")]
    pub retain: bool,
    /// Publish every tag again this often even when nothing changed (0: off).
    #[serde(default)]
    pub heartbeat_secs: u64,
    /// A value change smaller than this is not published (0: every change).
    #[serde(default)]
    pub deadband: Option<f64>,
    #[serde(default = "default_keep_alive")]
    pub keep_alive_secs: u16,
    /// Keep the queue in a spool file so it survives a restart (default on).
    #[serde(default = "yes")]
    pub spool: bool,
    #[serde(default = "default_spool_max")]
    pub spool_max_messages: usize,
}

fn yes() -> bool {
    true
}
fn one() -> u8 {
    1
}
fn default_prefix() -> String {
    "voltrus".into()
}
fn default_include() -> Vec<String> {
    vec!["**".into()]
}
fn default_keep_alive() -> u16 {
    30
}
fn default_spool_max() -> usize {
    100_000
}

/// One queued message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub topic: String,
    #[serde(with = "serde_bytes")]
    pub payload: Vec<u8>,
}

static CONNECTED: AtomicBool = AtomicBool::new(false);
static PUBLISHED: AtomicU64 = AtomicU64::new(0);
static QUEUED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Counters for the readiness probe.
pub fn status() -> Option<serde_json::Value> {
    RUNNING.load(Ordering::Relaxed).then(|| {
        serde_json::json!({
            "connected": CONNECTED.load(Ordering::Relaxed),
            "published": PUBLISHED.load(Ordering::Relaxed),
            "queued": QUEUED.load(Ordering::Relaxed),
            "dropped": DROPPED.load(Ordering::Relaxed),
        })
    })
}

pub(crate) struct Shared {
    journal: Mutex<Journal<Message>>,
    wake: tokio::sync::Notify,
    ack_path: Option<PathBuf>,
    /// Last delivered batch number, and whether it is newer than the ack file.
    delivered: Mutex<(u64, bool)>,
}

impl Shared {
    pub(crate) fn front(&self) -> Option<(u64, Vec<Message>)> {
        let j = self.journal.lock().unwrap_or_else(|e| e.into_inner());
        j.front().map(|(seq, rows)| (seq, rows.to_vec()))
    }

    pub(crate) fn delivered(&self, seq: u64, n: usize) {
        {
            let mut j = self.journal.lock().unwrap_or_else(|e| e.into_inner());
            j.pop_front();
            QUEUED.store(j.len() as u64, Ordering::Relaxed);
        }
        PUBLISHED.fetch_add(n as u64, Ordering::Relaxed);
        if seq > 0 {
            *self.delivered.lock().unwrap_or_else(|e| e.into_inner()) = (seq, true);
        }
    }

    pub(crate) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.wake.notified()
    }

    fn push(&self, messages: Vec<Message>) {
        if messages.is_empty() {
            return;
        }
        let mut j = self.journal.lock().unwrap_or_else(|e| e.into_inner());
        let dropped = j.push(messages);
        if dropped > 0 {
            DROPPED.fetch_add(dropped as u64, Ordering::Relaxed);
        }
        QUEUED.store(j.len() as u64, Ordering::Relaxed);
        drop(j);
        self.wake.notify_one();
    }

    /// Write the delivered mark when it moved (at most once a second).
    fn save_mark(&self) {
        let Some(path) = &self.ack_path else { return };
        let seq = {
            let mut d = self.delivered.lock().unwrap_or_else(|e| e.into_inner());
            if !d.1 {
                return;
            }
            d.1 = false;
            d.0
        };
        // One fixed-width record overwritten in place (no rename, no sync): a
        // crash can only leave an older mark, which repeats a few messages.
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(format!("{seq:020}\n").as_bytes())
            });
        if let Err(e) = result {
            tracing::warn!("MQTT publisher: saving {} failed: {e}", path.display());
        }
    }
}

fn read_mark(path: &std::path::Path) -> u64 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Spool and mark files for the database at `db_path`.
fn spool_paths(db_path: &str) -> Option<(PathBuf, PathBuf)> {
    if db_path.is_empty() || db_path == ":memory:" {
        return None;
    }
    Some((
        PathBuf::from(format!("{db_path}.mqtt.spool")),
        PathBuf::from(format!("{db_path}.mqtt.ack")),
    ))
}

/// Start the publisher when it is configured and enabled.
pub fn start(
    config: Option<&MqttPublisherConfig>,
    storage: crate::storage::Storage,
    ws: Arc<crate::ws_manager::WsManager>,
) {
    let Some(config) = config.filter(|c| c.enabled && !c.host.trim().is_empty()) else {
        return;
    };
    let mut config = config.clone();
    if config.password.is_none() {
        config.password = std::env::var("VOLTRUS_MQTT_PUBLISHER_PASSWORD").ok();
    }
    if config.qos > 1 {
        tracing::warn!(
            "mqtt_publisher.qos {} is not supported; using 1",
            config.qos
        );
        config.qos = 1;
    }
    let paths = config
        .spool
        .then(|| spool_paths(storage.db_path()))
        .flatten();
    let max = config.spool_max_messages.max(1);
    let (journal, ack_path) = match &paths {
        Some((spool, ack)) => match Journal::open("mqtt publisher", spool, false, max) {
            Ok(mut j) => {
                let restored = j.restore(read_mark(ack));
                if restored > 0 {
                    tracing::info!(
                        "MQTT publisher: {restored} message(s) from before the last stop wait for the broker"
                    );
                }
                (j, Some(ack.clone()))
            }
            Err(e) => {
                tracing::error!(
                    "MQTT publisher spool {} could not be opened, queueing in memory only: {e:#}",
                    spool.display()
                );
                (Journal::in_memory("mqtt publisher", max), None)
            }
        },
        None => (Journal::in_memory("mqtt publisher", max), None),
    };
    QUEUED.store(journal.len() as u64, Ordering::Relaxed);
    RUNNING.store(true, Ordering::Relaxed);
    let shared = Arc::new(Shared {
        journal: Mutex::new(journal),
        wake: tokio::sync::Notify::new(),
        ack_path,
        delivered: Mutex::new((0, false)),
    });
    tracing::info!(
        "MQTT publisher: {}:{} prefix '{}' (QoS {})",
        config.host,
        config.port.unwrap_or(if config.tls { 8883 } else { 1883 }),
        config.topic_prefix,
        config.qos
    );
    let config = Arc::new(config);
    tokio::spawn(produce(config.clone(), storage, ws, shared.clone()));
    tokio::spawn(session::run(config, shared));
}

/// The tags to publish and their topics, from the tag list.
fn select_tags(
    config: &MqttPublisherConfig,
    sources: &[crate::models::DataSource],
) -> HashMap<String, String> {
    let matches = |pattern: &String, ds: &crate::models::DataSource| {
        crate::tag_api::glob(pattern, &ds.key)
            || ds
                .path
                .as_deref()
                .is_some_and(|p| crate::tag_api::glob(pattern, p))
    };
    let prefix = config.topic_prefix.trim_end_matches('/');
    sources
        .iter()
        .filter(|ds| config.include.iter().any(|p| matches(p, ds)))
        .filter(|ds| !config.exclude.iter().any(|p| matches(p, ds)))
        .map(|ds| {
            let name = ds
                .path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .unwrap_or(&ds.key)
                .trim_matches('/');
            let topic = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            (ds.key.clone(), topic)
        })
        .collect()
}

fn messages(
    values: serde_json::Map<String, serde_json::Value>,
    topics: &HashMap<String, String>,
) -> Vec<Message> {
    let mut out: Vec<Message> = values
        .into_iter()
        .filter_map(|(key, value)| {
            let topic = topics.get(&key)?.clone();
            Some(Message {
                topic,
                payload: serde_json::to_vec(&value).ok()?,
            })
        })
        .collect();
    out.sort_by(|a, b| a.topic.cmp(&b.topic));
    out
}

/// Turn live tag changes into queued messages.
async fn produce(
    config: Arc<MqttPublisherConfig>,
    storage: crate::storage::Storage,
    ws: Arc<crate::ws_manager::WsManager>,
    shared: Arc<Shared>,
) {
    // Counted as a tag API consumer, so the live path publishes snapshots.
    let _consumer = ws.tag_consumer();
    let mut live = ws.tag_receiver();
    let mut topics: HashMap<String, String> = HashMap::new();
    let mut sub: Option<crate::tag_api::TagSub> = None;
    let mut refresh = tokio::time::interval(Duration::from_secs(10));
    let mut mark = tokio::time::interval(Duration::from_secs(1));
    let heartbeat_every =
        (config.heartbeat_secs > 0).then(|| Duration::from_secs(config.heartbeat_secs));
    let mut last_heartbeat = Instant::now();
    loop {
        tokio::select! {
            _ = refresh.tick() => {
                match storage.list_data_sources(None).await {
                    Ok(sources) => {
                        let next = select_tags(&config, &sources);
                        if next != topics || sub.is_none() {
                            let mut keys: Vec<String> = next.keys().cloned().collect();
                            keys.sort();
                            tracing::info!("MQTT publisher: {} tag(s) selected", keys.len());
                            topics = next;
                            // A new subscription sends every tag once.
                            sub = Some(crate::tag_api::TagSub::new(keys, config.deadband, None));
                        }
                    }
                    Err(e) => tracing::warn!("MQTT publisher: reading the tag list failed: {e:#}"),
                }
                continue;
            }
            _ = mark.tick() => {
                shared.save_mark();
                continue;
            }
            changed = live.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
        let Some(sub) = sub.as_mut() else { continue };
        if !crate::node_role::is_active() {
            continue;
        }
        let snap = live.borrow_and_update().clone();
        let now = Instant::now();
        let values = match heartbeat_every {
            Some(every) if now.duration_since(last_heartbeat) >= every => {
                last_heartbeat = now;
                sub.snapshot(&snap, now).0
            }
            _ => sub.changes(&snap, now),
        };
        shared.push(messages(values, &topics));
    }
}

#[cfg(test)]
mod tests;
