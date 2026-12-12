//! Import of an InTouch tag database (docs/import-intouch.md).
//!
//! Reads only text files the customer exports or owns: the DBDump CSV and,
//! optionally, `dde.cfg` (access names). The result is a `voltrus-project/1`
//! document (devices, tags with units, ranges, scaling, alarms and history
//! settings, one generated screen per tag group) plus a migration report of
//! everything skipped or left out. Nothing is written here: the project goes
//! through the normal project import, dry run first.

pub mod access;
pub mod cli;
pub mod dbdump;
pub mod items;
pub mod report;

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use access::{AccessName, Server};
use dbdump::Record;
use report::{Note, NoteKind, Report, SkipReason, Skipped};

use crate::project_yaml::{ProjectDoc, Severity};

/// Where to reach the device behind one access name. The DBDump does not
/// hold it (the I/O server's own configuration does).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct DeviceAddress {
    /// IP address or host name; for an OPC access name, the endpoint URL.
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    /// S7 rack and slot (default 0 and 1).
    #[serde(default)]
    pub rack: Option<u8>,
    #[serde(default)]
    pub slot: Option<u8>,
    /// Modbus unit id (default 1).
    #[serde(default)]
    pub unit_id: Option<u8>,
}

impl DeviceAddress {
    /// `host[:port][,rack=R][,slot=S][,unit=U]`, or an `opc.tcp://` URL.
    pub fn parse(spec: &str) -> anyhow::Result<Self> {
        let mut parts = spec.split(',').map(str::trim);
        let first = parts.next().unwrap_or("");
        anyhow::ensure!(!first.is_empty(), "the address is empty");
        let mut out = DeviceAddress::default();
        if first.contains("://") {
            out.host = first.to_string();
        } else if let Some((host, port)) = first.rsplit_once(':') {
            out.host = host.to_string();
            out.port = Some(
                port.parse()
                    .map_err(|_| anyhow::anyhow!("'{port}' is not a port number"))?,
            );
        } else {
            out.host = first.to_string();
        }
        for part in parts {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("'{part}' is not key=value"))?;
            let n: u8 = v
                .trim()
                .parse()
                .map_err(|_| anyhow::anyhow!("'{v}' is not a number from 0 to 255"))?;
            match k.trim().to_ascii_lowercase().as_str() {
                "rack" => out.rack = Some(n),
                "slot" => out.slot = Some(n),
                "unit" | "unit_id" => out.unit_id = Some(n),
                other => anyhow::bail!("unknown address option '{other}' (rack, slot, unit)"),
            }
        }
        Ok(out)
    }
}

/// How the import maps what InTouch leaves to the integrator's judgement.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Options {
    /// Alarm priorities from 1 to this number become critical, higher ones
    /// warnings (InTouch priorities run 1-999, 1 the most urgent).
    pub critical_max_priority: i64,
    /// Keep InTouch's read/write tags writable. Off by default: imported
    /// tags are read-only until someone decides which ones operators write.
    pub keep_write_access: bool,
    /// Import memory tags as internal tags.
    pub include_memory_tags: bool,
    /// Device address per access name (case-insensitive).
    pub devices: BTreeMap<String, DeviceAddress>,
    /// Most tags on one generated screen; a bigger group is split.
    pub screen_max_tags: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            critical_max_priority: 100,
            keep_write_access: false,
            include_memory_tags: true,
            devices: BTreeMap::new(),
            screen_max_tags: 150,
        }
    }
}

impl Options {
    fn address(&self, access_name: &str) -> Option<&DeviceAddress> {
        self.devices
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(access_name))
            .map(|(_, v)| v)
            .filter(|a| !a.host.trim().is_empty())
    }
}

/// The project and its report.
#[derive(Debug, Clone)]
pub struct Conversion {
    pub yaml: String,
    pub doc: ProjectDoc,
    pub report: Report,
}

/// Convert a DBDump CSV (and optionally `dde.cfg`) into a project.
pub fn convert(dbdump: &str, dde_cfg: Option<&str>, opts: &Options) -> anyhow::Result<Conversion> {
    let dump = dbdump::parse(dbdump)?;
    let mut access = access::from_dbdump(&dump);
    if let Some(cfg) = dde_cfg {
        for (k, v) in access::from_dde_cfg(cfg) {
            access.entry(k).or_insert(v);
        }
    }
    let mut m = Mapper::new(opts, access);
    m.report.source_sections = dump.counts();

    for (section, kind) in [
        ("IODisc", Kind::Disc),
        ("IOInt", Kind::Int),
        ("IOReal", Kind::Real),
    ] {
        for r in dump.section(section) {
            m.io_tag(section, kind, r);
        }
    }
    for (section, kind) in [
        ("MemoryDisc", Kind::Disc),
        ("MemoryInt", Kind::Int),
        ("MemoryReal", Kind::Real),
    ] {
        for r in dump.section(section) {
            m.memory_tag(section, kind, r);
        }
    }
    for (section, reason) in [
        ("IOMsg", SkipReason::TextTag),
        ("MemoryMsg", SkipReason::TextTag),
        ("IndirectDisc", SkipReason::IndirectTag),
        ("IndirectAnalog", SkipReason::IndirectTag),
        ("IndirectMsg", SkipReason::IndirectTag),
        ("GroupVar", SkipReason::InTouchOnlyType),
        ("HistoryTrend", SkipReason::InTouchOnlyType),
        ("TagID", SkipReason::InTouchOnlyType),
    ] {
        for r in dump.section(section) {
            m.skip(section, r.name(), reason, "");
        }
    }
    m.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Disc,
    Int,
    Real,
}

/// A device being built from the tags that use its access name.
struct DeviceBuild {
    access: AccessName,
    entries: Vec<Value>,
}

struct Mapper<'a> {
    opts: &'a Options,
    access: BTreeMap<String, AccessName>,
    devices: BTreeMap<String, DeviceBuild>,
    tags: Vec<Value>,
    /// (screen group label, tag ref) in tag order.
    screen_members: Vec<(String, String)>,
    keys: HashSet<String>,
    report: Report,
    uses_groups: bool,
    write_dropped: usize,
}

/// A Voltrus tag key from an InTouch tag name: lower case, every character
/// outside `a-z 0-9 _` replaced by `_`.
pub fn tag_key(name: &str) -> String {
    let key: String = name
        .trim()
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if key.is_empty() { "tag".into() } else { key }
}

fn is_root_group(group: &str) -> bool {
    group.is_empty() || group.eq_ignore_ascii_case("$system")
}

impl<'a> Mapper<'a> {
    fn new(opts: &'a Options, access: BTreeMap<String, AccessName>) -> Self {
        let mut report = Report::default();
        for a in access.values() {
            let server = serde_json::to_value(a.server)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            report.access_names.insert(a.name.clone(), server);
        }
        Self {
            opts,
            access,
            devices: BTreeMap::new(),
            tags: Vec::new(),
            screen_members: Vec::new(),
            keys: HashSet::new(),
            report,
            uses_groups: false,
            write_dropped: 0,
        }
    }

    fn skip(&mut self, section: &str, tag: &str, reason: SkipReason, detail: &str) {
        self.report.skipped.push(Skipped {
            tag: tag.to_string(),
            section: section.to_string(),
            reason,
            detail: detail.to_string(),
        });
    }

    fn note(&mut self, subject: &str, kind: NoteKind, detail: impl Into<String>) {
        self.report.notes.push(Note {
            subject: subject.to_string(),
            kind,
            detail: detail.into(),
        });
    }

    /// A free key for an InTouch name; notes a key that is more than a
    /// lower-cased copy of the name.
    fn key_for(&mut self, name: &str) -> String {
        let base = tag_key(name);
        let mut key = base.clone();
        let mut n = 2;
        while self.keys.contains(&key) {
            key = format!("{base}_{n}");
            n += 1;
        }
        self.keys.insert(key.clone());
        if key != name.trim().to_ascii_lowercase() {
            self.note(name, NoteKind::Renamed, format!("key {key}"));
        }
        key
    }

    fn severity(&self, priority: f64) -> &'static str {
        if priority <= self.opts.critical_max_priority as f64 {
            "crit"
        } else {
            "warn"
        }
    }

    fn io_tag(&mut self, section: &str, kind: Kind, r: &Record) {
        let name = r.name();
        if name.is_empty() {
            return;
        }
        let access_name = r.get("AccessName");
        let Some(access) = self.access.get(&access_name.to_ascii_lowercase()).cloned() else {
            return self.skip(section, name, SkipReason::UnknownAccessName, access_name);
        };
        let reason = match access.server {
            Server::Galaxy => Some(SkipReason::GalaxyReference),
            Server::InTouchView => Some(SkipReason::InTouchViewReference),
            Server::HistData => Some(SkipReason::HistoricalLogAccess),
            Server::Unsupported => Some(SkipReason::UnsupportedIoServer),
            Server::S7 | Server::ModbusTcp | Server::Opc => None,
        };
        if let Some(reason) = reason {
            let detail = format!("{} ({})", access.name, access.application);
            return self.skip(section, name, reason, &detail);
        }
        let item = if r.flag("ItemUseTagname") {
            name.to_string()
        } else {
            r.get("ItemName").to_string()
        };
        if item.is_empty() {
            return self.skip(section, name, SkipReason::NoItem, "");
        }

        // The device side first, so a refused item leaves no tag behind.
        let (source_type, device_ref, entry, group_label, scaled) = match access.server {
            Server::S7 => match self.s7_entry(kind, r, &item) {
                Ok((entry, label, scaled)) => ("s7", access.name.clone(), entry, label, scaled),
                Err(reason) => return self.skip(section, name, reason, &item),
            },
            Server::ModbusTcp => match self.modbus_entry(kind, r, name, &item) {
                Ok((entry, label, scaled)) => {
                    ("modbus", tag_key(&access.name), entry, label, scaled)
                }
                Err(reason) => return self.skip(section, name, reason, &item),
            },
            _ => {
                let entry = self.opc_entry(kind, r, name, &item);
                ("opcua", access.name.clone(), entry, String::new(), false)
            }
        };
        let key = self.key_for(name);
        let mut entry = entry;
        entry["name"] = json!(key);
        self.devices
            .entry(access.name.to_ascii_lowercase())
            .or_insert_with(|| DeviceBuild {
                access: access.clone(),
                entries: Vec::new(),
            })
            .entries
            .push(entry);

        let mut tag = self.tag_common(kind, r, name, &key, source_type, &device_ref, false);
        if scaled {
            self.report.imported.scaled += 1;
        }
        if source_type != "modbus" {
            tag["source_config"]["tag"] = json!(key);
        }
        let label = format!("{} {group_label}", access.name).trim().to_string();
        self.add_tag(r, tag, &device_ref, &key, label, source_type);
    }

    fn memory_tag(&mut self, section: &str, kind: Kind, r: &Record) {
        let name = r.name();
        if name.is_empty() {
            return;
        }
        if !self.opts.include_memory_tags {
            return self.skip(section, name, SkipReason::MemoryTagExcluded, "");
        }
        let key = self.key_for(name);
        let tag = self.tag_common(kind, r, name, &key, "internal", "internal", true);
        let initial = match kind {
            Kind::Disc => r.flag("InitialDisc"),
            _ => r.number_or_zero("InitialValue") != 0.0,
        };
        if initial {
            let value = match kind {
                Kind::Disc => r.get("InitialDisc").to_string(),
                _ => r.get("InitialValue").to_string(),
            };
            self.note(name, NoteKind::InitialValue, value);
        }
        self.add_tag(r, tag, "internal", &key, "Memory tags".into(), "internal");
    }

    fn add_tag(
        &mut self,
        r: &Record,
        tag: Value,
        device: &str,
        key: &str,
        label: String,
        source: &str,
    ) {
        let group = r.get("Group");
        let label = if is_root_group(group) {
            label
        } else {
            self.uses_groups = true;
            format!("group:{group}")
        };
        self.screen_members.push((label, format!("{device}/{key}")));
        *self
            .report
            .imported
            .tags
            .entry(source.to_string())
            .or_insert(0) += 1;
        self.tags.push(tag);
    }

    /// Fields every tag kind shares: names, range, unit, alarms, history,
    /// write policy.
    #[allow(clippy::too_many_arguments)]
    fn tag_common(
        &mut self,
        kind: Kind,
        r: &Record,
        name: &str,
        key: &str,
        source_type: &str,
        device: &str,
        memory: bool,
    ) -> Value {
        let comment = r.get("Comment");
        let mut tag = json!({
            "key": key,
            "device": device,
            "name": if comment.is_empty() { name } else { comment },
            "source_type": source_type,
            "source_config": {"intouch_tag": name},
        });
        let (min, max) = match kind {
            Kind::Disc => (0.0, 1.0),
            _ if memory => (r.number_or_zero("MinValue"), r.number_or_zero("MaxValue")),
            _ => (r.number_or_zero("MinEU"), r.number_or_zero("MaxEU")),
        };
        tag["min"] = json!(min);
        tag["max"] = json!(max);
        tag["decimals"] = json!(if kind == Kind::Real { 2 } else { 0 });
        let unit = r.get("EngUnits");
        if !unit.is_empty() {
            tag["unit"] = json!(unit);
        }
        let group = r.get("Group");
        if !is_root_group(group) {
            tag["path"] = json!(group);
        }
        if kind != Kind::Disc && r.number_or_zero("Deadband") > 0.0 && !memory {
            self.note(name, NoteKind::IoDeadband, r.get("Deadband"));
        }

        // History: InTouch logs what is marked Logged, on change.
        if r.flag("Logged") {
            let deadband = r.number_or_zero("LogDeadband").max(0.0);
            tag["source_config"]["history_deadband"] = json!(deadband);
            self.report.imported.historised += 1;
        } else {
            tag["source_config"]["history_enabled"] = json!(false);
            self.report.imported.not_historised += 1;
        }

        let alarm = match kind {
            Kind::Disc => self.discrete_alarm(r),
            _ => self.analog_alarm(r, name),
        };
        if let Some(mut alarm) = alarm {
            // A high limit of 0 or below only counts with its flag set.
            for (limit, flag) in [("crit", "crit_enabled"), ("warn", "warn_enabled")] {
                if alarm
                    .get(limit)
                    .and_then(Value::as_f64)
                    .is_some_and(|v| v <= 0.0)
                {
                    tag["source_config"][flag] = json!(true);
                }
            }
            let action = r.get("AlarmComment");
            if !action.is_empty() {
                alarm["action"] = json!(action);
            }
            tag["alarm"] = alarm;
        }
        let inhibited = [
            "DSCAlarmDisable",
            "DSCAlarmInhibitor",
            "LoLoAlarmInhibitor",
            "LoAlarmInhibitor",
            "HiAlarmInhibitor",
            "HiHiAlarmInhibitor",
        ]
        .iter()
        .map(|c| r.get(c))
        .find(|v| !v.is_empty() && *v != "0");
        if let Some(v) = inhibited {
            self.note(name, NoteKind::AlarmInhibitor, v);
        }

        if memory || !r.flag("ReadOnly") {
            if self.opts.keep_write_access {
                let mut write = json!({"writable": true});
                if kind != Kind::Disc && max > min {
                    write["min"] = json!(min);
                    write["max"] = json!(max);
                }
                tag["write"] = write;
                self.report.imported.writable += 1;
            } else if !memory {
                self.write_dropped += 1;
            }
        }
        tag
    }

    fn discrete_alarm(&mut self, r: &Record) -> Option<Value> {
        let state = r.get("AlarmState").to_ascii_lowercase();
        let severity = self.severity(r.number("AlarmPri").unwrap_or(1.0));
        let alarm = match state.as_str() {
            "on" => json!({ severity: 1.0 }),
            "off" => {
                let low = if severity == "crit" {
                    "low_crit"
                } else {
                    "low_warn"
                };
                json!({ low: 0.0 })
            }
            _ => return None,
        };
        self.count_alarm(severity);
        Some(alarm)
    }

    fn count_alarm(&mut self, severity: &str) {
        if severity == "crit" {
            self.report.imported.alarms_critical += 1;
        } else {
            self.report.imported.alarms_warning += 1;
        }
    }

    /// Hi/HiHi map to warn/crit and Lo/LoLo to low_warn/low_crit, each by
    /// its priority; two levels on one side with the same severity keep
    /// their order (the outer one critical).
    fn analog_alarm(&mut self, r: &Record, name: &str) -> Option<Value> {
        let level = |state: &str, value: &str, pri: &str| -> Option<(f64, f64)> {
            r.flag(state)
                .then(|| (r.number_or_zero(value), r.number(pri).unwrap_or(1.0)))
        };
        let mut alarm = serde_json::Map::new();
        for (outer, inner, crit_key, warn_key) in [
            (
                level("HiHiAlarmState", "HiHiAlarmValue", "HiHiAlarmPri"),
                level("HiAlarmState", "HiAlarmValue", "HiAlarmPri"),
                "crit",
                "warn",
            ),
            (
                level("LoLoAlarmState", "LoLoAlarmValue", "LoLoAlarmPri"),
                level("LoAlarmState", "LoAlarmValue", "LoAlarmPri"),
                "low_crit",
                "low_warn",
            ),
        ] {
            let slot = |sev: &str| if sev == "crit" { crit_key } else { warn_key };
            match (outer, inner) {
                (None, None) => {}
                (Some((v, p)), None) | (None, Some((v, p))) => {
                    let sev = self.severity(p);
                    alarm.insert(slot(sev).into(), json!(v));
                    self.count_alarm(sev);
                }
                (Some((ov, op)), Some((iv, ip))) => {
                    let (os, is) = (self.severity(op), self.severity(ip));
                    if os == is {
                        self.note(name, NoteKind::AlarmLevelsSplit, "");
                        alarm.insert(crit_key.into(), json!(ov));
                        alarm.insert(warn_key.into(), json!(iv));
                        self.count_alarm("crit");
                        self.count_alarm("warn");
                    } else {
                        alarm.insert(slot(os).into(), json!(ov));
                        alarm.insert(slot(is).into(), json!(iv));
                        self.count_alarm(os);
                        self.count_alarm(is);
                    }
                }
            }
        }
        if ["MinorDevAlarmState", "MajorDevAlarmState", "ROCAlarmState"]
            .iter()
            .any(|c| r.flag(c))
        {
            self.note(name, NoteKind::DeviationOrRateAlarm, "");
        }
        if alarm.is_empty() {
            return None;
        }
        let deadband = r.number_or_zero("AlarmValueDeadband");
        if deadband > 0.0 {
            alarm.insert("deadband".into(), json!(deadband));
        }
        Some(Value::Object(alarm))
    }

    /// The linear raw/EU ranges of an analog I/O tag when they differ.
    fn linear_scaling(r: &Record) -> Option<(f64, f64, f64, f64)> {
        let (rmin, rmax) = (r.number_or_zero("MinRaw"), r.number_or_zero("MaxRaw"));
        let (emin, emax) = (r.number_or_zero("MinEU"), r.number_or_zero("MaxEU"));
        if (rmin, rmax) == (emin, emax) || rmin == rmax || emin == emax {
            return None;
        }
        Some((rmin, rmax, emin, emax))
    }

    fn square_root(r: &Record) -> bool {
        r.get("Conversion").eq_ignore_ascii_case("squareroot")
            || r.get("Conversion").eq_ignore_ascii_case("square root")
    }

    fn s7_entry(
        &mut self,
        kind: Kind,
        r: &Record,
        item: &str,
    ) -> Result<(Value, String, bool), SkipReason> {
        let parsed = items::parse_s7(item).map_err(|e| match e {
            items::ItemError::Text => SkipReason::TextItem,
            items::ItemError::Unsupported => SkipReason::UnsupportedItem,
        })?;
        if parsed.is_bit() != (kind == Kind::Disc) {
            return Err(SkipReason::TypeMismatch);
        }
        let mut entry = json!({"tag_address": parsed.address, "data_type": parsed.data_type});
        let mut scaled = false;
        if kind != Kind::Disc {
            if Self::square_root(r) {
                self.note(r.name(), NoteKind::SquareRootConversion, "");
            } else if let Some((rmin, rmax, emin, emax)) = Self::linear_scaling(r) {
                entry["scaling"] = json!({
                    "raw_min": rmin, "raw_max": rmax, "eng_min": emin, "eng_max": emax,
                    "clamp": true,
                });
                scaled = true;
            }
        }
        let label = match parsed.address.split_once('.') {
            Some((db, _)) if db.starts_with("DB") => db.to_string(),
            _ => match parsed.address.as_bytes()[0] {
                b'M' => "markers".into(),
                b'I' => "inputs".into(),
                _ => "outputs".into(),
            },
        };
        Ok((entry, label, scaled))
    }

    fn modbus_entry(
        &mut self,
        kind: Kind,
        r: &Record,
        name: &str,
        item: &str,
    ) -> Result<(Value, String, bool), SkipReason> {
        let parsed = items::parse_modbus(item).map_err(|_| SkipReason::UnsupportedItem)?;
        if parsed.register_type.is_none() != (kind == Kind::Disc) {
            return Err(SkipReason::TypeMismatch);
        }
        let mut entry = json!({
            "address": parsed.address,
            "register_area": parsed.area,
            "register_type": parsed.register_type.unwrap_or("uint16"),
            "zero_based": true,
        });
        let mut scaled = false;
        if kind != Kind::Disc {
            if Self::square_root(r) {
                self.note(name, NoteKind::SquareRootConversion, "");
            } else if let Some((rmin, rmax, emin, emax)) = Self::linear_scaling(r) {
                let factor = (emax - emin) / (rmax - rmin);
                let offset = emin - rmin * factor;
                if offset.abs() < 1e-9 {
                    entry["scale"] = json!(factor);
                    scaled = true;
                } else {
                    self.note(
                        name,
                        NoteKind::ModbusOffsetScaling,
                        format!("raw {rmin}..{rmax} -> {emin}..{emax}"),
                    );
                }
            }
        }
        Ok((entry, parsed.area.to_string(), scaled))
    }

    fn opc_entry(&mut self, kind: Kind, r: &Record, name: &str, item: &str) -> Value {
        let node_id = if item.starts_with("ns=") || item.starts_with("i=") {
            item.to_string()
        } else {
            format!("ns=2;s={item}")
        };
        self.note(name, NoteKind::OpcNodeId, node_id.clone());
        if kind != Kind::Disc && (Self::linear_scaling(r).is_some() || Self::square_root(r)) {
            self.note(name, NoteKind::OpcScaling, "");
        }
        json!({"node_id": node_id})
    }

    fn device_entities(&mut self) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let (mut s7, mut modbus, mut opcua) = (Vec::new(), Vec::new(), Vec::new());
        let devices = std::mem::take(&mut self.devices);
        for d in devices.into_values() {
            let address = self.opts.address(&d.access.name).cloned();
            let enabled = address.is_some();
            if !enabled {
                self.note(
                    &d.access.name,
                    NoteKind::DeviceNeedsAddress,
                    d.access.application.clone(),
                );
            }
            let a = address.unwrap_or_default();
            self.report.devices.push(report::DeviceSummary {
                access_name: d.access.name.clone(),
                kind: match d.access.server {
                    Server::S7 => "s7",
                    Server::ModbusTcp => "modbus",
                    _ => "opcua",
                }
                .to_string(),
                tags: d.entries.len(),
                has_address: enabled,
            });
            match d.access.server {
                Server::S7 => {
                    let host = if enabled {
                        a.host.clone()
                    } else {
                        "0.0.0.0".into()
                    };
                    s7.push(json!({
                        "name": d.access.name,
                        "url": format!("{host}:{}", a.port.unwrap_or(102)),
                        "rack": a.rack.unwrap_or(0),
                        "slot": a.slot.unwrap_or(1),
                        "enabled": enabled,
                        "tags": d.entries,
                    }));
                }
                Server::ModbusTcp => {
                    modbus.push(json!({
                        "id": tag_key(&d.access.name),
                        "name": d.access.name,
                        "ip": if enabled { a.host.clone() } else { "0.0.0.0".into() },
                        "port": a.port.unwrap_or(502),
                        "unit_id": a.unit_id.unwrap_or(1),
                        "enabled": enabled,
                        "registers": d.entries,
                    }));
                }
                _ => {
                    let url = if enabled {
                        a.host.clone()
                    } else {
                        "opc.tcp://0.0.0.0:4840".into()
                    };
                    opcua.push(json!({
                        "name": d.access.name,
                        "url": url,
                        "enabled": enabled,
                        "nodes": d.entries,
                    }));
                }
            }
        }
        for (kind, list) in [("s7", &s7), ("modbus", &modbus), ("opcua", &opcua)] {
            if !list.is_empty() {
                self.report
                    .imported
                    .devices
                    .insert(kind.to_string(), list.len());
            }
        }
        (s7, modbus, opcua)
    }

    /// One screen per group (InTouch alarm group when the application uses
    /// groups, else access name and PLC data block), split into pages of
    /// `screen_max_tags`.
    fn screens(&mut self) -> Vec<Value> {
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (label, tag_ref) in std::mem::take(&mut self.screen_members) {
            let label = if self.uses_groups && !label.starts_with("group:") {
                "Ungrouped".to_string()
            } else {
                label.trim_start_matches("group:").to_string()
            };
            groups.entry(label).or_default().push(tag_ref);
        }
        let per_page = self.opts.screen_max_tags.max(1);
        let mut ids = HashSet::new();
        let mut screens = Vec::new();
        for (label, refs) in groups {
            let pages = refs.len().div_ceil(per_page);
            for (i, chunk) in refs.chunks(per_page).enumerate() {
                let base = format!(
                    "intouch-{}{}",
                    tag_key(&label).replace('_', "-"),
                    if pages > 1 {
                        format!("-{}", i + 1)
                    } else {
                        String::new()
                    }
                );
                let mut id = base.clone();
                let mut n = 2;
                while !ids.insert(id.clone()) {
                    id = format!("{base}-{n}");
                    n += 1;
                }
                let name = if pages > 1 {
                    format!("Imported: {label} ({}/{pages})", i + 1)
                } else {
                    format!("Imported: {label}")
                };
                let tags: Vec<Value> = chunk
                    .iter()
                    .enumerate()
                    .map(|(n, r)| json!({"ref": r, "sort_order": n}))
                    .collect();
                screens.push(json!({"id": id, "name": name, "tags": tags}));
            }
        }
        self.report.imported.screens = screens.len();
        screens
    }

    fn finish(mut self) -> anyhow::Result<Conversion> {
        if self.write_dropped > 0 {
            let n = self.write_dropped;
            self.note(
                &format!("{n} tag(s)"),
                NoteKind::WriteAccessDropped,
                "turn on 'keep write access' to keep them writable",
            );
        }
        let (s7, modbus, opcua) = self.device_entities();
        let screens = self.screens();
        let mut project = serde_json::Map::new();
        project.insert("format".into(), json!(crate::project_yaml::FORMAT));
        project.insert("server_version".into(), json!(env!("CARGO_PKG_VERSION")));
        project.insert("generated_at".into(), json!(crate::timeutil::now_iso()));
        for (section, list) in [
            ("modbus_devices", modbus),
            ("opcua_devices", opcua),
            ("s7_devices", s7),
            ("tags", std::mem::take(&mut self.tags)),
            ("screens", screens),
        ] {
            if !list.is_empty() {
                project.insert(section.into(), Value::Array(list));
            }
        }
        let yaml = serde_yaml_neo::to_string(&Value::Object(project))?;
        let doc = crate::project_yaml::parse_project_yaml(&yaml)?;
        let errors: Vec<String> = crate::project_yaml::validate_doc(&doc, None, false)
            .into_iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| i.to_string())
            .collect();
        anyhow::ensure!(
            errors.is_empty(),
            "the generated project is not valid (please report this):\n{}",
            errors.join("\n")
        );
        Ok(Conversion {
            yaml,
            doc,
            report: self.report,
        })
    }
}

#[cfg(test)]
mod tests;
