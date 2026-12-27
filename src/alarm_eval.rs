//! The value of a device tag and the alarm limits it is checked against,
//! shared by alarm evaluation and the live data API so both agree.

use std::collections::HashMap;

use crate::models::{DataSource, DeviceSnapshot, DeviceStatus};
use crate::quality::Quality;

/// A tag's current value, its quality and when it was read (Unix ms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TagValue {
    pub value: f64,
    pub quality: Quality,
    pub ts_ms: i64,
}

/// What a tag's `source_config` JSON says about where its value is read,
/// its alarm limits and its history deadband: parsed once, so the
/// persistence pass does not parse every tag's JSON on every pass (see
/// [`TagConfigs`]). A config that is not valid JSON reads as empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagConfig {
    /// `tag`: the name a protocol poller caches the value under.
    tag: Option<String>,
    /// `expression`: the tag is computed from its device's other metrics.
    pub(crate) expression: Option<String>,
    /// `warn_enabled` / `crit_enabled`, when they are booleans.
    warn_enabled: Option<bool>,
    crit_enabled: Option<bool>,
    low_warn: Option<f64>,
    low_crit: Option<f64>,
    /// `deadband`: the alarm hysteresis.
    deadband: Option<f64>,
    /// `history_deadband` and friends (see [`crate::deadband`]).
    pub history: Option<crate::deadband::HistoryRule>,
}

impl TagConfig {
    pub fn parse(source_config: &str) -> Self {
        let cfg: serde_json::Value =
            serde_json::from_str(source_config).unwrap_or(serde_json::Value::Null);
        let text = |key: &str| {
            cfg.get(key)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Self {
            tag: text("tag"),
            expression: text("expression"),
            warn_enabled: cfg.get("warn_enabled").and_then(|v| v.as_bool()),
            crit_enabled: cfg.get("crit_enabled").and_then(|v| v.as_bool()),
            low_warn: cfg.get("low_warn").and_then(|v| v.as_f64()),
            low_crit: cfg.get("low_crit").and_then(|v| v.as_f64()),
            deadband: cfg.get("deadband").and_then(|v| v.as_f64()),
            history: crate::deadband::HistoryRule::from_source_config(&cfg),
        }
    }

    pub fn of(ds: &DataSource) -> Self {
        Self::parse(&ds.source_config)
    }
}

/// One tag as the persistence pass last saw it, with its parsed config and
/// cache location.
struct CachedTag {
    source_type: String,
    device_id: String,
    key: String,
    source_config: String,
    config: TagConfig,
    location: Option<(String, String)>,
}

impl CachedTag {
    fn describes(&self, ds: &DataSource) -> bool {
        self.source_config == ds.source_config
            && self.key == ds.key
            && self.device_id == ds.device_id
            && self.source_type == ds.source_type
    }
}

/// The parsed config and cache location of every tag, by data source id,
/// kept from one persistence pass to the next. [`Self::refresh`] parses a
/// tag's `source_config` again only when it (or the key, device or type
/// the location comes from) changed.
#[derive(Default)]
pub struct TagConfigs {
    tags: HashMap<i64, CachedTag>,
}

impl TagConfigs {
    /// Bring the cache up to date with `sources`. True when anything was
    /// added, changed or removed.
    pub fn refresh(&mut self, sources: &[DataSource]) -> bool {
        let mut changed = false;
        for ds in sources {
            if self.tags.get(&ds.id).is_some_and(|t| t.describes(ds)) {
                continue;
            }
            let config = TagConfig::of(ds);
            let location = cache_location_with(ds, &config);
            self.tags.insert(
                ds.id,
                CachedTag {
                    source_type: ds.source_type.clone(),
                    device_id: ds.device_id.clone(),
                    key: ds.key.clone(),
                    source_config: ds.source_config.clone(),
                    config,
                    location,
                },
            );
            changed = true;
        }
        if self.tags.len() != sources.len() {
            let ids: std::collections::HashSet<i64> = sources.iter().map(|ds| ds.id).collect();
            self.tags.retain(|id, _| ids.contains(id));
            changed = true;
        }
        changed
    }

    /// Where `ds`'s value lives in the cache, if [`Self::refresh`] has seen
    /// it as it is (`None` inside for a tag not read from the cache).
    pub fn location(&self, ds: &DataSource) -> Option<Option<&(String, String)>> {
        self.tags
            .get(&ds.id)
            .filter(|t| t.describes(ds))
            .map(|t| t.location.as_ref())
    }

    /// The parsed config of `ds`, if [`Self::refresh`] has seen it as it is.
    pub fn get(&self, ds: &DataSource) -> Option<&TagConfig> {
        self.tags
            .get(&ds.id)
            .filter(|t| t.describes(ds))
            .map(|t| &t.config)
    }

    /// The history rules of the tags that have one, keyed by where their
    /// samples are cached (see [`cache_ref`]).
    pub fn history_rules(
        &self,
        sources: &[DataSource],
    ) -> HashMap<(String, String), crate::deadband::HistoryRule> {
        sources
            .iter()
            .filter_map(|ds| {
                let tag = self.tags.get(&ds.id).filter(|t| t.describes(ds))?;
                let rule = tag.config.history?;
                Some((cache_ref_with(ds, tag.location.as_ref()), rule))
            })
            .collect()
    }

    /// The value of a device tag, as [`resolve`] reads it, from `snapshots`
    /// indexed by device id.
    pub fn resolve(
        &self,
        ds: &DataSource,
        snapshots: &HashMap<&str, &DeviceSnapshot>,
    ) -> Option<TagValue> {
        match self.tags.get(&ds.id).filter(|t| t.describes(ds)) {
            Some(tag) => {
                let (device, metric) = tag.location.as_ref()?;
                resolve_in(
                    snapshots.get(device.as_str()).copied()?,
                    metric,
                    &tag.config,
                )
            }
            None => {
                let config = TagConfig::of(ds);
                let (device, metric) = cache_location_with(ds, &config)?;
                resolve_in(snapshots.get(device.as_str()).copied()?, &metric, &config)
            }
        }
    }

    /// The alarm limits of `ds`, as [`Thresholds::of`] reads them.
    pub fn thresholds(&self, ds: &DataSource) -> Thresholds {
        match self.get(ds) {
            Some(config) => Thresholds::with_config(ds, config),
            None => Thresholds::of(ds),
        }
    }
}

/// Whether tags of this `source_type` are read from a device by a poller,
/// as opposed to simulated or pushed through the API.
pub fn is_device_source_type(source_type: &str) -> bool {
    crate::voltrus_plc::is_source_type(source_type)
        || matches!(
            source_type,
            "modbus" | "s7" | "opcua" | "enip" | "ethernet_ip" | "iec104" | INTERNAL
        )
}

/// Whether tags of this `source_type` are simulated: their values come from
/// `api::generators` by design. This is the whole list on purpose. A tag of
/// any other type (a device, a feed, a type this version does not know) shows
/// what was read or stored, or nothing; it is never given a made-up value.
/// `none` is a static tag, whose value is the base value typed in.
pub fn is_simulated_source_type(source_type: &str) -> bool {
    matches!(
        source_type,
        "random_walk"
            | "sine"
            | "step"
            | "sawtooth"
            | "constant"
            | "noise"
            | "none"
            | "simulation"
            | "simulated"
    )
}

/// The device id and metric a tag's history is stored under; `None` for a
/// simulated tag, which has no stored history.
pub fn history_location(ds: &DataSource) -> Option<(String, String)> {
    (!is_simulated_source_type(&ds.source_type)).then(|| cache_ref(ds))
}

/// The source type of an internal tag: a tag with no device behind it, whose
/// value is what was last written to it (`crate::internal_tags`).
pub const INTERNAL: &str = "internal";

/// The cache prefix of a protocol whose poller fills the cache under
/// `<prefix>_<device id>`.
fn protocol_prefix(source_type: &str) -> Option<&'static str> {
    match source_type {
        "s7" => Some("s7"),
        "opcua" => Some("opcua"),
        "iec104" => Some("iec104"),
        "enip" | "ethernet_ip" => Some("enip"),
        _ => None,
    }
}

/// Where a device tag's value lives in the cache: the cache's device id and
/// the metric name. `None` for a tag that is not read from a device.
///
/// Modbus tags name the cache device directly and key their metric as
/// `<device>.<metric>` (or just `<metric>`); a vertical template's tags are
/// keyed `vt_<name>:<metric>`. The S7, OPC UA and EtherNet/IP
/// pollers fill the cache under `<protocol>_<id>` with the tag's name as the
/// metric. Their data sources carry the numeric device id; the tag name is
/// `source_config.tag` (written when the tag is created, backfilled at start),
/// else what follows the first `:` of the key `[s7_]<device name>:<tag name>`,
/// else the whole key (a tag made through the generic API).
///
/// The Voltrus PLC poller fills the cache under the bare device id, with the
/// metric the tag's `source_config.tag` names (see
/// `storage::schema::voltrus_plc_refs`), else the variable in its key.
pub fn cache_location(ds: &DataSource) -> Option<(String, String)> {
    cache_location_with(ds, &TagConfig::of(ds))
}

/// [`cache_location`] with the tag's config already parsed.
fn cache_location_with(ds: &DataSource, config: &TagConfig) -> Option<(String, String)> {
    if ds.source_type == INTERNAL {
        return Some((crate::internal_tags::DEVICE.to_string(), ds.key.clone()));
    }
    if ds.source_type == "modbus" {
        let metric = ds
            .key
            .strip_prefix(ds.device_id.as_str())
            .filter(|_| ds.device_id.starts_with("vt_"))
            .and_then(|rest| rest.strip_prefix(':'))
            .unwrap_or_else(|| crate::api::data::metric_name(&ds.key, &ds.device_id));
        return Some((ds.device_id.clone(), metric.to_string()));
    }
    if crate::voltrus_plc::is_source_type(&ds.source_type) {
        let metric = config.tag.clone().unwrap_or_else(|| {
            let bare = crate::api::data::metric_name(&ds.key, &ds.device_id);
            bare.split_once(':').map_or(bare, |(_, v)| v).to_string()
        });
        return Some((ds.device_id.clone(), metric));
    }
    let prefix = format!("{}_", protocol_prefix(&ds.source_type)?);
    let device = if ds.device_id.starts_with(&prefix) {
        ds.device_id.clone()
    } else {
        format!("{prefix}{}", ds.device_id)
    };
    let metric = config
        .tag
        .clone()
        .unwrap_or_else(|| match ds.key.split_once(':') {
            Some((_, name)) => name.to_string(),
            None => ds.key.clone(),
        });
    Some((device, metric))
}

/// The cache device id and metric a tag is read under: [`cache_location`]
/// for a device tag, otherwise the tag's own device id and key, as every
/// other tag kind has always been looked up.
pub fn cache_ref(ds: &DataSource) -> (String, String) {
    cache_ref_with(ds, cache_location(ds).as_ref())
}

fn cache_ref_with(ds: &DataSource, location: Option<&(String, String)>) -> (String, String) {
    location.cloned().unwrap_or_else(|| {
        (
            ds.device_id.clone(),
            crate::api::data::metric_name(&ds.key, &ds.device_id).to_string(),
        )
    })
}

/// The value of a device tag (see [`is_device_source_type`]) from the
/// cache. `None` when the device or the metric is not in the cache: nothing
/// was ever read, so there is nothing to show or to judge, and no stand-in
/// value is made up.
pub fn resolve(ds: &DataSource, snapshots: &[DeviceSnapshot]) -> Option<TagValue> {
    let config = TagConfig::of(ds);
    let (device, metric) = cache_location_with(ds, &config)?;
    let snap = snapshots.iter().find(|s| s.device_id == device)?;
    resolve_in(snap, &metric, &config)
}

/// [`resolve`] once the tag's device snapshot is found.
pub(crate) fn resolve_in(
    snap: &DeviceSnapshot,
    metric: &str,
    config: &TagConfig,
) -> Option<TagValue> {
    if snap.status != DeviceStatus::Online {
        return Some(TagValue {
            value: f64::NAN,
            quality: Quality::BadCommFailure,
            ts_ms: snap.ts_ms,
        });
    }
    if let Some(expr) = config.expression.as_deref() {
        return Some(evaluate_expression(expr, snap));
    }
    let value = *snap.metrics.get(metric)?;
    Some(TagValue {
        value,
        quality: snap.quality_of(metric),
        ts_ms: snap.metric_ts(metric),
    })
}

/// Evaluate a tag expression over a device's metrics. The expression gets
/// the quality of its inputs: if it cannot be computed from the good values
/// alone, it leans on a value that is not good.
fn evaluate_expression(expr: &str, snap: &DeviceSnapshot) -> TagValue {
    let ts_ms = snap.ts_ms;
    let value = match crate::expression::evaluate(expr, &snap.metrics) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Expression eval error for {}: {e}", snap.device_id);
            return TagValue {
                value: f64::NAN,
                quality: Quality::BadConfigError,
                ts_ms,
            };
        }
    };
    if !value.is_finite() {
        return TagValue {
            value,
            quality: Quality::Bad,
            ts_ms,
        };
    }
    if snap.quality.is_empty() {
        return TagValue {
            value,
            quality: Quality::Good,
            ts_ms,
        };
    }
    let good: HashMap<String, f64> = snap
        .metrics
        .iter()
        .filter(|(name, _)| snap.quality_of(name).is_good())
        .map(|(name, v)| (name.clone(), *v))
        .collect();
    let quality = if crate::expression::evaluate(expr, &good).is_ok() {
        Quality::Good
    } else {
        // We do not know which input it used; the worst of the device's
        // non-good values is the honest upper bound.
        snap.quality
            .values()
            .fold(Quality::Good, |worst, q| worst.worst(*q))
    };
    TagValue {
        value,
        quality,
        ts_ms,
    }
}

/// The alarm limits of a tag. `None` is a limit that is not set; any number,
/// 0 and negative included, is a limit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Thresholds {
    pub high_warn: Option<f64>,
    pub high_crit: Option<f64>,
    pub low_warn: Option<f64>,
    pub low_crit: Option<f64>,
    pub deadband: f64,
}

/// A high limit from its column and the optional `<name>_enabled` flag in
/// source_config. The columns are NOT NULL and have always used 0 for "not
/// set", so a tag without the flag keeps that reading (only a limit above 0
/// counts); a tag saved with the flag uses the column as is, so 0 and
/// negative limits work. No stored row changes meaning.
fn high_limit(column: f64, flag: Option<bool>) -> Option<f64> {
    match flag {
        Some(true) => Some(column),
        Some(false) => None,
        None => (column > 0.0).then_some(column),
    }
}

impl Thresholds {
    pub fn of(ds: &DataSource) -> Self {
        Self::with_config(ds, &TagConfig::of(ds))
    }

    /// [`Self::of`] with the tag's config already parsed.
    pub fn with_config(ds: &DataSource, config: &TagConfig) -> Self {
        Self {
            high_warn: high_limit(ds.warn_val, config.warn_enabled),
            high_crit: high_limit(ds.crit_val, config.crit_enabled),
            low_warn: config.low_warn,
            low_crit: config.low_crit,
            deadband: config.deadband.unwrap_or(0.0),
        }
    }

    /// The alarm condition `value` is in, if any: (severity, limit, "high" or
    /// "low"). High limits fire at value >= limit, low ones at value <= limit;
    /// critical wins over warning.
    pub fn condition(&self, value: f64) -> Option<(&'static str, f64, &'static str)> {
        if let Some(l) = self.high_crit.filter(|l| value >= *l) {
            Some(("critical", l, "high"))
        } else if let Some(l) = self.high_warn.filter(|l| value >= *l) {
            Some(("warning", l, "high"))
        } else if let Some(l) = self.low_crit.filter(|l| value <= *l) {
            Some(("critical", l, "low"))
        } else {
            self.low_warn
                .filter(|l| value <= *l)
                .map(|l| ("warning", l, "low"))
        }
    }
}

/// The value alarm evaluation may act on: only a good one. A bad or stale
/// value says nothing about the process, so the tag's alarms neither raise
/// nor clear on it.
pub fn alarmable(tag: Option<TagValue>) -> Option<f64> {
    tag.filter(|t| t.quality.is_good() && t.value.is_finite())
        .map(|t| t.value)
}

/// Most decimals a reading or limit is shown with: more is float noise.
const MAX_DECIMALS: usize = 6;

/// The decimals a tag's values are shown with: its configured `decimals`,
/// kept to 0..=6 so a bad setting neither panics nor prints float noise.
fn shown_decimals(decimals: i64) -> usize {
    decimals.clamp(0, MAX_DECIMALS as i64) as usize
}

/// The decimals an alarm limit is shown with: the tag's decimals, or more
/// when the limit needs them, so a limit of 0.05 on a one-decimal tag reads
/// `0.05`, not `0.1`.
fn limit_decimals(threshold: f64, decimals: i64) -> usize {
    let shown = shown_decimals(decimals);
    if !threshold.is_finite() {
        return shown;
    }
    (shown..=MAX_DECIMALS)
        .find(|&d| format!("{threshold:.d$}").parse::<f64>() == Ok(threshold))
        .unwrap_or(MAX_DECIMALS)
}

/// `value` with `decimals` decimals, rounded the way the web client's
/// `toFixed` rounds: to the nearest, halves away from zero, on the exact
/// value of the float (Rust's `{:.N}` rounds exact halves to even, so
/// `0.125` would print `0.12` here and `0.13` in the browser). Never `-0.00`.
/// `NaN` and infinities print as `NaN`, `inf` and `-inf`.
pub fn format_number(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    // The exact decimal expansion, far past any digit that could matter:
    // a tie at digit `decimals + 1` is then a 5 followed only by zeros.
    let long = format!("{:.*}", decimals + 40, value.abs());
    let (int_part, frac_part) = long.split_once('.').unwrap_or((&long, ""));
    let mut digits: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes().take(decimals))
        .collect();
    if frac_part
        .as_bytes()
        .get(decimals)
        .is_some_and(|&d| d >= b'5')
    {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let int_len = digits.len() - decimals;
    let mut out = String::with_capacity(digits.len() + 2);
    if value < 0.0 && digits.iter().any(|&d| d != b'0') {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&digits[..int_len]).unwrap_or("0"));
    if decimals > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&digits[int_len..]).unwrap_or(""));
    }
    out
}

/// `value` rounded to the tag's decimals, for channels that carry a number
/// (webhooks, chat). The same rounding as [`format_reading`], so the number
/// and the text never disagree.
pub fn round_to_decimals(value: f64, decimals: i64) -> f64 {
    format_number(value, shown_decimals(decimals))
        .parse()
        .unwrap_or(value)
}

/// [`round_to_decimals`] for an alarm limit: with the decimals
/// [`format_limit`] shows it with.
pub fn round_limit(threshold: f64, decimals: i64) -> f64 {
    format_number(threshold, limit_decimals(threshold, decimals))
        .parse()
        .unwrap_or(threshold)
}

fn with_unit(number: String, unit: &str) -> String {
    let unit = unit.trim();
    if unit.is_empty() {
        number
    } else if unit.starts_with('%') || unit.starts_with('\u{b0}') {
        format!("{number}{unit}")
    } else {
        format!("{number} {unit}")
    }
}

/// `value` with the tag's decimals and unit, e.g. `2.60 m` or `85.0%`.
pub fn format_reading(value: f64, decimals: i64, unit: &str) -> String {
    with_unit(format_number(value, shown_decimals(decimals)), unit)
}

/// An alarm limit with its unit, with at least the tag's decimals and as
/// many more as the limit needs (up to 6).
pub fn format_limit(threshold: f64, decimals: i64, unit: &str) -> String {
    with_unit(
        format_number(threshold, limit_decimals(threshold, decimals)),
        unit,
    )
}

/// The text of an alarm raised on `ds`: its value and the limit it crossed,
/// both with the tag's decimals and unit.
pub fn alarm_message(
    ds: &DataSource,
    severity: &str,
    alarm_type: &str,
    value: f64,
    threshold: f64,
) -> String {
    let reading = format_reading(value, ds.decimals, &ds.unit);
    let limit = format_limit(threshold, ds.decimals, &ds.unit);
    if alarm_type == "low" {
        format!("{} dropped to {reading} ({severity} low: {limit})", ds.name)
    } else {
        format!("{} reached {reading} ({severity}: {limit})", ds.name)
    }
}

/// An unresolved alarm raised by limit evaluation: what is needed to tell
/// whether the limit it was raised on still exists.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveLimitAlarm {
    pub id: i64,
    pub source_key: String,
    /// "warning" or "critical".
    pub severity: String,
    /// "high" or "low".
    pub alarm_type: String,
    /// The limit the alarm was raised on.
    pub threshold: f64,
    /// The deadband stored with the alarm when it was raised.
    pub deadband: f64,
}

/// Why an active limit alarm is resolved although its value never came back
/// inside the limit it was raised on.
#[derive(Debug, Clone, PartialEq)]
pub struct StaleAlarm {
    pub alarm_id: i64,
    /// `limit_removed`, `limit_changed`, `tag_deleted` or `not_alarmed`.
    pub reason: &'static str,
    /// What happened, for the alarm's audit trail.
    pub message: String,
    /// The tag's value when it was judged, if it had a good one.
    pub value: Option<f64>,
}

/// The limit of `thresholds` an alarm of this direction and severity is
/// raised on. `Err` for a severity limit evaluation never raises.
fn limit_for(thresholds: &Thresholds, alarm_type: &str, severity: &str) -> Result<Option<f64>, ()> {
    match (alarm_type, severity) {
        ("high", "critical") => Ok(thresholds.high_crit),
        ("high", "warning") => Ok(thresholds.high_warn),
        ("low", "critical") => Ok(thresholds.low_crit),
        ("low", "warning") => Ok(thresholds.low_warn),
        _ => Err(()),
    }
}

/// The active limit alarms whose condition no longer exists because the tag
/// changed, not its value: the limit was removed (or disabled), moved past
/// the current value, or the tag was deleted or no longer reads a device.
/// Alarms whose limit is unchanged are left to normal evaluation, which
/// clears them with deadband hysteresis once the value is back.
///
/// A removed limit or a deleted tag clears the alarm whatever the tag's
/// value; a changed limit needs a good value inside the new limit (with the
/// deadband stored on the alarm) to clear it. On a tag with an off delay
/// (ISA-18.2), the value must stay inside the changed limit for that long:
/// `inside_since` keeps, per alarm id, when it was first seen inside (Unix
/// seconds, `now` is the current time); an alarm whose value went back out
/// loses its entry, so a noisy value at the new limit does not clear and
/// re-raise the alarm on every pass.
pub fn stale_alarms(
    active: &[ActiveLimitAlarm],
    sources: &[DataSource],
    snapshots: &[DeviceSnapshot],
    inside_since: &mut HashMap<i64, i64>,
    now: i64,
) -> Vec<StaleAlarm> {
    let mut by_key: HashMap<&str, Vec<&DataSource>> = HashMap::new();
    for ds in sources {
        by_key.entry(ds.key.as_str()).or_default().push(ds);
    }
    let mut still_inside = std::collections::HashSet::new();
    let mut out = Vec::new();
    for alarm in active {
        let same_key: &[&DataSource] = by_key
            .get(alarm.source_key.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let tags: Vec<&DataSource> = same_key
            .iter()
            .copied()
            .filter(|ds| is_device_source_type(&ds.source_type))
            .collect();
        let stale = |reason, message: String, value| StaleAlarm {
            alarm_id: alarm.id,
            reason,
            message,
            value,
        };
        let Some(first) = tags.first() else {
            out.push(if same_key.is_empty() {
                stale(
                    "tag_deleted",
                    format!("Tag {} was deleted", alarm.source_key),
                    None,
                )
            } else {
                stale(
                    "not_alarmed",
                    format!(
                        "{} is no longer read from a device, so it raises no limit alarms",
                        same_key[0].name
                    ),
                    None,
                )
            });
            continue;
        };
        let direction = if alarm.alarm_type == "low" {
            "low"
        } else {
            "high"
        };
        let label = format!("{direction} {} limit", alarm.severity);
        let was = format_limit(alarm.threshold, first.decimals, &first.unit);
        // Alarms are keyed by tag key only; with several device tags sharing a
        // key, a limit still exists while any of them has it.
        let mut limits = Vec::new();
        let mut known = true;
        for tag in &tags {
            match limit_for(&Thresholds::of(tag), &alarm.alarm_type, &alarm.severity) {
                Ok(limit) => limits.push(limit),
                Err(()) => known = false,
            }
        }
        if !known {
            continue;
        }
        if limits.iter().all(Option::is_none) {
            out.push(stale(
                "limit_removed",
                format!("{}: {label} removed (was {was})", first.name),
                alarmable(resolve(first, snapshots)),
            ));
            continue;
        }
        let [tag] = tags.as_slice() else { continue };
        let Some(Some(limit)) = limits.first().copied() else {
            continue;
        };
        if limit == alarm.threshold {
            continue;
        }
        let Some(value) = alarmable(resolve(tag, snapshots)) else {
            continue;
        };
        let cleared = if direction == "low" {
            value > limit + alarm.deadband
        } else {
            value < limit - alarm.deadband
        };
        if !cleared {
            continue;
        }
        let off_delay = tag.off_delay_secs.max(0);
        if off_delay > 0 {
            still_inside.insert(alarm.id);
            let since = *inside_since.entry(alarm.id).or_insert(now);
            if now - since < off_delay {
                continue;
            }
        }
        out.push(stale(
            "limit_changed",
            format!(
                "{}: {label} changed from {was} to {}; {} is inside it",
                tag.name,
                format_limit(limit, tag.decimals, &tag.unit),
                format_reading(value, tag.decimals, &tag.unit)
            ),
            Some(value),
        ));
    }
    inside_since
        .retain(|id, _| still_inside.contains(id) && !out.iter().any(|s| s.alarm_id == *id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alarm_messages_use_the_tag_decimals_and_unit() {
        let mut tag = ds("wtp.filter1_headloss", 2.2, 2.6, serde_json::json!({}));
        tag.name = "Filter F-301 Headloss".into();
        tag.unit = "m".into();
        tag.decimals = 2;
        assert_eq!(
            alarm_message(&tag, "critical", "high", 2.602250099182129, 2.6),
            "Filter F-301 Headloss reached 2.60 m (critical: 2.60 m)"
        );
        tag.unit = "%".into();
        tag.decimals = 1;
        assert_eq!(
            alarm_message(&tag, "warning", "low", 19.94999, 20.0),
            "Filter F-301 Headloss dropped to 19.9% (warning low: 20.0%)"
        );
        tag.unit = String::new();
        tag.decimals = 0;
        assert_eq!(
            alarm_message(&tag, "critical", "high", 1.0, 1.0),
            "Filter F-301 Headloss reached 1 (critical: 1)"
        );
    }

    #[test]
    fn readings_round_to_sane_decimals() {
        assert_eq!(
            format_reading(2.602250099182129, 99, "mg/L"),
            "2.602250 mg/L"
        );
        assert_eq!(format_reading(2.6, -3, "\u{b0}C"), "3\u{b0}C");
        assert_eq!(round_to_decimals(2.602250099182129, 2), 2.6);
        assert_eq!(round_to_decimals(1234.5678, 1), 1234.6);
        assert_eq!(round_to_decimals(f64::MAX, 6), f64::MAX);
    }

    #[test]
    fn halves_round_away_from_zero_like_the_browser() {
        // Exact binary halves: `{:.N}` would give 2, 0.12, -2 (half to even).
        assert_eq!(format_number(2.5, 0), "3");
        assert_eq!(format_number(0.125, 2), "0.13");
        assert_eq!(format_number(-2.5, 0), "-3");
        assert_eq!(format_number(9.995, 2), "9.99"); // 9.99499999... in binary
        assert_eq!(format_number(99.95, 1), "100.0"); // 99.950000000000003
        assert_eq!(format_number(999.5, 0), "1000");
        assert_eq!(round_to_decimals(0.125, 2), 0.13);
    }

    #[test]
    fn negative_readings_and_negative_zero() {
        assert_eq!(format_reading(-12.345, 1, "\u{b0}C"), "-12.3\u{b0}C");
        assert_eq!(format_reading(-0.001, 2, "bar"), "0.00 bar");
        assert_eq!(format_reading(-0.0, 1, ""), "0.0");
        assert_eq!(format_number(-0.4, 0), "0");
        assert_eq!(round_to_decimals(-0.001, 2).to_string(), "0");
        let mut tag = ds("t", -5.0, -10.0, serde_json::json!({}));
        tag.unit = "\u{b0}C".into();
        tag.decimals = 1;
        assert_eq!(
            alarm_message(&tag, "critical", "low", -10.04, -10.0),
            "t dropped to -10.0\u{b0}C (critical low: -10.0\u{b0}C)"
        );
    }

    #[test]
    fn non_finite_readings_do_not_panic() {
        assert_eq!(format_reading(f64::NAN, 2, "m"), "NaN m");
        assert_eq!(format_reading(f64::INFINITY, 2, ""), "inf");
        assert_eq!(format_limit(f64::NEG_INFINITY, 2, "%"), "-inf%");
        assert!(round_to_decimals(f64::NAN, 2).is_nan());
        assert_eq!(round_limit(f64::INFINITY, 1), f64::INFINITY);
        let mut tag = ds("t", 1.0, 2.0, serde_json::json!({}));
        tag.decimals = 1;
        assert_eq!(
            alarm_message(&tag, "warning", "high", f64::NAN, 1.0),
            "t reached NaN (warning: 1.0)"
        );
    }

    #[test]
    fn limits_finer_than_the_tag_decimals_keep_their_digits() {
        let mut tag = ds("ph", 0.5, 0.05, serde_json::json!({}));
        tag.decimals = 0;
        assert_eq!(
            alarm_message(&tag, "warning", "high", 0.7, 0.5),
            "ph reached 1 (warning: 0.5)"
        );
        tag.decimals = 1;
        assert_eq!(
            alarm_message(&tag, "critical", "low", 0.04, 0.05),
            "ph dropped to 0.0 (critical low: 0.05)"
        );
        // A limit never prints more than six decimals, nor fewer than the tag's.
        assert_eq!(format_limit(0.1 + 0.2, 1, ""), "0.300000");
        assert_eq!(format_limit(2.0, 2, "m"), "2.00 m");
        assert_eq!(round_limit(0.05, 1), 0.05);
    }

    fn ds(key: &str, warn: f64, crit: f64, cfg: serde_json::Value) -> DataSource {
        serde_json::from_value(serde_json::json!({
            "id": 1, "key": key, "name": key, "unit": "", "color": "",
            "min_val": 0.0, "max_val": 100.0, "warn_val": warn, "crit_val": crit,
            "base_val": 50.0, "sort_order": 0, "decimals": 1,
            "source_type": "modbus", "source_config": cfg.to_string(),
            "device_id": "plc", "equipment_id": null, "chart_type": "sparkline",
            "path": null
        }))
        .unwrap()
    }

    fn snap(metrics: &[(&str, f64)], quality: &[(&str, Quality)], online: bool) -> DeviceSnapshot {
        DeviceSnapshot {
            device_id: "plc".into(),
            status: if online {
                DeviceStatus::Online
            } else {
                DeviceStatus::Offline
            },
            timestamp: 1,
            metrics: metrics.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            simulated: false,
            protocol: None,
            ts_ms: 1000,
            quality: quality.iter().map(|(k, q)| (k.to_string(), *q)).collect(),
            metric_ts_ms: HashMap::new(),
            quality_detail: Default::default(),
        }
    }

    #[test]
    fn legacy_zero_high_limits_stay_disabled() {
        let t = Thresholds::of(&ds("t", 0.0, 0.0, serde_json::json!({})));
        assert_eq!(t.high_warn, None);
        assert_eq!(t.high_crit, None);
        assert_eq!(t.condition(1000.0), None);
        let t = Thresholds::of(&ds("t", 80.0, 90.0, serde_json::json!({})));
        assert_eq!(t.condition(85.0), Some(("warning", 80.0, "high")));
        assert_eq!(t.condition(95.0), Some(("critical", 90.0, "high")));
    }

    #[test]
    fn enabled_zero_and_negative_high_limits_fire() {
        let cfg = serde_json::json!({"warn_enabled": true, "crit_enabled": true});
        let t = Thresholds::of(&ds("t", -10.0, 0.0, cfg));
        assert_eq!(t.condition(-20.0), None);
        assert_eq!(t.condition(-5.0), Some(("warning", -10.0, "high")));
        assert_eq!(t.condition(0.0), Some(("critical", 0.0, "high")));
    }

    #[test]
    fn a_disabled_flag_switches_a_positive_limit_off() {
        let cfg = serde_json::json!({"warn_enabled": false});
        let t = Thresholds::of(&ds("t", 80.0, 90.0, cfg));
        assert_eq!(t.condition(85.0), None);
        assert_eq!(t.condition(95.0), Some(("critical", 90.0, "high")));
    }

    #[test]
    fn zero_and_negative_low_limits_fire() {
        let cfg = serde_json::json!({"low_warn": 0.0, "low_crit": -5.0});
        let t = Thresholds::of(&ds("t", 0.0, 0.0, cfg));
        assert_eq!(t.condition(1.0), None);
        assert_eq!(t.condition(0.0), Some(("warning", 0.0, "low")));
        assert_eq!(t.condition(-5.0), Some(("critical", -5.0, "low")));
    }

    #[test]
    fn a_missing_metric_is_no_value_not_base_val() {
        let tag = ds("plc.temp", 80.0, 90.0, serde_json::json!({}));
        assert_eq!(resolve(&tag, &[snap(&[("other", 1.0)], &[], true)]), None);
        assert_eq!(resolve(&tag, &[]), None);
        assert_eq!(alarmable(resolve(&tag, &[])), None);
    }

    #[test]
    fn alarms_skip_values_that_are_not_good() {
        let tag = ds("plc.temp", 80.0, 90.0, serde_json::json!({}));
        let fresh = resolve(&tag, &[snap(&[("temp", 95.0)], &[], true)]);
        assert_eq!(alarmable(fresh), Some(95.0));

        for q in [
            Quality::BadDeviceError,
            Quality::UncertainStale,
            Quality::Uncertain,
        ] {
            let v = resolve(&tag, &[snap(&[("temp", 95.0)], &[("temp", q)], true)]);
            assert_eq!(v.unwrap().quality, q);
            assert_eq!(alarmable(v), None, "{q:?}");
        }

        let offline = resolve(&tag, &[snap(&[("temp", 95.0)], &[], false)]).unwrap();
        assert_eq!(offline.quality, Quality::BadCommFailure);
        assert!(offline.value.is_nan());
        assert_eq!(alarmable(Some(offline)), None);
    }

    #[test]
    fn an_expression_takes_the_quality_of_its_inputs() {
        let cfg = serde_json::json!({"expression": "{a} + 1"});
        let tag = ds("plc.sum", 0.0, 0.0, cfg);
        let good = resolve(
            &tag,
            &[snap(
                &[("a", 1.0), ("b", 2.0)],
                &[("b", Quality::Bad)],
                true,
            )],
        )
        .unwrap();
        assert_eq!((good.value, good.quality), (2.0, Quality::Good));

        let stale = resolve(
            &tag,
            &[snap(&[("a", 1.0)], &[("a", Quality::UncertainStale)], true)],
        )
        .unwrap();
        assert_eq!(stale.quality, Quality::UncertainStale);

        let broken = resolve(
            &ds(
                "plc.x",
                0.0,
                0.0,
                serde_json::json!({"expression": "{nope}"}),
            ),
            &[snap(&[("a", 1.0)], &[], true)],
        )
        .unwrap();
        assert_eq!(broken.quality, Quality::BadConfigError);
    }

    /// A tag as the S7, OPC UA and EtherNet/IP managers create it: the
    /// numeric device id and `[s7_]<device name>:<tag name>` as the key.
    fn protocol_tag(source_type: &str, key: &str, device_id: &str, warn: f64) -> DataSource {
        let mut tag = ds(key, warn, 0.0, serde_json::json!({}));
        tag.source_type = source_type.into();
        tag.device_id = device_id.into();
        tag
    }

    /// A cache snapshot as a protocol poller writes it: `<protocol>_<id>`
    /// as the device and the bare tag name as the metric.
    fn poller_snap(device_id: &str, metrics: &[(&str, f64)], online: bool) -> DeviceSnapshot {
        let mut s = snap(metrics, &[], online);
        s.device_id = device_id.into();
        s
    }

    #[test]
    fn s7_opcua_and_enip_tags_read_their_poller_cache() {
        for (source_type, key, cache_device) in [
            ("s7", "s7_Press1:Temp", "s7_3"),
            ("opcua", "Line1:Temp", "opcua_3"),
            ("enip", "Line1:Temp", "enip_3"),
        ] {
            let tag = protocol_tag(source_type, key, "3", 0.0);
            assert_eq!(
                cache_location(&tag),
                Some((cache_device.to_string(), "Temp".to_string())),
                "{source_type}"
            );
            let value = resolve(&tag, &[poller_snap(cache_device, &[("Temp", 42.0)], true)]);
            assert_eq!(
                value.map(|v| (v.value, v.quality)),
                Some((42.0, Quality::Good)),
                "{source_type}"
            );
        }
    }

    #[test]
    fn a_protocol_tag_on_an_offline_device_reads_comm_failure() {
        let tag = protocol_tag("s7", "s7_Press1:Temp", "3", 0.0);
        let value = resolve(&tag, &[poller_snap("s7_3", &[("Temp", 42.0)], false)]).unwrap();
        assert_eq!(value.quality, Quality::BadCommFailure);
    }

    #[test]
    fn a_protocol_tag_over_its_limit_is_in_alarm() {
        let tag = protocol_tag("opcua", "Line1:Temp", "3", 40.0);
        let value = alarmable(resolve(
            &tag,
            &[poller_snap("opcua_3", &[("Temp", 42.0)], true)],
        ))
        .unwrap();
        assert!(is_device_source_type(&tag.source_type));
        assert_eq!(
            Thresholds::of(&tag).condition(value),
            Some(("warning", 40.0, "high"))
        );
    }

    #[test]
    fn simulated_tags_have_no_cache_location() {
        let mut tag = ds("plc.x", 0.0, 0.0, serde_json::json!({}));
        tag.source_type = "random_walk".into();
        assert_eq!(cache_location(&tag), None);
        assert!(!is_device_source_type("random_walk"));
        assert!(is_simulated_source_type("random_walk"));
        assert_eq!(history_location(&tag), None);
        assert_eq!(cache_ref(&tag), ("plc".to_string(), "x".to_string()));
    }

    #[test]
    fn only_listed_types_are_simulated() {
        for device in ["modbus", "s7", "opcua", "enip", "iec104", INTERNAL] {
            assert!(!is_simulated_source_type(device), "{device}");
        }
        for fed in ["api", "voltrus-plc", "bacnet", "", "no such type"] {
            let mut tag = ds("plc.x", 0.0, 0.0, serde_json::json!({}));
            tag.source_type = fed.into();
            assert_eq!(
                history_location(&tag),
                Some(("plc".to_string(), "x".to_string())),
                "{fed}"
            );
        }
    }

    #[test]
    fn the_recorded_tag_name_wins_over_the_key() {
        // A device named after its address: the key has two ':'.
        let mut tag = protocol_tag("s7", "s7_10.0.0.5:102:temp", "3", 0.0);
        assert_eq!(
            cache_location(&tag),
            Some(("s7_3".to_string(), "102:temp".to_string()))
        );
        tag.source_config = serde_json::json!({"tag": "temp"}).to_string();
        assert_eq!(
            cache_location(&tag),
            Some(("s7_3".to_string(), "temp".to_string()))
        );
    }

    #[test]
    fn a_protocol_tag_without_a_colon_uses_its_key_on_its_protocol_device() {
        let tag = protocol_tag("s7", "temp", "3", 0.0);
        assert_eq!(
            cache_location(&tag),
            Some(("s7_3".to_string(), "temp".to_string()))
        );
        assert_eq!(cache_ref(&tag), ("s7_3".to_string(), "temp".to_string()));
    }

    #[test]
    fn ethernet_ip_is_the_enip_poller() {
        let tag = protocol_tag("ethernet_ip", "Line1:Count", "4", 0.0);
        assert!(is_device_source_type("ethernet_ip"));
        assert_eq!(
            cache_location(&tag),
            Some(("enip_4".to_string(), "Count".to_string()))
        );
    }

    fn active(id: i64, severity: &str, alarm_type: &str, threshold: f64) -> ActiveLimitAlarm {
        ActiveLimitAlarm {
            id,
            source_key: "plc.flow".into(),
            severity: severity.into(),
            alarm_type: alarm_type.into(),
            threshold,
            deadband: 0.0,
        }
    }

    /// [`stale_alarms`] for tags without an off delay.
    fn stale_now(
        active: &[ActiveLimitAlarm],
        sources: &[DataSource],
        snapshots: &[DeviceSnapshot],
    ) -> Vec<StaleAlarm> {
        stale_alarms(active, sources, snapshots, &mut HashMap::new(), 0)
    }

    fn flow_tag(warn: f64, crit: f64, cfg: serde_json::Value) -> DataSource {
        let mut tag = ds("plc.flow", warn, crit, cfg);
        tag.name = "Intake Flow".into();
        tag.unit = "m³/h".into();
        tag.decimals = 0;
        tag
    }

    #[test]
    fn a_removed_limit_clears_its_alarm_whatever_the_value() {
        let alarms = [active(7, "critical", "high", 90.0)];
        let tag = flow_tag(0.0, 0.0, serde_json::json!({}));
        let snaps = [snap(&[("flow", 1178.0)], &[], true)];
        let stale = stale_now(&alarms, std::slice::from_ref(&tag), &snaps);
        assert_eq!(
            stale,
            vec![StaleAlarm {
                alarm_id: 7,
                reason: "limit_removed",
                message: "Intake Flow: high critical limit removed (was 90 m³/h)".into(),
                value: Some(1178.0),
            }]
        );
        // No good value (device offline) does not keep it: the limit is gone.
        let offline = [snap(&[("flow", 1178.0)], &[], false)];
        let stale = stale_now(&alarms, std::slice::from_ref(&tag), &offline);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].value, None);
        // Switched off with the enabled flag counts as removed too.
        let disabled = flow_tag(0.0, 90.0, serde_json::json!({"crit_enabled": false}));
        assert_eq!(
            stale_now(&alarms, &[disabled], &snaps)[0].reason,
            "limit_removed"
        );
    }

    #[test]
    fn a_removed_low_limit_clears_its_alarm() {
        let alarms = [active(3, "warning", "low", 20.0)];
        let tag = flow_tag(0.0, 0.0, serde_json::json!({"low_crit": 10.0}));
        let stale = stale_now(&alarms, &[tag], &[snap(&[("flow", 15.0)], &[], true)]);
        assert_eq!(stale[0].reason, "limit_removed");
        assert_eq!(
            stale[0].message,
            "Intake Flow: low warning limit removed (was 20 m³/h)"
        );
    }

    #[test]
    fn a_limit_raised_above_the_value_clears_its_alarm() {
        let alarms = [active(7, "critical", "high", 90.0)];
        let snaps = [snap(&[("flow", 1178.0)], &[], true)];
        let raised = flow_tag(0.0, 2000.0, serde_json::json!({}));
        let stale = stale_now(&alarms, &[raised], &snaps);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].reason, "limit_changed");
        assert_eq!(
            stale[0].message,
            "Intake Flow: high critical limit changed from 90 m³/h to 2000 m³/h; 1178 m³/h is inside it"
        );
        // Raised, but the value is still over it: the alarm stays.
        let still_over = flow_tag(0.0, 1000.0, serde_json::json!({}));
        assert!(stale_now(&alarms, &[still_over], &snaps).is_empty());
        // Inside the new limit but not by the alarm's deadband: it stays. The
        // deadband stored with the alarm counts, not the tag's current one.
        let mut banded = alarms.clone();
        banded[0].deadband = 5.0;
        let in_band = flow_tag(0.0, 1180.0, serde_json::json!({}));
        assert!(stale_now(&banded, &[in_band], &snaps).is_empty());
        let tag_band_only = flow_tag(0.0, 1180.0, serde_json::json!({"deadband": 5.0}));
        assert_eq!(stale_now(&alarms, &[tag_band_only], &snaps).len(), 1);
        // Without a good value a changed limit is not judged.
        let raised = flow_tag(0.0, 2000.0, serde_json::json!({}));
        let bad = [snap(&[("flow", 1178.0)], &[("flow", Quality::Bad)], true)];
        assert!(stale_now(&alarms, &[raised], &bad).is_empty());
    }

    #[test]
    fn a_lowered_low_limit_clears_its_alarm() {
        let alarms = [active(4, "critical", "low", 10.0)];
        let tag = flow_tag(0.0, 0.0, serde_json::json!({"low_crit": 5.0}));
        let stale = stale_now(&alarms, &[tag], &[snap(&[("flow", 8.0)], &[], true)]);
        assert_eq!(stale[0].reason, "limit_changed");
    }

    #[test]
    fn an_unchanged_limit_is_left_to_normal_evaluation() {
        let alarms = [active(7, "critical", "high", 90.0)];
        let tag = flow_tag(0.0, 90.0, serde_json::json!({}));
        let snaps = [snap(&[("flow", 50.0)], &[], true)];
        assert!(stale_now(&alarms, &[tag], &snaps).is_empty());
    }

    #[test]
    fn a_deleted_or_unpolled_tag_clears_its_alarms() {
        let alarms = [active(7, "warning", "high", 80.0)];
        let stale = stale_now(&alarms, &[], &[]);
        assert_eq!(stale[0].reason, "tag_deleted");
        assert_eq!(stale[0].message, "Tag plc.flow was deleted");

        let mut simulated = flow_tag(80.0, 90.0, serde_json::json!({}));
        simulated.source_type = "random_walk".into();
        let stale = stale_now(&alarms, &[simulated], &[]);
        assert_eq!(stale[0].reason, "not_alarmed");
    }

    #[test]
    fn a_limit_kept_by_another_tag_with_the_same_key_keeps_the_alarm() {
        let alarms = [active(7, "critical", "high", 90.0)];
        let without = flow_tag(0.0, 0.0, serde_json::json!({}));
        let mut with = flow_tag(0.0, 90.0, serde_json::json!({}));
        with.id = 2;
        let snaps = [snap(&[("flow", 1178.0)], &[], true)];
        assert!(stale_now(&alarms, &[without, with], &snaps).is_empty());
    }

    #[test]
    fn a_changed_limit_waits_for_the_off_delay() {
        let alarms = [active(7, "critical", "high", 90.0)];
        let mut tag = flow_tag(0.0, 1180.0, serde_json::json!({}));
        tag.off_delay_secs = 30;
        let inside = [snap(&[("flow", 1178.0)], &[], true)];
        let outside = [snap(&[("flow", 1181.0)], &[], true)];
        let mut since = HashMap::new();
        let tags = std::slice::from_ref(&tag);
        // Just inside the raised limit: the delay starts, nothing clears yet.
        assert!(stale_alarms(&alarms, tags, &inside, &mut since, 100).is_empty());
        assert!(stale_alarms(&alarms, tags, &inside, &mut since, 120).is_empty());
        // Noise takes it back over the limit: the delay starts again.
        assert!(stale_alarms(&alarms, tags, &outside, &mut since, 125).is_empty());
        assert!(since.is_empty());
        assert!(stale_alarms(&alarms, tags, &inside, &mut since, 130).is_empty());
        assert!(stale_alarms(&alarms, tags, &inside, &mut since, 159).is_empty());
        // Inside for the whole off delay: it clears, and its entry goes.
        let stale = stale_alarms(&alarms, tags, &inside, &mut since, 160);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].reason, "limit_changed");
        assert!(since.is_empty());
        // A removed limit still clears at once, delay or not.
        let mut removed = flow_tag(0.0, 0.0, serde_json::json!({}));
        removed.off_delay_secs = 30;
        let stale = stale_alarms(&alarms, &[removed], &inside, &mut since, 200);
        assert_eq!(stale[0].reason, "limit_removed");
    }
}
