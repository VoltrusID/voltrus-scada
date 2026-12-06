//! Project inspections (docs/studio.md#inspections): engineering best
//! practice checked on a project, JetBrains style. Each finding has a rule,
//! a severity, where it is (`section[key]`), what is wrong and, where one is
//! safe, a quick fix: the entity with the fix applied, which an import in
//! merge mode writes (so a fix is reviewed and applied like any change).
//!
//! The checks read the project ([`ProjectDoc`]), its playbook files
//! (`playbook/alarm-philosophy.yaml`, `playbook/tag-naming.yaml`) and, when a
//! runtime is at hand, its facts ([`RuntimeFacts`]: alarm chatter, standing
//! and shelved alarms, the listen address). Findings are suppressed only with
//! a reason, in `playbook/inspections.yaml`; a suppression without one is a
//! finding itself.
//!
//! `voltrus project inspect <PATH> [--config CONFIG] [--json] [--strict]` runs
//! them; Studio shows them on its Project page.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_yaml_neo::{Mapping, Value};

use super::model::ProjectDoc;

/// The playbook folder of a project directory; the import leaves it alone.
pub const PLAYBOOK_DIR: &str = "playbook";
pub const PHILOSOPHY_FILE: &str = "alarm-philosophy.yaml";
pub const NAMING_FILE: &str = "tag-naming.yaml";
pub const SUPPRESSIONS_FILE: &str = "inspections.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
    Info,
}

/// A safe change that resolves a finding: `entity` replaces the entity of
/// `section`, and each of `more` the entity of its section (one import in
/// merge mode).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fix {
    pub label: String,
    pub section: String,
    pub entity: Mapping,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<FixPart>,
}

/// Another entity a [`Fix`] changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FixPart {
    pub section: String,
    pub entity: Mapping,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Level,
    /// `section[key]`, or the section alone for a project-wide finding.
    pub at: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

/// `playbook/alarm-philosophy.yaml`: the project's alarm rules (ISA-18.2).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Philosophy {
    /// Deadband a fix gives an analog alarm, in percent of the tag's span.
    pub default_deadband_pct: f64,
    /// On-delay a fix gives a chattering alarm, in seconds.
    pub chatter_on_delay_secs: i64,
    /// Most of the configured alarm limits that may be critical (percent).
    pub max_critical_pct: f64,
    /// Fewest limits before the share of critical ones is judged.
    pub min_limits_for_share: usize,
    /// An alarm active longer than this is a standing alarm (hours).
    pub standing_hours: i64,
}

impl Default for Philosophy {
    fn default() -> Self {
        Self {
            default_deadband_pct: 1.0,
            chatter_on_delay_secs: crate::alarm_chatter::CHATTERING_ON_DELAY_SECS,
            max_critical_pct: 20.0,
            min_limits_for_share: 5,
            standing_hours: 24,
        }
    }
}

/// `playbook/tag-naming.yaml`: the rule tag keys follow.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Naming {
    /// A regular expression a tag key must match in full.
    pub pattern: Option<String>,
    /// What the pattern means, for the message (e.g. `area_equipment_signal`).
    pub description: Option<String>,
    /// What the rule checks: the tag `key` (default) or its display `name`.
    pub applies_to: NamingTarget,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NamingTarget {
    #[default]
    Key,
    Name,
}

impl NamingTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Name => "name",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suppression {
    pub rule: String,
    /// `section[key]`; absent: every finding of the rule.
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Suppressions {
    pub suppress: Vec<Suppression>,
}

/// The playbook files of a project.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Playbook {
    pub philosophy: Philosophy,
    pub naming: Naming,
    pub suppressions: Suppressions,
}

fn read_yaml<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T> {
    if !path.is_file() {
        return Ok(T::default());
    }
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    if text.trim().is_empty() {
        return Ok(T::default());
    }
    serde_yaml_neo::from_str(&text).with_context(|| path.display().to_string())
}

impl Playbook {
    /// The playbook of the project directory `root` (defaults for files that
    /// are missing; a single-file project has none).
    pub fn read(root: &Path) -> Result<Self> {
        if !root.is_dir() {
            return Ok(Self::default());
        }
        let dir = root.join(PLAYBOOK_DIR);
        Ok(Self {
            philosophy: read_yaml(&dir.join(PHILOSOPHY_FILE))?,
            naming: read_yaml(&dir.join(NAMING_FILE))?,
            suppressions: read_yaml(&dir.join(SUPPRESSIONS_FILE))?,
        })
    }
}

/// What a running server knows that the files do not.
#[derive(Debug, Clone, Default)]
pub struct RuntimeFacts {
    /// Tags (`device/key` or bare key) whose alarm chattered in the last day.
    pub chattering: Vec<String>,
    /// Active alarms: source key, source name, seconds active.
    pub standing: Vec<(String, String, i64)>,
    /// Shelved alarms with no expiry: id, source name.
    pub shelved_forever: Vec<(i64, String)>,
    /// The address the server listens on (`server_host`).
    pub listen_host: Option<String>,
    /// Accounts whose password is still the generated one, or their name.
    pub default_credentials: Vec<String>,
    /// The built-in MQTT broker, when enabled: its port and auth mode.
    pub mqtt_broker: Option<(u16, String)>,
    /// High availability is on without TLS on the link between the nodes.
    pub ha_without_tls: bool,
}

/// Whether `host` is this computer only.
fn loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "[::1]" | "localhost")
}

fn num(m: &Mapping, key: &str) -> Option<f64> {
    m.get(key)
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)))
}

fn text<'a>(m: &'a Mapping, key: &str) -> Option<&'a str> {
    m.get(key).and_then(Value::as_str)
}

fn tag_ref(tag: &Mapping) -> String {
    let key = text(tag, "key").unwrap_or_default();
    match text(tag, "device") {
        Some(device) if !device.is_empty() => format!("{device}/{key}"),
        _ => key.to_owned(),
    }
}

fn alarm(tag: &Mapping) -> Option<&Mapping> {
    tag.get("alarm").and_then(Value::as_mapping)
}

/// Alarm limits a tag sets, as (name, value): the high ones count when not
/// zero (zero is "none" in the database), the low ones when present.
fn limits(alarm: &Mapping) -> Vec<(&'static str, f64)> {
    let mut out = Vec::new();
    for key in ["warn", "crit"] {
        if let Some(v) = num(alarm, key).filter(|v| *v != 0.0) {
            out.push((key, v));
        }
    }
    for key in ["low_warn", "low_crit"] {
        if let Some(v) = num(alarm, key) {
            out.push((key, v));
        }
    }
    out
}

/// A tag that reads a two-state signal: its span is 0..1 or it is named
/// like a state, so a deadband means nothing.
fn digital(tag: &Mapping) -> bool {
    let (min, max) = (
        num(tag, "min").unwrap_or(0.0),
        num(tag, "max").unwrap_or(0.0),
    );
    min == 0.0 && max == 1.0
}

/// A rounded value with three significant digits, for suggested numbers.
fn round3(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let digits = 2 - v.abs().log10().floor() as i32;
    let factor = 10f64.powi(digits);
    (v * factor).round() / factor
}

fn with(entity: &Mapping, path: &[&str], value: Value) -> Mapping {
    let mut out = entity.clone();
    match path {
        [key] => {
            out.insert(Value::from(*key), value);
        }
        [outer, key] => {
            let mut inner = out
                .get(*outer)
                .and_then(Value::as_mapping)
                .cloned()
                .unwrap_or_default();
            inner.insert(Value::from(*key), value);
            out.insert(Value::from(*outer), Value::Mapping(inner));
        }
        _ => {}
    }
    out
}

/// A unit that carries a scale, `0.1 A` or `x10 kWh`: the factor and the
/// unit without it.
fn scaled_unit(unit: &str) -> Option<(f64, String)> {
    let unit = unit.trim();
    let body = unit
        .strip_prefix(['x', 'X', '×'])
        .map(str::trim_start)
        .unwrap_or(unit);
    let end = body
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(body.len());
    let (number, rest) = body.split_at(end);
    let rest = rest.trim();
    let factor: f64 = number.parse().ok()?;
    (factor > 0.0
        && factor != 1.0
        && !rest.is_empty()
        && rest.starts_with(|c: char| c.is_alphabetic() || c == '%' || c == '°'))
    .then(|| (factor, rest.to_owned()))
}

const WIDE: [&str; 6] = ["int32", "uint32", "float32", "int64", "uint64", "float64"];

/// Run every inspection on `doc` with its `playbook` and, when given, the
/// `runtime`'s facts. Suppressed findings are left out; how many were is the
/// second value.
pub fn inspect(
    doc: &ProjectDoc,
    playbook: &Playbook,
    runtime: Option<&RuntimeFacts>,
) -> (Vec<Finding>, usize) {
    let mut out = Vec::new();
    let philosophy = &playbook.philosophy;
    let tags = doc.entities("tags");

    // Alarms.
    let mut total_limits = 0usize;
    let mut critical_limits = 0usize;
    for tag in tags {
        let Some(alarm) = alarm(tag) else { continue };
        let set = limits(alarm);
        if set.is_empty() {
            continue;
        }
        total_limits += set.len();
        critical_limits += set.iter().filter(|(k, _)| k.ends_with("crit")).count();
        let at = format!("tags[{}]", tag_ref(tag));
        let deadband = num(alarm, "deadband").unwrap_or(0.0);
        if !digital(tag) && deadband == 0.0 {
            let span = num(tag, "max").unwrap_or(0.0) - num(tag, "min").unwrap_or(0.0);
            let fix = (span > 0.0).then(|| {
                let value = round3(span * philosophy.default_deadband_pct / 100.0);
                Fix {
                    label: format!(
                        "Set the deadband to {value} ({}% of the span)",
                        philosophy.default_deadband_pct
                    ),
                    section: "tags".into(),
                    entity: with(tag, &["alarm", "deadband"], Value::from(value)),
                    more: vec![],
                }
            });
            out.push(Finding {
                rule: "alarm-deadband-zero",
                severity: Level::Warning,
                at: at.clone(),
                message: "Analog alarm with no deadband: noise at the limit raises and clears it again and again.".into(),
                fix,
            });
        }
        if text(alarm, "action").is_none_or(|a| a.trim().is_empty()) {
            out.push(Finding {
                rule: "alarm-no-action-text",
                severity: Level::Warning,
                at: at.clone(),
                message: "Alarm with no operator action: ISA-18.2 wants every alarm to say what the operator does about it (alarm.action, shown in the alarm sheet).".into(),
                fix: None,
            });
        }
        if let Some(facts) = runtime {
            let on_delay = num(alarm, "on_delay_secs").unwrap_or(0.0);
            let key = text(tag, "key").unwrap_or_default();
            let noisy = facts
                .chattering
                .iter()
                .any(|c| *c == tag_ref(tag) || c == key);
            if noisy && on_delay == 0.0 {
                out.push(Finding {
                    rule: "alarm-chatter-no-on-delay",
                    severity: Level::Warning,
                    at,
                    message: format!(
                        "The alarm chattered ({} or more per hour) and has no on-delay.",
                        crate::alarm_chatter::CHATTER_PER_HOUR
                    ),
                    fix: Some(Fix {
                        label: format!(
                            "Set the on-delay to {} s",
                            philosophy.chatter_on_delay_secs
                        ),
                        section: "tags".into(),
                        entity: with(
                            tag,
                            &["alarm", "on_delay_secs"],
                            Value::from(philosophy.chatter_on_delay_secs),
                        ),
                        more: vec![],
                    }),
                });
            }
        }
    }
    if total_limits >= philosophy.min_limits_for_share {
        let pct = critical_limits as f64 * 100.0 / total_limits as f64;
        if pct > philosophy.max_critical_pct {
            out.push(Finding {
                rule: "alarm-critical-share",
                severity: Level::Warning,
                at: "tags".into(),
                message: format!(
                    "{critical_limits} of {total_limits} alarm limits ({pct:.0}%) are critical; the philosophy allows {}%. Too many top-priority alarms hide the ones that matter.",
                    philosophy.max_critical_pct
                ),
                fix: None,
            });
        }
    }

    // Modbus addressing.
    for device in doc.entities("modbus_devices") {
        let id = text(device, "id").unwrap_or_default();
        let registers = device
            .get("registers")
            .and_then(Value::as_sequence)
            .cloned()
            .unwrap_or_default();
        let linked = text(device, "template_id").is_some();
        let endianness = text(device, "endianness").unwrap_or("big");
        let wide: Vec<&str> = registers
            .iter()
            .filter_map(Value::as_mapping)
            .filter(|r| text(r, "register_type").is_some_and(|t| WIDE.contains(&t)))
            .filter_map(|r| text(r, "name"))
            .collect();
        if !wide.is_empty() && !linked && endianness == "big" {
            out.push(Finding {
                rule: "modbus-word-order",
                severity: Level::Warning,
                at: format!("modbus_devices[{id}]"),
                message: format!(
                    "{} 32/64-bit point(s) ({}) read with the default word order (AB CD). Confirm it against the device (Voltrus Tools shows all four orders side by side), then set it or suppress this with the reason.",
                    wide.len(),
                    wide.iter().take(3).copied().collect::<Vec<_>>().join(", ")
                ),
                fix: None,
            });
        }
        for (index, register) in registers.iter().enumerate() {
            let Some(register) = register.as_mapping() else {
                continue;
            };
            let Some(address) = register.get("address").and_then(Value::as_i64) else {
                continue;
            };
            if address < 30001 {
                continue;
            }
            let name = text(register, "name").unwrap_or_default();
            let zero_based = register
                .get("zero_based")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let offset = if address >= 40001 {
                address - 40001
            } else {
                address - 30001
            };
            let area = if address >= 40001 { "holding" } else { "input" };
            let mut fixed_register = register.clone();
            fixed_register.insert("address".into(), Value::from(offset));
            fixed_register.insert("zero_based".into(), Value::from(true));
            fixed_register.insert("register_area".into(), Value::from(area));
            let mut fixed = registers.clone();
            fixed[index] = Value::Mapping(fixed_register);
            let fix = Fix {
                label: format!("Write it as {area} offset {offset}"),
                section: "modbus_devices".into(),
                entity: with(device, &["registers"], Value::Sequence(fixed)),
                more: vec![],
            };
            let (severity, message) = if zero_based {
                (
                    Level::Error,
                    format!(
                        "{name}: {address} looks like a Modicon reference typed into a 0-based offset field; the poller reads offset {address}, which is almost certainly wrong."
                    ),
                )
            } else {
                (
                    Level::Warning,
                    format!(
                        "{name}: address {address} is a Modicon reference, converted to {area} offset {offset} when polled. Write the 0-based offset and its area so the point list says what goes on the wire."
                    ),
                )
            };
            out.push(Finding {
                rule: "modbus-modicon-address",
                severity,
                at: format!("modbus_devices[{id}].registers[{name}]"),
                message,
                fix: Some(fix),
            });
        }
    }

    // Modbus: registers that overlap, and scaling left in the unit.
    for device in doc.entities("modbus_devices") {
        let id = text(device, "id").unwrap_or_default();
        let registers: Vec<Mapping> = device
            .get("registers")
            .and_then(Value::as_sequence)
            .map(|regs| regs.iter().filter_map(Value::as_mapping).cloned().collect())
            .unwrap_or_default();
        let mut spans: Vec<(String, i64, i64, String)> = registers
            .iter()
            .filter_map(|r| {
                let area = text(r, "register_area").unwrap_or("holding").to_owned();
                let address = r.get("address").and_then(Value::as_i64)?;
                let zero_based = r
                    .get("zero_based")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let wire = if zero_based || address < 30001 {
                    address
                } else if address >= 40001 {
                    address - 40001
                } else {
                    address - 30001
                };
                let width = if matches!(area.as_str(), "coil" | "discrete") {
                    1
                } else {
                    match text(r, "register_type").unwrap_or("float32") {
                        "int64" | "uint64" | "float64" => 4,
                        "int32" | "uint32" | "float32" => 2,
                        _ => 1,
                    }
                };
                Some((area, wire, wire + width, text(r, "name")?.to_owned()))
            })
            .collect();
        spans.sort();
        for pair in spans.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.0 == b.0 && b.1 < a.2 {
                out.push(Finding {
                    rule: "modbus-register-overlap",
                    severity: Level::Error,
                    at: format!("modbus_devices[{id}].registers[{}]", b.3),
                    message: format!(
                        "{} ({} {}) overlaps {} ({} {}..{}): one of them reads half of the other's value (wrong width, or a 1-based address).",
                        b.3, b.0, b.1, a.3, a.0, a.1, a.2 - 1
                    ),
                    fix: None,
                });
            }
        }
        for (index, register) in registers.iter().enumerate() {
            let name = text(register, "name").unwrap_or_default();
            let scale = num(register, "scale").unwrap_or(1.0);
            if scale != 1.0 {
                continue;
            }
            let Some(tag) = tags.iter().find(|t| {
                text(t, "key") == Some(name) && text(t, "device").is_some_and(|d| d == id)
            }) else {
                continue;
            };
            let unit = text(tag, "unit").unwrap_or_default();
            let Some((factor, rest)) = scaled_unit(unit) else {
                continue;
            };
            let mut fixed = registers.clone();
            fixed[index].insert("scale".into(), Value::from(factor));
            out.push(Finding {
                rule: "modbus-scale-unit",
                severity: Level::Warning,
                at: format!("tags[{id}/{name}]"),
                message: format!(
                    "The unit \"{unit}\" carries a scale ({factor}) but the register's scale is 1: the tag shows raw counts."
                ),
                fix: Some(Fix {
                    label: format!("Scale by {factor}, unit \"{rest}\""),
                    section: "modbus_devices".into(),
                    entity: with(
                        device,
                        &["registers"],
                        Value::Sequence(fixed.into_iter().map(Value::Mapping).collect()),
                    ),
                    more: vec![FixPart {
                        section: "tags".into(),
                        entity: with(tag, &["unit"], Value::from(rest)),
                    }],
                }),
            });
        }
    }

    // OT exposure in the project: OPC UA without security.
    for device in doc.entities("opcua_devices") {
        let policy = text(device, "security_policy").unwrap_or("none");
        let mode = text(device, "security_mode").unwrap_or("none");
        if policy.eq_ignore_ascii_case("none") || mode.eq_ignore_ascii_case("none") {
            out.push(Finding {
                rule: "protocol-no-tls",
                severity: Level::Warning,
                at: format!("opcua_devices[{}]", text(device, "name").unwrap_or_default()),
                message: "OPC UA session without security (policy or mode none): values and writes cross the network unsigned and unencrypted. Use Basic256Sha256 with SignAndEncrypt where the server offers it.".into(),
                fix: None,
            });
        }
    }

    // Tag naming.
    if let Some(pattern) = playbook.naming.pattern.as_deref() {
        match regex::Regex::new(&format!("^(?:{pattern})$")) {
            Ok(re) => {
                let field = playbook.naming.applies_to.as_str();
                for tag in tags {
                    let key = text(tag, field).unwrap_or_default();
                    if !re.is_match(key) {
                        out.push(Finding {
                            rule: "tag-naming",
                            severity: Level::Info,
                            at: format!("tags[{}]", tag_ref(tag)),
                            message: format!(
                                "{key} does not follow the naming rule{}.",
                                playbook
                                    .naming
                                    .description
                                    .as_deref()
                                    .map(|d| format!(" ({d})"))
                                    .unwrap_or_default()
                            ),
                            fix: None,
                        });
                    }
                }
            }
            Err(error) => out.push(Finding {
                rule: "playbook-invalid",
                severity: Level::Error,
                at: format!("{PLAYBOOK_DIR}/{NAMING_FILE}"),
                message: format!("pattern is not a regular expression: {error}"),
                fix: None,
            }),
        }
    }

    // What only a running server knows.
    if let Some(facts) = runtime {
        let limit = philosophy.standing_hours * 3600;
        for (key, name, secs) in &facts.standing {
            if *secs > limit {
                out.push(Finding {
                    rule: "alarm-standing",
                    severity: Level::Warning,
                    at: format!("alarms[{key}]"),
                    message: format!(
                        "{name} has been in alarm for {} h (more than {} h): a standing alarm teaches operators to ignore the list. Fix the cause, the limit, or shelve it with a reason and an expiry.",
                        secs / 3600,
                        philosophy.standing_hours
                    ),
                    fix: None,
                });
            }
        }
        for (id, name) in &facts.shelved_forever {
            out.push(Finding {
                rule: "alarm-shelved-no-expiry",
                severity: Level::Error,
                at: format!("alarms[#{id}]"),
                message: format!(
                    "{name} is shelved with no expiry: it will never come back on its own."
                ),
                fix: None,
            });
        }
        let exposed = facts.listen_host.as_deref().is_some_and(|h| !loopback(h));
        if exposed {
            for user in &facts.default_credentials {
                out.push(Finding {
                    rule: "service-default-credentials",
                    severity: Level::Error,
                    at: format!("users[{user}]"),
                    message: format!(
                        "{user} still has its generated or default password on a server other computers reach. Set a real one (or disable the account)."
                    ),
                    fix: None,
                });
            }
        }
        if let Some((port, auth)) = &facts.mqtt_broker {
            let open = auth.eq_ignore_ascii_case("none");
            out.push(Finding {
                rule: "protocol-no-tls",
                severity: if open { Level::Error } else { Level::Warning },
                at: "config.yaml[mqtt_broker]".into(),
                message: format!(
                    "The built-in MQTT broker serves port {port} without TLS{}. Keep it on the OT segment and put a TLS proxy in front of anything that crosses it.",
                    if open { " and without authentication" } else { "" }
                ),
                fix: None,
            });
        }
        if facts.ha_without_tls {
            out.push(Finding {
                rule: "protocol-no-tls",
                severity: Level::Warning,
                at: "config.yaml[ha]".into(),
                message: "The high-availability link between the nodes has no TLS.".into(),
                fix: None,
            });
        }
        if let Some(host) = facts.listen_host.as_deref()
            && matches!(host, "0.0.0.0" | "::" | "[::]" | "")
        {
            out.push(Finding {
                rule: "service-all-interfaces",
                severity: Level::Warning,
                at: "config.yaml[server_host]".into(),
                message: format!(
                    "The server listens on every interface ({}). Bind it to the interface of the network it serves (OT segmentation).",
                    if host.is_empty() { "unset" } else { host }
                ),
                fix: None,
            });
        }
    }

    // Suppressions: only with a reason.
    let mut suppressed = 0;
    for s in &playbook.suppressions.suppress {
        if s.reason.trim().is_empty() {
            out.push(Finding {
                rule: "suppression-without-reason",
                severity: Level::Error,
                at: format!("{PLAYBOOK_DIR}/{SUPPRESSIONS_FILE}[{}]", s.rule),
                message: "A suppression needs a reason; it is ignored until it has one.".into(),
                fix: None,
            });
        }
    }
    out.retain(|finding| {
        let hidden = playbook.suppressions.suppress.iter().any(|s| {
            !s.reason.trim().is_empty()
                && s.rule == finding.rule
                && s.at.as_deref().is_none_or(|at| at == finding.at)
        });
        if hidden {
            suppressed += 1;
        }
        !hidden
    });
    out.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.at.cmp(&b.at)));
    (out, suppressed)
}

/// Read what a server's database and config know (`--config`).
pub async fn runtime_facts(
    storage: &crate::storage::Storage,
    config: &crate::models::AppConfig,
    now: i64,
) -> Result<RuntimeFacts> {
    let analytics = storage
        .get_alarm_analytics(Some(now - 24 * 3600), Some(now))
        .await?;
    let chattering = analytics
        .into_iter()
        .filter(|e| e.chattering)
        .map(|e| e.source_key)
        .collect();
    let mut standing = Vec::new();
    for status in ["active", "acknowledged"] {
        for alarm in storage.list_alarms(Some(status), 1000).await? {
            if alarm.resolved_at.is_none() {
                standing.push((
                    alarm.source_key,
                    alarm.source_name,
                    now - alarm.triggered_at,
                ));
            }
        }
    }
    let shelved_forever = storage
        .list_alarms(Some("shelved"), 1000)
        .await?
        .into_iter()
        .filter(|a| a.shelved_until.is_none())
        .map(|a| (a.id, a.source_name))
        .collect();
    let mut default_credentials = Vec::new();
    for user in storage.list_users().await? {
        if user.disabled {
            continue;
        }
        let same = crate::api::auth::verify_password(&user.username, &user.password_hash);
        if user.must_change_password || same {
            default_credentials.push(user.username);
        }
    }
    Ok(RuntimeFacts {
        chattering,
        standing,
        shelved_forever,
        listen_host: Some(config.server_host.clone()),
        default_credentials,
        mqtt_broker: config.mqtt_broker.enabled.then(|| {
            (
                config.mqtt_broker.port,
                config.mqtt_broker.auth.mode.clone(),
            )
        }),
        ha_without_tls: config.ha.enabled && config.ha.tls.is_none(),
    })
}

/// Counts by severity, for the summary line.
pub fn counts(findings: &[Finding]) -> BTreeMap<Level, usize> {
    let mut out = BTreeMap::new();
    for f in findings {
        *out.entry(f.severity).or_default() += 1;
    }
    out
}

/// The files a new project starts with (Studio's template, `voltrus project
/// inspect --init`): the alarm philosophy, the naming rule and an empty
/// suppression list, each commented.
pub const STARTER_PHILOSOPHY: &str = "# Alarm philosophy (ISA-18.2), read by the project inspections.\n\
# See https://forum.voltrus.id for the playbook behind each number.\n\
default_deadband_pct: 1.0     # deadband a fix gives an analog alarm, % of span\n\
chatter_on_delay_secs: 10     # on-delay a fix gives a chattering alarm\n\
max_critical_pct: 20.0        # most alarm limits that may be critical\n\
min_limits_for_share: 5\n\
standing_hours: 24            # active longer than this: a standing alarm\n";

pub const STARTER_NAMING: &str = "# Tag naming rule, read by the project inspections (and the rename wizard).\n\
# A regular expression each tag key (applies_to: key) or display name\n\
# (applies_to: name; the rename wizard's target) matches in full.\n\
applies_to: key\n\
pattern: '[a-z][a-z0-9]*(_[a-z0-9]+)*'\n\
description: lower case words joined by underscores, e.g. t101_level\n";

pub const STARTER_SUPPRESSIONS: &str = "# Inspections switched off on purpose, each with its reason.\n\
# - {rule: modbus-word-order, at: 'modbus_devices[plc1]', reason: 'Word order confirmed on site, 2026-12-06'}\n\
suppress: []\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(yaml: &str) -> ProjectDoc {
        super::super::parse_project_yaml(yaml).expect("a project")
    }

    const PROJECT: &str = "format: voltrus-project/1
modbus_devices:
- id: plc
  name: PLC
  ip: 10.0.0.5
  registers:
  - {name: level, address: 0, register_type: float32}
  - {name: flow, address: 40011, register_type: uint16}
  - {name: temp, address: 30005, register_type: uint16, register_area: input, zero_based: true}
tags:
- {key: level, device: plc, name: Level, min: 0.0, max: 200.0, source_type: modbus, alarm: {warn: 150.0, crit: 180.0}}
- {key: flow, device: plc, name: Flow, min: 0.0, max: 50.0, source_type: modbus, alarm: {warn: 40.0, crit: 45.0, deadband: 0.5}}
- {key: Pump1Run, device: plc, name: Pump, min: 0.0, max: 1.0, source_type: modbus, alarm: {crit: 1.0}}
";

    fn rules(findings: &[Finding]) -> Vec<(&str, &str)> {
        findings.iter().map(|f| (f.rule, f.at.as_str())).collect()
    }

    #[test]
    fn the_file_checks_find_what_the_playbooks_describe() {
        let doc = doc(PROJECT);
        let mut playbook = Playbook::default();
        playbook.naming.pattern = Some("[a-z][a-z0-9]*(_[a-z0-9]+)*".into());
        let (findings, suppressed) = inspect(&doc, &playbook, None);
        assert_eq!(suppressed, 0);
        let found = rules(&findings);
        // Errors first.
        assert_eq!(
            found[0],
            (
                "modbus-modicon-address",
                "modbus_devices[plc].registers[temp]"
            )
        );
        assert!(found.contains(&("alarm-deadband-zero", "tags[plc/level]")));
        assert!(
            !found.contains(&("alarm-deadband-zero", "tags[plc/flow]")),
            "has one"
        );
        assert!(
            !found.contains(&("alarm-deadband-zero", "tags[plc/Pump1Run]")),
            "digital"
        );
        assert!(found.contains(&("modbus-word-order", "modbus_devices[plc]")));
        assert!(found.contains(&(
            "modbus-modicon-address",
            "modbus_devices[plc].registers[flow]"
        )));
        assert!(found.contains(&("tag-naming", "tags[plc/Pump1Run]")));
        // 3 critical of 5 limits.
        assert!(found.contains(&("alarm-critical-share", "tags")));
        // No runtime: no runtime checks.
        assert!(
            !found
                .iter()
                .any(|(rule, _)| rule.starts_with("alarm-standing"))
        );
    }

    #[test]
    fn fixes_are_whole_entities_with_the_change() {
        let doc = doc(PROJECT);
        let (findings, _) = inspect(&doc, &Playbook::default(), None);
        let deadband = findings
            .iter()
            .find(|f| f.rule == "alarm-deadband-zero")
            .and_then(|f| f.fix.clone())
            .unwrap();
        assert_eq!(deadband.section, "tags");
        let alarm = deadband
            .entity
            .get("alarm")
            .and_then(Value::as_mapping)
            .unwrap();
        assert_eq!(alarm.get("deadband").and_then(Value::as_f64), Some(2.0));
        assert_eq!(
            alarm.get("warn").and_then(Value::as_f64),
            Some(150.0),
            "the rest kept"
        );
        assert_eq!(
            deadband.entity.get("name").and_then(Value::as_str),
            Some("Level")
        );

        let modicon = findings
            .iter()
            .find(|f| f.at == "modbus_devices[plc].registers[flow]")
            .and_then(|f| f.fix.clone())
            .unwrap();
        let registers = modicon
            .entity
            .get("registers")
            .and_then(Value::as_sequence)
            .unwrap();
        assert_eq!(registers.len(), 3);
        let flow = registers[1].as_mapping().unwrap();
        assert_eq!(flow.get("address").and_then(Value::as_i64), Some(10));
        assert_eq!(
            flow.get("register_area").and_then(Value::as_str),
            Some("holding")
        );
        assert_eq!(flow.get("zero_based").and_then(Value::as_bool), Some(true));

        // The fixed entity parses as a project again.
        let mut fixed = Mapping::new();
        fixed.insert("format".into(), "voltrus-project/1".into());
        fixed.insert(
            "tags".into(),
            Value::Sequence(vec![Value::Mapping(deadband.entity)]),
        );
        super::super::parse_project_yaml(&serde_yaml_neo::to_string(&fixed).unwrap()).unwrap();
    }

    #[test]
    fn runtime_facts_add_their_checks() {
        let doc = doc(PROJECT);
        let facts = RuntimeFacts {
            chattering: vec!["flow".into()],
            standing: vec![
                ("level".into(), "Level".into(), 30 * 3600),
                ("flow".into(), "Flow".into(), 60),
            ],
            shelved_forever: vec![(7, "Pump".into())],
            listen_host: Some("0.0.0.0".into()),
            ..RuntimeFacts::default()
        };
        let (findings, _) = inspect(&doc, &Playbook::default(), Some(&facts));
        let found = rules(&findings);
        assert!(found.contains(&("alarm-chatter-no-on-delay", "tags[plc/flow]")));
        assert!(found.contains(&("alarm-standing", "alarms[level]")));
        assert!(!found.contains(&("alarm-standing", "alarms[flow]")));
        assert!(found.contains(&("alarm-shelved-no-expiry", "alarms[#7]")));
        assert!(found.contains(&("service-all-interfaces", "config.yaml[server_host]")));
        let chatter = findings
            .iter()
            .find(|f| f.rule == "alarm-chatter-no-on-delay")
            .unwrap();
        let alarm = chatter
            .fix
            .as_ref()
            .unwrap()
            .entity
            .get("alarm")
            .and_then(Value::as_mapping)
            .unwrap();
        assert_eq!(alarm.get("on_delay_secs").and_then(Value::as_i64), Some(10));
    }

    #[test]
    fn phase_two_rules_find_overlaps_scaled_units_missing_actions_and_open_protocols() {
        let doc = doc("format: voltrus-project/1
modbus_devices:
- id: m
  name: Meter
  ip: 10.0.0.9
  endianness: little
  registers:
  - {name: power, address: 0, register_type: float32, zero_based: true}
  - {name: energy, address: 1, register_type: uint16, zero_based: true}
  - {name: current, address: 10, register_type: uint16, zero_based: true}
opcua_devices:
- {name: Line OPC, url: 'opc.tcp://10.0.0.20:4840'}
tags:
- {key: current, device: m, name: Current, unit: '0.1 A', min: 0.0, max: 100.0, source_type: modbus}
- {key: power, device: m, name: Power, unit: kW, min: 0.0, max: 100.0, source_type: modbus, alarm: {warn: 80.0, deadband: 1.0, action: 'Shed the feeder load'}}
- {key: energy, device: m, name: Energy, unit: kWh, min: 0.0, max: 1000.0, source_type: modbus, alarm: {warn: 900.0, deadband: 5.0}}
");
        let (findings, _) = inspect(&doc, &Playbook::default(), None);
        let found = rules(&findings);
        assert!(
            found.contains(&(
                "modbus-register-overlap",
                "modbus_devices[m].registers[energy]"
            )),
            "{found:?}"
        );
        assert!(found.contains(&("alarm-no-action-text", "tags[m/energy]")));
        assert!(!found.contains(&("alarm-no-action-text", "tags[m/power]")));
        assert!(found.contains(&("protocol-no-tls", "opcua_devices[Line OPC]")));
        let scale = findings
            .iter()
            .find(|f| f.rule == "modbus-scale-unit")
            .expect("scale");
        assert_eq!(scale.at, "tags[m/current]");
        let fix = scale.fix.as_ref().unwrap();
        let regs = fix
            .entity
            .get("registers")
            .and_then(Value::as_sequence)
            .unwrap();
        assert_eq!(
            regs[2]
                .as_mapping()
                .unwrap()
                .get("scale")
                .and_then(Value::as_f64),
            Some(0.1)
        );
        assert_eq!(fix.more[0].section, "tags");
        assert_eq!(
            fix.more[0].entity.get("unit").and_then(Value::as_str),
            Some("A")
        );
        assert_eq!(scaled_unit("x10 kWh"), Some((10.0, "kWh".into())));
        assert_eq!(scaled_unit("kW"), None);
        assert_eq!(scaled_unit("1 A"), None);
    }

    #[test]
    fn exposure_rules_need_a_reachable_server() {
        let doc = doc(PROJECT);
        let mut facts = RuntimeFacts {
            listen_host: Some("127.0.0.1".into()),
            default_credentials: vec!["admin".into()],
            mqtt_broker: Some((1883, "none".into())),
            ..RuntimeFacts::default()
        };
        let (findings, _) = inspect(&doc, &Playbook::default(), Some(&facts));
        let found = rules(&findings);
        assert!(
            !found
                .iter()
                .any(|(r, _)| *r == "service-default-credentials"),
            "loopback only"
        );
        assert!(found.contains(&("protocol-no-tls", "config.yaml[mqtt_broker]")));
        facts.listen_host = Some("10.0.0.2".into());
        let (findings, _) = inspect(&doc, &Playbook::default(), Some(&facts));
        assert!(rules(&findings).contains(&("service-default-credentials", "users[admin]")));
    }

    #[test]
    fn suppressions_need_a_reason() {
        let doc = doc(PROJECT);
        let mut playbook = Playbook::default();
        playbook.suppressions.suppress = vec![
            Suppression {
                rule: "modbus-word-order".into(),
                at: Some("modbus_devices[plc]".into()),
                reason: "Confirmed on site".into(),
            },
            Suppression {
                rule: "alarm-critical-share".into(),
                at: None,
                reason: "  ".into(),
            },
        ];
        let (findings, suppressed) = inspect(&doc, &playbook, None);
        assert_eq!(suppressed, 1);
        let found = rules(&findings);
        assert!(!found.iter().any(|(rule, _)| *rule == "modbus-word-order"));
        assert!(
            found
                .iter()
                .any(|(rule, _)| *rule == "alarm-critical-share"),
            "no reason, no suppression"
        );
        assert!(
            found
                .iter()
                .any(|(rule, _)| *rule == "suppression-without-reason")
        );
    }

    #[test]
    fn the_starter_playbook_reads_and_a_bad_pattern_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let pb = dir.path().join(PLAYBOOK_DIR);
        std::fs::create_dir_all(&pb).unwrap();
        std::fs::write(pb.join(PHILOSOPHY_FILE), STARTER_PHILOSOPHY).unwrap();
        std::fs::write(pb.join(NAMING_FILE), STARTER_NAMING).unwrap();
        std::fs::write(pb.join(SUPPRESSIONS_FILE), STARTER_SUPPRESSIONS).unwrap();
        let playbook = Playbook::read(dir.path()).unwrap();
        assert_eq!(playbook.philosophy, Philosophy::default());
        assert!(playbook.naming.pattern.is_some());
        assert!(playbook.suppressions.suppress.is_empty());

        let mut bad = Playbook::default();
        bad.naming.pattern = Some("(".into());
        let (findings, _) = inspect(&doc(PROJECT), &bad, None);
        assert!(findings.iter().any(|f| f.rule == "playbook-invalid"));
    }
}
