use super::Storage;
use anyhow::Context;

use crate::events::{EventQuery, EventRecord, StoredEvent};
use crate::quality::Quality;

fn quality_from_str(s: &str) -> Quality {
    match s {
        "uncertain" => Quality::Uncertain,
        "uncertain_stale" => Quality::UncertainStale,
        "bad" => Quality::Bad,
        "bad_comm_failure" => Quality::BadCommFailure,
        "bad_device_error" => Quality::BadDeviceError,
        "bad_config_error" => Quality::BadConfigError,
        "bad_no_value" => Quality::BadNoValue,
        _ => Quality::Good,
    }
}

impl Storage {
    /// Store events in one transaction.
    pub async fn insert_events(&self, events: Vec<EventRecord>) -> anyhow::Result<()> {
        self.insert_events_marked(events, None).await
    }

    /// [`Storage::insert_events`] that also records the event spool's `mark`
    /// in the same transaction (see `crate::journal`).
    pub async fn insert_events_marked(
        &self,
        events: Vec<EventRecord>,
        mark: Option<crate::journal::Mark>,
    ) -> anyhow::Result<()> {
        if events.is_empty() && mark.is_none() {
            return Ok(());
        }
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            super::with_write_timeout(&conn, mark.is_some(), || {
            let tx = conn.unchecked_transaction()?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO events (device_id, metric, source_ts_ms, recv_ts_ms, value, quality, quality_detail, cause, flags)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;
                for e in &events {
                    stmt.execute(rusqlite::params![
                        e.device_id,
                        e.metric,
                        e.source_ts_ms,
                        e.recv_ts_ms,
                        e.value,
                        e.quality.as_str(),
                        e.quality_detail,
                        e.cause,
                        e.flags,
                    ])?;
                }
            }
            if let Some(mark) = &mark {
                super::set_spool_mark(&tx, mark)?;
            }
            tx.commit().context("Commit events failed")
            })
        })
        .await
        .context("Task join failed")?
    }

    /// Events matching `q`, newest first by source time (receive time when there is none).
    pub async fn query_events(&self, q: &EventQuery) -> anyhow::Result<Vec<StoredEvent>> {
        let conn = self.conn.clone();
        let q = q.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare_cached(
                "SELECT id, device_id, metric, source_ts_ms, recv_ts_ms, value, quality, quality_detail, cause, flags
                 FROM events
                 WHERE (?1 IS NULL OR device_id = ?1)
                   AND (?2 IS NULL OR metric = ?2)
                   AND (?3 IS NULL OR COALESCE(source_ts_ms, recv_ts_ms) >= ?3)
                   AND (?4 IS NULL OR COALESCE(source_ts_ms, recv_ts_ms) <= ?4)
                 ORDER BY COALESCE(source_ts_ms, recv_ts_ms) DESC, id DESC
                 LIMIT ?5",
            )?;
            let limit = q.limit.unwrap_or(1000).clamp(1, 10_000);
            let rows = stmt
                .query_map(rusqlite::params![q.device_id, q.metric, q.from_ms, q.to_ms, limit], |row| {
                    let detail: u16 = row.get(7)?;
                    Ok(StoredEvent {
                        id: row.get(0)?,
                        event: EventRecord {
                            device_id: row.get(1)?,
                            metric: row.get(2)?,
                            source_ts_ms: row.get(3)?,
                            recv_ts_ms: row.get(4)?,
                            value: row.get(5)?,
                            quality: quality_from_str(&row.get::<_, String>(6)?),
                            quality_detail: detail,
                            cause: row.get(8)?,
                            flags: row.get(9)?,
                        },
                        quality_detail_names: crate::quality::detail::names(detail).into_iter().map(String::from).collect(),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .context("Task join failed")?
    }

    /// Delete events received before `before_ms`. Returns how many.
    pub async fn prune_events(&self, before_ms: i64) -> anyhow::Result<usize> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            Ok(conn.execute(
                "DELETE FROM events WHERE recv_ts_ms < ?1",
                rusqlite::params![before_ms],
            )?)
        })
        .await
        .context("Task join failed")?
    }
}
