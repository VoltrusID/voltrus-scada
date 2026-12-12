//! Write-path filtering for the historian.
//!
//! The persistence loop hands every cached sample to [`HistoryFilter`] before
//! it reaches the database. A tag opts in with keys in its `source_config`:
//!
//! ```json
//! { "history_deadband": 0.5, "history_deadband_type": "absolute",
//!   "history_max_interval_secs": 300 }
//! ```
//!
//! * `history_deadband` stores a new sample only when it differs from the last
//!   *stored* sample by more than this much (`0` stores every change).
//! * `history_deadband_type` is `"absolute"` (engineering units, the default)
//!   or `"percent"` (percent of the last stored value).
//! * `history_max_interval_secs` stores a sample at least this often even when
//!   nothing changed, so a flat line still has points and a gap in the trend
//!   always means "no data" rather than "no change".
//!
//! * `history_enabled: false` stores nothing for the tag: it is live only
//!   (alarms, screens and the tag API still see every value). It wins over
//!   the keys above.
//!
//! Tags without `history_deadband` are stored as before, with one exception
//! that applies to every tag: a sample identical to the last stored one in
//! both timestamp and value (the persistence loop re-reads the cache of a
//! device that stopped answering) is dropped.
//!
//! [`HistoryFilter::select`] is what the persistence loop calls: it offers
//! the filter only the readings that are new since the previous pass (value,
//! quality or the tag's own read time changed), plus every reading of a tag
//! with a heartbeat, so the cost of a pass follows the number of changes, not
//! the number of tags. A polled tag is read again on every poll, so its
//! reading is new on every pass, as before. A tag of a report-by-exception
//! source (an OPC UA subscription) that reported nothing is not stored again
//! with another tag's timestamp.

use std::collections::HashMap;

use crate::models::DeviceSnapshot;
use crate::quality::Quality;

/// `(device_id, timestamp, metric, value)`, the row shape of `Storage::insert_batch`.
pub type Record = (String, i64, String, f64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeadbandKind {
    Absolute,
    Percent,
    /// `history_enabled: false`: nothing is stored.
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryRule {
    pub kind: DeadbandKind,
    pub deadband: f64,
    pub max_interval_secs: Option<i64>,
}

impl HistoryRule {
    /// Read the rule from a tag's `source_config`. `None` when the tag has no
    /// `history_deadband` (or one that is negative or not a number) and does
    /// not switch history off.
    pub fn from_source_config(config: &serde_json::Value) -> Option<Self> {
        if config.get("history_enabled").and_then(|v| v.as_bool()) == Some(false) {
            return Some(Self {
                kind: DeadbandKind::Off,
                deadband: 0.0,
                max_interval_secs: None,
            });
        }
        let deadband = config.get("history_deadband")?.as_f64()?;
        if !deadband.is_finite() || deadband < 0.0 {
            return None;
        }
        let kind = match config
            .get("history_deadband_type")
            .and_then(|v| v.as_str())
            .unwrap_or("absolute")
        {
            "percent" => DeadbandKind::Percent,
            _ => DeadbandKind::Absolute,
        };
        let max_interval_secs = config
            .get("history_max_interval_secs")
            .and_then(|v| v.as_i64())
            .filter(|&s| s > 0);
        Some(Self {
            kind,
            deadband,
            max_interval_secs,
        })
    }

    fn threshold(&self, last_stored: f64) -> f64 {
        match self.kind {
            DeadbandKind::Absolute => self.deadband,
            DeadbandKind::Percent => self.deadband / 100.0 * last_stored.abs(),
            DeadbandKind::Off => f64::INFINITY,
        }
    }
}

/// A tag's reading as one persistence pass saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    value_bits: u64,
    quality: Quality,
    ts_ms: i64,
}

/// What the filter keeps per tag.
#[derive(Default)]
struct TagState {
    /// Timestamp and value of the last sample let through.
    stored: Option<(i64, f64)>,
    /// The reading of the previous pass, for [`HistoryFilter::select`].
    seen: Option<Seen>,
}

/// Per device id, per metric: looked up by `&str`, so a pass allocates
/// nothing for a tag it has seen before.
type ByTag<T> = HashMap<String, HashMap<String, T>>;

fn get<'a, T>(map: &'a ByTag<T>, device: &str, metric: &str) -> Option<&'a T> {
    map.get(device)?.get(metric)
}

fn get_mut<'a, T: Default>(map: &'a mut ByTag<T>, device: &str, metric: &str) -> &'a mut T {
    if !map.contains_key(device) {
        map.insert(device.to_owned(), HashMap::new());
    }
    let tags = map.get_mut(device).expect("inserted above");
    if !tags.contains_key(metric) {
        tags.insert(metric.to_owned(), T::default());
    }
    tags.get_mut(metric).expect("inserted above")
}

#[derive(Default)]
pub struct HistoryFilter {
    rules: ByTag<HistoryRule>,
    tags: ByTag<TagState>,
}

impl HistoryFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the rule set (called whenever the tag list changed).
    /// Tags that lost their rule are forgotten.
    pub fn set_rules(&mut self, rules: HashMap<(String, String), HistoryRule>) {
        self.rules.clear();
        for ((device, metric), rule) in rules {
            self.rules.entry(device).or_default().insert(metric, rule);
        }
    }

    /// Forget what was last stored and seen. Called when a batch failed to
    /// reach the database, so the next cycle offers every reading again and
    /// compares against nothing instead of against samples that were never
    /// saved.
    pub fn reset(&mut self) {
        self.tags.clear();
    }

    /// Keep the records that should be stored, in order.
    pub fn filter(&mut self, records: Vec<Record>) -> Vec<Record> {
        records
            .into_iter()
            .filter(|(device, ts, metric, value)| self.offer(device, *ts, metric, *value))
            .collect()
    }

    /// Whether the sample `(ts, value)` of a tag should be stored; if so it
    /// becomes the tag's last stored sample.
    fn offer(&mut self, device: &str, ts: i64, metric: &str, value: f64) -> bool {
        let rule = get(&self.rules, device, metric).copied();
        if rule.is_some_and(|r| r.kind == DeadbandKind::Off) {
            return false;
        }
        let state = get_mut(&mut self.tags, device, metric);
        let store = match state.stored {
            None => true,
            Some((last_ts, last_value)) => {
                let repeat = ts == last_ts && value.to_bits() == last_value.to_bits();
                if repeat {
                    false
                } else if let Some(rule) = rule {
                    value.is_nan()
                        || last_value.is_nan()
                        || (value - last_value).abs() > rule.threshold(last_value)
                        || rule
                            .max_interval_secs
                            .is_some_and(|max| ts.saturating_sub(last_ts) >= max)
                } else {
                    true
                }
            }
        };
        if store {
            state.stored = Some((ts, value));
        }
        store
    }

    /// The records of one persistence pass over `snapshots`: each tag whose
    /// reading is new since the previous pass (its value, quality or own
    /// read time changed) and each tag with a heartbeat
    /// (`history_max_interval_secs`) is offered to the filter, stamped with
    /// its device's update time as before; the others cannot pass the filter
    /// unchanged and are skipped without being looked at again. Bad and
    /// stale readings are never stored: history shows a gap there.
    pub fn select(&mut self, snapshots: &[DeviceSnapshot]) -> Vec<Record> {
        let mut records = Vec::new();
        for snap in snapshots {
            for (metric, &value) in &snap.metrics {
                let quality = snap.quality_of(metric);
                let reading = Seen {
                    value_bits: value.to_bits(),
                    quality,
                    ts_ms: snap.metric_ts(metric),
                };
                let state = get_mut(&mut self.tags, &snap.device_id, metric);
                let new = state.seen != Some(reading);
                state.seen = Some(reading);
                let heartbeat = || {
                    get(&self.rules, &snap.device_id, metric)
                        .is_some_and(|rule| rule.max_interval_secs.is_some())
                };
                if !new && !heartbeat() {
                    continue;
                }
                // A bad value has no number worth keeping and a stale one
                // was stored when it was read; history shows a gap.
                if quality.is_bad() || quality == Quality::UncertainStale {
                    continue;
                }
                if self.offer(&snap.device_id, snap.timestamp, metric, value) {
                    records.push((
                        snap.device_id.clone(),
                        snap.timestamp,
                        metric.clone(),
                        value,
                    ));
                }
            }
        }
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ts: i64, v: f64) -> Record {
        ("dev".into(), ts, "temp".into(), v)
    }

    fn filter_with(rule: HistoryRule) -> HistoryFilter {
        let mut f = HistoryFilter::new();
        f.set_rules(HashMap::from([(("dev".into(), "temp".into()), rule)]));
        f
    }

    fn absolute(deadband: f64, max_interval_secs: Option<i64>) -> HistoryRule {
        HistoryRule {
            kind: DeadbandKind::Absolute,
            deadband,
            max_interval_secs,
        }
    }

    #[test]
    fn tag_without_rule_stores_everything_but_exact_repeats() {
        let mut f = HistoryFilter::new();
        let kept = f.filter(vec![rec(1, 5.0), rec(2, 5.0), rec(2, 5.0), rec(3, 5.0)]);
        assert_eq!(kept, vec![rec(1, 5.0), rec(2, 5.0), rec(3, 5.0)]);
        // The same timestamp with another value is a correction, not a repeat.
        assert_eq!(f.filter(vec![rec(3, 6.0)]), vec![rec(3, 6.0)]);
    }

    #[test]
    fn deadband_is_measured_from_the_last_stored_sample() {
        let mut f = filter_with(absolute(1.0, None));
        // 10.0 stored; 10.6 and 10.9 are inside the band; 11.2 is 1.2 from 10.0.
        let kept = f.filter(vec![rec(1, 10.0), rec(2, 10.6), rec(3, 10.9), rec(4, 11.2)]);
        assert_eq!(kept, vec![rec(1, 10.0), rec(4, 11.2)]);
        // A slow drift cannot slip through unseen: 11.2 -> 12.0 is only 0.8,
        // but 12.3 is 1.1 from the stored 11.2.
        assert_eq!(
            f.filter(vec![rec(5, 12.0), rec(6, 12.3)]),
            vec![rec(6, 12.3)]
        );
    }

    #[test]
    fn history_off_stores_nothing_and_wins_over_a_deadband() {
        let rule = HistoryRule::from_source_config(&serde_json::json!({
            "history_enabled": false, "history_deadband": 0.0,
        }))
        .unwrap();
        assert_eq!(rule.kind, DeadbandKind::Off);
        let mut f = filter_with(rule);
        assert!(f.filter(vec![rec(1, 1.0), rec(2, 5.0)]).is_empty());
        // Other tags are untouched.
        let other = ("dev".to_string(), 1, "other".to_string(), 1.0);
        assert_eq!(f.filter(vec![other.clone()]), vec![other]);
        // `history_enabled: true` is the default: no rule at all.
        assert_eq!(
            HistoryRule::from_source_config(&serde_json::json!({"history_enabled": true})),
            None
        );
    }

    #[test]
    fn deadband_edge_is_exclusive() {
        let mut f = filter_with(absolute(1.0, None));
        assert_eq!(f.filter(vec![rec(1, 10.0), rec(2, 11.0)]).len(), 1);
    }

    #[test]
    fn zero_deadband_stores_every_change() {
        let mut f = filter_with(absolute(0.0, None));
        let kept = f.filter(vec![
            rec(1, 3.0),
            rec(2, 3.0),
            rec(3, 3.0000001),
            rec(4, 3.0),
        ]);
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn percent_deadband_scales_with_the_stored_value() {
        let mut f = filter_with(HistoryRule {
            kind: DeadbandKind::Percent,
            deadband: 1.0,
            max_interval_secs: None,
        });
        // 1% of 200 is 2.
        let kept = f.filter(vec![rec(1, 200.0), rec(2, 201.5), rec(3, 202.5)]);
        assert_eq!(kept, vec![rec(1, 200.0), rec(3, 202.5)]);
    }

    #[test]
    fn heartbeat_stores_a_flat_signal_every_max_interval() {
        let mut f = filter_with(absolute(5.0, Some(60)));
        let kept = f.filter(vec![
            rec(0, 1.0),
            rec(30, 1.0),
            rec(59, 1.0),
            rec(60, 1.0),
            rec(100, 1.0),
            rec(120, 1.0),
        ]);
        assert_eq!(kept, vec![rec(0, 1.0), rec(60, 1.0), rec(120, 1.0)]);
    }

    #[test]
    fn rules_are_per_tag() {
        let mut f = filter_with(absolute(10.0, None));
        let other = |ts, v| ("dev".to_string(), ts, "other".to_string(), v);
        let kept = f.filter(vec![rec(1, 0.0), other(1, 0.0), rec(2, 1.0), other(2, 1.0)]);
        // `temp` has a band of 10, `other` has none.
        assert_eq!(kept, vec![rec(1, 0.0), other(1, 0.0), other(2, 1.0)]);
    }

    /// A device snapshot at `ts` (seconds) with `(metric, value, read at ms)`.
    fn snapshot(ts: i64, metrics: &[(&str, f64, i64)]) -> DeviceSnapshot {
        DeviceSnapshot {
            device_id: "dev".into(),
            status: crate::models::DeviceStatus::Online,
            timestamp: ts,
            metrics: metrics
                .iter()
                .map(|(m, v, _)| (m.to_string(), *v))
                .collect(),
            simulated: false,
            protocol: None,
            ts_ms: ts * 1000,
            quality: HashMap::new(),
            metric_ts_ms: metrics
                .iter()
                .map(|(m, _, at)| (m.to_string(), *at))
                .collect(),
            quality_detail: Default::default(),
        }
    }

    fn sorted(mut records: Vec<Record>) -> Vec<Record> {
        records.sort_by(|a, b| a.2.cmp(&b.2));
        records
    }

    #[test]
    fn select_skips_tags_whose_reading_did_not_change() {
        let mut f = HistoryFilter::new();
        let first = f.select(&[snapshot(1, &[("temp", 1.0, 1000), ("other", 2.0, 1000)])]);
        assert_eq!(
            sorted(first),
            vec![rec_of("other", 1, 2.0), rec_of("temp", 1, 1.0)]
        );
        // `temp` reported a new value; `other` reported nothing (a subscription
        // only sends changes) and is not stored again with temp's timestamp.
        let second = f.select(&[snapshot(2, &[("temp", 3.0, 2000), ("other", 2.0, 1000)])]);
        assert_eq!(second, vec![rec_of("temp", 2, 3.0)]);
        // Nothing new at all: nothing stored.
        assert!(
            f.select(&[snapshot(2, &[("temp", 3.0, 2000), ("other", 2.0, 1000)])])
                .is_empty()
        );
        // The same value read again later is a new reading.
        assert_eq!(
            f.select(&[snapshot(3, &[("temp", 3.0, 3000), ("other", 2.0, 1000)])]),
            vec![rec_of("temp", 3, 3.0)]
        );
    }

    #[test]
    fn select_stores_a_polled_tag_on_every_pass_as_before() {
        // A poller reads every tag on every poll, so every pass has a new
        // reading of each, changed or not: the same rows as offering the
        // filter every cached value.
        let passes: Vec<DeviceSnapshot> = (1..=6)
            .map(|t| {
                snapshot(
                    t,
                    &[("temp", (t / 3) as f64, t * 1000), ("other", 7.0, t * 1000)],
                )
            })
            .collect();
        let mut by_change = HistoryFilter::new();
        let mut every_value = HistoryFilter::new();
        for snap in &passes {
            let all: Vec<Record> = snap
                .metrics
                .iter()
                .map(|(m, v)| (snap.device_id.clone(), snap.timestamp, m.clone(), *v))
                .collect();
            assert_eq!(
                sorted(by_change.select(std::slice::from_ref(snap))),
                sorted(every_value.filter(all))
            );
        }
    }

    #[test]
    fn select_still_stores_an_unchanged_tag_on_its_heartbeat() {
        let mut f = filter_with(absolute(5.0, Some(10)));
        let mut stored = Vec::new();
        // `temp` never changes; another tag of the device does, so the device
        // time moves on every pass.
        for t in [0, 5, 10, 15, 20, 25] {
            stored.extend(
                f.select(&[snapshot(
                    t,
                    &[("temp", 1.0, 0), ("other", t as f64, t * 1000)],
                )])
                .into_iter()
                .filter(|r| r.2 == "temp"),
            );
        }
        assert_eq!(stored, vec![rec(0, 1.0), rec(10, 1.0), rec(20, 1.0)]);
    }

    #[test]
    fn select_never_stores_bad_or_stale_readings() {
        let mut f = HistoryFilter::new();
        let mut snap = snapshot(1, &[("temp", 4.0, 1000)]);
        assert_eq!(f.select(std::slice::from_ref(&snap)), vec![rec(1, 4.0)]);
        // The value goes stale: a quality change, but not a sample to keep.
        snap.timestamp = 2;
        snap.quality.insert("temp".into(), Quality::UncertainStale);
        assert!(f.select(std::slice::from_ref(&snap)).is_empty());
        // A failed read.
        snap = snapshot(3, &[("temp", f64::NAN, 3000)]);
        snap.quality.insert("temp".into(), Quality::BadCommFailure);
        assert!(f.select(std::slice::from_ref(&snap)).is_empty());
        // Read again: stored.
        assert_eq!(
            f.select(&[snapshot(4, &[("temp", 4.0, 4000)])]),
            vec![rec(4, 4.0)]
        );
    }

    #[test]
    fn select_offers_everything_again_after_a_failed_write() {
        let mut f = HistoryFilter::new();
        let snap = snapshot(1, &[("temp", 4.0, 1000)]);
        assert_eq!(f.select(std::slice::from_ref(&snap)), vec![rec(1, 4.0)]);
        assert!(f.select(std::slice::from_ref(&snap)).is_empty());
        // The batch did not reach the database: the next pass stores it.
        f.reset();
        assert_eq!(f.select(std::slice::from_ref(&snap)), vec![rec(1, 4.0)]);
    }

    fn rec_of(metric: &str, ts: i64, v: f64) -> Record {
        ("dev".into(), ts, metric.into(), v)
    }

    #[test]
    fn source_config_parsing() {
        let cfg = serde_json::json!({
            "history_deadband": 0.5, "history_deadband_type": "percent",
            "history_max_interval_secs": 300, "deadband": 9.0
        });
        assert_eq!(
            HistoryRule::from_source_config(&cfg),
            Some(HistoryRule {
                kind: DeadbandKind::Percent,
                deadband: 0.5,
                max_interval_secs: Some(300)
            })
        );
        // The alarm hysteresis key is a different setting and must not enable this.
        assert_eq!(
            HistoryRule::from_source_config(&serde_json::json!({"deadband": 1.0})),
            None
        );
        assert_eq!(
            HistoryRule::from_source_config(&serde_json::json!({"history_deadband": -1.0})),
            None
        );
        assert_eq!(
            HistoryRule::from_source_config(&serde_json::json!({"history_deadband": 2})),
            Some(absolute(2.0, None))
        );
    }
}
