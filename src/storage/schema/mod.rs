mod canonical_values;
mod device_refs;
pub mod ledger;
mod migrations;
mod tables;
pub(super) mod voltrus_plc_refs;

use anyhow::{Context, Result};
use rusqlite::Connection;

pub fn init_schema(conn: &Connection) -> Result<()> {
    tables::create_tables(conn).context("Failed to create tables")?;
    migrations::run_migrations(conn);
    migrations::add_login_failures(conn).context("Failed to add the login_failures table")?;
    device_refs::repair_device_refs(conn);
    canonical_values::repair_canonical_values(conn);
    let state = ledger::run(conn, ledger::MIGRATIONS, env!("CARGO_PKG_VERSION"))?;
    voltrus_plc_refs::repair(conn);
    set_state(state);
    Ok(())
}

fn state_cell() -> &'static std::sync::RwLock<ledger::SchemaState> {
    static STATE: std::sync::OnceLock<std::sync::RwLock<ledger::SchemaState>> =
        std::sync::OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn set_state(state: ledger::SchemaState) {
    *state_cell().write().unwrap_or_else(|e| e.into_inner()) = state;
}

/// The schema ledger as of the last database opened by this process.
pub fn state() -> ledger::SchemaState {
    state_cell()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}
