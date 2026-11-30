use crate::api::{self, AppState};
use crate::cache::DeviceCache;
use crate::edition::{Extension, StartContext};
use crate::models::DeviceStatus;
use crate::poller_manager::PollerManager;
use crate::storage::Storage;
use crate::{
    cli, command_queue, config, health, network, notification, oee, retention, widget_sdk,
};
use axum::serve::ListenerExt;
use std::sync::Arc;

fn run_watchdog() {
    tracing_subscriber::fmt::init();
    tracing::info!("Voltrus watchdog process started");

    let rt = tokio::runtime::Runtime::new().expect("Failed to create runtime");
    rt.block_on(async {
        let mut failures = 0u32;
        let max_failures = 3u32;
        let max_restarts = 5u32;
        let mut restarts = 0u32;
        let cooldown = std::time::Duration::from_secs(30);

        let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));

        loop {
            interval.tick().await;

            let healthy = matches!(
                reqwest::get("http://localhost:8080/api/v1/health").await,
                Ok(resp) if resp.status().is_success()
            );

            if healthy {
                failures = 0;
                continue;
            }

            failures += 1;
            tracing::warn!("Health check failed ({}/{})", failures, max_failures);

            if failures >= max_failures && restarts < max_restarts {
                tracing::warn!(
                    "Restarting Voltrus main process (attempt {}/{})",
                    restarts + 1,
                    max_restarts
                );

                #[cfg(unix)]
                {
                    let _ = std::process::Command::new("pkill")
                        .args(["-f", "voltrus"])
                        .output();
                }

                tokio::time::sleep(std::time::Duration::from_secs(2)).await;

                let exe = std::env::current_exe().expect("Cannot find executable");
                match std::process::Command::new(exe).spawn() {
                    Ok(child) => {
                        tracing::info!("Started Voltrus process (PID: {:?})", child.id());
                        restarts += 1;
                        failures = 0;
                        tokio::time::sleep(cooldown).await;
                    }
                    Err(e) => {
                        tracing::error!("Failed to start Voltrus: {}", e);
                    }
                }
            }
        }
    });
}

/// Start the server (or handle a CLI subcommand) with the given edition hooks.
///
/// The `voltrus` binary passes [`crate::edition::Community`]. Call this from
/// your own `main` to run the core with an add-on edition.
pub async fn run(ext: Arc<dyn Extension>) -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();

    // `voltrus service run` logs to the station's log file, so it sets up
    // tracing itself.
    if args.get(1).map(String::as_str) == Some("service")
        && args.get(2).map(String::as_str) == Some("run")
    {
        let dir = crate::station::dir_arg(&args[3..])?;
        return exit_once_stopped(crate::service::run(ext, &dir).await);
    }

    init_tracing(None)?;

    if args.contains(&"--watchdog".to_string()) {
        run_watchdog();
        return Ok(());
    }

    if cli::handle_cli(&args, ext.as_ref()).await {
        return Ok(());
    }

    let config_path = args.get(1).map(|s| s.as_str()).unwrap_or("config.yaml");
    let shutdown = shutdown_signal();
    exit_once_stopped(serve(ext, config_path, shutdown, None).await)
}

/// After a clean stop the data is saved and the connections are closed, but
/// background work that never ends on its own (the MQTT broker's blocking
/// task) would keep the runtime, and so the process, from exiting; launchd
/// would then kill it and count a failed exit. So the process exits here.
fn exit_once_stopped(result: anyhow::Result<()>) -> anyhow::Result<()> {
    result?;
    std::process::exit(0)
}

/// Install the global tracing subscriber: stderr, or `log_file` (appended,
/// without colours) when the server runs as a service.
pub(crate) fn init_tracing(log_file: Option<&std::path::Path>) -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::from_default_env().add_directive("info".parse()?);
    match log_file {
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
        Some(path) => {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| anyhow::anyhow!("Cannot open log file {}: {e}", path.display()))?;
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .init();
        }
    }
    Ok(())
}

/// Resolves on the first request to stop the process: SIGTERM or Ctrl-C on
/// unix; Ctrl-C, Ctrl-Break, console close or system shutdown on Windows.
///
/// The listeners are registered when this is called, not when the future is
/// first polled, so a stop request during server startup is not lost (and on
/// unix does not kill the process outright).
pub(crate) fn shutdown_signal() -> impl Future<Output = ()> + Send + 'static {
    // Each signal has its own listener type in tokio; all have `recv`.
    macro_rules! listen {
        ($name:literal, $listener:expr) => {{
            let listener = $listener;
            async move {
                match listener {
                    Ok(mut listener) => {
                        listener.recv().await;
                    }
                    Err(e) => {
                        tracing::warn!("Cannot listen for {}: {e}", $name);
                        std::future::pending::<()>().await;
                    }
                }
            }
        }};
    }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let terminate = listen!("SIGTERM", signal(SignalKind::terminate()));
        let interrupt = listen!("Ctrl-C", signal(SignalKind::interrupt()));
        async move {
            tokio::select! {
                () = terminate => tracing::info!("Received SIGTERM"),
                () = interrupt => tracing::info!("Received Ctrl-C"),
            }
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let ctrl_c = listen!("Ctrl-C", windows::ctrl_c());
        let ctrl_break = listen!("Ctrl-Break", windows::ctrl_break());
        let close = listen!("console close", windows::ctrl_close());
        let shutdown = listen!("system shutdown", windows::ctrl_shutdown());
        async move {
            tokio::select! {
                () = ctrl_c => tracing::info!("Received Ctrl-C"),
                () = ctrl_break => tracing::info!("Received Ctrl-Break"),
                () = close => tracing::info!("Console closed"),
                () = shutdown => tracing::info!("System shutting down"),
            }
        }
    }
}

/// How long connections get to finish after a shutdown request.
const DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Run the server from `config_path` until `shutdown` resolves, then stop
/// accepting connections and give open ones up to 3 s to finish. `ready`, if
/// given, fires once the listener is bound.
pub(crate) async fn serve(
    ext: Arc<dyn Extension>,
    config_path: &str,
    shutdown: impl Future<Output = ()> + Send + 'static,
    ready: Option<tokio::sync::oneshot::Sender<()>>,
) -> anyhow::Result<()> {
    let app_config = config::load_config(config_path)?;
    crate::security::outbound::set_policy(app_config.outbound_http);
    crate::security::set_trusted_proxy(app_config.trusted_proxy.clone());

    tracing::info!(
        "Loaded config: {} devices in YAML, port {}",
        app_config.devices.len(),
        app_config.server_port
    );

    let cache = DeviceCache::new();
    let ws_manager = Arc::new(crate::ws_manager::WsManager::new());
    let cache = cache.with_ws_manager(ws_manager.clone());
    let storage =
        Storage::new_with_key(&app_config.db_path, app_config.db_encryption_key.as_deref())?;
    let cache = cache.with_storage(storage.clone());
    match storage.flag_interrupted_ai_applies().await {
        Ok(0) => {}
        Ok(n) => tracing::warn!(
            "{n} AI proposal(s) were being applied when the server stopped; marked failed, check them in the AI copilot"
        ),
        Err(e) => tracing::error!("Could not check for interrupted AI proposal applies: {e:#}"),
    }
    let license_status = {
        let status = ext.resolve_license(&storage).await;
        let start = ext
            .resolve_node_role(&app_config, &storage, &status)
            .await?;
        crate::node_role::set(start.active, start.passive_polling);
        if !start.active {
            tracing::warn!("Starting as the passive node of a redundant pair");
        }
        Arc::new(std::sync::RwLock::new(status))
    };
    tracing::info!("Edition: {}", ext.name());
    crate::edition::install(ext.clone());

    // SMTP settings, shared by the settings API and the flow engine's notify nodes.
    let smtp_config = Arc::new(tokio::sync::RwLock::new(app_config.smtp.clone()));

    // FlowEngine (lazy: only spawns when enabled flows exist)
    let flow_engine = {
        let engine = crate::flow_engine::engine::FlowEngine::new(storage.clone(), cache.clone())
            .with_smtp(smtp_config.clone())
            .with_ws_manager(ws_manager.clone());
        let mut has_enabled_flows = false;
        if let Ok(flows) = storage.list_flows().await {
            for flow in &flows {
                if flow.enabled {
                    match crate::flow_engine::engine::Flow::from_db(flow) {
                        Ok(engine_flow) => {
                            engine.add_flow(engine_flow).await;
                            has_enabled_flows = true;
                        }
                        Err(e) => {
                            tracing::warn!("Flow {} is not valid, skipping it: {}", flow.id, e);
                        }
                    }
                }
            }
        }
        engine.spawn().await;
        tracing::info!(
            seeded_flows = has_enabled_flows,
            "FlowEngine started (runtime-added flows are picked up live)"
        );
        Some(Arc::new(engine))
    };

    // Auto-seed on startup if no admin user exists
    storage.seed_database(&app_config.devices).await?;

    // Migrate YAML devices to DB (one-time)
    if !storage.is_yaml_migrated().await? && !app_config.devices.is_empty() {
        storage.import_yaml_devices(&app_config.devices).await?;
        storage.mark_yaml_migrated().await?;
        tracing::info!(
            "Migrated {} devices from YAML to database",
            app_config.devices.len()
        );
    }

    // Load device configs from DB and start pollers. The passive node of a
    // redundant pair starts none: its peer owns the devices until it takes over.
    let network_manager = network::NetworkManager::new(app_config.networks.clone());
    let poller_manager =
        PollerManager::new(cache.clone(), storage.clone(), network_manager.clone());
    if crate::node_role::polls_devices() {
        match poller_manager.start_all_enabled().await {
            Ok(started) => tracing::info!("Started {started} device poller(s)"),
            Err(e) => tracing::warn!("Failed to start device pollers: {e:#}"),
        }
    } else {
        tracing::info!("Passive node: device pollers start when this node takes over");
    }

    // Build optional email notifier from SMTP config
    let email_notifier = match &app_config.smtp {
        Some(smtp_cfg) => match notification::email::EmailNotifier::new(smtp_cfg) {
            Ok(notifier) => {
                tracing::info!(
                    "Email notifier initialized (from: {})",
                    smtp_cfg.from_address
                );
                Some(notifier)
            }
            Err(e) => {
                tracing::warn!("Failed to initialize email notifier: {}", e);
                None
            }
        },
        None => None,
    };

    // Spawn persistence task. A message on `flush_tx` asks for one last
    // cycle at shutdown; the task answers once the samples are written.
    let (flush_tx, mut flush_rx) =
        tokio::sync::mpsc::channel::<tokio::sync::oneshot::Sender<()>>(1);
    {
        let cache = cache.clone();
        let storage = storage.clone();
        let email_notifier = email_notifier.clone();
        let alarm_ws_manager = ws_manager.clone();
        let interval = app_config.persist_interval_secs;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval));
            // ISA-18.2 on/off delay state per source key. Starts empty on
            // startup and recomputes from the current value — no stale
            // pendings survive a restart.
            let mut alarm_delays: std::collections::HashMap<
                String,
                crate::alarm_delay::DelayState,
            > = std::collections::HashMap::new();
            // Per alarm id: since when the value has been inside a changed
            // limit, for tags with an off delay (see alarm_eval::stale_alarms).
            let mut changed_limit_inside: std::collections::HashMap<i64, i64> =
                std::collections::HashMap::new();
            let mut history_filter = crate::deadband::HistoryFilter::new();
            let mut tag_changes = crate::notification::TagChangeTracker::default();
            let tag_change_queue = crate::notification::TagChangeQueue::start(
                storage.clone(),
                crate::notification::TAG_CHANGE_QUEUE_CAPACITY,
                crate::notification::TAG_CHANGE_WORKERS,
            );
            loop {
                let flush_ack = tokio::select! {
                    _ = ticker.tick() => None,
                    ack = flush_rx.recv() => ack,
                };
                // The passive node of a redundant pair never stores samples or
                // raises alarms: the active node does, and replication feeds this one.
                if !crate::node_role::is_active() {
                    if let Some(ack) = flush_ack {
                        let _ = ack.send(());
                        return;
                    }
                    continue;
                }
                let snapshots = cache.get_all().await;
                if snapshots.is_empty() {
                    if let Some(ack) = flush_ack {
                        let _ = ack.send(());
                        return;
                    }
                    continue;
                }
                let mut records = Vec::new();
                for snap in &snapshots {
                    for (metric, value) in &snap.metrics {
                        // A bad value has no number worth keeping and a stale one
                        // was stored when it was read; history shows a gap.
                        let quality = snap.quality_of(metric);
                        if quality.is_bad() || quality == crate::quality::Quality::UncertainStale {
                            continue;
                        }
                        records.push((
                            snap.device_id.clone(),
                            snap.timestamp,
                            metric.clone(),
                            *value,
                        ));
                    }
                }
                // Per-tag history deadband (see deadband.rs): the tag list is
                // read once per cycle and shared with alarm evaluation below.
                let sources = storage.list_data_sources(None).await;
                if let Ok(sources) = &sources {
                    history_filter.set_rules(
                        sources
                            .iter()
                            .filter_map(|source| {
                                let cfg = serde_json::from_str::<serde_json::Value>(
                                    &source.source_config,
                                )
                                .ok()?;
                                let rule = crate::deadband::HistoryRule::from_source_config(&cfg)?;
                                Some((crate::alarm_eval::cache_ref(source), rule))
                            })
                            .collect(),
                    );
                }
                let records = history_filter.filter(records);
                if let Err(e) = storage.insert_batch(&records).await {
                    history_filter.reset();
                    tracing::error!("Persistence error: {e}");
                }
                if let Some(ack) = flush_ack {
                    tracing::info!("Final persistence pass wrote {} sample(s)", records.len());
                    let _ = ack.send(());
                    return;
                }

                // Evaluate alarm thresholds
                if let Ok(sources) = sources {
                    // Alarms whose limit was removed or moved past the value, or
                    // whose tag was deleted, clear now: normal evaluation below
                    // only clears an alarm once the value is back inside the
                    // limit it was raised on, which may never happen.
                    clear_stale_alarms(
                        &storage,
                        &sources,
                        &snapshots,
                        &alarm_ws_manager,
                        &mut changed_limit_inside,
                    )
                    .await;
                    // Tags with an open alarm, read after the stale ones were
                    // cleared. None when the read fails: then every tag is
                    // checked, as before. An alarm raised elsewhere during this
                    // pass is looked at on the next one.
                    let open_alarm_keys = storage.unresolved_limit_alarm_keys().await.ok();
                    for source in &sources {
                        // Only real device tags raise alarms, and only on a good
                        // value: a value that is missing, bad or stale leaves the
                        // tag's alarms as they are rather than raising or clearing
                        // them on a number that does not describe the process.
                        if !crate::alarm_eval::is_device_source_type(&source.source_type) {
                            continue;
                        }
                        let Some(value) = crate::alarm_eval::alarmable(crate::alarm_eval::resolve(
                            source, &snapshots,
                        )) else {
                            continue;
                        };
                        let thresholds = crate::alarm_eval::Thresholds::of(source);
                        let deadband = thresholds.deadband;
                        let cond = thresholds.condition(value);

                        // ISA-18.2 on/off delays (seconds) from the source's
                        // threshold config. 0 keeps the immediate behavior.
                        let now = crate::timeutil::now_secs();
                        let on_delay = source.on_delay_secs.max(0);
                        let off_delay = source.off_delay_secs.max(0);

                        match cond {
                            Some((severity, threshold, alarm_type)) => {
                                // Non-repeating: suppress while an unresolved alarm of this
                                // severity exists or while in cooldown.
                                let has_unresolved = storage
                                    .has_unresolved_alarm(&source.key, severity)
                                    .await
                                    .unwrap_or(false);
                                let in_cooldown = storage
                                    .is_in_cooldown(&source.key, severity)
                                    .await
                                    .unwrap_or(false);
                                // ISA-18.2 on delay: the raised condition must persist
                                // for on_delay seconds before the alarm fires. While
                                // suppressed by an existing alarm or cooldown, a fresh
                                // delay starts after it resolves. The condition being
                                // back also restarts any off delay.
                                let may_fire = match alarm_delays.get_mut(&source.key) {
                                    Some(state) => crate::alarm_delay::raised(
                                        state,
                                        !has_unresolved && !in_cooldown,
                                        on_delay,
                                        now,
                                    ),
                                    None if on_delay > 0 => crate::alarm_delay::raised(
                                        alarm_delays.entry(source.key.clone()).or_default(),
                                        !has_unresolved && !in_cooldown,
                                        on_delay,
                                        now,
                                    ),
                                    None => !has_unresolved && !in_cooldown,
                                };
                                if may_fire {
                                    let msg = crate::alarm_eval::alarm_message(
                                        source, severity, alarm_type, value, threshold,
                                    );
                                    match storage
                                        .create_alarm_with_type(
                                            &source.key,
                                            severity,
                                            value,
                                            threshold,
                                            &msg,
                                            deadband,
                                            alarm_type,
                                        )
                                        .await
                                    {
                                        Ok(alarm_id) => {
                                            let notif_storage = storage.clone();
                                            let notif_notifier = email_notifier.clone();
                                            let alarm = crate::models::Alarm {
                                                id: alarm_id,
                                                source_key: source.key.clone(),
                                                source_name: source.name.clone(),
                                                severity: severity.to_string(),
                                                priority: severity.to_string(),
                                                value,
                                                threshold,
                                                message: msg.clone(),
                                                triggered_at: crate::timeutil::now_secs(),
                                                resolved_at: None,
                                                acknowledged_at: None,
                                                acknowledged_by: None,
                                                cooldown_until: None,
                                                shelved_until: None,
                                                shelved_by: None,
                                                shelved_reason: None,
                                                deadband,
                                                state: "active".to_string(),
                                                alarm_type: alarm_type.to_string(),
                                            };
                                            // Broadcast alarm via WebSocket
                                            alarm_ws_manager.broadcast_alarm(
                                                crate::ws_types::ServerMessage::Alarm {
                                                    alarm_id,
                                                    tag_id: source.key.clone(),
                                                    severity: severity.to_string(),
                                                    message: msg,
                                                    value,
                                                    ts: alarm.triggered_at,
                                                },
                                            );
                                            tokio::spawn(async move {
                                                notification::dispatch_alarm_notifications(
                                                    notif_storage,
                                                    &alarm,
                                                    notif_notifier,
                                                )
                                                .await;
                                            });
                                        }
                                        Err(e) => tracing::error!("Failed to create alarm: {}", e),
                                    }
                                }
                            }
                            None => {
                                // Blip: the raised condition dropped before the on
                                // delay elapsed — clear the pending, it never fires.
                                if on_delay > 0
                                    && let Some(state) = alarm_delays.get_mut(&source.key)
                                {
                                    state.pending_since = None;
                                }
                                // ISA-18.2 off delay: with off_delay > 0 an active alarm
                                // stays raised until the normal condition persists that
                                // long. With off_delay = 0 resolve immediately with
                                // direction-aware deadband hysteresis (unchanged).
                                let resolve_now = if off_delay > 0 {
                                    let any_active = storage
                                        .has_any_unresolved_alarm(&source.key)
                                        .await
                                        .unwrap_or(false);
                                    if any_active {
                                        let state =
                                            alarm_delays.entry(source.key.clone()).or_default();
                                        crate::alarm_delay::update_delay(
                                            state, false, 0, off_delay, now,
                                        ) == crate::alarm_delay::DelayTransition::Resolve
                                    } else {
                                        // Nothing to resolve; also drop any stale
                                        // clear pending from a restart.
                                        if let Some(state) = alarm_delays.get_mut(&source.key) {
                                            state.clear_pending_since = None;
                                        }
                                        false
                                    }
                                } else {
                                    true
                                };
                                let has_open = open_alarm_keys
                                    .as_ref()
                                    .is_none_or(|keys| keys.contains(&source.key));
                                if resolve_now
                                    && has_open
                                    && let Ok(resolved) = storage
                                        .resolve_active_alarms(&source.key, Some(value))
                                        .await
                                {
                                    alarm_ws_manager
                                        .broadcast_alarm_updates("resolved", None, &resolved);
                                }
                            }
                        }
                    }
                }

                // ── Outbound webhooks: tag_change events (v0.39.0) ──
                // Dispatch tag_change webhooks for the latest data.
                // We do this after persistence + alarm evaluation, not on every
                // tick — outbound webhooks get the latest snapshot values.
                // Webhooks are loaded once per cycle and fire only for tags
                // whose value or quality changed since the last one sent.
                let webhooks = storage
                    .get_outbound_webhooks_for_event("tag_change")
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!("Failed to load outbound webhooks: {e}");
                        Vec::new()
                    });
                if !webhooks.is_empty() {
                    let mut queue_full = 0usize;
                    let present: std::collections::HashSet<&str> =
                        snapshots.iter().map(|s| s.device_id.as_str()).collect();
                    tag_changes.retain_devices(&present);
                    for snap in &snapshots {
                        if snap.status != DeviceStatus::Online {
                            continue;
                        }
                        for (metric, value) in &snap.metrics {
                            let quality = snap.quality_of(metric);
                            if !tag_changes.changed(&snap.device_id, metric, *value, quality) {
                                continue;
                            }
                            let payload = serde_json::json!({
                                "event": "tag_change",
                                "device_id": snap.device_id,
                                "metric": metric,
                                "value": value,
                                "timestamp": snap.timestamp,
                                "status": "online",
                                "quality": quality,
                            });
                            // Recorded only once queued: a change the full
                            // queue refused is offered again next cycle.
                            if tag_change_queue.enqueue(&webhooks, payload) {
                                tag_changes.record(&snap.device_id, metric, *value, quality);
                            } else {
                                queue_full += 1;
                            }
                        }
                    }
                    if queue_full > 0 {
                        tracing::warn!(
                            "tag_change webhook queue full: {queue_full} change(s) wait for the next cycle"
                        );
                    }
                }
            }
        });
    }

    // A deploy key a crashed git sync left behind goes now.
    crate::design_git::cleanup_stale_keys(&crate::design_git::data_dir(&storage));
    // Designer version history: squash and prune the change log daily.
    tokio::spawn(crate::storage::design_history::run_maintenance_task(
        storage.clone(),
    ));

    // Spawn retention task
    {
        let storage = storage.clone();
        let retention_config = app_config.retention.clone();
        let retention_license = license_status.clone();
        tokio::spawn(async move {
            retention::run_retention_task(storage, retention_config, retention_license).await;
        });
        tracing::info!("Data retention/compression task started");
    }

    // Spawn alarm auto-unshelf task
    {
        let storage = storage.clone();
        let unshelf_ws_manager = ws_manager.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                interval.tick().await;
                if !crate::node_role::is_active() {
                    continue;
                }
                match storage.auto_unshelf_expired_alarms().await {
                    Ok(unshelved) => {
                        unshelf_ws_manager.broadcast_alarm_updates("unshelved", None, &unshelved);
                    }
                    Err(e) => tracing::warn!("Auto-unshelf task failed: {}", e),
                }
            }
        });
    }

    // Spawn egress scheduler
    {
        let egress_storage = storage.clone();
        tokio::spawn(crate::integration::egress::run_egress_scheduler(
            egress_storage,
        ));
        tracing::info!("Data egress scheduler started");
    }

    // Spawn OEE monitor
    {
        let oee_cache = cache.clone();
        let oee_storage = storage.clone();
        tokio::spawn(async move {
            oee::run_oee_monitor(oee_cache, oee_storage).await;
        });
        tracing::info!("OEE monitor started");
    }

    // Shared Modbus connection pool (used by both command queue and direct writes)
    #[cfg(feature = "modbus")]
    let modbus_pool = std::sync::Arc::new(
        crate::modbus::ModbusPool::new()
            .with_network_manager(network_manager.clone())
            .with_traffic(cache.traffic().clone()),
    );

    // Spawn command queue processor
    #[cfg(feature = "modbus")]
    let queue =
        command_queue::CommandQueue::new(storage.clone(), cache.clone(), modbus_pool.clone())
            .with_ws_manager(ws_manager.clone());
    #[cfg(not(feature = "modbus"))]
    let queue = command_queue::CommandQueue::new(storage.clone(), cache.clone())
        .with_ws_manager(ws_manager.clone());
    // Optional handle so the command queue can publish MQTT writes once the
    // embedded broker starts (broker init runs after the queue is spawned).
    #[cfg(feature = "mqtt-broker")]
    let queue_broker_handle = queue.mqtt_broker_handle();
    tokio::spawn(async move {
        queue.run().await;
    });
    tracing::info!("Command queue processor started");

    let auth_secret = match &app_config.auth_secret {
        Some(secret) => {
            anyhow::ensure!(
                secret.len() >= 16,
                "auth_secret must be at least 16 characters"
            );
            secret.clone()
        }
        None => {
            use rand::Rng;
            let secret: String = rand::rng()
                .sample_iter(&rand::distr::Alphanumeric)
                .take(32)
                .map(char::from)
                .collect();
            tracing::warn!(
                "auth_secret not set in config — generated a random secret. Set auth_secret in config.yaml for persistent sessions."
            );
            secret
        }
    };

    match crate::ai_copilot::key_store::migrate_plaintext(&storage, &auth_secret).await {
        Ok(true) => tracing::info!("Encrypted the stored AI copilot API key"),
        Ok(false) => {}
        Err(e) => tracing::warn!("Could not encrypt the stored AI copilot API key: {e}"),
    }

    let login_rate_limiter = crate::security::LoginRateLimiter::new();
    let global_rate_limiter = crate::security::GlobalRateLimiter::new();
    let intrusion_detector = crate::security::IntrusionDetector::new();

    // Periodic cleanup of rate limiter entries to prevent unbounded memory growth
    {
        let login_rl = login_rate_limiter.clone();
        let global_rl = global_rate_limiter.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(120));
            loop {
                interval.tick().await;
                login_rl.cleanup();
                global_rl.cleanup();
            }
        });
    }

    let (audit_logger, audit_rx) = crate::security::AuditLogger::new();
    crate::security::AuditLogger::spawn_writer(storage.clone(), audit_rx);
    let shutdown_audit = audit_logger.clone();

    // Initialize MQTT broker
    #[cfg(feature = "mqtt-broker")]
    let mqtt_broker_state = {
        {
            let broker_state = crate::mqtt_broker::MqttBrokerState::new();
            let mqtt_cfg = &app_config.mqtt_broker;

            if mqtt_cfg.enabled {
                {
                    let mut cfg = broker_state.config.write().await;
                    *cfg = Some(mqtt_cfg.clone());
                }

                match crate::mqtt_broker::start_broker(broker_state.clone(), mqtt_cfg.clone()).await
                {
                    Ok(()) => {
                        tracing::info!(
                            "Embedded MQTT broker auto-started on port {}",
                            mqtt_cfg.port
                        );
                    }
                    Err(e) => {
                        tracing::warn!("Failed to auto-start MQTT broker: {}", e);
                    }
                }
            }

            Some(broker_state)
        }
    };
    // Hand the running broker to the command queue so MQTT command writes can publish.
    #[cfg(feature = "mqtt-broker")]
    if let Some(broker) = mqtt_broker_state.as_ref() {
        *queue_broker_handle.write().await = Some(broker.clone());
        tracing::info!("Command queue connected to MQTT broker for writes");
    }

    #[cfg(not(feature = "mqtt-broker"))]
    let mqtt_broker_state: Option<()> = None;

    // Feed the embedded MQTT broker's message stream into the flow engine so
    // flows with MQTT triggers fire on broker messages (BLE bridge / gateway /
    // sensors publishing to the broker). No-op without the `mqtt-broker` feature.
    #[cfg(feature = "mqtt-broker")]
    if let (Some(engine), Some(broker)) = (flow_engine.as_ref(), mqtt_broker_state.as_ref()) {
        engine.set_broker_tracker(broker.topic_tracker.clone());
        tracing::info!("FlowEngine subscribed to MQTT broker event stream");
    }

    // Initialize health monitor and HA state
    let health_monitor = Arc::new(health::watchdog::HealthMonitor::new(
        app_config.watchdog.clone(),
    ));
    {
        let storage_check = {
            let storage = storage.clone();
            move || match storage.conn_health() {
                true => Ok("ok".to_string()),
                false => Err("connection unhealthy".to_string()),
            }
        };
        health_monitor
            .register("storage", Box::new(storage_check))
            .await;
    }
    if app_config.watchdog.enabled {
        health_monitor.start();
        tracing::info!(
            "Health monitor started (interval: {}s)",
            app_config.watchdog.health_check_interval_secs
        );
    }

    // A catalog URL in the config file is the device template catalog setting.
    if let Some(url) = app_config
        .device_templates
        .catalog_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        match crate::device_templates::catalog::validate_url(url) {
            Ok(()) => {
                storage
                    .upsert_setting(crate::device_templates::catalog::SETTING_CATALOG_URL, url)
                    .await?;
            }
            Err(e) => tracing::warn!("Ignoring device_templates.catalog_url: {e}"),
        }
    }

    // Let the add-on edition start its own background work before the server listens.
    ext.start(StartContext {
        config: app_config.clone(),
        config_path: config_path.to_string(),
        storage: storage.clone(),
        cache: cache.clone(),
        ws_manager: ws_manager.clone(),
        poller_manager: poller_manager.clone(),
        license_status: license_status.clone(),
        email_notifier: email_notifier.clone(),
    })
    .await?;

    let public_demo = api::shared_accounts::PublicDemo::from_config(&app_config);
    api::shared_accounts::check_no_shared_admins(&storage, &public_demo).await?;

    let state = AppState {
        cache: cache.clone(),
        storage: storage.clone(),
        poller_manager,
        started_at: std::time::Instant::now(),
        auth_secret,
        cors_origin: app_config.cors_origin.clone(),
        cookie_secure: app_config.cookie_secure,
        public_demo: Arc::new(public_demo),
        retention_config: app_config.retention.clone(),
        flow_engine,
        login_rate_limiter,
        global_rate_limiter,
        audit_logger,
        mcp_guard: Arc::new(crate::security::McpGuard::new(app_config.mcp.clone())),
        intrusion_detector,
        license_status,
        ext: ext.clone(),
        smtp_config,
        config_path: config_path.to_string(),
        ws_manager: ws_manager.clone(),
        collab: Default::default(),
        mqtt_broker_state,
        network_manager: network_manager.clone(),
        health_monitor,
        widget_registry: widget_sdk::WidgetRegistry::new(std::path::PathBuf::from(
            "voltrus/widgets",
        )),
        #[cfg(feature = "modbus")]
        modbus_pool,
    };

    api::stream::spawn_data_broadcaster(cache.clone(), storage.clone(), Some(ws_manager.clone()));
    let state_for_shutdown = state.clone();
    // Alarm pushes to paired phones, through the relay the edition registers.
    crate::mobile::spawn_dispatcher(
        storage.clone(),
        ws_manager.clone(),
        state.license_status.clone(),
    );
    let app = api::create_router(state);
    // The push relay connector (an add-on) forwards phone requests through it.
    crate::edition::set_app_router(app.clone());
    api::ui::log_source().await;

    let addr = format!("{}:{}", app_config.server_host, app_config.server_port);
    tracing::info!("Server listening on {addr}");

    let listener = bind_listener(&addr).await?;
    if let Some(ready) = ready {
        let _ = ready.send(());
    }

    // Once `shutdown` resolves the samples read since the last persistence pass
    // and the queued audit entries are saved, then the server stops accepting;
    // open connections (live-data WebSockets never end on their own) get
    // DRAIN_TIMEOUT to finish.
    let (draining_tx, draining_rx) = tokio::sync::oneshot::channel::<()>();
    let collab_state = state_for_shutdown;
    let shutdown = async move {
        shutdown.await;
        tracing::info!("Shutting down, saving data...");
        // Designer edits not yet written to the draft rows
        // (docs/collaboration.md): no more are taken from here (clients keep
        // what is refused and send it to the next session), then what the
        // sessions hold is written.
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            collab_state.collab.shutdown(&collab_state),
        )
        .await;
        flush_before_exit(
            &flush_tx,
            &shutdown_audit,
            std::time::Duration::from_secs(5),
        )
        .await;
        tracing::info!("Draining connections...");
        let _ = draining_tx.send(());
    };
    let drain_deadline = async move {
        match draining_rx.await {
            Ok(()) => tokio::time::sleep(DRAIN_TIMEOUT).await,
            Err(_) => std::future::pending().await,
        }
    };

    // `serve(listener, router)` runs `Router::clone().with_state(())` for every accepted
    // connection, which deep-copies the whole route table (every route's layer stack
    // and its `AppState`): ~14 MB held for as long as the connection stays open.
    // The make-service form hands each connection a cheap `Arc` clone of the router,
    // and records the peer address as `ConnectInfo` for `security::client_ip`.
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .into_future();
    tokio::select! {
        result = server => result?,
        () = drain_deadline => tracing::info!("Drain timeout, closing remaining connections"),
    }

    tracing::info!("Server shutdown complete");
    Ok(())
}

/// Resolve the active limit alarms whose condition the tag no longer has
/// (see [`crate::alarm_eval::stale_alarms`]) and push the change to clients.
async fn clear_stale_alarms(
    storage: &Storage,
    sources: &[crate::models::DataSource],
    snapshots: &[crate::models::DeviceSnapshot],
    ws_manager: &crate::ws_manager::WsManager,
    changed_limit_inside: &mut std::collections::HashMap<i64, i64>,
) {
    let active = match storage.list_unresolved_limit_alarms().await {
        Ok(active) if !active.is_empty() => active,
        Ok(_) => {
            changed_limit_inside.clear();
            return;
        }
        Err(e) => {
            tracing::warn!("Could not list active limit alarms: {e:#}");
            return;
        }
    };
    let stale = crate::alarm_eval::stale_alarms(
        &active,
        sources,
        snapshots,
        changed_limit_inside,
        crate::timeutil::now_secs(),
    );
    if stale.is_empty() {
        return;
    }
    match storage.resolve_stale_alarms(&stale).await {
        Ok(resolved) => {
            for s in &stale {
                tracing::info!("Alarm {} resolved: {}", s.alarm_id, s.message);
            }
            ws_manager.broadcast_alarm_updates("resolved", None, &resolved);
        }
        Err(e) => tracing::error!("Could not resolve stale alarms: {e:#}"),
    }
}

/// Before exiting: one last persistence pass for the samples read since the
/// previous one, then let the audit writer store what is queued. Bounded by
/// `limit` so a stuck database cannot hold the process up.
async fn flush_before_exit(
    flush_tx: &tokio::sync::mpsc::Sender<tokio::sync::oneshot::Sender<()>>,
    audit: &crate::security::AuditLogger,
    limit: std::time::Duration,
) {
    let deadline = tokio::time::Instant::now() + limit;
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    let persisted = async {
        flush_tx.send(ack_tx).await.ok()?;
        ack_rx.await.ok()
    };
    if tokio::time::timeout_at(deadline, persisted).await.is_err() {
        tracing::warn!("Final persistence pass did not finish in time");
    }
    while audit.queued() > 0 {
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!("{} audit event(s) not written before exit", audit.queued());
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Listen on `addr`, with TCP_NODELAY on every accepted socket: live-data frames are
/// small and sent right after a request or response, so Nagle's algorithm plus the
/// browser's delayed ACK would hold them back by tens of milliseconds.
async fn bind_listener(
    addr: &str,
) -> anyhow::Result<axum::serve::TapIo<tokio::net::TcpListener, fn(&mut tokio::net::TcpStream)>> {
    Ok(tokio::net::TcpListener::bind(addr)
        .await?
        .tap_io(set_nodelay as fn(&mut tokio::net::TcpStream)))
}

fn set_nodelay(tcp_stream: &mut tokio::net::TcpStream) {
    if let Err(err) = tcp_stream.set_nodelay(true) {
        tracing::debug!("failed to set TCP_NODELAY on accepted socket: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::serve::Listener;

    #[tokio::test]
    async fn shutdown_waits_for_the_final_persistence_pass() {
        let (flush_tx, mut flush_rx) =
            tokio::sync::mpsc::channel::<tokio::sync::oneshot::Sender<()>>(1);
        let written = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w = written.clone();
        tokio::spawn(async move {
            let ack = flush_rx.recv().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            w.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = ack.send(());
        });
        let (audit, _rx) = crate::security::AuditLogger::new();
        flush_before_exit(&flush_tx, &audit, std::time::Duration::from_secs(5)).await;
        assert!(written.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn shutdown_flush_is_bounded() {
        // Nobody answers the flush and the audit queue is never read.
        let (flush_tx, _flush_rx) = tokio::sync::mpsc::channel(1);
        let (audit, _rx) = crate::security::AuditLogger::new();
        audit.log(crate::security::AuditEvent {
            action: "test".into(),
            username: "u".into(),
            resource: "r".into(),
            details: None,
        });
        assert_eq!(audit.queued(), 1);
        let started = std::time::Instant::now();
        flush_before_exit(&flush_tx, &audit, std::time::Duration::from_millis(200)).await;
        let took = started.elapsed();
        assert!(took >= std::time::Duration::from_millis(200));
        assert!(took < std::time::Duration::from_secs(2));
    }

    #[tokio::test]
    async fn accepted_sockets_have_tcp_nodelay() {
        let mut listener = bind_listener("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client =
            tokio::spawn(async move { tokio::net::TcpStream::connect(addr).await.unwrap() });
        let (accepted, _) = listener.accept().await;
        assert!(
            accepted.nodelay().unwrap(),
            "the server side of the connection must not use Nagle"
        );
        client.await.unwrap();
    }
}
