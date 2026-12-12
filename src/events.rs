//! The event (sequence-of-events) record: every change a telecontrol driver receives, with the
//! time the device stamped it and the time it arrived. History (`telemetry`) samples the cache for
//! trends; this table keeps each event, so a breaker that trips and recloses between two history
//! passes is still on record. See docs/specs/iec104-driver.md section 3.4.
//!
//! Drivers hand events to [`record`]; a writer task (started by the app, [`spawn_writer`]) stores
//! them in batches. Only the active node of a redundant pair stores events, like history.

use std::sync::RwLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use utoipa::ToSchema;

use crate::quality::Quality;

/// One received change of one metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct EventRecord {
    /// Cache device id (`iec104_3`, `dnp3_1`, ...).
    pub device_id: String,
    pub metric: String,
    /// Time the device stamped the event (Unix ms); `None` for data without a time tag.
    pub source_ts_ms: Option<i64>,
    /// Time this server received it (Unix ms).
    pub recv_ts_ms: i64,
    pub value: f64,
    pub quality: Quality,
    /// [`crate::quality::detail`] bits.
    pub quality_detail: u16,
    /// Why the device sent it: the IEC 104 cause of transmission (`spont`, `inrogen`, `retrem`,
    /// ...), `event` or `unsolicited` for DNP3, `dropped` for the writer's own overflow record.
    pub cause: String,
    /// [`flags`] bits.
    pub flags: u16,
}

/// Flags of an event record.
pub mod flags {
    /// The source time was more than the allowed skew ahead of or behind this server's clock.
    pub const CLOCK_SUSPECT: u16 = 0x0001;
    /// The device marked its own time stamp invalid.
    pub const TIME_INVALID: u16 = 0x0002;
    /// A record the writer added: `value` events were dropped because the queue was full.
    pub const DROPPED: u16 = 0x0004;
    /// A takeover of the redundant pair happened here; events around it may be missing.
    pub const TAKEOVER: u16 = 0x0008;
}

/// Events waiting for the writer; past this, events are counted as dropped.
pub const QUEUE_CAPACITY: usize = 50_000;
/// Rows per insert transaction.
const BATCH: usize = 1_000;
/// Events are kept this long (longer than raw history: they are evidence after a fault).
pub const RETENTION_DAYS: i64 = 365;

static SINK: RwLock<Option<mpsc::Sender<EventRecord>>> = RwLock::new(None);
static DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Hand events to the writer. Never blocks: when the queue is full the events are counted and the
/// writer records how many were lost. Without a writer (tests, tools) events are discarded.
pub fn record(events: impl IntoIterator<Item = EventRecord>) {
    let guard = SINK.read().unwrap_or_else(|e| e.into_inner());
    let Some(tx) = guard.as_ref() else { return };
    for e in events {
        if tx.try_send(e).is_err() {
            DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Where the event writer's spool lives for the database at `db_path`.
pub fn spool_path(db_path: &str) -> Option<std::path::PathBuf> {
    if db_path.is_empty() || db_path == ":memory:" {
        return None;
    }
    Some(std::path::PathBuf::from(format!("{db_path}.events.spool")))
}

/// Route [`record`] to `tx` instead of a writer: a driver process
/// (`crate::driver_host`) forwards its events to the server this way.
pub fn forward_to(tx: mpsc::Sender<EventRecord>) {
    *SINK.write().unwrap_or_else(|e| e.into_inner()) = Some(tx);
}

/// Start the writer for `storage` and route [`record`] to it. Replaces an earlier writer.
///
/// Each batch is appended to a spool next to the database before it is
/// written (see `crate::journal`): events survive a crash of the process and a
/// database that refuses writes for a while (up to [`QUEUE_CAPACITY`] waiting;
/// past that the oldest go, counted in a `dropped` record).
pub fn spawn_writer(storage: crate::storage::Storage) {
    let (tx, mut rx) = mpsc::channel::<EventRecord>(QUEUE_CAPACITY);
    *SINK.write().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    tokio::spawn(async move {
        let mut journal = match spool_path(storage.db_path()) {
            Some(path) => {
                match crate::journal::Journal::open("events", &path, true, QUEUE_CAPACITY) {
                    Ok(j) => j,
                    Err(e) => {
                        tracing::error!(
                            "Event spool {} could not be opened, events wait in memory only: {e:#}",
                            path.display()
                        );
                        crate::journal::Journal::in_memory("events", QUEUE_CAPACITY)
                    }
                }
            }
            None => crate::journal::Journal::in_memory("events", QUEUE_CAPACITY),
        };
        if let Some(id) = journal.spool_id().map(str::to_string) {
            let mark = storage.spool_mark(&id).await.unwrap_or(0);
            let restored = journal.restore(mark);
            if restored > 0 {
                tracing::warn!(
                    "Events: {restored} event(s) from before the last stop were not stored yet; storing them now"
                );
            }
        }
        let mut batch = Vec::with_capacity(BATCH);
        let mut prune = tokio::time::interval(Duration::from_secs(3600));
        let mut retry = tokio::time::interval(Duration::from_secs(1));
        let mut failing = false;
        loop {
            tokio::select! {
                _ = retry.tick() => {
                    if !journal.is_empty() && crate::node_role::is_active() {
                        failing = store(&storage, &mut journal, failing).await;
                    }
                }
                n = rx.recv_many(&mut batch, BATCH) => {
                    if n == 0 {
                        return; // replaced by a newer writer
                    }
                    // Let more of a burst arrive before writing.
                    if batch.len() < BATCH {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        while batch.len() < BATCH {
                            match rx.try_recv() {
                                Ok(e) => batch.push(e),
                                Err(_) => break,
                            }
                        }
                    }
                    let dropped = DROPPED.swap(0, std::sync::atomic::Ordering::Relaxed);
                    if dropped > 0 {
                        batch.push(dropped_record(dropped));
                    }
                    if crate::node_role::is_active() {
                        let dropped = journal.push(std::mem::take(&mut batch));
                        if dropped > 0 {
                            DROPPED.fetch_add(dropped as u64, std::sync::atomic::Ordering::Relaxed);
                        }
                        failing = store(&storage, &mut journal, failing).await;
                    }
                    batch.clear();
                }
                _ = prune.tick() => {
                    if crate::node_role::is_active() {
                        let before = crate::timeutil::now_millis() - RETENTION_DAYS * 86_400_000;
                        if let Err(e) = storage.prune_events(before).await {
                            tracing::warn!("Pruning events failed: {e:#}");
                        }
                    }
                }
            }
        }
    });
}

/// Write what the journal holds; returns whether the database refused it.
async fn store(
    storage: &crate::storage::Storage,
    journal: &mut crate::journal::Journal<EventRecord>,
    was_failing: bool,
) -> bool {
    let outcome = journal
        .drain(|rows, mark| storage.insert_events_marked(rows, mark))
        .await;
    match &outcome.error {
        Some(e) if !was_failing => {
            tracing::warn!(
                "Storing events failed ({e}); {} event(s) wait for the next try",
                outcome.queued
            );
            true
        }
        Some(_) => true,
        None => {
            if was_failing {
                tracing::info!("Events are stored again");
            }
            false
        }
    }
}

fn dropped_record(count: u64) -> EventRecord {
    EventRecord {
        device_id: String::new(),
        metric: String::new(),
        source_ts_ms: None,
        recv_ts_ms: crate::timeutil::now_millis(),
        value: count as f64,
        quality: Quality::Bad,
        quality_detail: 0,
        cause: "dropped".into(),
        flags: flags::DROPPED,
    }
}

/// Filter for reading events back.
#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
pub struct EventQuery {
    pub device_id: Option<String>,
    pub metric: Option<String>,
    /// From this time (Unix ms), by source time where there is one, else receive time.
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// At most this many (default 1000, at most 10000), newest first.
    pub limit: Option<i64>,
}

/// A stored event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct StoredEvent {
    pub id: i64,
    #[serde(flatten)]
    pub event: EventRecord,
    /// Names of the quality detail bits.
    pub quality_detail_names: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(metric: &str, source: Option<i64>, recv: i64) -> EventRecord {
        EventRecord {
            device_id: "iec104_1".into(),
            metric: metric.into(),
            source_ts_ms: source,
            recv_ts_ms: recv,
            value: 1.0,
            quality: Quality::Good,
            quality_detail: crate::quality::detail::SUBSTITUTED,
            cause: "spont".into(),
            flags: 0,
        }
    }

    #[tokio::test]
    async fn events_are_stored_and_read_back_in_source_time_order() {
        let storage = crate::storage::Storage::new_in_memory().unwrap();
        storage
            .insert_events(vec![
                event("cb", Some(2_000), 9_000),
                event("cb", Some(1_000), 9_100),
                event("p", None, 1_500),
                event("cb", Some(500), 100),
            ])
            .await
            .unwrap();
        let all = storage.query_events(&EventQuery::default()).await.unwrap();
        // Newest first, by source time where there is one.
        let order: Vec<(Option<i64>, i64)> = all
            .iter()
            .map(|e| (e.event.source_ts_ms, e.event.recv_ts_ms))
            .collect();
        assert_eq!(
            order,
            [
                (Some(2_000), 9_000),
                (None, 1_500),
                (Some(1_000), 9_100),
                (Some(500), 100)
            ]
        );
        assert_eq!(all[0].quality_detail_names, ["SB"]);
        let cb = storage
            .query_events(&EventQuery {
                metric: Some("cb".into()),
                from_ms: Some(800),
                to_ms: Some(1_500),
                ..EventQuery::default()
            })
            .await
            .unwrap();
        assert_eq!(cb.len(), 1);
        assert_eq!(cb[0].event.source_ts_ms, Some(1_000));
        assert_eq!(
            storage.prune_events(1_200).await.unwrap(),
            1,
            "the event at 500 is older"
        );
    }
}
