//! The migration report: what was imported, and every tag that was skipped
//! or imported with something left out, with the reason.

use std::collections::BTreeMap;

use serde::Serialize;

/// Why a tag was not imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Indirect tags are runtime pointers to other tags.
    IndirectTag,
    /// Message (text) tags; Voltrus tags are numbers.
    TextTag,
    /// Tag types that only mean something inside InTouch (GroupVar,
    /// HistoryTrend, TagID).
    InTouchOnlyType,
    /// A Galaxy (Application Server) reference.
    GalaxyReference,
    /// A tag read from another InTouch node (VIEW).
    InTouchViewReference,
    /// A tag reading the classic historical log (HistData).
    HistoricalLogAccess,
    /// An access name whose I/O server Voltrus does not speak.
    UnsupportedIoServer,
    /// The access name is not in the file (nor in dde.cfg).
    UnknownAccessName,
    /// An I/O tag without an item name.
    NoItem,
    /// A text item (strings, dates).
    TextItem,
    /// An item syntax the importer does not read.
    UnsupportedItem,
    /// A discrete tag on a word item, or an analog tag on a bit item.
    TypeMismatch,
    /// A memory tag, with memory tags excluded by the options.
    MemoryTagExcluded,
}

impl SkipReason {
    pub fn text(self) -> &'static str {
        match self {
            Self::IndirectTag => "indirect tag (a runtime pointer to another tag)",
            Self::TextTag => "message (text) tag: Voltrus tags are numeric",
            Self::InTouchOnlyType => {
                "InTouch-only tag type (group variable, history trend or tag ID)"
            }
            Self::GalaxyReference => "Galaxy (Application Server) reference",
            Self::InTouchViewReference => "read from another InTouch node (VIEW)",
            Self::HistoricalLogAccess => "reads the InTouch historical log (HistData)",
            Self::UnsupportedIoServer => "I/O server Voltrus does not connect to",
            Self::UnknownAccessName => "access name not defined in the file or in dde.cfg",
            Self::NoItem => "I/O tag without an item name",
            Self::TextItem => "text item (string, date or time)",
            Self::UnsupportedItem => "item syntax not recognised",
            Self::TypeMismatch => "discrete tag on a word item, or analog tag on a bit item",
            Self::MemoryTagExcluded => "memory tag (memory tags were excluded)",
        }
    }
}

/// Something a tag lost on the way in, while the tag itself was imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// The tag key differs from the InTouch name beyond letter case.
    Renamed,
    /// Square-root conversion; imported unscaled.
    SquareRootConversion,
    /// Linear scaling with an offset on a Modbus register (registers only
    /// have a factor); imported unscaled.
    ModbusOffsetScaling,
    /// Linear scaling on an OPC tag; imported unscaled.
    OpcScaling,
    /// An OPC item kept as the node id `ns=2;s=<item>`: check it.
    OpcNodeId,
    /// Deviation or rate-of-change alarm, not imported.
    DeviationOrRateAlarm,
    /// Alarm disable or inhibitor tag, not imported.
    AlarmInhibitor,
    /// Hi and HiHi (or Lo and LoLo) priorities pointed at the same severity;
    /// the outer limit was made critical and the inner one a warning.
    AlarmLevelsSplit,
    /// The InTouch tag was read/write; imported read-only (writes off).
    WriteAccessDropped,
    /// A memory tag with a non-zero initial value; internal tags start empty.
    InitialValue,
    /// I/O deadband (change filter on reads) not imported.
    IoDeadband,
    /// The device has no address yet: set it, then enable the device.
    DeviceNeedsAddress,
}

impl NoteKind {
    pub fn text(self) -> &'static str {
        match self {
            Self::Renamed => {
                "tag key differs from the InTouch name (characters replaced or a clash)"
            }
            Self::SquareRootConversion => {
                "square-root conversion: imported unscaled, scale it by hand"
            }
            Self::ModbusOffsetScaling => {
                "linear scaling with an offset on a Modbus register: imported unscaled"
            }
            Self::OpcScaling => "linear scaling on an OPC tag: imported unscaled",
            Self::OpcNodeId => {
                "OPC item kept as node id ns=2;s=<item>: check it against the server"
            }
            Self::DeviationOrRateAlarm => "deviation or rate-of-change alarm not imported",
            Self::AlarmInhibitor => "alarm disable/inhibitor tag not imported",
            Self::AlarmLevelsSplit => {
                "two alarm levels mapped to one severity: outer limit made critical, inner a warning"
            }
            Self::WriteAccessDropped => "read/write in InTouch, imported read-only",
            Self::InitialValue => {
                "initial value not imported (internal tags start without a value)"
            }
            Self::IoDeadband => "I/O deadband not imported",
            Self::DeviceNeedsAddress => "device has no address: set it and enable the device",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub tag: String,
    pub section: String,
    pub reason: SkipReason,
    /// The item or access name concerned, when there is one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    /// Tag (or device) name as in InTouch.
    pub subject: String,
    pub kind: NoteKind,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// Counts of what the project contains.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Imported {
    /// Devices per kind (`s7`, `modbus`, `opcua`).
    pub devices: BTreeMap<String, usize>,
    /// Tags per source (`s7`, `modbus`, `opcua`, `internal`).
    pub tags: BTreeMap<String, usize>,
    pub alarms_critical: usize,
    pub alarms_warning: usize,
    pub historised: usize,
    pub not_historised: usize,
    pub scaled: usize,
    pub writable: usize,
    pub screens: usize,
}

impl Imported {
    pub fn tag_total(&self) -> usize {
        self.tags.values().sum()
    }
}

/// One device the project creates.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceSummary {
    /// The InTouch access name (the device's name).
    pub access_name: String,
    /// `s7`, `modbus` or `opcua`.
    pub kind: String,
    pub tags: usize,
    /// False: created disabled until its address is set.
    pub has_address: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// Entries per DBDump section, as read.
    pub source_sections: BTreeMap<String, usize>,
    /// Access names found (DBDump and dde.cfg) and the server each points at.
    pub access_names: BTreeMap<String, String>,
    pub imported: Imported,
    pub devices: Vec<DeviceSummary>,
    pub skipped: Vec<Skipped>,
    pub notes: Vec<Note>,
}

impl Report {
    /// Skipped tags per reason.
    pub fn skipped_by_reason(&self) -> BTreeMap<SkipReason, usize> {
        let mut out = BTreeMap::new();
        for s in &self.skipped {
            *out.entry(s.reason).or_insert(0) += 1;
        }
        out
    }

    /// Notes per kind.
    pub fn notes_by_kind(&self) -> BTreeMap<NoteKind, usize> {
        let mut out = BTreeMap::new();
        for n in &self.notes {
            *out.entry(n.kind).or_insert(0) += 1;
        }
        out
    }

    /// The report as JSON, with the per-reason counts next to the lists.
    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        let by_reason: BTreeMap<String, serde_json::Value> = self
            .skipped_by_reason()
            .into_iter()
            .map(|(r, n)| {
                (
                    serde_json::to_value(r)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    serde_json::json!({"count": n, "text": r.text()}),
                )
            })
            .collect();
        let by_kind: BTreeMap<String, serde_json::Value> = self
            .notes_by_kind()
            .into_iter()
            .map(|(k, n)| {
                (
                    serde_json::to_value(k)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    serde_json::json!({"count": n, "text": k.text()}),
                )
            })
            .collect();
        v["skipped_by_reason"] = serde_json::json!(by_reason);
        v["notes_by_kind"] = serde_json::json!(by_kind);
        v["imported"]["tag_total"] = serde_json::json!(self.imported.tag_total());
        v
    }

    /// The report as Markdown, for a file next to the project.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("# InTouch migration report\n\n## Read\n\n");
        out.push_str("| Section | Entries |\n|---|---:|\n");
        for (s, n) in &self.source_sections {
            out.push_str(&format!("| {s} | {n} |\n"));
        }
        if !self.access_names.is_empty() {
            out.push_str("\n| Access name | I/O server |\n|---|---|\n");
            for (a, s) in &self.access_names {
                out.push_str(&format!("| {a} | {s} |\n"));
            }
        }
        let i = &self.imported;
        out.push_str("\n## Imported\n\n");
        if !self.devices.is_empty() {
            out.push_str("| Device (access name) | Kind | Tags | Address |\n|---|---|---:|---|\n");
            for d in &self.devices {
                out.push_str(&format!(
                    "| {} | {} | {} | {} |\n",
                    md(&d.access_name),
                    d.kind,
                    d.tags,
                    if d.has_address {
                        "set"
                    } else {
                        "missing: device created disabled"
                    }
                ));
            }
            out.push('\n');
        }
        for (k, n) in &i.devices {
            out.push_str(&format!("* {n} {k} device(s)\n"));
        }
        for (k, n) in &i.tags {
            out.push_str(&format!("* {n} {k} tag(s)\n"));
        }
        out.push_str(&format!(
            "* {} alarm(s): {} critical, {} warning\n* {} tag(s) historised, {} live only\n\
             * {} tag(s) scaled, {} writable\n* {} generated screen(s)\n",
            i.alarms_critical + i.alarms_warning,
            i.alarms_critical,
            i.alarms_warning,
            i.historised,
            i.not_historised,
            i.scaled,
            i.writable,
            i.screens
        ));
        out.push_str(&format!("\n## Skipped ({})\n\n", self.skipped.len()));
        if self.skipped.is_empty() {
            out.push_str("Nothing was skipped.\n");
        } else {
            out.push_str("| Reason | Tags |\n|---|---:|\n");
            for (r, n) in self.skipped_by_reason() {
                out.push_str(&format!("| {} | {n} |\n", r.text()));
            }
            out.push_str("\n| Tag | Section | Reason | Detail |\n|---|---|---|---|\n");
            for s in &self.skipped {
                out.push_str(&format!(
                    "| {} | {} | {} | {} |\n",
                    md(&s.tag),
                    s.section,
                    s.reason.text(),
                    md(&s.detail)
                ));
            }
        }
        out.push_str(&format!("\n## To review ({})\n\n", self.notes.len()));
        if self.notes.is_empty() {
            out.push_str("Nothing to review.\n");
        } else {
            out.push_str("| Note | Count |\n|---|---:|\n");
            for (k, n) in self.notes_by_kind() {
                out.push_str(&format!("| {} | {n} |\n", k.text()));
            }
            out.push_str("\n| Tag or device | Note | Detail |\n|---|---|---|\n");
            for n in &self.notes {
                out.push_str(&format!(
                    "| {} | {} | {} |\n",
                    md(&n.subject),
                    n.kind.text(),
                    md(&n.detail)
                ));
            }
        }
        out
    }
}

/// A table cell: pipes and line breaks would break the table.
fn md(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}
