//! The live protocol's messages and the per-subscription change filter
//! (docs/custom-web-ui.md#protocol).

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::tag_api::TagQuery;

/// The protocol version a client names in `hello`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Largest client message accepted, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
/// Subscriptions (tag and alarm) one connection may hold.
pub const MAX_SUBSCRIPTIONS: usize = 32;
/// Tags one connection may watch, all its subscriptions together.
pub const MAX_TAGS_PER_CONNECTION: usize = 10_000;
/// How often the server sends a heartbeat.
pub const HEARTBEAT: Duration = Duration::from_secs(5);
/// A client that sends nothing (not even a `ping`) for this long is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a client has to send `hello`.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// A frame the client does not take within this time closes the connection.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// Client messages per second (a burst of twice that is allowed).
pub const MESSAGES_PER_SECOND: f64 = 50.0;
/// Writes per second per connection (a burst of twice that is allowed).
pub const WRITES_PER_SECOND: f64 = 10.0;

/// A message from the page.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        token: String,
        #[serde(default)]
        version: Option<u32>,
    },
    Subscribe {
        id: String,
        /// Tag keys, or
        #[serde(default)]
        tags: Option<Vec<String>>,
        /// a query, resolved when subscribing (`tags.find` of scripts).
        #[serde(default)]
        query: Option<TagQuery>,
        /// Send a value only when it moved more than this from the last one
        /// sent (absolute, in the tag's unit). Status and quality changes
        /// always go out.
        #[serde(default)]
        deadband: Option<f64>,
        /// At most one update per tag in this many milliseconds; the newest
        /// value goes out when the interval is over.
        #[serde(default)]
        min_interval_ms: Option<u64>,
    },
    /// The latest values of these tags, once (`tags.get`).
    Get {
        req: String,
        tags: Vec<String>,
    },
    /// Tags matching a query (`tags.find`).
    Find {
        req: String,
        #[serde(default)]
        query: TagQuery,
    },
    SubscribeAlarms {
        id: String,
    },
    Unsubscribe {
        id: String,
    },
    Write {
        /// The client's request id, echoed on the `write_result`.
        req: String,
        tag: String,
        value: f64,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Acknowledge an alarm (needs the same rights as a write).
    AckAlarm {
        req: String,
        alarm: i64,
    },
    Ping,
}

/// What a page needs to show a tag besides its value: name, unit, decimals
/// and range, as configured on the data source.
pub fn tag_meta(ds: &crate::models::DataSource) -> Value {
    json!({
        "name": ds.name,
        "unit": ds.unit,
        "decimals": ds.decimals,
        "min": serde_json::Number::from_f64(ds.min_val).map_or(Value::Null, Value::Number),
        "max": serde_json::Number::from_f64(ds.max_val).map_or(Value::Null, Value::Number),
        "limits": limits_json(&crate::alarm_eval::Thresholds::of(ds)),
        "history_silence_ms": history_silence_ms(ds),
    })
}

/// The longest stretch without stored samples that is normal for a tag: 0 when
/// every reading is stored, the heartbeat of a history deadband, `null` when
/// silence says nothing (stored on change only). A trend leaves a longer one
/// open. The web client (`trendGaps.ts`) and the console (`gaps.rs`) use the
/// same rule.
fn history_silence_ms(ds: &crate::models::DataSource) -> Option<u64> {
    let config: Value = serde_json::from_str(&ds.source_config).unwrap_or_default();
    let band = config["history_deadband"]
        .as_f64()
        .filter(|band| *band >= 0.0);
    if band.is_some() {
        return config["history_max_interval_secs"]
            .as_u64()
            .filter(|secs| *secs > 0)
            .map(|secs| secs.saturating_mul(1000));
    }
    (!matches!(ds.source_type.as_str(), "opcua" | "iec104" | "internal")).then_some(0)
}

/// The alarm limits a page draws the normal band from: `high_warn`,
/// `high_crit`, `low_warn`, `low_crit` (`null` when not set).
fn limits_json(t: &crate::alarm_eval::Thresholds) -> Value {
    let n = |v: Option<f64>| {
        v.and_then(serde_json::Number::from_f64)
            .map_or(Value::Null, Value::Number)
    };
    json!({
        "high_warn": n(t.high_warn),
        "high_crit": n(t.high_crit),
        "low_warn": n(t.low_warn),
        "low_crit": n(t.low_crit),
    })
}

/// An error message: `code` is stable, `message` is for people.
pub fn error(code: &str, message: impl Into<String>, about: Option<(&str, &str)>) -> Value {
    let mut v = json!({"type": "error", "code": code, "message": message.into()});
    if let Some((k, val)) = about {
        v[k] = Value::String(val.to_string());
    }
    v
}

/// A token bucket: `rate` per second, bursts up to twice that.
#[derive(Debug)]
pub struct Bucket {
    rate: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    pub fn new(rate: f64, now: Instant) -> Self {
        Self {
            rate,
            tokens: rate * 2.0,
            last: now,
        }
    }

    pub fn take(&mut self, now: Instant) -> bool {
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.rate * 2.0);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_messages_parse() {
        let m: ClientMsg =
            serde_json::from_str(r#"{"type":"subscribe","id":"s1","tags":["a"],"deadband":0.5}"#)
                .unwrap();
        assert!(matches!(m, ClientMsg::Subscribe { deadband: Some(d), .. } if d == 0.5));
        let m: ClientMsg = serde_json::from_str(r#"{"type":"ping"}"#).unwrap();
        assert!(matches!(m, ClientMsg::Ping));
        assert!(serde_json::from_str::<ClientMsg>(r#"{"type":"dpConnect"}"#).is_err());
    }

    #[test]
    fn bucket_limits_bursts() {
        let t0 = Instant::now();
        let mut b = Bucket::new(2.0, t0);
        assert!((0..4).all(|_| b.take(t0)));
        assert!(!b.take(t0));
        assert!(b.take(t0 + Duration::from_millis(600)));
    }
}
