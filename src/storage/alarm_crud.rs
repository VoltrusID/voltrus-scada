use super::Storage;
use anyhow::{Context, Result};

use crate::models::Alarm;

impl Storage {
    // ── Alarm CRUD & queries ──

    pub async fn create_alarm(
        &self,
        source_key: &str,
        severity: &str,
        value: f64,
        threshold: f64,
        message: &str,
        deadband: f64,
    ) -> Result<i64> {
        self.create_alarm_with_type(
            source_key, severity, value, threshold, message, deadband, "high",
        )
        .await
    }

    /// Create an alarm with an explicit direction (`alarm_type` = "high"|"low").
    /// High alarms fire when value ≥ threshold; low alarms when value ≤ threshold.
    /// The direction is stored so `resolve_active_alarms` can clear each alarm
    /// with the correct hysteresis inequality.
    pub async fn create_alarm_with_type(
        &self,
        source_key: &str,
        severity: &str,
        value: f64,
        threshold: f64,
        message: &str,
        deadband: f64,
        alarm_type: &str,
    ) -> Result<i64> {
        let conn = self.conn.clone();
        let source_key = source_key.to_string();
        let severity = severity.to_string();
        let message = message.to_string();
        let alarm_type = alarm_type.to_string();
        tokio::task::spawn_blocking(move || {
            let guard = conn.lock().unwrap();
            super::durable_tx(&guard, |conn| {
            let now = crate::timeutil::now_secs();
            let priority = match severity.as_str() {
                "critical" => "critical",
                "info" => "info",
                _ => "warning",
            };
            conn.execute(
                "INSERT INTO alarms (source_key, severity, value, threshold, message, triggered_at, priority, state, deadband, alarm_type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?9)",
                rusqlite::params![source_key, severity, value, threshold, message, now, priority, deadband, alarm_type],
            )
            .context("Insert alarm failed")?;
            let id = conn.last_insert_rowid();
            // Create audit entry
            let _ = conn.execute(
                "INSERT INTO alarm_audit_log (alarm_id, action, performed_by, details, created_at) VALUES (?1, 'created', 'system', ?2, ?3)",
                rusqlite::params![id, format!("{{\"severity\":\"{}\",\"value\":{},\"threshold\":{},\"alarm_type\":\"{}\"}}", severity, value, threshold, alarm_type), now],
            );
            // Journal: ISA-18.2 append-only lifecycle history.
            let _ = conn.execute(
                "INSERT INTO alarm_journal (alarm_id, event, at, actor) VALUES (?1, 'triggered', ?2, NULL)",
                rusqlite::params![id, now],
            );
            Ok(id)
            })
        })
        .await
        .context("Task join failed")?
    }

    /// Store limit alarms with their own trigger times, and the alarm spool's
    /// `mark`, in one transaction flushed to the disk before it returns. The
    /// ids come back in order.
    pub async fn insert_pending_alarms(
        &self,
        alarms: &[crate::alarm_cycle::PendingAlarm],
        mark: Option<crate::journal::Mark>,
    ) -> Result<Vec<i64>> {
        let conn = self.conn.clone();
        let alarms = alarms.to_vec();
        tokio::task::spawn_blocking(move || {
            let guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            super::durable_tx_queued(&guard, true, |conn| {
                let mut ids = Vec::with_capacity(alarms.len());
                for a in &alarms {
                    let priority = match a.severity.as_str() {
                        "critical" => "critical",
                        "info" => "info",
                        _ => "warning",
                    };
                    conn.execute(
                        "INSERT INTO alarms (source_key, severity, value, threshold, message, triggered_at, priority, state, deadband, alarm_type)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?9)",
                        rusqlite::params![a.source_key, a.severity, a.value, a.threshold, a.message, a.triggered_at, priority, a.deadband, a.alarm_type],
                    )
                    .context("Insert alarm failed")?;
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO alarm_audit_log (alarm_id, action, performed_by, details, created_at) VALUES (?1, 'created', 'system', ?2, ?3)",
                        rusqlite::params![id, serde_json::json!({"severity": a.severity, "value": a.value, "threshold": a.threshold, "alarm_type": a.alarm_type}).to_string(), a.triggered_at],
                    )?;
                    conn.execute(
                        "INSERT INTO alarm_journal (alarm_id, event, at, actor) VALUES (?1, 'triggered', ?2, NULL)",
                        rusqlite::params![id, a.triggered_at],
                    )?;
                    ids.push(id);
                }
                if let Some(mark) = &mark {
                    super::set_spool_mark(conn, mark)?;
                }
                Ok(ids)
            })
        })
        .await
        .context("Task join failed")?
    }

    pub async fn count_active_alarms(&self) -> Result<i64> {
        self.with_reader(move |conn| {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM alarms
                     WHERE acknowledged_at IS NULL AND resolved_at IS NULL",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            Ok(count)
        })
        .await
    }

    /// Whether an alarm with this id exists.
    pub async fn alarm_exists(&self, id: i64) -> Result<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM alarms WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get(0),
                )
                .context("Alarm lookup failed")?;
            Ok(count > 0)
        })
        .await
        .context("Task join failed")?
    }

    /// Check if there is any unresolved limit alarm (high or low) for this
    /// source_key, regardless of severity. Used by the off-delay logic, which
    /// must not start its clear pending unless an alarm is actually raised.
    /// Flow `event` alarms are not counted: limit evaluation never clears them.
    pub async fn has_any_unresolved_alarm(&self, source_key: &str) -> Result<bool> {
        let conn = self.conn.clone();
        let source_key = source_key.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM alarms
                     WHERE source_key = ?1 AND resolved_at IS NULL
                       AND alarm_type IN ('high', 'low')",
                    rusqlite::params![source_key],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            Ok(count > 0)
        })
        .await
        .context("Task join failed")?
    }

    /// Source keys that have an unresolved alarm `resolve_active_alarms` could
    /// clear (high, low, or no type). Read once per evaluation pass, so tags
    /// without one skip that query (one per tag per pass before, a large part
    /// of the pass with tens of thousands of tags and few open alarms).
    pub async fn unresolved_limit_alarm_keys(&self) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare_cached(
                "SELECT DISTINCT source_key FROM alarms
                 WHERE resolved_at IS NULL
                   AND (alarm_type IS NULL OR alarm_type IN ('high', 'low'))",
            )?;
            let keys = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(keys)
        })
        .await
        .context("Task join failed")?
    }

    /// Check if there is any unresolved alarm for this source_key+severity.
    /// Uses `resolved_at IS NULL` (regardless of acknowledgment status) so that
    /// a new alarm cannot fire until the previous one is fully resolved.
    /// This implements non-repeating alarm behavior. Only limit alarms (high or
    /// low) count: a flow's `event` alarm on the same key does not hold back a
    /// limit alarm.
    pub async fn has_unresolved_alarm(&self, source_key: &str, severity: &str) -> Result<bool> {
        let conn = self.conn.clone();
        let source_key = source_key.to_string();
        let severity = severity.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM alarms
                     WHERE source_key = ?1 AND severity = ?2
                       AND resolved_at IS NULL AND alarm_type IN ('high', 'low')",
                    rusqlite::params![source_key, severity],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            Ok(count > 0)
        })
        .await
        .context("Task join failed")?
    }

    /// Alarms newest first. Each status has a partial index that holds only
    /// its rows (`schema::ledger`), so the oldest waiting alarm is found
    /// without reading the resolved ones raised since.
    pub async fn list_alarms(&self, status: Option<&str>, limit: i64) -> Result<Vec<Alarm>> {
        let status = status.map(|s| s.to_string());
        self.with_reader(move |conn| {
            let (sql, params): (&str, Vec<Box<dyn rusqlite::types::ToSql>>) = match &status {
                Some(s) if s == "active" => (
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     WHERE acknowledged_at IS NULL AND resolved_at IS NULL
                       AND COALESCE(state, 'active') = 'active'
                     ORDER BY triggered_at DESC LIMIT ?1",
                    vec![Box::new(limit)],
                ),
                Some(s) if s == "unresolved" => (
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     WHERE resolved_at IS NULL
                     ORDER BY triggered_at DESC LIMIT ?1",
                    vec![Box::new(limit)],
                ),
                Some(s) if s == "acknowledged" => (
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     WHERE acknowledged_at IS NOT NULL
                     ORDER BY triggered_at DESC LIMIT ?1",
                    vec![Box::new(limit)],
                ),
                Some(s) if s == "shelved" => (
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     WHERE state = 'shelved'
                     ORDER BY triggered_at DESC LIMIT ?1",
                    vec![Box::new(limit)],
                ),
                _ => (
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     ORDER BY triggered_at DESC LIMIT ?1",
                    vec![Box::new(limit)],
                ),
            };
            let mut stmt = conn.prepare(sql).context("Prepare failed")?;
            let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
            let rows = stmt
                .query_map(param_refs.as_slice(), |row| {
                    Ok(Alarm {
                        id: row.get(0)?,
                        source_key: row.get(1)?,
                        source_name: row.get(2)?,
                        severity: row.get(3)?,
                        priority: row.get(4)?,
                        value: row.get(5)?,
                        threshold: row.get(6)?,
                        message: row.get(7)?,
                        triggered_at: row.get(8)?,
                        resolved_at: row.get(9)?,
                        acknowledged_at: row.get(10)?,
                        acknowledged_by: row.get(11)?,
                        cooldown_until: row.get(12)?,
                        shelved_until: row.get(13)?,
                        shelved_by: row.get(14)?,
                        shelved_reason: row.get(15)?,
                        deadband: row.get(16)?,
                        state: row.get(17)?,
                        alarm_type: row.get(18)?,
                    })
                })
                .context("Query failed")?;
            rows.collect::<Result<Vec<_>, _>>()
                .context("Row mapping failed")
        })
        .await
    }

    /// One alarm by id, `None` if there is no such alarm. `source_name` is
    /// what is stored with the alarm, not looked up from its tag.
    pub async fn get_alarm(&self, id: i64) -> Result<Option<Alarm>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            conn.query_row(
                "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                        triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                        shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                 FROM alarms WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok(Alarm {
                        id: row.get(0)?,
                        source_key: row.get(1)?,
                        source_name: row.get(2)?,
                        severity: row.get(3)?,
                        priority: row.get(4)?,
                        value: row.get(5)?,
                        threshold: row.get(6)?,
                        message: row.get(7)?,
                        triggered_at: row.get(8)?,
                        resolved_at: row.get(9)?,
                        acknowledged_at: row.get(10)?,
                        acknowledged_by: row.get(11)?,
                        cooldown_until: row.get(12)?,
                        shelved_until: row.get(13)?,
                        shelved_by: row.get(14)?,
                        shelved_reason: row.get(15)?,
                        deadband: row.get(16)?,
                        state: row.get(17)?,
                        alarm_type: row.get(18)?,
                    })
                },
            )
            .optional()
            .context("Read alarm failed")
        })
        .await
        .context("Task join failed")?
    }

    /// Alarms raised in `[from, to)` (Unix seconds), newest first, with no row cap.
    pub async fn list_alarms_between(&self, from: i64, to: i64) -> Result<Vec<Alarm>> {
        self.with_reader(move |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, source_key, COALESCE(source_name, ''), severity, COALESCE(priority, severity), value, threshold, message,
                            triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until,
                            shelved_until, shelved_by, shelved_reason, COALESCE(deadband, 0), COALESCE(state, 'active'), COALESCE(alarm_type, 'high')
                     FROM alarms
                     WHERE triggered_at >= ?1 AND triggered_at < ?2
                     ORDER BY triggered_at DESC",
                )
                .context("Prepare failed")?;
            let rows = stmt
                .query_map(rusqlite::params![from, to], |row| {
                    Ok(Alarm {
                        id: row.get(0)?,
                        source_key: row.get(1)?,
                        source_name: row.get(2)?,
                        severity: row.get(3)?,
                        priority: row.get(4)?,
                        value: row.get(5)?,
                        threshold: row.get(6)?,
                        message: row.get(7)?,
                        triggered_at: row.get(8)?,
                        resolved_at: row.get(9)?,
                        acknowledged_at: row.get(10)?,
                        acknowledged_by: row.get(11)?,
                        cooldown_until: row.get(12)?,
                        shelved_until: row.get(13)?,
                        shelved_by: row.get(14)?,
                        shelved_reason: row.get(15)?,
                        deadband: row.get(16)?,
                        state: row.get(17)?,
                        alarm_type: row.get(18)?,
                    })
                })
                .context("Query failed")?;
            rows.collect::<Result<Vec<_>, _>>()
                .context("Row mapping failed")
        })
        .await
    }
}
