//! Limit alarm evaluation, run by the persistence loop after each historian
//! write (every `persist_interval_secs`).
//!
//! Every device tag's condition is worked out on every pass, from its config
//! parsed once ([`TagConfigs`]) and its cached value, which costs no database
//! access. The database is asked only about tags where something can happen:
//! a tag over a limit (has an alarm of that severity been raised, is it in
//! cooldown), a tag with an open alarm (may it clear), or a tag with an on or
//! off delay running. A tag inside its limits with no open alarm and no delay
//! pending is left alone: for it, evaluation has nothing to do.

use std::collections::{HashMap, HashSet};

use crate::alarm_eval::TagConfigs;
use crate::models::{DataSource, DeviceSnapshot};
use crate::notification::email::EmailNotifier;
use crate::storage::Storage;
use crate::ws_manager::WsManager;

/// What alarm evaluation keeps from one pass to the next.
#[derive(Default)]
pub struct AlarmCycle {
    /// ISA-18.2 on/off delay state per source key. Starts empty on startup
    /// and recomputes from the current value: no stale pendings survive a
    /// restart.
    delays: HashMap<String, crate::alarm_delay::DelayState>,
    /// Per alarm id: since when the value has been inside a changed limit,
    /// for tags with an off delay (see alarm_eval::stale_alarms).
    changed_limit_inside: HashMap<i64, i64>,
}

impl AlarmCycle {
    /// Whether `key` has an on or off delay running.
    fn delay_pending(&self, key: &str) -> bool {
        self.delays
            .get(key)
            .is_some_and(|s| s.pending_since.is_some() || s.clear_pending_since.is_some())
    }

    /// One evaluation pass over `sources` with the values in `snapshots`.
    pub async fn evaluate(
        &mut self,
        storage: &Storage,
        sources: &[DataSource],
        configs: &TagConfigs,
        snapshots: &[DeviceSnapshot],
        ws_manager: &WsManager,
        email_notifier: &Option<EmailNotifier>,
    ) {
        // Alarms whose limit was removed or moved past the value, or whose tag
        // was deleted, clear now: normal evaluation below only clears an alarm
        // once the value is back inside the limit it was raised on, which may
        // never happen.
        clear_stale_alarms(
            storage,
            sources,
            snapshots,
            ws_manager,
            &mut self.changed_limit_inside,
        )
        .await;
        // Tags with an open alarm, read after the stale ones were cleared.
        // None when the read fails: then every tag is checked, as before. An
        // alarm raised elsewhere during this pass is looked at on the next one.
        let open_alarm_keys: Option<HashSet<String>> =
            storage.unresolved_limit_alarm_keys().await.ok();
        let by_device: HashMap<&str, &DeviceSnapshot> = snapshots
            .iter()
            .map(|snap| (snap.device_id.as_str(), snap))
            .collect();
        for source in sources {
            // Only real device tags raise alarms, and only on a good value: a
            // value that is missing, bad or stale leaves the tag's alarms as
            // they are rather than raising or clearing them on a number that
            // does not describe the process.
            if !crate::alarm_eval::is_device_source_type(&source.source_type) {
                continue;
            }
            let Some(value) = crate::alarm_eval::alarmable(configs.resolve(source, &by_device))
            else {
                continue;
            };
            let thresholds = configs.thresholds(source);
            let deadband = thresholds.deadband;
            let cond = thresholds.condition(value);
            let has_open = open_alarm_keys
                .as_ref()
                .is_none_or(|keys| keys.contains(&source.key));
            // Inside the limits with no open alarm and no delay running: the
            // branch below would clear nothing and resolve nothing.
            if cond.is_none() && !has_open && !self.delay_pending(&source.key) {
                continue;
            }

            // ISA-18.2 on/off delays (seconds) from the source's threshold
            // config. 0 keeps the immediate behavior.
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
                    // ISA-18.2 on delay: the raised condition must persist for
                    // on_delay seconds before the alarm fires. While suppressed
                    // by an existing alarm or cooldown, a fresh delay starts
                    // after it resolves. The condition being back also restarts
                    // any off delay.
                    let may_fire = match self.delays.get_mut(&source.key) {
                        Some(state) => crate::alarm_delay::raised(
                            state,
                            !has_unresolved && !in_cooldown,
                            on_delay,
                            now,
                        ),
                        None if on_delay > 0 => crate::alarm_delay::raised(
                            self.delays.entry(source.key.clone()).or_default(),
                            !has_unresolved && !in_cooldown,
                            on_delay,
                            now,
                        ),
                        None => !has_unresolved && !in_cooldown,
                    };
                    if may_fire {
                        raise(
                            storage,
                            source,
                            (severity, threshold, alarm_type),
                            value,
                            deadband,
                            ws_manager,
                            email_notifier,
                        )
                        .await;
                    }
                }
                None => {
                    // Blip: the raised condition dropped before the on delay
                    // elapsed: clear the pending, it never fires.
                    if on_delay > 0
                        && let Some(state) = self.delays.get_mut(&source.key)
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
                            let state = self.delays.entry(source.key.clone()).or_default();
                            crate::alarm_delay::update_delay(state, false, 0, off_delay, now)
                                == crate::alarm_delay::DelayTransition::Resolve
                        } else {
                            // Nothing to resolve; also drop any stale clear
                            // pending from a restart.
                            if let Some(state) = self.delays.get_mut(&source.key) {
                                state.clear_pending_since = None;
                            }
                            false
                        }
                    } else {
                        true
                    };
                    if resolve_now
                        && has_open
                        && let Ok(resolved) = storage
                            .resolve_active_alarms(&source.key, Some(value))
                            .await
                    {
                        ws_manager.broadcast_alarm_updates("resolved", None, &resolved);
                    }
                }
            }
        }
    }
}

/// Store a new limit alarm, push it to clients and send its notifications.
async fn raise(
    storage: &Storage,
    source: &DataSource,
    (severity, threshold, alarm_type): (&'static str, f64, &'static str),
    value: f64,
    deadband: f64,
    ws_manager: &WsManager,
    email_notifier: &Option<EmailNotifier>,
) {
    let msg = crate::alarm_eval::alarm_message(source, severity, alarm_type, value, threshold);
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
            ws_manager.broadcast_alarm(crate::ws_types::ServerMessage::Alarm {
                alarm_id,
                tag_id: source.key.clone(),
                severity: severity.to_string(),
                message: msg,
                value,
                ts: alarm.triggered_at,
            });
            tokio::spawn(async move {
                crate::notification::dispatch_alarm_notifications(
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

/// Resolve the active limit alarms whose condition the tag no longer has
/// (see [`crate::alarm_eval::stale_alarms`]) and push the change to clients.
async fn clear_stale_alarms(
    storage: &Storage,
    sources: &[DataSource],
    snapshots: &[DeviceSnapshot],
    ws_manager: &WsManager,
    changed_limit_inside: &mut HashMap<i64, i64>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DeviceStatus;

    /// Modbus tag `tank` on device `plc`: warning at 80, critical at 90.
    fn tank(on_delay_secs: i64, off_delay_secs: i64) -> DataSource {
        let mut ds: DataSource = serde_json::from_value(serde_json::json!({
            "id": 1, "key": "tank", "name": "Tank", "unit": "%", "color": "",
            "min_val": 0.0, "max_val": 100.0, "warn_val": 80.0, "crit_val": 90.0,
            "base_val": 50.0, "sort_order": 0, "decimals": 1,
            "source_type": "modbus", "source_config": "{}",
            "device_id": "plc", "equipment_id": null, "chart_type": "sparkline",
            "path": null
        }))
        .unwrap();
        ds.on_delay_secs = on_delay_secs;
        ds.off_delay_secs = off_delay_secs;
        ds
    }

    fn plc(value: f64) -> Vec<DeviceSnapshot> {
        vec![DeviceSnapshot {
            device_id: "plc".into(),
            status: DeviceStatus::Online,
            timestamp: 1,
            metrics: HashMap::from([("tank".to_string(), value)]),
            simulated: false,
            protocol: None,
            ts_ms: 1000,
            quality: HashMap::new(),
            metric_ts_ms: HashMap::new(),
            quality_detail: Default::default(),
        }]
    }

    struct Pass {
        storage: Storage,
        ws: WsManager,
        cycle: AlarmCycle,
        configs: TagConfigs,
        sources: Vec<DataSource>,
    }

    impl Pass {
        fn new(tag: DataSource) -> Self {
            let sources = vec![tag];
            let mut configs = TagConfigs::default();
            configs.refresh(&sources);
            Self {
                storage: Storage::new_in_memory().unwrap(),
                ws: WsManager::new(),
                cycle: AlarmCycle::default(),
                configs,
                sources,
            }
        }

        async fn run(&mut self, value: f64) {
            self.cycle
                .evaluate(
                    &self.storage,
                    &self.sources,
                    &self.configs,
                    &plc(value),
                    &self.ws,
                    &None,
                )
                .await;
        }

        async fn open(&self) -> Vec<String> {
            let mut keys: Vec<String> = self
                .storage
                .unresolved_limit_alarm_keys()
                .await
                .unwrap()
                .into_iter()
                .collect();
            keys.sort();
            keys
        }

        async fn raised(&self) -> usize {
            self.storage
                .list_unresolved_limit_alarms()
                .await
                .unwrap()
                .len()
        }
    }

    #[tokio::test]
    async fn an_alarm_raises_once_and_clears_when_the_value_is_back_to_normal() {
        let mut pass = Pass::new(tank(0, 0));
        pass.run(50.0).await;
        assert!(pass.open().await.is_empty());
        pass.run(95.0).await;
        assert_eq!(pass.open().await, ["tank"]);
        // The value does not change: no second alarm.
        pass.run(95.0).await;
        assert_eq!(pass.raised().await, 1);
        // Back inside the limits: the alarm clears.
        pass.run(50.0).await;
        assert!(pass.open().await.is_empty());
        // And a value that stays normal leaves it so.
        pass.run(50.0).await;
        assert!(pass.open().await.is_empty());
    }

    #[tokio::test]
    async fn an_alarm_raised_elsewhere_on_a_normal_tag_clears_on_the_next_pass() {
        let mut pass = Pass::new(tank(0, 0));
        pass.run(50.0).await;
        pass.storage
            .create_alarm_with_type("tank", "critical", 95.0, 90.0, "m", 0.0, "high")
            .await
            .unwrap();
        // The value did not change since the last pass, but there is now an
        // open alarm to clear.
        pass.run(50.0).await;
        assert!(pass.open().await.is_empty());
    }

    #[tokio::test]
    async fn an_unchanged_value_over_the_limit_fires_once_its_on_delay_is_over() {
        let mut pass = Pass::new(tank(1, 0));
        pass.run(95.0).await;
        assert!(pass.open().await.is_empty(), "on delay pending");
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        pass.run(95.0).await;
        assert_eq!(pass.open().await, ["tank"]);
    }

    #[tokio::test]
    async fn an_unchanged_normal_value_clears_once_its_off_delay_is_over() {
        let mut pass = Pass::new(tank(0, 1));
        pass.run(95.0).await;
        assert_eq!(pass.open().await, ["tank"]);
        pass.run(50.0).await;
        assert_eq!(pass.open().await, ["tank"], "off delay pending");
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        pass.run(50.0).await;
        assert!(pass.open().await.is_empty());
    }

    #[tokio::test]
    async fn a_limit_lowered_under_an_unchanged_value_raises_an_alarm() {
        let mut pass = Pass::new(tank(0, 0));
        pass.run(70.0).await;
        assert!(pass.open().await.is_empty());
        pass.sources[0].warn_val = 60.0;
        pass.configs.refresh(&pass.sources);
        pass.run(70.0).await;
        assert_eq!(pass.open().await, ["tank"]);
    }
}
