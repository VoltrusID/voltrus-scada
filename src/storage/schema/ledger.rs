//! Tracked schema migrations and the record of which binaries opened the file.
//!
//! The schema grew through `migrations::run_migrations`: idempotent statements
//! that run on every open and ignore their errors. That block stays as it is,
//! recorded once as [`LEGACY_STEP`]: existing databases depend on it, and it
//! is safe to repeat. Everything new is a [`Migration`] in [`MIGRATIONS`]: it
//! runs once, in one transaction with its row in `schema_migrations`, and a
//! failure is an error rather than a silent `let _ =`.
//!
//! `schema_versions` records every binary version that opened the database.
//! When a newer version than the running one has opened it, the binary was
//! rolled back after an upgrade: start-up warns and the readiness probe
//! reports `schema.newer_binary_seen`.
//!
//! Both tables describe this node's own file. The Enterprise hot standby keeps
//! them node-local (not replicated).

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

/// Name under which the idempotent legacy block is recorded.
pub const LEGACY_STEP: &str = "0000_legacy_idempotent";

/// One tracked migration. `name` sorts in apply order (`NNNN_description`).
pub struct Migration {
    pub name: &'static str,
    pub apply: fn(&Connection) -> rusqlite::Result<()>,
}

/// Tracked migrations, in order. Append only: never rename, reorder or edit an
/// entry that shipped. Within a release a migration must be expand-only (add
/// tables, columns or indexes), because during a rolling upgrade of a pair the
/// previous release still reads and writes the same rows.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        name: "0001_s7_tag_scaling",
        apply: add_s7_tag_scaling,
    },
    Migration {
        name: "0002_screen_images",
        apply: add_screen_images,
    },
    Migration {
        name: "0003_alarm_list_indexes",
        apply: add_alarm_list_indexes,
    },
    Migration {
        name: "0004_user_second_factor",
        apply: add_user_second_factor,
    },
];

/// Two-step sign-in (`storage::second_factor`): one row per account that has
/// it on, or has begun to turn it on (`confirmed` 0).
fn add_user_second_factor(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS user_second_factor (
             username TEXT PRIMARY KEY,
             secret TEXT NOT NULL,
             confirmed INTEGER NOT NULL DEFAULT 0,
             last_step INTEGER NOT NULL DEFAULT 0,
             recovery TEXT NOT NULL DEFAULT '[]',
             wrong INTEGER NOT NULL DEFAULT 0,
             window_start INTEGER NOT NULL DEFAULT 0,
             locked_until INTEGER NOT NULL DEFAULT 0
         );",
    )
}

/// One small index per alarm list, newest first, holding only that list's rows.
/// Without them the open, shelved and acknowledged alarms are found by reading
/// back through every resolved alarm, and the task that ends expired shelving
/// does so every minute.
fn add_alarm_list_indexes(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_alarms_open
             ON alarms(triggered_at DESC) WHERE resolved_at IS NULL;
         CREATE INDEX IF NOT EXISTS idx_alarms_shelved
             ON alarms(triggered_at DESC) WHERE state = 'shelved';
         CREATE INDEX IF NOT EXISTS idx_alarms_acknowledged
             ON alarms(triggered_at DESC) WHERE acknowledged_at IS NOT NULL;",
    )
}

/// `screen_images`: the project's image library that image parts show by id
/// (docs/screen-format.md#images).
fn add_screen_images(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(crate::screen_images::TABLE_DDL)
}

/// `s7_tags.scaling`: the linear raw -> engineering scaling of an analog tag
/// as JSON, NULL for a tag read as is (docs/import-intouch.md#scaling).
fn add_s7_tag_scaling(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("ALTER TABLE s7_tags ADD COLUMN scaling TEXT")
}

const LEDGER_DDL: &str = "
CREATE TABLE IF NOT EXISTS schema_migrations(
    name TEXT PRIMARY KEY,
    applied_at INTEGER NOT NULL,
    binary_version TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS schema_versions(
    binary_version TEXT PRIMARY KEY,
    first_opened_at INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL
);";

/// What the readiness probe and `voltrus db migrations` report.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct SchemaState {
    /// Tracked steps recorded as applied (the legacy step included).
    pub applied: usize,
    /// Tracked steps this binary knows that are not applied yet.
    pub pending: Vec<String>,
    /// Steps in the ledger this binary does not know: a newer binary applied them.
    pub unknown: Vec<String>,
    /// The newest binary version that ever opened this file, when it is newer
    /// than the running one.
    pub newer_binary_seen: Option<String>,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `major.minor.patch` as numbers; anything after `-` or `+` is ignored.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

/// Create the ledger, record the legacy step, apply pending tracked migrations
/// and record that `binary_version` opened the file.
pub fn run(
    conn: &Connection,
    migrations: &[Migration],
    binary_version: &str,
) -> Result<SchemaState> {
    conn.execute_batch(LEDGER_DDL)
        .context("Failed to create the schema ledger")?;
    let now = now_secs();
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations(name, applied_at, binary_version) VALUES (?1, ?2, ?3)",
        rusqlite::params![LEGACY_STEP, now, binary_version],
    )?;
    for m in migrations {
        let done: Option<String> = conn
            .query_row(
                "SELECT name FROM schema_migrations WHERE name = ?1",
                [m.name],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_some() {
            continue;
        }
        let tx = conn.unchecked_transaction()?;
        (m.apply)(&tx).with_context(|| format!("Migration {} failed", m.name))?;
        tx.execute(
            "INSERT INTO schema_migrations(name, applied_at, binary_version) VALUES (?1, ?2, ?3)",
            rusqlite::params![m.name, now, binary_version],
        )?;
        tx.commit()
            .with_context(|| format!("Migration {} failed to commit", m.name))?;
        tracing::info!("Applied schema migration {}", m.name);
    }
    conn.execute(
        "INSERT INTO schema_versions(binary_version, first_opened_at, last_opened_at) VALUES (?1, ?2, ?2)
         ON CONFLICT(binary_version) DO UPDATE SET last_opened_at = excluded.last_opened_at",
        rusqlite::params![binary_version, now],
    )?;
    let state = status(conn, migrations, binary_version)?;
    if let Some(newer) = &state.newer_binary_seen {
        tracing::warn!(
            "This database was opened by Voltrus {newer}, newer than this binary ({binary_version}): \
             a rollback after an upgrade. Data written by the newer version may not be understood."
        );
    }
    Ok(state)
}

/// Read the ledger without changing anything. A database without a ledger
/// reports every step as pending.
pub fn status(
    conn: &Connection,
    migrations: &[Migration],
    binary_version: &str,
) -> Result<SchemaState> {
    let has_ledger: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
        [],
        |r| r.get(0),
    )?;
    let mut state = SchemaState::default();
    if !has_ledger {
        state.pending = std::iter::once(LEGACY_STEP.to_string())
            .chain(migrations.iter().map(|m| m.name.to_string()))
            .collect();
        return Ok(state);
    }
    let applied: Vec<String> = {
        let mut stmt = conn.prepare("SELECT name FROM schema_migrations ORDER BY name")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    state.applied = applied.len();
    state.pending = migrations
        .iter()
        .filter(|m| !applied.iter().any(|a| a == m.name))
        .map(|m| m.name.to_string())
        .collect();
    state.unknown = applied
        .iter()
        .filter(|a| a.as_str() != LEGACY_STEP && !migrations.iter().any(|m| m.name == a.as_str()))
        .cloned()
        .collect();
    let versions: Vec<String> = {
        let mut stmt = conn.prepare("SELECT binary_version FROM schema_versions")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let running = parse_version(binary_version);
    state.newer_binary_seen = versions
        .iter()
        .filter_map(|v| parse_version(v).map(|p| (p, v)))
        .filter(|(p, _)| running.is_some_and(|r| *p > r))
        .max_by_key(|(p, _)| *p)
        .map(|(_, v)| v.clone());
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_widgets(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch("CREATE TABLE widgets(id INTEGER PRIMARY KEY)")
    }
    fn add_colour(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch("ALTER TABLE widgets ADD COLUMN colour TEXT")
    }
    fn broken(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch("CREATE TABLE half(id INTEGER); ALTER TABLE missing ADD COLUMN x")
    }

    const STEPS: &[Migration] = &[
        Migration {
            name: "0001_widgets",
            apply: add_widgets,
        },
        Migration {
            name: "0002_widget_colour",
            apply: add_colour,
        },
    ];

    #[test]
    fn fresh_database_applies_every_step_once() {
        let conn = Connection::open_in_memory().unwrap();
        let s = run(&conn, STEPS, "1.0.0").unwrap();
        assert_eq!(s.applied, 3);
        assert!(s.pending.is_empty());
        // A second open is a no-op (re-running ALTER would fail).
        let s = run(&conn, STEPS, "1.0.0").unwrap();
        assert_eq!(s.applied, 3);
    }

    #[test]
    fn database_from_an_older_release_gets_only_the_new_steps() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn, &STEPS[..1], "1.0.0").unwrap();
        let before = status(&conn, STEPS, "1.1.0").unwrap();
        assert_eq!(before.pending, vec!["0002_widget_colour"]);
        let after = run(&conn, STEPS, "1.1.0").unwrap();
        assert!(after.pending.is_empty());
        conn.execute("INSERT INTO widgets(colour) VALUES ('red')", [])
            .unwrap();
    }

    #[test]
    fn a_failing_step_leaves_no_ledger_row_and_no_partial_change() {
        let conn = Connection::open_in_memory().unwrap();
        let steps = [Migration {
            name: "0001_broken",
            apply: broken,
        }];
        let err = run(&conn, &steps, "1.0.0").unwrap_err();
        assert!(format!("{err:#}").contains("0001_broken"));
        let s = status(&conn, &steps, "1.0.0").unwrap();
        assert_eq!(s.pending, vec!["0001_broken"]);
        let half: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'half')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!half, "the step's own changes were rolled back");
    }

    #[test]
    fn rollback_to_an_older_binary_is_detected() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn, STEPS, "0.56.0").unwrap();
        let s = run(&conn, &STEPS[..1], "0.55.2").unwrap();
        assert_eq!(s.newer_binary_seen.as_deref(), Some("0.56.0"));
        assert_eq!(s.unknown, vec!["0002_widget_colour"]);
        let s = run(&conn, STEPS, "0.56.1").unwrap();
        assert_eq!(s.newer_binary_seen, None);
    }

    #[test]
    fn status_without_a_ledger_changes_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        let s = status(&conn, STEPS, "1.0.0").unwrap();
        assert_eq!(s.pending.len(), 3);
        let ledger: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'schema_migrations')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!ledger);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("0.55.2+lab-1"), Some((0, 55, 2)));
        assert_eq!(parse_version("dev"), None);
    }
}
