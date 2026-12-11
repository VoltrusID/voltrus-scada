//! A tag subscription's change filter: snapshot first, then only the tags that
//! changed, with an optional deadband and minimum interval.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::{TagSnapshot, TagValue, value_json as tag_json};

/// Longest a held value waits under `min_interval_ms`.
pub const MAX_MIN_INTERVAL_MS: u64 = 3_600_000;

/// What a subscription last sent for a tag.
#[derive(Debug, Clone)]
struct Sent {
    value: f64,
    status: &'static str,
    quality: crate::quality::Quality,
    at: Instant,
}

/// One tag subscription: its tags and filter, and what it last sent of each.
#[derive(Debug)]
pub struct TagSub {
    tags: Vec<String>,
    deadband: f64,
    min_interval: Duration,
    sent: HashMap<String, Sent>,
    /// A change was held back by `min_interval`: look again on the next tick.
    pub pending: bool,
}

impl TagSub {
    pub fn new(tags: Vec<String>, deadband: Option<f64>, min_interval_ms: Option<u64>) -> Self {
        let mut seen = std::collections::HashSet::new();
        let tags = tags
            .into_iter()
            .filter(|t| seen.insert(t.clone()))
            .collect();
        Self {
            tags,
            deadband: deadband
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(0.0),
            min_interval: Duration::from_millis(
                min_interval_ms.unwrap_or(0).min(MAX_MIN_INTERVAL_MS),
            ),
            sent: HashMap::new(),
            pending: false,
        }
    }

    /// The subscribed tag keys, without duplicates.
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    pub fn tag_count(&self) -> usize {
        self.tags.len()
    }

    /// The first message: every tag the snapshot has, and the names it does not know.
    pub fn snapshot(
        &mut self,
        snap: &TagSnapshot,
        now: Instant,
    ) -> (Map<String, Value>, Vec<String>) {
        let mut values = Map::new();
        let mut unknown = Vec::new();
        for key in &self.tags {
            match snap.get(key) {
                Some(tag) => {
                    values.insert(key.clone(), tag_json(tag));
                    self.sent.insert(key.clone(), sent_of(tag, now));
                }
                None => unknown.push(key.clone()),
            }
        }
        (values, unknown)
    }

    /// The tags that changed since they were last sent and pass the filter.
    /// Only these go out: never the whole list.
    pub fn changes(&mut self, snap: &TagSnapshot, now: Instant) -> Map<String, Value> {
        let mut out = Map::new();
        self.pending = false;
        for key in &self.tags {
            let Some(tag) = snap.get(key) else {
                continue;
            };
            let send = match self.sent.get(key) {
                None => true,
                Some(last) => {
                    let moved = moved(last, tag, self.deadband);
                    if !moved {
                        false
                    } else if now.duration_since(last.at) < self.min_interval {
                        self.pending = true;
                        false
                    } else {
                        true
                    }
                }
            };
            if send {
                out.insert(key.clone(), tag_json(tag));
                self.sent.insert(key.clone(), sent_of(tag, now));
            }
        }
        out
    }
}

fn sent_of(tag: &TagValue, at: Instant) -> Sent {
    Sent {
        value: tag.value,
        status: tag.status,
        quality: tag.quality,
        at,
    }
}

/// Whether `tag` differs from what was sent enough to send it again.
fn moved(last: &Sent, tag: &TagValue, deadband: f64) -> bool {
    if last.status != tag.status || last.quality != tag.quality {
        return true;
    }
    match (last.value.is_nan(), tag.value.is_nan()) {
        (true, true) => false,
        (true, false) | (false, true) => true,
        (false, false) => {
            if deadband > 0.0 {
                (tag.value - last.value).abs() > deadband
            } else {
                tag.value.to_bits() != last.value.to_bits()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::Quality;
    use serde_json::json;

    fn snap(vals: &[(&str, f64)]) -> TagSnapshot {
        TagSnapshot::from_pairs(vals.iter().enumerate().map(|(i, (k, v))| {
            (
                k.to_string(),
                TagValue {
                    id: i as i64,
                    value: *v,
                    status: "normal",
                    quality: Quality::Good,
                    ts_ms: Some(1),
                },
            )
        }))
    }

    #[test]
    fn snapshot_then_only_changed_tags() {
        let now = Instant::now();
        let mut sub = TagSub::new(vec!["a".into(), "b".into(), "zz".into()], None, None);
        let (values, unknown) = sub.snapshot(&snap(&[("a", 1.0), ("b", 2.0)]), now);
        assert_eq!(values.len(), 2);
        assert_eq!(unknown, vec!["zz".to_string()]);
        let changes = sub.changes(&snap(&[("a", 1.0), ("b", 2.5)]), now);
        assert_eq!(changes.keys().collect::<Vec<_>>(), vec!["b"]);
        assert!(
            sub.changes(&snap(&[("a", 1.0), ("b", 2.5)]), now)
                .is_empty()
        );
    }

    #[test]
    fn deadband_holds_small_moves_and_accumulates() {
        let now = Instant::now();
        let mut sub = TagSub::new(vec!["a".into()], Some(0.5), None);
        sub.snapshot(&snap(&[("a", 10.0)]), now);
        assert!(sub.changes(&snap(&[("a", 10.3)]), now).is_empty());
        assert!(sub.changes(&snap(&[("a", 10.5)]), now).is_empty());
        // 0.6 from the last value sent, not from the previous one.
        assert_eq!(sub.changes(&snap(&[("a", 10.6)]), now).len(), 1);
    }

    #[test]
    fn status_or_quality_change_passes_the_deadband() {
        let now = Instant::now();
        let mut sub = TagSub::new(vec!["a".into()], Some(100.0), None);
        sub.snapshot(&snap(&[("a", 1.0)]), now);
        let s = TagSnapshot::from_pairs([(
            "a".to_string(),
            TagValue {
                id: 0,
                value: 1.0,
                status: "normal",
                quality: Quality::BadCommFailure,
                ts_ms: Some(1),
            },
        )]);
        assert_eq!(sub.changes(&s, now).len(), 1);
    }

    #[test]
    fn min_interval_sends_the_newest_value_later() {
        let t0 = Instant::now();
        let mut sub = TagSub::new(vec!["a".into()], None, Some(1000));
        sub.snapshot(&snap(&[("a", 1.0)]), t0);
        assert!(
            sub.changes(&snap(&[("a", 2.0)]), t0 + Duration::from_millis(100))
                .is_empty()
        );
        assert!(sub.pending);
        assert!(
            sub.changes(&snap(&[("a", 3.0)]), t0 + Duration::from_millis(500))
                .is_empty()
        );
        let out = sub.changes(&snap(&[("a", 4.0)]), t0 + Duration::from_millis(1001));
        assert_eq!(out["a"]["v"], json!(4.0));
        assert!(!sub.pending);
    }

    #[test]
    fn nan_is_null_and_counts_as_a_change() {
        let now = Instant::now();
        let mut sub = TagSub::new(vec!["a".into()], None, None);
        sub.snapshot(&snap(&[("a", 1.0)]), now);
        let out = sub.changes(&snap(&[("a", f64::NAN)]), now);
        assert_eq!(out["a"]["v"], Value::Null);
        assert!(sub.changes(&snap(&[("a", f64::NAN)]), now).is_empty());
    }

    #[test]
    fn duplicate_tags_count_once() {
        let sub = TagSub::new(vec!["a".into(), "a".into()], None, None);
        assert_eq!(sub.tag_count(), 1);
    }
}
