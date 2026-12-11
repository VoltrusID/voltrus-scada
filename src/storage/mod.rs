mod ai_copilot;
mod alarm_crud;
mod alarm_management;
mod api_keys;
#[cfg(feature = "bacnet")]
mod bacnet;
mod camera;
mod config_snapshots_storage;
mod cq_commands;
mod cq_policies;
pub mod design_comments;
pub mod design_history;
mod device_crud;
mod device_layouts;
mod device_templates;
#[cfg(feature = "dnp3")]
mod dnp3;
mod downsampling;
mod egress;
#[cfg(feature = "ethernet-ip")]
mod enip_storage;
pub mod equipment_types;
mod events;
mod faceplates;
mod flows;
mod historian;
mod hub;
#[cfg(feature = "iec104")]
mod iec104;
mod internal_tags;
mod license_storage;
mod login_failures;
mod mobile;
#[cfg(feature = "modbus")]
mod modbus_storage;
mod notifications;
mod oee;
#[cfg(feature = "opcua")]
mod opcua_storage;
mod purge;
mod recipes_storage;
mod reports;
mod retention;
#[cfg(feature = "s7")]
mod s7_storage;
mod schema;
pub use schema::ledger::{self as schema_ledger, SchemaState};

/// The schema ledger of the database this process opened last (readiness probe).
pub fn schema_state() -> SchemaState {
    schema::state()
}
mod scripts_storage;
mod security_events;
mod security_extras;
mod settings_audit;
mod settings_compliance;
mod settings_jit;
mod settings_kv;
mod settings_roles;
mod settings_scada;
mod settings_seed;
mod settings_shortcuts;
mod template_links;
#[cfg(test)]
mod tests;
mod users;
pub use design_comments::{Comment, CommentPatch, NewComment};
pub use design_history::DesignActor;
pub use login_failures::{
    ACCOUNT_BACKOFF_SECS, ACCOUNT_MAX_FAILURES, FAILURE_WINDOW_SECS, FailureOutcome,
    KNOWN_SOURCE_SECS, LoginAttempt, LoginBlock, PAIR_LOCK_SECS, PAIR_MAX_FAILURES, SESSION_SOURCE,
    SOURCE_LOCK_SECS, SOURCE_MAX_FAILURES,
};
pub use mobile::{
    DEVICE_TOKEN_PREFIX, MOBILE_DEVICE_LIMIT, MobileDevice, MobileDeviceUpdate, NewMobileDevice,
    PairError,
};
pub use settings_audit::AuditChainReport;
pub(crate) use settings_scada::write_some_rows;
pub use settings_scada::{LayoutBase, LayoutSave, LayoutView};
pub use settings_seed::{
    INITIAL_ADMIN_PASSWORD_FILE, initial_admin_password_path, remove_initial_admin_password,
};
pub use users::{ACCESS, DELETED_USER, access_changed};
mod voltrus_plc_storage;

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::models::DataPoint;

pub use historian::{
    Agg, ArchiveSink, BUCKET_SECS, ExpireReport, PackReport, PackedStats, Sample, SeriesBucket,
};
pub use purge::{FullVacuumReport, PurgeKind, VacuumReport};

/// Upper bound the WAL file is truncated to after a checkpoint. A burst (a large
/// purge, a restore, a project import) can grow the WAL well past this; without
/// the limit it would then stay that size on disk for good.
const WAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

/// The database encryption key, kept so side connections can open the same file.
/// Never printed.
#[derive(Clone, Default)]
struct DbKey(Option<Arc<str>>);

impl std::fmt::Debug for DbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "DbKey(set)"
        } else {
            "DbKey(none)"
        })
    }
}

#[derive(Clone, Debug)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
    db_path: String,
    key: DbKey,
}

impl Storage {
    pub fn new(path: &str) -> Result<Self> {
        Self::new_with_key(path, None)
    }

    /// Lock the mutex, recovering from poison if a previous holder panicked.
    /// In SCADA, crashing and restarting is better than silently losing data,
    /// so we recover the lock and log a warning rather than propagating the panic.
    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| {
            tracing::error!(
                "Storage mutex poisoned — another thread panicked: {e}. Recovering lock."
            );
            e.into_inner()
        })
    }

    /// Simple health check — verify the connection is usable.
    pub fn conn_health(&self) -> bool {
        self.lock_conn().execute_batch("SELECT 1").is_ok()
    }

    /// Run `f` on the shared connection on a blocking thread. The closure gets
    /// exclusive access for its whole duration, so it can open one transaction
    /// that spans several tables. Used by the project YAML import/export and by
    /// add-on editions that replicate the database.
    pub async fn with_conn<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let storage = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = storage.lock_conn();
            f(&mut conn)
        })
        .await
        .context("Task join failed")?
    }

    /// Open a second, read-only connection to the same database file. A long
    /// read (a consistent snapshot of every table) on it does not hold the
    /// shared connection, so the pollers and the API keep writing meanwhile.
    /// WAL mode gives the reader a stable view for the length of its
    /// transaction. Fails for an in-memory database.
    pub fn open_reader(&self) -> Result<Connection> {
        anyhow::ensure!(
            self.db_path != ":memory:",
            "an in-memory database has no file to open a second connection on"
        );
        let conn = Connection::open_with_flags(
            &self.db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("Failed to open database for reading: {}", self.db_path))?;
        if let Some(key) = self.key.0.as_deref() {
            conn.execute_batch(&format!("PRAGMA key = '{}';", key.replace('\'', "''")))
                .context("Failed to set database encryption key on reader")?;
        }
        conn.execute_batch("PRAGMA busy_timeout=5000;")?;
        Ok(conn)
    }

    pub fn new_with_key(path: &str, encryption_key: Option<&str>) -> Result<Self> {
        let conn =
            Connection::open(path).with_context(|| format!("Failed to open database: {path}"))?;

        if let Some(key) = encryption_key {
            // Only a SQLCipher build encrypts: plain SQLite (what Voltrus is built
            // with, rusqlite `bundled`) accepts `PRAGMA key` and ignores it.
            // SQLCipher answers `PRAGMA cipher_version`; plain SQLite returns no row.
            let sqlcipher = conn
                .query_row("PRAGMA cipher_version;", [], |r| r.get::<_, String>(0))
                .is_ok();
            if sqlcipher {
                if let Err(e) =
                    conn.execute_batch(&format!("PRAGMA key = '{}';", key.replace("'", "''")))
                {
                    anyhow::bail!(
                        "Failed to set database encryption key. Database will NOT be created without encryption. Error: {}",
                        e
                    );
                }
                tracing::info!("Database encryption key applied (SQLCipher)");
            } else if !key.is_empty() {
                tracing::error!(
                    "db_encryption_key is set but this build uses plain SQLite, which cannot encrypt: \
                     {path} is NOT encrypted. Remove the setting and use disk encryption \
                     (LUKS, BitLocker, FileVault) to protect the data at rest."
                );
            }
        }

        // auto_vacuum only takes effect on a database that has no tables yet, so it
        // is set before the first write: a new database can then hand free pages
        // back with `incremental_vacuum` (see `Storage::incremental_vacuum`). An
        // existing database keeps the mode it was created with until `voltrus db
        // vacuum` rebuilds it.
        let _ = conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;");
        // WAL with synchronous=NORMAL, the settings the database runs with, are set
        // before the schema is created. Creating it in the default rollback-journal
        // mode with synchronous=FULL costs an fsync (several, in fact) per statement:
        // about 950 ms of a first start on a VPS disk. In WAL mode a commit does not
        // sync; the WAL is synced at checkpoints, as in normal operation.
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL;");
        let _ = conn.execute_batch("PRAGMA synchronous=NORMAL;");
        let _ = conn.execute_batch("PRAGMA wal_autocheckpoint=1000;");
        let _ = conn.execute_batch("PRAGMA busy_timeout=5000;");
        // Without a limit the WAL file keeps the size of its largest burst forever.
        let _ = conn.execute_batch(&format!(
            "PRAGMA journal_size_limit={WAL_SIZE_LIMIT_BYTES};"
        ));

        schema::init_schema(&conn)?;

        // Initialize asset tables
        if let Err(e) = crate::asset::storage::AssetStorage::init_schema(&conn) {
            tracing::warn!("Failed to initialize asset schema: {}", e);
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: path.to_string(),
            key: DbKey(encryption_key.map(Arc::from)),
        })
    }

    pub fn new_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("Failed to open in-memory DB")?;
        schema::init_schema(&conn)?;
        if let Err(e) = crate::asset::storage::AssetStorage::init_schema(&conn) {
            tracing::warn!("Failed to initialize asset schema: {}", e);
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: ":memory:".to_string(),
            key: DbKey::default(),
        })
    }

    pub fn db_path(&self) -> &str {
        &self.db_path
    }

    /// Returns an `AssetStorage` handle backed by the same underlying connection.
    pub fn asset(&self) -> crate::asset::storage::AssetStorage {
        crate::asset::storage::AssetStorage::new(self.conn.clone())
    }

    pub async fn insert_batch(&self, records: &[(String, i64, String, f64)]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }

        let conn = self.conn.clone();
        let mut records = records.to_vec();
        // In index order (device, metric, time): each tag's new row lands at
        // the end of that tag's run in the index, so in this order the insert
        // walks the index once from left to right instead of jumping to a
        // random page for every row, which with more tags than the page cache
        // holds meant reading most pages back in.
        records.sort_by(|a, b| {
            (a.0.as_str(), a.2.as_str(), a.1).cmp(&(b.0.as_str(), b.2.as_str(), b.1))
        });

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| { tracing::error!("Storage mutex poisoned: {e}"); e.into_inner() });
            let tx = conn.unchecked_transaction().context("Begin tx failed")?;
            {
                // One compiled statement for the whole batch: compiling the
                // INSERT once per row was a large part of every persist pass.
                let mut insert = tx
                    .prepare_cached(
                        "INSERT INTO telemetry (device_id, timestamp, metric, value) VALUES (?1, ?2, ?3, ?4)",
                    )
                    .context("Prepare insert failed")?;
                // A failed read is cached as NaN. It is a gap in the history, not a
                // sample: storing it would hit the NOT NULL column and roll back the
                // whole batch, every device's samples with it.
                for (device_id, timestamp, metric, value) in
                    records.iter().filter(|(_, _, _, v)| !v.is_nan())
                {
                    insert
                        .execute(rusqlite::params![device_id, timestamp, metric, value])
                        .context("Insert failed")?;
                }
            }
            tx.commit().context("Commit failed")
        })
        .await
        .context("Task join failed")?
    }

    /// Full-resolution samples of one tag in `[from, to]`, oldest first. Packed
    /// and raw samples are merged transparently. A window with more than 10000
    /// samples is thinned evenly over the whole window (keeping each stretch's
    /// lowest and highest sample), never cut off at the end.
    pub async fn query_history(
        &self,
        device_id: &str,
        metric: &str,
        from: i64,
        to: i64,
    ) -> Result<Vec<DataPoint>> {
        let storage = self.clone();
        let device_id = device_id.to_string();
        let metric = metric.to_string();

        tokio::task::spawn_blocking(move || {
            let conn = storage.lock_conn();
            let samples = historian::read_series_thinned(
                &conn,
                &device_id,
                &metric,
                from,
                to,
                historian::THIN_CAP,
                historian::Thin::Extremes,
            )?;
            Ok(samples
                .into_iter()
                .map(|(timestamp, value)| DataPoint { timestamp, value })
                .collect())
        })
        .await
        .context("Task join failed")?
    }

    /// Query a SQLite PRAGMA setting and return its string value.
    /// Used by the EDR compatibility module to verify I/O optimizations.
    pub async fn query_pragma(&self, pragma: &str) -> Result<String> {
        let conn = self.conn.clone();
        let sql = format!("PRAGMA {}", pragma);

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| {
                tracing::error!("Storage mutex poisoned: {e}");
                e.into_inner()
            });
            // Pragmas answer with text (`journal_mode`) or integers (`auto_vacuum`).
            let result: String = conn
                .query_row(&sql, [], |row| {
                    Ok(match row.get::<_, rusqlite::types::Value>(0)? {
                        rusqlite::types::Value::Text(text) => text,
                        rusqlite::types::Value::Integer(n) => n.to_string(),
                        rusqlite::types::Value::Real(x) => x.to_string(),
                        other => format!("{other:?}"),
                    })
                })
                .context(format!("Failed to query PRAGMA: {}", sql))?;
            Ok(result)
        })
        .await
        .context("Task join failed")?
    }
}
