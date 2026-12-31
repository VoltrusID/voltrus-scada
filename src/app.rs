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

/// `voltrus --watchdog [CONFIG]`: run the server as a child process and
/// restart it when `GET /api/v1/health/live` on the configured port fails three
/// times in a row (at most five restarts). It only ever stops its own child.
/// On a machine with systemd or Kubernetes, prefer their restart policy and
/// liveness probe; this is for hosts without a supervisor.
fn run_watchdog(args: &[String]) {
    tracing::info!("Voltrus watchdog process started");
    let config_path = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_else(|| "config.yaml".to_string());
    let port = config::load_config(&config_path)
        .map(|c| c.server_port)
        .unwrap_or(3000);
    let url = format!("http://127.0.0.1:{port}/api/v1/health/live");
    let exe = std::env::current_exe().expect("Cannot find executable");
    let start =
        |exe: &std::path::Path| match std::process::Command::new(exe).arg(&config_path).spawn() {
            Ok(child) => {
                tracing::info!("Started Voltrus (PID {})", child.id());
                Some(child)
            }
            Err(e) => {
                tracing::error!("Failed to start Voltrus: {e}");
                None
            }
        };

    let rt = tokio::runtime::Runtime::new().expect("Failed to create runtime");
    rt.block_on(async {
        let max_failures = 3u32;
        let max_restarts = 5u32;
        let (mut failures, mut restarts) = (0u32, 0u32);
        let cooldown = std::time::Duration::from_secs(30);
        let mut child = start(&exe);
        tokio::time::sleep(cooldown).await;
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
        loop {
            interval.tick().await;
            let healthy = matches!(
                reqwest::get(&url).await,
                Ok(resp) if resp.status().is_success()
            );
            if healthy {
                failures = 0;
                continue;
            }
            failures += 1;
            tracing::warn!("Health check failed ({failures}/{max_failures}): {url}");
            if failures < max_failures || restarts >= max_restarts {
                continue;
            }
            tracing::warn!(
                "Restarting Voltrus (attempt {}/{max_restarts})",
                restarts + 1
            );
            if let Some(mut old) = child.take() {
                let _ = old.kill();
                let _ = old.wait();
            }
            child = start(&exe);
            restarts += 1;
            failures = 0;
            tokio::time::sleep(cooldown).await;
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

    // A driver child process (crate::driver_host): stdout carries its data, so
    // it logs to stderr, which the server passes through to its own log.
    if args.get(1).map(String::as_str) == Some("driver-host") {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .try_init();
        crate::driver_host::run_child_process().await;
        std::process::exit(0);
    }

    // The client commands (docs/cli.md) talk to a running server: their
    // output is for people and scripts, so only warnings are logged.
    if crate::remote::handles(&args) {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
            )
            .try_init();
        std::process::exit(crate::remote::run(&args).await);
    }

    init_tracing(None)?;

    if args.contains(&"--watchdog".to_string()) {
        run_watchdog(&args);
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
    crate::api::live::configure(crate::api::live::Settings::from_config(
        &app_config.custom_ui,
        app_config.project_dir.as_deref(),
    ));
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
    // Telecontrol drivers record every event here (src/events.rs).
    crate::events::spawn_writer(storage.clone());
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
        PollerManager::new(cache.clone(), storage.clone(), network_manager.clone())
            .with_simulated_devices(app_config.simulate_devices)
            .with_driver_isolation(&app_config.driver_isolation);
    if app_config.simulate_devices {
        tracing::warn!("simulate_devices is on: Modbus devices are simulated, not polled");
    }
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
        let history_buffer_max_rows = app_config.history_buffer_max_rows;
        let spool_path = app_config
            .historian_spool
            .then(|| crate::history_buffer::spool_path(storage.db_path()))
            .flatten();
        let spool_sync = app_config.historian_spool_sync;
        tokio::spawn(async move {
            // Samples a crash left in the spool, that the database does not
            // have yet, are written by the first pass, ahead of its own.
            let mut history_buffer = match &spool_path {
                Some(path) => {
                    let mut buf = crate::history_buffer::HistoryBuffer::with_spool(
                        path,
                        spool_sync,
                        history_buffer_max_rows,
                    );
                    if let Some(id) = buf.spool_id().map(str::to_string) {
                        match storage.spool_mark(&id).await {
                            Ok(mark) => {
                                let restored = buf.restore(mark);
                                if restored > 0 {
                                    tracing::warn!(
                                        "Historian: {restored} sample(s) from before the last stop were not in the database; writing them now"
                                    );
                                }
                            }
                            Err(e) => {
                                tracing::error!(
                                    "Historian spool mark unreadable ({e:#}); its samples may be written twice"
                                );
                                buf.restore(0);
                            }
                        }
                    }
                    buf
                }
                None => crate::history_buffer::HistoryBuffer::new(history_buffer_max_rows),
            };
            let mut last_drop_log: Option<std::time::Instant> = None;
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval));
            let mut alarms = crate::alarm_cycle::AlarmCycle::with_spool(&storage).await;
            let mut tag_configs = crate::alarm_eval::TagConfigs::default();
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
                    // No device has reported yet: still write what the spool
                    // brought back from before the restart.
                    if !history_buffer.is_empty() {
                        let outcome = history_buffer
                            .write(Vec::new(), |rows, mark| {
                                let storage = storage.clone();
                                async move { storage.insert_batch_marked(&rows, mark).await }
                            })
                            .await;
                        if let Some(e) = &outcome.error {
                            tracing::error!(
                                "Persistence error: {e}; {} sample(s) queued for the next pass",
                                outcome.queued
                            );
                        }
                    }
                    if let Some(ack) = flush_ack {
                        let _ = ack.send(());
                        return;
                    }
                    continue;
                }
                // The tag list is read once per pass and shared with alarm
                // evaluation below; each tag's config is parsed again only
                // when it changed.
                let sources = storage.list_data_sources(None).await;
                if let Ok(sources) = &sources
                    && tag_configs.refresh(sources)
                {
                    // Per-tag history deadband (see deadband.rs).
                    history_filter.set_rules(tag_configs.history_rules(sources));
                }
                // Only the readings that are new since the last pass (and
                // tags with a heartbeat) are offered to the historian.
                // A failed write keeps its rows in the store-and-forward queue
                // (crate::history_buffer); the next pass writes them first.
                let records = history_filter.select(&snapshots);
                let had_backlog = !history_buffer.is_empty();
                let outcome = history_buffer
                    .write(records, |rows, mark| {
                        let storage = storage.clone();
                        async move { storage.insert_batch_marked(&rows, mark).await }
                    })
                    .await;
                crate::storage::set_writes_failing(outcome.error.is_some());
                if let Some(e) = &outcome.error {
                    tracing::error!(
                        "Persistence error: {e}; {} sample(s) queued for the next pass",
                        outcome.queued
                    );
                } else if had_backlog {
                    tracing::info!(
                        "Historian writes again: wrote {} sample(s), including the queued ones",
                        outcome.written
                    );
                }
                if outcome.dropped > 0
                    && last_drop_log
                        .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60))
                {
                    last_drop_log = Some(std::time::Instant::now());
                    tracing::error!(
                        "Historian queue full ({history_buffer_max_rows} rows): dropped the {} oldest sample(s); {} dropped since start",
                        outcome.dropped,
                        crate::history_buffer::stats().dropped_rows
                    );
                }
                if let Some(ack) = flush_ack {
                    tracing::info!(
                        "Final persistence pass wrote {} sample(s){}",
                        outcome.written,
                        if outcome.queued > 0 {
                            format!(", {} could not be written", outcome.queued)
                        } else {
                            String::new()
                        }
                    );
                    let _ = ack.send(());
                    return;
                }

                if let Ok(sources) = sources {
                    alarms
                        .evaluate(
                            &storage,
                            &sources,
                            &tag_configs,
                            &snapshots,
                            &alarm_ws_manager,
                            &email_notifier,
                        )
                        .await;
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

    // MQTT publisher to an external broker (unified namespace), beside the live path.
    crate::mqtt_publisher::start(
        app_config.mqtt_publisher.as_ref(),
        storage.clone(),
        ws_manager.clone(),
    );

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
        history_guard: Arc::new(crate::security::HistoryGuard::new(
            app_config.history.clone(),
        )),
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
    // Scripts that subscribe to tags run as services (docs/scripting.md).
    // Internal tags: their last values into the cache (and again on a takeover).
    crate::internal_tags::spawn(storage.clone(), cache.clone());
    crate::script_service::spawn(storage.clone(), cache.clone(), ws_manager.clone());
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
    // TCP_NODELAY on every accepted socket: live-data frames are small and sent
    // right after a request or response, so Nagle's algorithm plus the browser's
    // delayed ACK would hold them back by tens of milliseconds.
    let listener =
        crate::tls_listener::bind(&addr, app_config.tls.as_ref(), &app_config.db_path).await?;
    let scheme = if app_config.tls.is_some() {
        crate::tls_listener::mark_serving();
        "https"
    } else {
        "http"
    };
    tracing::info!("Server listening on {scheme}://{addr}");

    if let Some(ready) = ready {
        let _ = ready.send(());
    }

    // Once `shutdown` resolves the samples read since the last persistence pass
    // and the queued audit entries are saved, then the server stops accepting;
    // open connections (live-data WebSockets never end on their own) get
    // DRAIN_TIMEOUT to finish.
    let (draining_tx, draining_rx) = tokio::sync::oneshot::channel::<()>();
    let collab_state = state_for_shutdown;
    let shutdown_delay = crate::lifecycle::shutdown_delay(app_config.shutdown_delay_ms);
    let shutdown = async move {
        shutdown.await;
        begin_drain(shutdown_delay).await;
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
        // The tap is what gives the peer address for any listener.
        listener.tap_io(|_| {}),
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

/// First step of a stop: readiness answers 503 at once, so a Service or load
/// balancer stops routing here, while the server keeps serving for `delay`.
/// Then every live WebSocket is asked to reconnect (close 1012), and clients
/// come back through the load balancer to a node that still runs.
async fn begin_drain(delay: std::time::Duration) {
    crate::lifecycle::begin_draining();
    if !delay.is_zero() {
        tracing::info!(
            "Still serving for {} ms while load balancers stop routing here",
            delay.as_millis()
        );
        tokio::time::sleep(delay).await;
    }
    crate::lifecycle::request_reconnect("server stopping");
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
    async fn drain_turns_readiness_off_first_and_asks_clients_to_reconnect_after_the_delay() {
        let _guard = crate::lifecycle::TEST_LOCK.lock().await;
        crate::lifecycle::reset_for_tests();
        let reconnect = crate::lifecycle::subscribe_reconnect();
        let delay = std::time::Duration::from_millis(300);
        let drain = tokio::spawn(begin_drain(delay));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(crate::lifecycle::is_draining(), "readiness off at once");
        assert!(
            !reconnect.has_changed().unwrap(),
            "clients keep their connection during the delay"
        );
        drain.await.unwrap();
        assert!(
            reconnect.has_changed().unwrap(),
            "then they are asked to reconnect"
        );
        crate::lifecycle::reset_for_tests();
    }

    #[tokio::test]
    async fn accepted_sockets_have_tcp_nodelay() {
        let mut listener = crate::tls_listener::bind("127.0.0.1:0", None, "")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let client =
            tokio::spawn(async move { tokio::net::TcpStream::connect(addr).await.unwrap() });
        let (accepted, _) = listener.accept().await;
        let crate::tls_listener::Stream::Plain(accepted) = accepted else {
            panic!("plain without a tls block");
        };
        assert!(
            accepted.nodelay().unwrap(),
            "the server side of the connection must not use Nagle"
        );
        client.await.unwrap();
    }
}
