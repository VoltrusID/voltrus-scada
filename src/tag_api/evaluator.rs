//! Evaluate only the tags that can have changed.
//!
//! The data broadcaster runs on every cache update. It used to copy every
//! device snapshot and evaluate every tag from scratch each time (parsing each
//! tag's config, finding its device by a linear search): at 10,000 tags about
//! 14 ms of CPU per update. The [`Evaluator`] keeps the evaluated tags between
//! updates and, per update, looks only at the tags of devices that were
//! updated since (the cache's update number of the device moved), reading the cache's
//! snapshots in place with each tag's parsed config, and rebuilds the row of
//! a tag only when its reading moved. Everything is evaluated
//! again once a second, for time-driven changes (a value going stale, a
//! generated value), and whenever the tag list changes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::models::{DataSource, DataSourceData, DeviceSnapshot, DeviceStatus};

/// How often every tag is evaluated whatever changed.
const FULL_EVERY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Evaluator {
    sources: Vec<DataSource>,
    configs: crate::alarm_eval::TagConfigs,
    thresholds: Vec<crate::alarm_eval::Thresholds>,
    /// Per tag: its cache metric and parsed config (device tags only).
    plans: Vec<Option<(String, crate::alarm_eval::TagConfig)>>,
    /// Bumped whenever the tag list changes (snapshots share their key index
    /// while it stays the same).
    generation: u64,
    /// Cache device -> indexes of its tags.
    by_device: HashMap<String, Vec<usize>>,
    /// Tags not read from a device cache entry (generated or pushed).
    others: Vec<usize>,
    /// Devices whose tags include an expression (their staleness needs the
    /// whole snapshot marked, as `DeviceCache::get_all` does).
    expressions: std::collections::HashSet<String>,
    /// Each device's update number when its tags were last evaluated.
    seen: HashMap<String, Option<u64>>,
    sensors: Vec<DataSourceData>,
    last_full: Option<Instant>,
    /// Tags whose row the last [`Self::update`] rebuilt (for measurements).
    pub last_evaluated: usize,
}

impl Evaluator {
    /// Take a (possibly) new tag list; everything is evaluated on the next
    /// update when it differs.
    pub fn set_sources(&mut self, sources: Vec<DataSource>) {
        let changed = self.configs.refresh(&sources)
            || sources.len() != self.sources.len()
            || sources
                .iter()
                .zip(&self.sources)
                .any(|(a, b)| a.id != b.id || a.warn_val != b.warn_val || a.crit_val != b.crit_val);
        if !changed && !self.sources.is_empty() {
            return;
        }
        self.by_device.clear();
        self.others.clear();
        self.expressions.clear();
        for (i, ds) in sources.iter().enumerate() {
            match self.configs.location(ds).flatten() {
                Some((device, _)) if crate::alarm_eval::is_device_source_type(&ds.source_type) => {
                    self.by_device.entry(device.clone()).or_default().push(i);
                    if self.configs.get(ds).is_some_and(|c| c.expression.is_some()) {
                        self.expressions.insert(device.clone());
                    }
                }
                _ => self.others.push(i),
            }
        }
        self.thresholds = sources
            .iter()
            .map(|ds| self.configs.thresholds(ds))
            .collect();
        self.plans = sources
            .iter()
            .map(|ds| {
                let (_, metric) = self.configs.location(ds).flatten()?;
                Some((metric.clone(), self.configs.get(ds)?.clone()))
            })
            .collect();
        self.generation += 1;
        self.sources = sources;
        self.sensors.clear();
        self.last_full = None;
    }

    pub fn has_sources(&self) -> bool {
        !self.sources.is_empty()
    }

    /// Changes whenever the tag list does.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The evaluated tags, in data-source order.
    pub fn sensors(&self) -> &[DataSourceData] {
        &self.sensors
    }

    /// Bring the evaluated tags up to date with `devices` (the cache, shared)
    /// at `now_ms`.
    pub fn update(
        &mut self,
        devices: &[Arc<DeviceSnapshot>],
        intervals: &HashMap<String, u64>,
        versions: &HashMap<String, u64>,
        now_ms: i64,
    ) {
        let full = self.sensors.len() != self.sources.len()
            || self.last_full.is_none_or(|t| t.elapsed() >= FULL_EVERY);
        if full {
            self.last_full = Some(Instant::now());
            if self.sensors.len() != self.sources.len() {
                self.sensors = self
                    .sources
                    .iter()
                    .zip(&self.thresholds)
                    .map(|(ds, t)| crate::api::tag_data(ds, crate::api::NEVER_READ, t))
                    .collect();
            }
        }
        let by_id: HashMap<&str, &DeviceSnapshot> = devices
            .iter()
            .map(|d| (d.device_id.as_str(), d.as_ref()))
            .collect();
        let mut evaluated = 0;
        let mut marked: Option<DeviceSnapshot>;
        for (device, tags) in &self.by_device {
            let snap = by_id.get(device.as_str()).copied();
            let version = snap.and(versions.get(device).copied());
            let unchanged = self.seen.get(device) == Some(&version);
            if unchanged && !full {
                continue;
            }
            self.seen.insert(device.clone(), version);
            let interval = intervals.get(device).copied();
            // An expression reads the device's other metrics: mark them stale
            // on a copy, as the full cache read does.
            let snap = match snap {
                Some(s) if interval.is_some() && self.expressions.contains(device) => {
                    let mut copy = s.clone();
                    crate::cache::mark_stale(&mut copy, interval, now_ms);
                    marked = Some(copy);
                    marked.as_ref()
                }
                other => other,
            };
            for &i in tags {
                let ds = &self.sources[i];
                let tag = snap
                    .and_then(|s| {
                        let (metric, config) = self.plans[i].as_ref()?;
                        let mut tag = crate::alarm_eval::resolve_in(s, metric, config)?;
                        if config.expression.is_none() {
                            tag.quality =
                                crate::quality::effective(tag.quality, tag.ts_ms, now_ms, interval);
                        }
                        Some(tag)
                    })
                    .unwrap_or(crate::api::NEVER_READ);
                // Only a tag whose reading moved gets a new row (its status
                // follows from the value; new limits come with set_sources).
                let cur = &self.sensors[i];
                if !full
                    && cur.value.to_bits() == tag.value.to_bits()
                    && cur.quality == tag.quality
                    && cur.ts_ms == (tag.ts_ms > 0).then_some(tag.ts_ms)
                {
                    continue;
                }
                self.sensors[i] = crate::api::tag_data(ds, tag, &self.thresholds[i]);
                evaluated += 1;
            }
        }
        let now = now_ms as f64 / 1000.0;
        for &i in &self.others {
            let ds = &self.sources[i];
            let metric = crate::api::metric_name(&ds.key, &ds.device_id);
            let snap = by_id
                .get(ds.device_id.as_str())
                .copied()
                .filter(|s| s.status == DeviceStatus::Online);
            let tag = crate::api::synthetic_value(ds, metric, snap, now.floor());
            self.sensors[i] = crate::api::tag_data(ds, tag, &self.thresholds[i]);
            evaluated += 1;
        }
        self.last_evaluated = evaluated;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::DeviceCache;

    fn ds(
        id: i64,
        key: &str,
        source_type: &str,
        device: &str,
        config: &str,
        warn: f64,
    ) -> DataSource {
        DataSource {
            id,
            key: key.into(),
            name: key.into(),
            unit: String::new(),
            color: String::new(),
            min_val: 0.0,
            max_val: 100.0,
            warn_val: warn,
            crit_val: 0.0,
            base_val: 50.0,
            sort_order: id,
            decimals: 1,
            source_type: source_type.into(),
            source_config: config.into(),
            device_id: device.into(),
            equipment_id: None,
            chart_type: String::new(),
            path: None,
            on_delay_secs: 0,
            off_delay_secs: 0,
        }
    }

    fn same(a: &[DataSourceData], b: &[DataSourceData]) {
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b) {
            assert_eq!(x.key, y.key);
            assert!(
                x.value.to_bits() == y.value.to_bits() || (x.value.is_nan() && y.value.is_nan()),
                "{} {} {}",
                x.key,
                x.value,
                y.value
            );
            assert_eq!(
                (x.quality, &x.status, x.ts_ms),
                (y.quality, &y.status, y.ts_ms),
                "{}",
                x.key
            );
        }
    }

    /// The evaluator gives what the full evaluation gives, on every kind of
    /// tag, and evaluates only the updated device's tags in between.
    #[tokio::test]
    async fn matches_the_full_evaluation_and_skips_unchanged_devices() {
        let sources = vec![
            ds(1, "plc.temp", "modbus", "plc", "{}", 80.0),
            ds(
                2,
                "plc.calc",
                "modbus",
                "plc",
                r#"{"expression":"temp * 2"}"#,
                0.0,
            ),
            ds(3, "speed", "opcua", "7", "{}", 0.0),
            ds(
                4,
                "line_oee",
                crate::alarm_eval::INTERNAL,
                crate::internal_tags::DEVICE,
                "{}",
                0.0,
            ),
            ds(5, "demo", "random_walk", "sim", "{}", 0.0),
            ds(6, "missing", "opcua", "9", "{}", 0.0),
        ];
        let cache = DeviceCache::new();
        cache
            .update("plc", [("temp".to_string(), 85.0)].into(), false)
            .await;
        cache.register_poll_interval("plc", 1000).await;
        cache
            .update("opcua_7", [("speed".to_string(), 12.0)].into(), false)
            .await;
        crate::internal_tags::apply(&cache, "line_oee", 87.5, crate::timeutil::now_millis()).await;

        let mut ev = Evaluator::default();
        ev.set_sources(sources.clone());
        let now = crate::timeutil::now_millis();
        let (devices, intervals) = cache.get_all_shared().await;
        ev.update(&devices, &intervals, &cache.versions(), now);
        let full =
            crate::api::evaluate_tags(&sources, &cache.get_all_at(now).await, (now / 1000) as f64);
        // The generated tag depends on the time only; compare the others.
        same(&ev.sensors()[..4], &full[..4]);
        same(&ev.sensors()[5..], &full[5..]);
        assert_eq!(ev.sensors()[0].status, "warning");
        assert_eq!(ev.sensors()[3].value, 87.5);

        // One device updates: only its tags (and the generated one) are evaluated.
        cache
            .update("opcua_7", [("speed".to_string(), 13.0)].into(), false)
            .await;
        let (devices, intervals) = cache.get_all_shared().await;
        ev.update(
            &devices,
            &intervals,
            &cache.versions(),
            crate::timeutil::now_millis(),
        );
        // speed, and the generated tag if its value moved with the clock.
        assert!(
            (1..=2).contains(&ev.last_evaluated),
            "{}",
            ev.last_evaluated
        );
        assert_eq!(ev.sensors()[2].value, 13.0);

        // Much later, with no update: a full pass marks the polled values stale.
        let later = now + 60_000;
        ev.last_full = None;
        let (devices, intervals) = cache.get_all_shared().await;
        ev.update(&devices, &intervals, &cache.versions(), later);
        let full = crate::api::evaluate_tags(
            &sources,
            &cache.get_all_at(later).await,
            (later / 1000) as f64,
        );
        same(&ev.sensors()[..4], &full[..4]);
        assert_eq!(
            ev.sensors()[0].quality,
            crate::quality::Quality::UncertainStale
        );
    }
}
