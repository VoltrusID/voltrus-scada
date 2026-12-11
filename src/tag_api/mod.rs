//! The tag API: one set of semantics for reading, finding, subscribing to and
//! writing tags, shared by scripts (`tags.get/find/subscribe/write`,
//! docs/scripting.md) and the public live API.
//!
//! * **get**: the latest value of a tag from the live snapshot
//!   (`{v, q, s, ts}`: value, data quality, status, read time).
//! * **find**: tags matching a [`TagQuery`] (key, path, device, name,
//!   equipment type, instance, role, quality), from the configuration.
//! * **subscribe**: a [`TagSub`] gives a snapshot of its tags, then only the
//!   tags whose value, quality or status changed, with an optional absolute
//!   deadband and minimum interval; the newest value wins.
//! * **write**: through the command queue with the tag's write policy, audit
//!   trail and read-back (`crate::api::commands`).

mod evaluator;
mod filter;
pub mod host;
mod query;

pub use evaluator::Evaluator;
pub use filter::TagSub;
pub use host::{AppTagHost, TagHost};
pub use query::{TagQuery, find, glob, instances, tag_info};

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value};

/// One tag's latest value in a [`TagSnapshot`].
#[derive(Debug, Clone, PartialEq)]
pub struct TagValue {
    /// The data source id (writes go to it).
    pub id: i64,
    pub value: f64,
    /// The tag's status: `normal`, `warning`, `critical`, `offline`.
    pub status: &'static str,
    pub quality: crate::quality::Quality,
    /// When the value was read, Unix ms.
    pub ts_ms: Option<i64>,
}

/// Every tag's latest value by key. A key shared by several data sources
/// keeps the first. The key index is shared between snapshots while the tag
/// list stays the same, so a new snapshot copies only the values (no strings).
#[derive(Debug, Default)]
pub struct TagSnapshot {
    /// Tag keys in data-source order, and key -> position of its first source.
    keys: Arc<Vec<String>>,
    index: Arc<HashMap<String, usize>>,
    values: Vec<TagValue>,
    /// The evaluator's tag-list generation it was built from, if any.
    generation: Option<u64>,
    /// When it was built.
    pub built_at: Option<std::time::Instant>,
}

impl TagSnapshot {
    /// The snapshot of evaluated data sources; reuses `prev`'s key index when
    /// the tags are the same.
    pub fn from_sensors(
        sensors: &[crate::models::DataSourceData],
        prev: Option<&TagSnapshot>,
    ) -> Self {
        Self::from_sensors_gen(sensors, prev, None)
    }

    /// [`Self::from_sensors`] for a tag list of `generation`: `prev` of the
    /// same generation shares its key index without comparing the keys.
    pub fn from_sensors_gen(
        sensors: &[crate::models::DataSourceData],
        prev: Option<&TagSnapshot>,
        generation: Option<u64>,
    ) -> Self {
        let values = sensors
            .iter()
            .map(|s| TagValue {
                id: s.id,
                value: s.value,
                status: status_str(&s.status),
                quality: s.quality,
                ts_ms: s.ts_ms,
            })
            .collect();
        let same = prev.is_some_and(|p| {
            p.keys.len() == sensors.len()
                && match (generation, p.generation) {
                    (Some(a), Some(b)) => a == b,
                    _ => p.keys.iter().zip(sensors).all(|(k, s)| *k == s.key),
                }
        });
        let (keys, index) = match prev {
            Some(p) if same => (p.keys.clone(), p.index.clone()),
            _ => {
                let keys: Vec<String> = sensors.iter().map(|s| s.key.clone()).collect();
                let mut index = HashMap::with_capacity(keys.len());
                for (i, k) in keys.iter().enumerate() {
                    index.entry(k.clone()).or_insert(i);
                }
                (Arc::new(keys), Arc::new(index))
            }
        };
        Self {
            keys,
            index,
            values,
            generation,
            built_at: Some(std::time::Instant::now()),
        }
    }

    /// A snapshot of these values (tests, tools).
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, TagValue)>) -> Self {
        let (keys, values): (Vec<String>, Vec<TagValue>) = pairs.into_iter().unzip();
        let mut index = HashMap::with_capacity(keys.len());
        for (i, k) in keys.iter().enumerate() {
            index.entry(k.clone()).or_insert(i);
        }
        Self {
            keys: Arc::new(keys),
            index: Arc::new(index),
            values,
            generation: None,
            built_at: Some(std::time::Instant::now()),
        }
    }

    /// The latest value of `key`.
    pub fn get(&self, key: &str) -> Option<&TagValue> {
        self.index.get(key).and_then(|&i| self.values.get(i))
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

/// The status names as static strings, so a snapshot of many tags allocates
/// only its keys.
fn status_str(status: &str) -> &'static str {
    match status {
        "normal" => "normal",
        "warning" => "warning",
        "critical" => "critical",
        "offline" => "offline",
        _ => "unknown",
    }
}

/// One tag's value as the tag API hands it out: `v` value (`null` when it could
/// not be read), `q` data quality, `s` status, `ts` read time (Unix ms, when known).
pub fn value_json(tag: &TagValue) -> Value {
    let mut m = Map::with_capacity(4);
    m.insert(
        "v".into(),
        serde_json::Number::from_f64(tag.value).map_or(Value::Null, Value::Number),
    );
    m.insert("q".into(), Value::String(tag.quality.as_str().into()));
    m.insert("s".into(), Value::String(tag.status.into()));
    if let Some(ts) = tag.ts_ms {
        m.insert("ts".into(), Value::from(ts));
    }
    Value::Object(m)
}

/// A snapshot built now from the configuration and the live cache, for a
/// consumer that has none published (a script run by a flow, say).
pub async fn snapshot_now(
    storage: &crate::storage::Storage,
    cache: &crate::cache::DeviceCache,
) -> anyhow::Result<TagSnapshot> {
    let sources = storage.list_data_sources(None).await?;
    let devices = cache.get_all().await;
    let now = crate::timeutil::now_secs() as f64;
    let sensors = crate::api::evaluate_tags(&sources, &devices, now);
    Ok(TagSnapshot::from_sensors(&sensors, None))
}
