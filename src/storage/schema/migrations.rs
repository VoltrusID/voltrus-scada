use rusqlite::{Connection, OptionalExtension};

/// Incremental schema migrations applied after initial table creation.
/// Each migration is idempotent (uses `IF NOT EXISTS` / ignores errors on `ALTER TABLE`).
pub(super) fn run_migrations(conn: &Connection) {
    // Migration: add chart_type column
    let _ = conn.execute_batch(
        "ALTER TABLE data_sources ADD COLUMN chart_type TEXT NOT NULL DEFAULT 'sparkline'",
    );

    // Migration: add equipment_name column to twin_layouts
    let _ = conn.execute_batch(
        "ALTER TABLE twin_layouts ADD COLUMN equipment_name TEXT NOT NULL DEFAULT ''",
    );

    // Migration: rename legacy tables from sensor -> data_source
    let _ = conn.execute_batch("ALTER TABLE sensors RENAME TO data_sources");
    let _ = conn.execute_batch("ALTER TABLE screen_sensors RENAME TO screen_data_sources");
    let _ = conn
        .execute_batch("ALTER TABLE screen_data_sources RENAME COLUMN sensor_id TO data_source_id");
    let _ =
        conn.execute_batch("ALTER TABLE user_shortcuts RENAME COLUMN sensor_id TO data_source_id");

    // Migration: add role column to users
    let _ = conn.execute_batch("ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'user'");
    let _ = conn.execute_batch("UPDATE users SET role = 'admin' WHERE username = 'admin'");

    // Migration: add cooldown_until column to alarms
    let _ = conn.execute_batch("ALTER TABLE alarms ADD COLUMN cooldown_until INTEGER");

    // Migration: add register_area column to modbus_registers
    let _ = conn.execute_batch(
        "ALTER TABLE modbus_registers ADD COLUMN register_area TEXT NOT NULL DEFAULT 'holding'",
    );

    // Migration: add zero_based column to modbus_registers (address is a 0-based offset, not a 5-digit reference)
    let _ = conn.execute_batch(
        "ALTER TABLE modbus_registers ADD COLUMN zero_based INTEGER NOT NULL DEFAULT 0",
    );

    // Migration: add must_change_password column to users. Only the run that adds the
    // column flags existing admins (they likely have the default "admin" password);
    // doing it on every start would force a password change after each restart.
    if conn
        .execute_batch(
            "ALTER TABLE users ADD COLUMN must_change_password INTEGER NOT NULL DEFAULT 0",
        )
        .is_ok()
    {
        let _ = conn
            .execute_batch("UPDATE users SET must_change_password = 1 WHERE username = 'admin'");
    }

    // Migration: add account lockout columns to users
    let _ = conn
        .execute_batch("ALTER TABLE users ADD COLUMN failed_attempts INTEGER NOT NULL DEFAULT 0");
    let _ = conn.execute_batch("ALTER TABLE users ADD COLUMN locked_until INTEGER");

    // Migration: account disable flag (a disabled user cannot sign in)
    let _ = conn.execute_batch("ALTER TABLE users ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0");

    // Migration: add refresh_tokens table
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS refresh_tokens (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            token_hash TEXT NOT NULL UNIQUE,
            username TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            revoked_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_refresh_tokens_username ON refresh_tokens(username);
        CREATE INDEX IF NOT EXISTS idx_refresh_tokens_hash ON refresh_tokens(token_hash);",
    );

    // Migration: add license_activation table
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS license_activation (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            license_key TEXT NOT NULL UNIQUE,
            fingerprint_hash TEXT NOT NULL,
            fingerprint_hostname TEXT NOT NULL,
            fingerprint_cpu TEXT NOT NULL,
            fingerprint_disk_serial TEXT NOT NULL,
            fingerprint_mac TEXT NOT NULL,
            fingerprint_machine_id TEXT NOT NULL,
            activation_blob BLOB NOT NULL,
            activated_at TEXT NOT NULL,
            expires_at TEXT,
            tier TEXT,
            device_limit INTEGER
        );",
    );

    // Migration: add tier and device_limit columns to existing databases
    let _ = conn.execute_batch("ALTER TABLE license_activation ADD COLUMN tier TEXT;");
    let _ = conn.execute_batch("ALTER TABLE license_activation ADD COLUMN device_limit INTEGER;");

    // Migration: per-site licence and annual support contract
    let _ = conn.execute_batch("ALTER TABLE license_activation ADD COLUMN site_id TEXT;");
    let _ = conn.execute_batch("ALTER TABLE license_activation ADD COLUMN site_name TEXT;");
    let _ = conn.execute_batch("ALTER TABLE license_activation ADD COLUMN support_until INTEGER;");

    // Migration: add recipes table
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS recipes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            category TEXT,
            device_id TEXT NOT NULL,
            \"values\" TEXT NOT NULL,
            version INTEGER NOT NULL DEFAULT 1,
            description TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_recipes_device ON recipes(device_id);",
    );

    // Migration: add role_id column to users (roles table is created in main schema above)
    let _ = conn.execute_batch("ALTER TABLE users ADD COLUMN role_id INTEGER REFERENCES roles(id)");

    // Migration: v0.22.0 -- IEC 62443 security audit mode
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS security_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            event_type TEXT NOT NULL,
            severity TEXT NOT NULL DEFAULT 'info',
            source_ip TEXT,
            user_agent TEXT,
            username TEXT,
            details TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_security_log_type ON security_log(event_type);
        CREATE INDEX IF NOT EXISTS idx_security_log_created ON security_log(created_at);
        CREATE INDEX IF NOT EXISTS idx_security_log_severity ON security_log(severity);

        CREATE TABLE IF NOT EXISTS security_thresholds (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            failed_login_threshold INTEGER NOT NULL DEFAULT 5,
            failed_login_window_secs INTEGER NOT NULL DEFAULT 60,
            suspicious_401_threshold INTEGER NOT NULL DEFAULT 10,
            suspicious_401_window_secs INTEGER NOT NULL DEFAULT 60,
            rate_limit_threshold INTEGER NOT NULL DEFAULT 100,
            rate_limit_window_secs INTEGER NOT NULL DEFAULT 60
        );
        INSERT OR IGNORE INTO security_thresholds (id) VALUES (1);",
    );

    // Migration: v0.23.0 -- Alarm Management Overhaul
    let _ = conn
        .execute_batch("ALTER TABLE alarms ADD COLUMN priority TEXT NOT NULL DEFAULT 'warning'");
    let _ = conn.execute_batch("ALTER TABLE alarms ADD COLUMN shelved_until INTEGER");
    let _ = conn.execute_batch("ALTER TABLE alarms ADD COLUMN shelved_by TEXT");
    let _ = conn.execute_batch("ALTER TABLE alarms ADD COLUMN shelved_reason TEXT");
    let _ = conn.execute_batch("ALTER TABLE alarms ADD COLUMN deadband REAL NOT NULL DEFAULT 0");
    let _ =
        conn.execute_batch("ALTER TABLE alarms ADD COLUMN state TEXT NOT NULL DEFAULT 'active'");
    let _ =
        conn.execute_batch("ALTER TABLE alarms ADD COLUMN source_name TEXT NOT NULL DEFAULT ''");

    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS alarm_audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            alarm_id INTEGER NOT NULL,
            action TEXT NOT NULL,
            performed_by TEXT NOT NULL,
            details TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_alarm_audit_alarm_time
            ON alarm_audit_log(alarm_id, created_at);
        CREATE INDEX IF NOT EXISTS idx_alarm_audit_action_time
            ON alarm_audit_log(action, created_at);",
    );

    // Migration: v0.24.0 -- Command & Control tables
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS commands (
            id TEXT PRIMARY KEY,
            data_source_id INTEGER NOT NULL,
            device_id INTEGER NOT NULL,
            protocol TEXT NOT NULL,
            value TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            policy TEXT NOT NULL DEFAULT 'immediate',
            scheduled_at INTEGER,
            retry_count INTEGER NOT NULL DEFAULT 0,
            max_retries INTEGER NOT NULL DEFAULT 3,
            error_message TEXT,
            created_at INTEGER NOT NULL,
            sent_at INTEGER,
            acked_at INTEGER,
            resolved_at INTEGER,
            created_by TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_commands_status ON commands(status);
        CREATE INDEX IF NOT EXISTS idx_commands_data_source ON commands(data_source_id);
        CREATE INDEX IF NOT EXISTS idx_commands_device ON commands(device_id);
        CREATE INDEX IF NOT EXISTS idx_commands_created ON commands(created_at);

        CREATE TABLE IF NOT EXISTS command_audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            command_id TEXT NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
            old_status TEXT NOT NULL,
            new_status TEXT NOT NULL,
            changed_by TEXT NOT NULL,
            reason TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_command_audit_command ON command_audit_log(command_id);

        CREATE TABLE IF NOT EXISTS dnp3_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            ip TEXT NOT NULL,
            port INTEGER NOT NULL DEFAULT 20000,
            master_address INTEGER NOT NULL DEFAULT 1,
            outstation_address INTEGER NOT NULL DEFAULT 10,
            enable_unsolicited INTEGER NOT NULL DEFAULT 1,
            integrity_poll_interval_secs INTEGER NOT NULL DEFAULT 300,
            event_scan_interval_ms INTEGER,
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS dnp3_points (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id INTEGER NOT NULL REFERENCES dnp3_devices(id) ON DELETE CASCADE,
            group_num INTEGER NOT NULL,
            variation INTEGER NOT NULL,
            point_index INTEGER NOT NULL,
            name TEXT NOT NULL,
            display_name TEXT NOT NULL DEFAULT '',
            data_type TEXT NOT NULL DEFAULT 'float64',
            scale REAL NOT NULL DEFAULT 1.0,
            deadband REAL NOT NULL DEFAULT 0.0,
            created_at INTEGER NOT NULL,
            UNIQUE(device_id, name)
        );
        CREATE INDEX IF NOT EXISTS idx_dnp3_points_device ON dnp3_points(device_id);

        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id TEXT NOT NULL,
            metric TEXT NOT NULL,
            source_ts_ms INTEGER,
            recv_ts_ms INTEGER NOT NULL,
            value REAL NOT NULL,
            quality TEXT NOT NULL,
            quality_detail INTEGER NOT NULL DEFAULT 0,
            cause TEXT NOT NULL DEFAULT '',
            flags INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_events_device_metric_time
            ON events(device_id, metric, source_ts_ms);
        CREATE INDEX IF NOT EXISTS idx_events_time ON events(COALESCE(source_ts_ms, recv_ts_ms));
        CREATE INDEX IF NOT EXISTS idx_events_recv ON events(recv_ts_ms);

        CREATE TABLE IF NOT EXISTS iec104_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            config TEXT NOT NULL DEFAULT '{}',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );",
    );

    // Migration: carry the text device id of a command. Modbus ids are text,
    // `device_id` holds only the numeric id of the other protocols.
    if conn
        .execute_batch("ALTER TABLE commands ADD COLUMN device_ref TEXT NOT NULL DEFAULT ''")
        .is_ok()
    {
        let _ = conn.execute_batch(
            "UPDATE commands SET device_ref = COALESCE(
                 (SELECT ds.device_id FROM data_sources ds WHERE ds.id = commands.data_source_id),
                 CAST(device_id AS TEXT))",
        );
    }

    // Migration: write read-back. An acknowledged write is confirmed (or not)
    // by the next poll; these record the outcome next to the command.
    let _ = conn.execute_batch("ALTER TABLE commands ADD COLUMN readback_status TEXT");
    let _ = conn.execute_batch("ALTER TABLE commands ADD COLUMN readback_value REAL");
    let _ = conn.execute_batch(
        "ALTER TABLE commands ADD COLUMN readback_attempts INTEGER NOT NULL DEFAULT 0",
    );
    let _ = conn.execute_batch("ALTER TABLE commands ADD COLUMN readback_ts TEXT");

    // Migration: v0.31.0 -- BACnet/IP device and object tables
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bacnet_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            ip TEXT NOT NULL,
            port INTEGER NOT NULL DEFAULT 47808,
            device_instance INTEGER NOT NULL DEFAULT 0,
            interval_ms INTEGER NOT NULL DEFAULT 5000,
            cov_enabled INTEGER NOT NULL DEFAULT 0,
            cov_lifetime INTEGER NOT NULL DEFAULT 3600,
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS bacnet_objects (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id INTEGER NOT NULL REFERENCES bacnet_devices(id) ON DELETE CASCADE,
            object_type TEXT NOT NULL,
            object_instance INTEGER NOT NULL,
            property TEXT NOT NULL DEFAULT 'presentValue',
            name TEXT NOT NULL,
            display_name TEXT NOT NULL DEFAULT '',
            cov_increment REAL NOT NULL DEFAULT 0.0,
            created_at INTEGER NOT NULL,
            UNIQUE(device_id, object_type, object_instance)
        );
        CREATE INDEX IF NOT EXISTS idx_bacnet_objects_device ON bacnet_objects(device_id);",
    );

    // Migration: v0.24.0 -- Write policy columns on data_sources
    let _ = conn
        .execute_batch("ALTER TABLE data_sources ADD COLUMN writable INTEGER NOT NULL DEFAULT 0");
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN write_min REAL");
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN write_max REAL");
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN write_max_rate INTEGER");
    let _ = conn.execute_batch(
        "ALTER TABLE data_sources ADD COLUMN write_requires_reason INTEGER NOT NULL DEFAULT 0",
    );
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN write_deadband REAL");

    // Migration: v0.26.0 -- Simulation columns on devices
    let _ = conn
        .execute_batch("ALTER TABLE devices ADD COLUMN simulation_mode INTEGER NOT NULL DEFAULT 0");
    let _ = conn.execute_batch("ALTER TABLE devices ADD COLUMN sim_profile_id INTEGER");
    let _ = conn.execute_batch("ALTER TABLE devices ADD COLUMN sim_config TEXT");
    // Migration: v0.26.0 -- Simulation column on data_sources
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN sim_value REAL");

    // Migration: v0.32.0 -- UNS path column on data_sources for tag browser tree
    let _ = conn.execute_batch("ALTER TABLE data_sources ADD COLUMN path TEXT DEFAULT NULL");

    // Migration: v0.28.0 -- Custom metrics table for analytics
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS custom_metrics (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            description TEXT NOT NULL DEFAULT '',
            formula TEXT NOT NULL,
            unit TEXT,
            tag_refs TEXT NOT NULL DEFAULT '[]',
            validation_error TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );",
    );

    // Migration: v0.32.0 -- Audit log search indexes
    let _ = conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_audit_log_action ON audit_log(action);
         CREATE INDEX IF NOT EXISTS idx_audit_log_username ON audit_log(username);
         CREATE INDEX IF NOT EXISTS idx_audit_log_action_user_time ON audit_log(action, username, created_at);"
    );

    // Migration: fix alarms CHECK constraint to allow 'info' severity. Only runs
    // on a table whose CHECK still lacks it (see `rebuild_alarms_for_info_severity`).
    if let Err(e) = rebuild_alarms_for_info_severity(conn) {
        tracing::error!("Failed to migrate alarms: {e}");
    }

    // Migration: v0.39.0 -- Data egress jobs for scheduled CSV/Parquet export
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS egress_jobs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            schedule TEXT NOT NULL DEFAULT 'daily',
            format TEXT NOT NULL DEFAULT 'csv',
            destination TEXT NOT NULL,
            device_ids TEXT NOT NULL DEFAULT 'all',
            time_range TEXT NOT NULL DEFAULT '24h',
            compression INTEGER NOT NULL DEFAULT 0,
            last_run INTEGER,
            last_status TEXT,
            last_error TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_egress_jobs_enabled ON egress_jobs(enabled);",
    );

    // Migration: v0.39.0 -- Outbound webhooks for external systems
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS outbound_webhooks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            url TEXT NOT NULL,
            events TEXT NOT NULL DEFAULT '[\"alarm\"]',
            device_filter TEXT NOT NULL DEFAULT '\"all\"',
            headers TEXT NOT NULL DEFAULT '{}',
            enabled INTEGER NOT NULL DEFAULT 1,
            retry_count INTEGER NOT NULL DEFAULT 3,
            timeout_ms INTEGER NOT NULL DEFAULT 10000,
            last_triggered INTEGER,
            last_status TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_outbound_webhooks_enabled ON outbound_webhooks(enabled);",
    );

    // Migration: EtherNet/IP implicit I/O assembly config (device instance + tag byte offsets)
    let _ = conn.execute_batch(
        "ALTER TABLE enip_devices ADD COLUMN assembly_instance INTEGER NOT NULL DEFAULT 0",
    );
    let _ = conn.execute_batch(
        "ALTER TABLE enip_tags ADD COLUMN assembly_offset INTEGER NOT NULL DEFAULT 0",
    );
    let _ = conn.execute_batch(
        "ALTER TABLE enip_tags ADD COLUMN assembly_length INTEGER NOT NULL DEFAULT 0",
    );

    // Migration: alarm direction (low alarms).
    // Low-alarm thresholds (low_warn/low_crit) live in data_sources.source_config
    // alongside `deadband`, so no new columns are needed there. This migration
    // adds `alarm_type` ('high' default, 'low') to alarms so auto-resolution is
    // direction-aware: a low alarm clears when the value rises back above its
    // threshold (+deadband), not when it drops further below it.
    let _ =
        conn.execute_batch("ALTER TABLE alarms ADD COLUMN alarm_type TEXT NOT NULL DEFAULT 'high'");

    // Migration: persist per-widget config (setpoints, labels, colors, thresholds)
    // for SCADA mimic equipment so operator customizations survive reload.
    // Idempotent — ignored once the column exists.
    let _ = conn
        .execute_batch("ALTER TABLE scada_equipment ADD COLUMN config TEXT NOT NULL DEFAULT '{}'");

    // Migration: API key roles. Adds a per-key role column ('api' default =
    // read-only, unchanged legacy behavior; 'integration' = write-capable key
    // that also passes demo-allowed operational routes). Idempotent — ignored
    // once the column exists.
    let _ = conn.execute_batch("ALTER TABLE api_keys ADD COLUMN role TEXT NOT NULL DEFAULT 'api'");

    // Migration: ISA-18.2 alarm on/off delays. The threshold config lives on
    // the tag that owns it (data_sources), so the delay values do too.
    // 0 disables the delay and preserves the immediate historical behavior.
    let _ = conn.execute_batch(
        "ALTER TABLE data_sources ADD COLUMN on_delay_secs INTEGER NOT NULL DEFAULT 0",
    );
    let _ = conn.execute_batch(
        "ALTER TABLE data_sources ADD COLUMN off_delay_secs INTEGER NOT NULL DEFAULT 0",
    );

    // Migration: append-only alarm journal. One row per lifecycle event
    // (triggered, acknowledged, shelved, unshelved, resolved), written from
    // both the evaluation loop and the management API paths.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS alarm_journal (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            alarm_id INTEGER NOT NULL REFERENCES alarms(id) ON DELETE CASCADE,
            event TEXT NOT NULL,
            at INTEGER NOT NULL,
            actor TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_alarm_journal_alarm ON alarm_journal(alarm_id, at);",
    );

    // Migration: shared device template library. `body` is the canonical
    // voltrus-device-template/1 JSON; the other columns repeat what lists and
    // lookups filter on. Built-in templates are generated at startup and not stored.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS device_templates (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            template_id TEXT NOT NULL,
            source TEXT NOT NULL,
            version TEXT NOT NULL,
            manufacturer TEXT NOT NULL,
            model TEXT NOT NULL,
            protocol TEXT NOT NULL,
            verified INTEGER NOT NULL DEFAULT 0,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            UNIQUE(template_id, source, version)
        );
        CREATE INDEX IF NOT EXISTS idx_device_templates_manufacturer
            ON device_templates(manufacturer, model);",
    );

    // Migration: packed full-resolution history. The compaction worker turns the
    // raw `telemetry` rows of every complete hour into one Gorilla/RLE block per
    // tag and hour (see compression::block); readers merge both. `seq` numbers the
    // blocks of one tag-hour (only more than one past 4M samples). Databases
    // created before this keep all their raw rows until the worker packs them.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS telemetry_blocks (
            device_id TEXT NOT NULL,
            metric TEXT NOT NULL,
            bucket_start INTEGER NOT NULL,
            seq INTEGER NOT NULL,
            first_ts INTEGER NOT NULL,
            last_ts INTEGER NOT NULL,
            sample_count INTEGER NOT NULL,
            data BLOB NOT NULL,
            PRIMARY KEY (device_id, metric, bucket_start, seq)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS idx_telemetry_blocks_bucket
            ON telemetry_blocks(bucket_start);",
    );
    // Migration: let notification_settings hold the chat channels. SQLite
    // cannot alter a CHECK constraint, so the table is rebuilt.
    if let Err(e) = rebuild_notification_settings(conn) {
        tracing::error!("Failed to migrate notification_settings: {e}");
    }
    // Migration: per-block summaries (lowest, highest, sum and newest value) so a
    // long trend bucket that holds a whole block does not decode it. NULL on
    // blocks packed before this; those are decoded as before.
    for col in ["min_v", "max_v", "sum_v", "last_v"] {
        let _ = conn.execute_batch(&format!(
            "ALTER TABLE telemetry_blocks ADD COLUMN {col} REAL"
        ));
    }

    // Migration: the alarm audit trail outlives the alarm row. Event retention
    // removes old cleared alarms; their audit rows are only ever removed by the
    // separate, opt-in `audit_keep_secs`, which a `ON DELETE CASCADE` would bypass.
    if let Err(e) = detach_alarm_audit_from_alarms(conn) {
        tracing::error!("Failed to migrate alarm_audit_log: {e}");
    }

    // Migration: indexes for the retention purge, which finds rows by age. Without
    // them every batch of a large first purge would scan the whole table.
    let _ = conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_alarm_audit_created ON alarm_audit_log(created_at);
         CREATE INDEX IF NOT EXISTS idx_flow_runs_started ON flow_runs(started_at);",
    );

    // Migration: retention before 0.49 compared second timestamps with millisecond
    // cutoffs and wrote rollup rows whose bucket_start is in milliseconds, which no
    // trend ever reaches. Move them to the second-based bucket they belong to.
    for (table, width) in [("telemetry_hourly", 3600), ("telemetry_daily", 86_400)] {
        match repair_millisecond_buckets(conn, table, width) {
            Ok(0) => {}
            Ok(n) => {
                tracing::info!("Recovered {n} {table} rows stored with millisecond timestamps")
            }
            Err(e) => tracing::error!("Failed to repair {table} timestamps: {e}"),
        }
    }

    // Migration: hash chain on the audit log (tamper evidence). Older rows keep
    // NULL and are reported as pre-chain by verify_audit_chain.
    let _ = conn.execute_batch("ALTER TABLE audit_log ADD COLUMN prev_hash TEXT");
    let _ = conn.execute_batch("ALTER TABLE audit_log ADD COLUMN hash TEXT");

    // Migration: the tag's value when a write was queued, on the command's
    // first audit entry (audit trail of setpoint changes: old and new value).
    let _ = conn.execute_batch("ALTER TABLE command_audit_log ADD COLUMN previous_value REAL");
    // Which front end queued a command (session, api_key, mcp, flow, recipe);
    // NULL on commands written before, which are classified by `created_by`.
    let _ = conn.execute_batch("ALTER TABLE commands ADD COLUMN origin TEXT");
    // Faceplate definitions: one popup for an equipment kind, opened from any
    // number of SCADA symbols, each with its own tag per role.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS faceplates (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'analog',
            description TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS faceplate_roles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            faceplate_id TEXT NOT NULL REFERENCES faceplates(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            label TEXT NOT NULL DEFAULT '',
            kind TEXT NOT NULL,
            required INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_faceplate_roles_faceplate ON faceplate_roles(faceplate_id);",
    );
    // Equipment types (Pump, Valve, ...) and their one-line instances
    // (docs/equipment-types.md). JSON columns hold the type's tag roles,
    // bindings, symbol config and flow templates, and an instance's overrides.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS equipment_types (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            category TEXT NOT NULL DEFAULT '',
            symbol TEXT NOT NULL,
            faceplate TEXT,
            tags TEXT NOT NULL DEFAULT '[]',
            bindings TEXT NOT NULL DEFAULT '{}',
            symbol_config TEXT NOT NULL DEFAULT '{}',
            flows TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS equipment_instances (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            type_id TEXT NOT NULL,
            device_id TEXT NOT NULL,
            base INTEGER,
            prefix TEXT,
            description TEXT NOT NULL DEFAULT '',
            symbol TEXT,
            overrides TEXT NOT NULL DEFAULT '{}',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_equipment_instances_type ON equipment_instances(type_id);",
    );
    // A Modbus device that follows a device template instead of a copy of it.
    for col in ["template_id", "template_version", "template_source"] {
        let _ = conn.execute_batch(&format!("ALTER TABLE modbus_devices ADD COLUMN {col} TEXT"));
    }

    // Migration: session limits (idle and absolute timeout). A refresh token
    // carries when its session started and when the user was last active;
    // older rows fall back to created_at.
    let _ = conn.execute_batch("ALTER TABLE refresh_tokens ADD COLUMN session_started_at INTEGER");
    let _ = conn.execute_batch("ALTER TABLE refresh_tokens ADD COLUMN last_activity_at INTEGER");

    // Migration: flow graphs. The per-node trace of a flow's recent runs (kept
    // on the newest runs only, see insert_flow_run), and the SHA-256 of the
    // flow's webhook token (the token itself is shown once and not stored).
    let _ = conn.execute_batch("ALTER TABLE flow_runs ADD COLUMN trace TEXT");
    let _ = conn.execute_batch("ALTER TABLE flows ADD COLUMN webhook_token_hash TEXT");

    // Migration: why an AI proposal's apply failed (status 'failed').
    let _ = conn.execute_batch("ALTER TABLE ai_proposals ADD COLUMN error_message TEXT");

    // Migration: active alarms are looked up on every evaluation pass (stale
    // limit alarms, "is one already raised"): a partial index over the few
    // unresolved rows keeps that from scanning the whole alarm history. After
    // the alarms rebuild above, which drops the table's indexes.
    let _ = conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_alarms_unresolved
             ON alarms(source_key) WHERE resolved_at IS NULL",
    );

    // Migration: Designer version history (docs/version-history.md). An
    // append-only change log per design object, with one batch per save; named
    // versions of a screen (snapshots, so a restore never replays the log);
    // the published copy of each screen's 2D rows that operators see.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS design_batches (
            batch TEXT PRIMARY KEY,
            username TEXT NOT NULL,
            source TEXT NOT NULL,
            operation TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS design_changes (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            batch TEXT NOT NULL,
            screen_id TEXT NOT NULL DEFAULT '',
            object_type TEXT NOT NULL,
            object_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            before TEXT,
            after TEXT,
            username TEXT NOT NULL,
            source TEXT NOT NULL,
            operation TEXT NOT NULL,
            at_ms INTEGER NOT NULL,
            squashed INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_design_changes_obj
            ON design_changes(screen_id, object_type, object_id, seq);
        CREATE INDEX IF NOT EXISTS idx_design_changes_batch ON design_changes(batch);
        CREATE INDEX IF NOT EXISTS idx_design_changes_at ON design_changes(at_ms);
        CREATE TABLE IF NOT EXISTS design_versions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            screen_id TEXT NOT NULL,
            name TEXT NOT NULL,
            message TEXT NOT NULL DEFAULT '',
            upto_seq INTEGER NOT NULL,
            snapshot TEXT NOT NULL,
            username TEXT NOT NULL,
            at_ms INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'saved',
            requested_by TEXT,
            reviewed_by TEXT,
            review_note TEXT,
            reviewed_at_ms INTEGER,
            published_at_ms INTEGER,
            published_by TEXT,
            signature TEXT,
            UNIQUE(screen_id, name)
        );
        CREATE INDEX IF NOT EXISTS idx_design_versions_screen ON design_versions(screen_id, id);
        CREATE TABLE IF NOT EXISTS design_screen_state (
            screen_id TEXT PRIMARY KEY,
            version_id INTEGER NOT NULL,
            upto_seq INTEGER NOT NULL,
            published_at_ms INTEGER NOT NULL,
            published_by TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS scada_equipment_published (
            screen_id TEXT NOT NULL,
            equipment_id TEXT NOT NULL,
            equipment_type TEXT NOT NULL,
            equipment_name TEXT NOT NULL DEFAULT '',
            x REAL NOT NULL DEFAULT 0,
            y REAL NOT NULL DEFAULT 0,
            width REAL NOT NULL DEFAULT 100,
            height REAL NOT NULL DEFAULT 60,
            rotation REAL NOT NULL DEFAULT 0,
            sensor_bindings TEXT NOT NULL DEFAULT '[]',
            config TEXT NOT NULL DEFAULT '{}',
            PRIMARY KEY (screen_id, equipment_id)
        );
        CREATE TABLE IF NOT EXISTS scada_connections_published (
            screen_id TEXT NOT NULL,
            connection_id TEXT NOT NULL,
            from_equipment TEXT NOT NULL,
            to_equipment TEXT NOT NULL,
            waypoints TEXT NOT NULL DEFAULT '[]',
            connection_type TEXT NOT NULL DEFAULT 'power',
            PRIMARY KEY (screen_id, connection_id)
        );
        CREATE INDEX IF NOT EXISTS idx_design_changes_screen_seq
            ON design_changes(screen_id, seq);
        CREATE TABLE IF NOT EXISTS design_heads (
            screen_id TEXT PRIMARY KEY,
            seq INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS design_meta (
            key TEXT PRIMARY KEY,
            value INTEGER NOT NULL
        );",
    );
    // A screen's change-log head never goes down (squashing and pruning
    // delete rows), and versions keep their row counts so a list needs no
    // snapshot parsing (-1: not counted yet).
    let _ = conn.execute_batch(
        "ALTER TABLE design_versions ADD COLUMN widgets INTEGER NOT NULL DEFAULT -1",
    );
    let _ = conn.execute_batch(
        "ALTER TABLE design_versions ADD COLUMN connections INTEGER NOT NULL DEFAULT -1",
    );

    // Migration: Designer comments (docs/collaboration.md#comments), threads
    // pinned to a widget, a connection or a point of a screen.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS design_comments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            screen_id TEXT NOT NULL,
            parent_id INTEGER,
            object_id TEXT,
            object_type TEXT,
            x REAL NOT NULL DEFAULT 0,
            y REAL NOT NULL DEFAULT 0,
            body TEXT NOT NULL,
            author TEXT NOT NULL,
            mentions TEXT NOT NULL DEFAULT '[]',
            resolved INTEGER NOT NULL DEFAULT 0,
            resolved_by TEXT,
            resolved_at_ms INTEGER,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_design_comments_screen
            ON design_comments(screen_id, created_at_ms);",
    );
    // Migration: who was notified of a mention in which comment, so an edit
    // never notifies twice; also the per-author rate of notifications.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS design_comment_mentions (
            comment_id INTEGER NOT NULL,
            username TEXT NOT NULL,
            author TEXT NOT NULL,
            at_ms INTEGER NOT NULL,
            PRIMARY KEY (comment_id, username)
        );
        CREATE INDEX IF NOT EXISTS idx_design_comment_mentions_author
            ON design_comment_mentions(author, at_ms);
        CREATE INDEX IF NOT EXISTS idx_design_comments_author
            ON design_comments(author, created_at_ms);",
    );

    // Migration: alarms raised by a flow's alarm node used to be stored as
    // type 'high' with value, limit and deadband 0. They are 'event' alarms
    // now (limit evaluation never touches them, acknowledging one resolves
    // it). A limit alarm always has a message made by alarm evaluation
    // ("<tag> reached <value> (<severity>: <limit>)"), so a real high limit
    // of 0 reached at exactly 0 is not mistaken for one.
    let _ = conn.execute_batch(
        "UPDATE alarms SET alarm_type = 'event'
         WHERE alarm_type = 'high' AND value = 0 AND threshold = 0
           AND COALESCE(deadband, 0) = 0
           AND message NOT LIKE '% reached % (%: %)'",
    );

    // Migration: the browser Web Push groundwork never had routes, so no
    // subscription or `push` rule ever delivered anything. Phone alarms go to
    // paired phones instead (mobile.rs).
    let _ = conn.execute_batch(
        "DROP TABLE IF EXISTS push_subscriptions;
         DELETE FROM notification_settings WHERE channel_type = 'push';",
    );

    // Migration: phones paired with the Voltrus SCADA app (storage/mobile.rs).
    // A device acts as the user who paired it; only the SHA-256 of its token
    // and of a pairing code is stored.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS mobile_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL,
            name TEXT NOT NULL DEFAULT '',
            platform TEXT NOT NULL DEFAULT '',
            token_hash TEXT NOT NULL UNIQUE,
            push_token TEXT,
            min_priority TEXT NOT NULL DEFAULT 'warning',
            lang TEXT NOT NULL DEFAULT 'id',
            created_at INTEGER NOT NULL,
            last_seen_at INTEGER,
            expires_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_mobile_devices_user ON mobile_devices(username);
        CREATE TABLE IF NOT EXISTS mobile_pairings (
            code_hash TEXT PRIMARY KEY,
            username TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL
        );",
    );
}

/// Migration: failed sign-ins counted per (account, client address) instead
/// of per account (storage/login_failures.rs), so wrong passwords from one
/// address no longer lock the account for everyone. The run that creates the
/// table also lifts locks of the old account-wide kind; the users columns
/// failed_attempts and locked_until stay but are no longer used. Sign-in
/// needs the table, so unlike the migrations above a failure stops startup.
pub(super) fn add_login_failures(conn: &Connection) -> rusqlite::Result<()> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'login_failures'",
        [],
        |r| r.get(0),
    )?;
    if exists > 0 {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE login_failures (
            username TEXT NOT NULL,
            source TEXT NOT NULL,
            failures INTEGER NOT NULL DEFAULT 0,
            window_start INTEGER NOT NULL DEFAULT 0,
            locked_until INTEGER,
            last_failed_at INTEGER,
            last_success_at INTEGER,
            PRIMARY KEY (username, source)
        );
        UPDATE users SET failed_attempts = 0, locked_until = NULL
            WHERE failed_attempts != 0 OR locked_until IS NOT NULL;",
    )?;
    tx.commit()
}

/// Any second-based timestamp before the year 5138 is below this; a rollup
/// bucket above it was written in milliseconds.
const MILLIS_THRESHOLD: i64 = 100_000_000_000;

/// Re-bucket `table` rows whose `bucket_start` is in milliseconds into
/// `width`-second buckets, merging (count-weighted) with rows already there.
/// Returns how many bad rows were repaired. A no-op once none are left.
fn repair_millisecond_buckets(
    conn: &Connection,
    table: &str,
    width: i64,
) -> rusqlite::Result<usize> {
    let bad: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE bucket_start >= {MILLIS_THRESHOLD}"),
        [],
        |row| row.get(0),
    )?;
    if bad == 0 {
        return Ok(0);
    }
    conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         INSERT INTO {table} (device_id, metric, bucket_start, avg_value, min_value, max_value, sample_count)
             SELECT device_id, metric, (bucket_start / 1000 / {width}) * {width} AS b,
                    COALESCE(SUM(avg_value * sample_count) / NULLIF(SUM(sample_count), 0), AVG(avg_value)),
                    MIN(min_value), MAX(max_value), SUM(sample_count)
             FROM {table}
             WHERE bucket_start >= {MILLIS_THRESHOLD}
             GROUP BY device_id, metric, b
         ON CONFLICT(device_id, metric, bucket_start) DO UPDATE SET
             avg_value = COALESCE(
                 ({table}.avg_value * {table}.sample_count + excluded.avg_value * excluded.sample_count)
                     / NULLIF({table}.sample_count + excluded.sample_count, 0),
                 excluded.avg_value),
             min_value = MIN({table}.min_value, excluded.min_value),
             max_value = MAX({table}.max_value, excluded.max_value),
             sample_count = {table}.sample_count + excluded.sample_count;
         DELETE FROM {table} WHERE bucket_start >= {MILLIS_THRESHOLD};
         COMMIT;"
    ))
    .inspect_err(|_| {
        let _ = conn.execute_batch("ROLLBACK;");
    })?;
    Ok(bad as usize)
}

/// Rebuild `alarm_audit_log` without its foreign key to `alarms` when the stored
/// table still has it (SQLite cannot drop a constraint in place). Rows are kept.
fn detach_alarm_audit_from_alarms(conn: &Connection) -> rusqlite::Result<()> {
    let has_fk: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_foreign_key_list('alarm_audit_log')",
        [],
        |row| row.get(0),
    )?;
    if has_fk == 0 {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN;
         CREATE TABLE alarm_audit_log_new (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             alarm_id INTEGER NOT NULL,
             action TEXT NOT NULL,
             performed_by TEXT NOT NULL,
             details TEXT NOT NULL DEFAULT '',
             created_at INTEGER NOT NULL
         );
         INSERT INTO alarm_audit_log_new (id, alarm_id, action, performed_by, details, created_at)
             SELECT id, alarm_id, action, performed_by, details, created_at FROM alarm_audit_log;
         DROP TABLE alarm_audit_log;
         ALTER TABLE alarm_audit_log_new RENAME TO alarm_audit_log;
         CREATE INDEX IF NOT EXISTS idx_alarm_audit_alarm_time
             ON alarm_audit_log(alarm_id, created_at);
         CREATE INDEX IF NOT EXISTS idx_alarm_audit_action_time
             ON alarm_audit_log(action, created_at);
         COMMIT;",
    )
    .inspect_err(|_| {
        let _ = conn.execute_batch("ROLLBACK;");
    })
}

/// Every column of `alarms` in its current order. The rebuild below copies the
/// ones the stored table already has and lets the rest take their defaults.
const ALARM_COLUMNS: [&str; 19] = [
    "id",
    "source_key",
    "severity",
    "value",
    "threshold",
    "message",
    "triggered_at",
    "resolved_at",
    "acknowledged_at",
    "acknowledged_by",
    "cooldown_until",
    "priority",
    "shelved_until",
    "shelved_by",
    "shelved_reason",
    "deadband",
    "state",
    "source_name",
    "alarm_type",
];

/// Puts `PRAGMA foreign_keys` back to its earlier value when dropped, whatever
/// happened in between.
struct ForeignKeysRestore<'a> {
    conn: &'a Connection,
    was_on: bool,
}

impl<'a> ForeignKeysRestore<'a> {
    /// Turns foreign key enforcement off for a table rebuild (SQLite ignores the
    /// pragma inside a transaction, so this must happen before `BEGIN`).
    fn off(conn: &'a Connection) -> rusqlite::Result<Self> {
        let was_on = conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))? != 0;
        if was_on {
            conn.execute_batch("PRAGMA foreign_keys = OFF")?;
        }
        Ok(Self { conn, was_on })
    }
}

impl Drop for ForeignKeysRestore<'_> {
    fn drop(&mut self) {
        if self.was_on
            && let Err(e) = self.conn.execute_batch("PRAGMA foreign_keys = ON")
        {
            tracing::error!("Failed to turn foreign key enforcement back on: {e}");
        }
    }
}

/// Rebuild `alarms` so its `severity` CHECK accepts `'info'`, when the stored
/// table predates that (SQLite cannot alter a CHECK in place). Returns whether a
/// rebuild ran.
///
/// This used to run on every start with `INSERT ... SELECT *` into an 18-column
/// table, which fails once `alarm_type` exists: the batch aborted after
/// `PRAGMA foreign_keys = OFF`, leaving enforcement off for the connection and a
/// stray `alarms_new` table behind. Now it checks the stored definition first,
/// copies named columns, runs in one transaction and always restores the pragma.
/// A leftover `alarms_new` from the old behaviour is dropped.
fn rebuild_alarms_for_info_severity(conn: &Connection) -> rusqlite::Result<bool> {
    conn.execute_batch("DROP TABLE IF EXISTS alarms_new")?;

    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'alarms'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if sql.is_none_or(|sql| sql.contains("'info'")) {
        return Ok(false);
    }

    let existing: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('alarms')")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let copied = ALARM_COLUMNS
        .iter()
        .filter(|column| existing.iter().any(|name| name == *column))
        .copied()
        .collect::<Vec<_>>()
        .join(", ");

    let _restore = ForeignKeysRestore::off(conn)?;
    let result = conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         CREATE TABLE alarms_new (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             source_key TEXT NOT NULL,
             severity TEXT NOT NULL CHECK(severity IN ('warning', 'critical', 'info')),
             value REAL NOT NULL,
             threshold REAL NOT NULL,
             message TEXT NOT NULL,
             triggered_at INTEGER NOT NULL,
             resolved_at INTEGER,
             acknowledged_at INTEGER,
             acknowledged_by TEXT,
             cooldown_until INTEGER,
             priority TEXT NOT NULL DEFAULT 'warning',
             shelved_until INTEGER,
             shelved_by TEXT,
             shelved_reason TEXT,
             deadband REAL NOT NULL DEFAULT 0,
             state TEXT NOT NULL DEFAULT 'active',
             source_name TEXT NOT NULL DEFAULT '',
             alarm_type TEXT NOT NULL DEFAULT 'high'
         );
         INSERT INTO alarms_new ({copied}) SELECT {copied} FROM alarms;
         DROP TABLE alarms;
         ALTER TABLE alarms_new RENAME TO alarms;
         CREATE INDEX IF NOT EXISTS idx_alarms_active ON alarms(source_key, severity, acknowledged_at);
         CREATE INDEX IF NOT EXISTS idx_alarms_triggered ON alarms(triggered_at DESC);
         COMMIT;"
    ));
    if let Err(e) = result {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    Ok(true)
}

const NOTIFICATION_CHANNELS: &str = "'email', 'webhook', 'push', 'telegram', 'whatsapp'";

/// Rebuild `notification_settings` with the current `channel_type` CHECK when
/// the stored table predates it. Rows of a channel type that is no longer
/// supported cannot satisfy the CHECK: they move to
/// `notification_settings_retired`, disabled, and one warning says so.
/// Returns the number of rows retired.
fn rebuild_notification_settings(conn: &Connection) -> rusqlite::Result<usize> {
    let sql: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'notification_settings'",
        [],
        |row| row.get(0),
    )?;
    if sql.contains("'telegram'") && sql.contains("'whatsapp'") {
        return Ok(0);
    }

    let result = (|| {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(&format!(
            "CREATE TABLE notification_settings_new (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source_key TEXT NOT NULL,
                channel_type TEXT NOT NULL CHECK(channel_type IN ({NOTIFICATION_CHANNELS})),
                config TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL
            );
            INSERT INTO notification_settings_new (id, source_key, channel_type, config, enabled, created_at)
                SELECT id, source_key, channel_type, config, enabled, created_at
                FROM notification_settings
                WHERE channel_type IN ({NOTIFICATION_CHANNELS});"
        ))?;
        let retired: usize = conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM notification_settings WHERE channel_type NOT IN ({NOTIFICATION_CHANNELS})"
            ),
            [],
            |row| row.get(0),
        )?;
        if retired > 0 {
            conn.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS notification_settings_retired (
                    id INTEGER PRIMARY KEY,
                    source_key TEXT NOT NULL,
                    channel_type TEXT NOT NULL,
                    config TEXT NOT NULL,
                    enabled INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL
                );
                INSERT OR REPLACE INTO notification_settings_retired
                    (id, source_key, channel_type, config, enabled, created_at)
                    SELECT id, source_key, channel_type, config, 0, created_at
                    FROM notification_settings
                    WHERE channel_type NOT IN ({NOTIFICATION_CHANNELS});"
            ))?;
        }
        conn.execute_batch(
            "DROP TABLE notification_settings;
            ALTER TABLE notification_settings_new RENAME TO notification_settings;
            CREATE INDEX IF NOT EXISTS idx_notification_settings_source
                ON notification_settings(source_key);
            COMMIT;",
        )?;
        Ok(retired)
    })();

    match result {
        Ok(retired) => {
            if retired > 0 {
                tracing::warn!(
                    "{retired} notification rule(s) used a channel that is no longer supported. They were disabled and moved to the notification_settings_retired table; set up Telegram or WhatsApp rules instead."
                );
            }
            Ok(retired)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hourly_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE telemetry_hourly (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id TEXT NOT NULL, metric TEXT NOT NULL, bucket_start INTEGER NOT NULL,
                avg_value REAL NOT NULL, min_value REAL NOT NULL, max_value REAL NOT NULL,
                sample_count INTEGER NOT NULL,
                UNIQUE(device_id, metric, bucket_start));",
        )
        .unwrap();
        conn
    }

    fn hourly_rows(conn: &Connection) -> Vec<(String, i64, f64, f64, f64, i64)> {
        conn.prepare(
            "SELECT metric, bucket_start, avg_value, min_value, max_value, sample_count
             FROM telemetry_hourly ORDER BY metric, bucket_start",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    #[test]
    fn millisecond_rollups_move_to_their_hour_and_merge_count_weighted() {
        let conn = hourly_db();
        // 1_791_642_387 s is inside the hour starting 1_791_640_800.
        let hour = 1_791_640_800_i64;
        conn.execute_batch(&format!(
            "INSERT INTO telemetry_hourly (device_id, metric, bucket_start, avg_value, min_value, max_value, sample_count) VALUES
                ('d', 'flow', 1791642387600, 10.0, 5.0, 20.0, 100),
                ('d', 'flow', 1791642400000,  20.0, 1.0, 30.0, 300),
                ('d', 'flow', {hour},          0.0, 0.0,  0.0, 100),
                ('d', 'level', {later},       50.0, 40.0, 60.0, 12);",
            later = hour + 7200
        ))
        .unwrap();

        assert_eq!(
            repair_millisecond_buckets(&conn, "telemetry_hourly", 3600).unwrap(),
            2
        );
        let rows = hourly_rows(&conn);
        // Both millisecond rows and the existing row for that hour become one:
        // (10*100 + 20*300 + 0*100) / 500 = 14.
        assert_eq!(rows[0], ("flow".into(), hour, 14.0, 0.0, 30.0, 500));
        // A correct row is left alone.
        assert_eq!(rows[1], ("level".into(), hour + 7200, 50.0, 40.0, 60.0, 12));
        assert_eq!(rows.len(), 2);

        // Running again changes nothing.
        assert_eq!(
            repair_millisecond_buckets(&conn, "telemetry_hourly", 3600).unwrap(),
            0
        );
        assert_eq!(hourly_rows(&conn), rows);
    }

    #[test]
    fn millisecond_rollups_with_zero_counts_keep_a_finite_average() {
        let conn = hourly_db();
        conn.execute(
            "INSERT INTO telemetry_hourly (device_id, metric, bucket_start, avg_value, min_value, max_value, sample_count)
             VALUES ('d', 'm', 1791642387600, 7.0, 7.0, 7.0, 0)",
            [],
        )
        .unwrap();
        repair_millisecond_buckets(&conn, "telemetry_hourly", 3600).unwrap();
        assert_eq!(
            hourly_rows(&conn),
            [("m".into(), 1_791_640_800, 7.0, 7.0, 7.0, 0)]
        );
    }

    const LEGACY: &str = "CREATE TABLE notification_settings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        source_key TEXT NOT NULL,
        channel_type TEXT NOT NULL CHECK(channel_type IN ('email', 'webhook', 'push')),
        config TEXT NOT NULL DEFAULT '[]',
        enabled INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX idx_notification_settings_source ON notification_settings(source_key);";

    fn legacy_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(LEGACY).unwrap();
        conn.execute_batch(
            "INSERT INTO notification_settings (id, source_key, channel_type, config, enabled, created_at) VALUES
                (1, 'a', 'email', '[\"x@y.z\"]', 1, 10),
                (7, 'b', 'webhook', '[\"https://h\"]', 0, 11);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn rebuild_keeps_rows_and_ids_and_accepts_chat_channels() {
        let conn = legacy_db();
        assert_eq!(rebuild_notification_settings(&conn).unwrap(), 0);
        let rows: Vec<(i64, String, bool)> = conn
            .prepare("SELECT id, channel_type, enabled FROM notification_settings ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i32>(2)? != 0)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            [(1, "email".into(), true), (7, "webhook".into(), false)]
        );
        for channel in ["telegram", "whatsapp"] {
            conn.execute(
                "INSERT INTO notification_settings (source_key, channel_type, config, created_at) VALUES ('', ?1, '{}', 1)",
                [channel],
            )
            .unwrap();
        }
        // Autoincrement continues after the highest migrated id.
        let max: i64 = conn
            .query_row("SELECT MAX(id) FROM notification_settings", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(max, 9);
        assert!(
            conn.execute(
                "INSERT INTO notification_settings (source_key, channel_type, config, created_at) VALUES ('', 'pager', '[]', 1)",
                [],
            )
            .is_err()
        );
        // The source index survived the rebuild.
        let idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_notification_settings_source'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx, 1);
    }

    #[test]
    fn rebuild_is_a_no_op_on_a_current_table() {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::schema::init_schema(&conn).unwrap();
        assert_eq!(rebuild_notification_settings(&conn).unwrap(), 0);
        conn.execute(
            "INSERT INTO notification_settings (source_key, channel_type, config, created_at) VALUES ('', 'telegram', '{}', 1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn retired_channel_rows_are_disabled_and_kept_aside() {
        // A database from before the CHECK existed can hold rows of a retired channel.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE notification_settings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source_key TEXT NOT NULL,
                channel_type TEXT NOT NULL,
                config TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL
            );
            INSERT INTO notification_settings (id, source_key, channel_type, config, enabled, created_at) VALUES
                (1, 'a', 'email', '[]', 1, 1),
                (2, 'a', 'pager', '[{\"to\":\"1\"}]', 1, 2);",
        )
        .unwrap();
        assert_eq!(rebuild_notification_settings(&conn).unwrap(), 1);
        let live: i64 = conn
            .query_row("SELECT COUNT(*) FROM notification_settings", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(live, 1);
        let (channel, enabled): (String, i32) = conn
            .query_row(
                "SELECT channel_type, enabled FROM notification_settings_retired WHERE id = 2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((channel.as_str(), enabled), ("pager", 0));
        // Running again changes nothing and logs nothing.
        assert_eq!(rebuild_notification_settings(&conn).unwrap(), 0);
    }

    // ── alarms rebuild ──

    fn foreign_keys(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap()
    }

    /// Every table, index and trigger definition, to compare runs.
    fn schema_snapshot(conn: &Connection) -> Vec<(String, String, Option<String>)> {
        conn.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn alarms_sql(conn: &Connection) -> String {
        conn.query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'alarms'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    const OLD_ALARMS: &str = "CREATE TABLE alarms (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        source_key TEXT NOT NULL,
        severity TEXT NOT NULL CHECK(severity IN ('warning', 'critical')),
        value REAL NOT NULL,
        threshold REAL NOT NULL,
        message TEXT NOT NULL,
        triggered_at INTEGER NOT NULL,
        resolved_at INTEGER,
        acknowledged_at INTEGER,
        acknowledged_by TEXT,
        cooldown_until INTEGER
    );
    INSERT INTO alarms (id, source_key, severity, value, threshold, message, triggered_at, resolved_at, acknowledged_at, acknowledged_by, cooldown_until)
        VALUES (3, 'tank', 'critical', 91.5, 90, 'Tank high', 1000, 1500, 1100, 'ann', 1200),
               (9, 'pump', 'warning', 12, 10, 'Pump high', 2000, NULL, NULL, NULL, NULL);";

    /// A database from before per-address lockout (schema of v0.51 main):
    /// the upgrade adds login_failures and lifts old account-wide locks once;
    /// later starts leave both alone.
    #[test]
    fn an_old_database_gets_login_failures_and_loses_account_locks_once() {
        let conn = Connection::open_in_memory().unwrap();
        super::super::init_schema(&conn).unwrap();
        conn.execute_batch(
            "DROP TABLE login_failures;
             INSERT INTO users (username, password_hash, salt, role, failed_attempts, locked_until)
                 VALUES ('ops', 'h', '', 'operator', 7, 99999999999),
                        ('eve', 'h', '', 'viewer', 3, NULL);",
        )
        .unwrap();

        super::super::init_schema(&conn).unwrap();
        let stale: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE failed_attempts != 0 OR locked_until IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale, 0, "old account-wide locks are lifted");
        conn.execute(
            "INSERT INTO login_failures (username, source, failures, window_start, locked_until)
             VALUES ('ops', '10.0.0.1', 10, 1, 99999999999)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE users SET failed_attempts = 2 WHERE username = 'eve'",
            [],
        )
        .unwrap();

        let before = schema_snapshot(&conn);
        super::super::init_schema(&conn).unwrap();
        assert_eq!(schema_snapshot(&conn), before);
        let (rows, eve): (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM login_failures),
                        (SELECT failed_attempts FROM users WHERE username = 'eve')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((rows, eve), (1, 2), "a later start changes nothing");
    }

    #[test]
    fn running_migrations_twice_is_a_no_op_and_keeps_foreign_keys_on() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(
            foreign_keys(&conn),
            1,
            "the build enforces foreign keys by default"
        );

        super::super::init_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO alarms (source_key, severity, value, threshold, message, triggered_at, alarm_type)
             VALUES ('tank', 'info', 1, 2, 'm', 5, 'low')",
            [],
        )
        .unwrap();
        let alarm = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO alarm_journal (alarm_id, event, at) VALUES (?1, 'triggered', 5)",
            [alarm],
        )
        .unwrap();
        let first = schema_snapshot(&conn);
        assert_eq!(foreign_keys(&conn), 1);

        for run in 2..=3 {
            super::super::init_schema(&conn).unwrap();
            assert_eq!(foreign_keys(&conn), 1, "foreign keys on after run {run}");
            assert_eq!(
                schema_snapshot(&conn),
                first,
                "run {run} changed the schema"
            );
        }

        let (kept, kind): (i64, String) = conn
            .query_row("SELECT COUNT(*), MAX(alarm_type) FROM alarms", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((kept, kind.as_str()), (1, "low"));
        // The journal still references the live alarms table: enforcement is on
        // and the cascade fires.
        conn.execute("DELETE FROM alarms WHERE id = ?1", [alarm])
            .unwrap();
        let journal: i64 = conn
            .query_row("SELECT COUNT(*) FROM alarm_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, 0);
    }

    #[test]
    fn an_old_alarms_table_is_upgraded_once_with_its_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(OLD_ALARMS).unwrap();
        assert!(!alarms_sql(&conn).contains("'info'"));

        super::super::init_schema(&conn).unwrap();

        assert!(alarms_sql(&conn).contains("'info'"));
        assert_eq!(foreign_keys(&conn), 1);
        let stray: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'alarms_new'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stray, 0);
        let rows: Vec<(i64, String, f64, Option<i64>, Option<String>, String, String, String)> = conn
            .prepare(
                "SELECT id, severity, value, resolved_at, acknowledged_by, priority, state, alarm_type
                 FROM alarms ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            [
                (
                    3,
                    "critical".into(),
                    91.5,
                    Some(1500),
                    Some("ann".into()),
                    "warning".into(),
                    "active".into(),
                    "high".into()
                ),
                (
                    9,
                    "warning".into(),
                    12.0,
                    None,
                    None,
                    "warning".into(),
                    "active".into(),
                    "high".into()
                ),
            ]
        );
        // 'info' is accepted now, ids continue, indexes exist.
        conn.execute(
            "INSERT INTO alarms (source_key, severity, value, threshold, message, triggered_at)
             VALUES ('x', 'info', 1, 1, 'm', 1)",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 10);
        for index in ["idx_alarms_active", "idx_alarms_triggered"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [index],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{index}");
        }

        // The second start is a no-op.
        let after_first = schema_snapshot(&conn);
        super::super::init_schema(&conn).unwrap();
        assert_eq!(schema_snapshot(&conn), after_first);
        assert_eq!(foreign_keys(&conn), 1);
    }

    #[test]
    fn an_old_table_that_already_has_alarm_type_keeps_it() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(OLD_ALARMS).unwrap();
        conn.execute_batch(
            "ALTER TABLE alarms ADD COLUMN alarm_type TEXT NOT NULL DEFAULT 'high';
             UPDATE alarms SET alarm_type = 'low' WHERE id = 9;",
        )
        .unwrap();

        super::super::init_schema(&conn).unwrap();

        let kinds: Vec<String> = conn
            .prepare("SELECT alarm_type FROM alarms ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kinds, ["high", "low"]);
        assert!(alarms_sql(&conn).contains("'info'"));
    }

    #[test]
    fn a_stray_alarms_new_from_the_old_behaviour_is_dropped() {
        let conn = Connection::open_in_memory().unwrap();
        super::super::init_schema(&conn).unwrap();
        conn.execute_batch("CREATE TABLE alarms_new (id INTEGER PRIMARY KEY)")
            .unwrap();

        super::super::init_schema(&conn).unwrap();

        let stray: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'alarms_new'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stray, 0);
    }

    #[test]
    fn a_failed_rebuild_rolls_back_and_restores_foreign_keys() {
        let conn = Connection::open_in_memory().unwrap();
        // No `message` column, which the new table requires: the copy fails.
        conn.execute_batch(
            "CREATE TABLE alarms (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 source_key TEXT NOT NULL,
                 severity TEXT NOT NULL CHECK(severity IN ('warning', 'critical')),
                 value REAL NOT NULL,
                 threshold REAL NOT NULL,
                 triggered_at INTEGER NOT NULL
             );
             INSERT INTO alarms VALUES (1, 'a', 'warning', 1, 1, 1);",
        )
        .unwrap();

        assert!(rebuild_alarms_for_info_severity(&conn).is_err());

        assert_eq!(foreign_keys(&conn), 1);
        let (rows, stray): (i64, i64) = (
            conn.query_row("SELECT COUNT(*) FROM alarms", [], |r| r.get(0))
                .unwrap(),
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'alarms_new'",
                [],
                |r| r.get(0),
            )
            .unwrap(),
        );
        assert_eq!((rows, stray), (1, 0), "the old table is untouched");
        assert!(!alarms_sql(&conn).contains("'info'"));
        assert!(conn.is_autocommit(), "no transaction left open");
    }

    #[test]
    fn the_rebuild_leaves_foreign_keys_off_when_they_were_off() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(OLD_ALARMS).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();

        assert!(rebuild_alarms_for_info_severity(&conn).unwrap());

        assert_eq!(
            foreign_keys(&conn),
            0,
            "restored to what it was, not forced on"
        );
    }
}
