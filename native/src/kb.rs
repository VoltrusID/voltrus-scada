//! Spec → SCADA (docs/studio.md#spec--scada): a power meter's manual and the
//! engineer's needs become a `voltrus-project/1` project, through the
//! Voltrus knowledge service (voltrus-ai, reached through the console at
//! `/api/connect/ai/kb/*` with the Connect token). No UI, so it can be
//! tested on its own.
//!
//! - The manual is uploaded to a knowledge library (or picked from one) and
//!   read there: page text, register tables, each register checked against
//!   its page ([`Client::upload`], [`Client::document`]).
//! - [`Client::generate`] (`POST /v1/scada/generate`) turns one manual and
//!   the needs form ([`needs_json`]) into `site.yaml` and `generation.json`,
//!   which cites the manual page of every register.
//! - [`proposal`] reads what the project holds (devices, tags, screens) for
//!   review; the project's own dry run (`POST /api/v1/project/import?dry_run=true`
//!   on the Studio runtime, the same check as `voltrus project import
//!   --dry-run`) has the final word before anything is written.
//!
//! Who may use it is the console's call ([`access`]): Voltrus AI Plus (or a
//! grandfathered Tools Pro subscriber) without limit, everyone else with the
//! account's free AI imports, where uploading a manual to the personal
//! library and generating a project use one each.

use std::path::{Path, PathBuf};

use anyhow::anyhow;
use serde::Deserialize;

use crate::connect::{self, AiStatus};

/// The largest manual the service reads (`KB_DOC_MAX_BYTES`).
pub const MAX_UPLOAD_BYTES: u64 = 24 * 1024 * 1024;
/// Document kinds whose register tables are read.
pub const REGISTER_KINDS: [&str; 3] = ["manual", "register_map", "datasheet"];
/// Where Studio keeps the `generation.json` of an imported project: in the
/// project folder, so the citations travel with the project in git (the
/// project import reads YAML only).
pub const GENERATIONS_DIR: &str = "ai";

/// A value group of the needs form (the service's `values`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub id: &'static str,
    pub label: &'static str,
    /// Energy or power quality.
    pub energy: bool,
    /// Asked for when the engineer does not choose.
    pub default: bool,
}

/// The value groups, energy first (`GROUPS` in voltrus-ai `scada/roles.ts`).
pub const GROUPS: [Group; 8] = [
    Group {
        id: "kw",
        label: "Active power (kW)",
        energy: true,
        default: true,
    },
    Group {
        id: "kvar",
        label: "Reactive power (kvar)",
        energy: true,
        default: true,
    },
    Group {
        id: "kva",
        label: "Apparent power (kVA)",
        energy: true,
        default: false,
    },
    Group {
        id: "kwh",
        label: "Energy (kWh)",
        energy: true,
        default: true,
    },
    Group {
        id: "voltage",
        label: "Voltage",
        energy: false,
        default: true,
    },
    Group {
        id: "current",
        label: "Current",
        energy: false,
        default: true,
    },
    Group {
        id: "pf",
        label: "Power factor",
        energy: false,
        default: true,
    },
    Group {
        id: "hz",
        label: "Frequency",
        energy: false,
        default: true,
    },
];

/// The console's knowledge routes: `<console>/api/connect/ai/kb` maps to
/// voltrus-ai's `/v1`.
pub fn kb_base(console: &str) -> String {
    format!("{}/api/connect/ai/kb", console.trim_end_matches('/'))
}

// ── Who may use it ─────────────────────────────────────────────────────

/// What the signed-in account may do with Spec → SCADA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// No Voltrus account in Studio yet.
    SignedOut,
    /// Signed in, the status not known yet.
    Checking,
    /// The console has the AI off for this account.
    Unavailable,
    /// Voltrus AI Plus (or a grandfathered Tools Pro subscriber): no
    /// import limit, the team library.
    Plus { grandfathered: bool },
    /// The account's free AI imports, `left` of `limit`.
    Free { left: u32, limit: u32 },
    /// The free imports are used and the account has no AI Plus.
    Locked { limit: u32 },
}

/// The access the console's AI status gives.
pub fn access(signed_in: bool, status: Option<&AiStatus>) -> Access {
    if !signed_in {
        return Access::SignedOut;
    }
    let Some(status) = status else {
        return Access::Checking;
    };
    if !status.enabled {
        return Access::Unavailable;
    }
    if status.ai_plus || status.grandfathered || status.entitled {
        return Access::Plus {
            grandfathered: status.grandfathered && !status.ai_plus,
        };
    }
    match status.free_imports {
        Some(free) if free.left > 0 => Access::Free {
            left: free.left,
            limit: free.limit,
        },
        Some(free) => Access::Locked { limit: free.limit },
        None => Access::Locked { limit: 0 },
    }
}

impl Access {
    /// A project may be generated from a manual that is already read.
    pub fn can_generate(self) -> bool {
        matches!(self, Self::Plus { .. } | Self::Free { .. })
    }

    /// A manual may be uploaded: with free imports, only while one is left
    /// for the generation after it.
    pub fn can_upload(self) -> bool {
        match self {
            Self::Plus { .. } => true,
            Self::Free { left, .. } => left >= 2,
            _ => false,
        }
    }

    pub fn unlimited(self) -> bool {
        matches!(self, Self::Plus { .. })
    }
}

/// The library an upload goes to: the first team library (the service's
/// `default`) with AI Plus; the personal library with free imports (free
/// imports go there only).
pub fn upload_library(access: Access, libraries: &[Library]) -> String {
    if access.unlimited() {
        return "default".to_owned();
    }
    libraries
        .iter()
        .find(|library| library.kind == "personal" && library.access == "write")
        .map_or_else(|| "default".to_owned(), |library| library.id.clone())
}

// ── Errors ─────────────────────────────────────────────────────────────

/// Why a knowledge call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KbError {
    /// The access token expired or was revoked (401).
    Unauthorized,
    /// The service refused: its `error` code and `message`.
    Refused {
        status: u16,
        code: String,
        message: String,
    },
    /// No answer, or one that could not be read.
    Failed(String),
}

impl std::fmt::Display for KbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("Voltrus Connect asks to sign in again"),
            Self::Refused {
                status,
                code,
                message,
            } => match code.as_str() {
                "ai_plus_required" | "entitlement_required" => {
                    write!(f, "Voltrus AI Plus is needed: {message}")
                }
                "not_ready" => write!(f, "The manual is still being read: {message}"),
                "no_registers" => write!(
                    f,
                    "No register table was found in this manual: {message}. Upload the Modbus register list (the communication manual or register map)."
                ),
                "too_large" | "storage_full" | "unsupported_type" | "invalid_request" => {
                    f.write_str(message)
                }
                "rate_limited" | "cap_exceeded" | "global_cap" => {
                    write!(
                        f,
                        "The AI is busy or this month's AI budget is used: {message}"
                    )
                }
                _ if message.is_empty() => write!(f, "The knowledge service answered {status}"),
                _ => write!(f, "{message} ({status})"),
            },
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for KbError {}

impl From<reqwest::Error> for KbError {
    fn from(error: reqwest::Error) -> Self {
        Self::Failed(format!(
            "The knowledge service could not be reached: {error}"
        ))
    }
}

/// The error of a non-success answer (`{error, message}`).
pub fn refusal(status: u16, body: &str) -> KbError {
    if status == 401 {
        return KbError::Unauthorized;
    }
    let value = serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
    let text = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    KbError::Refused {
        status,
        code: text("error"),
        message: text("message"),
    }
}

/// Run `call` with the access token; when the console refuses it as
/// expired (tokens live 15 minutes), sign in again with the saved refresh
/// token (which rotates and is saved) and run it once more. The new access
/// token comes back with the value, for the console to keep.
pub async fn with_token<T, F, Fut>(
    console: &str,
    access: &str,
    call: F,
) -> anyhow::Result<(T, Option<String>)>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<T, KbError>>,
{
    match call(access.to_owned()).await {
        Ok(value) => Ok((value, None)),
        Err(KbError::Unauthorized) => {
            let saved =
                connect::load().ok_or_else(|| anyhow!("Sign in to Voltrus Connect again"))?;
            let tokens = connect::refresh(console, &saved.refresh_token).await?;
            connect::save(&connect::Saved {
                refresh_token: tokens.refresh_token.clone(),
            })?;
            let value = call(tokens.access_token.clone())
                .await
                .map_err(|error| anyhow!("{error}"))?;
            Ok((value, Some(tokens.access_token)))
        }
        Err(error) => Err(anyhow!("{error}")),
    }
}

// ── Libraries and documents ────────────────────────────────────────────

/// A knowledge library (`GET /v1/libraries`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Library {
    pub id: String,
    /// `personal`, `team` or `project`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    /// `read` or `write`.
    #[serde(default)]
    pub access: String,
}

/// A document in a library.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Document {
    pub id: String,
    #[serde(default)]
    pub library_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    /// `queued`, `processing`, `ready` or `failed`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub pages: Option<u32>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stats: Option<serde_json::Value>,
}

impl Document {
    pub fn ready(&self) -> bool {
        self.status == "ready"
    }

    /// Ready or failed: nothing more will change.
    pub fn settled(&self) -> bool {
        matches!(self.status.as_str(), "ready" | "failed")
    }

    /// A kind whose register tables are read.
    pub fn has_registers_kind(&self) -> bool {
        REGISTER_KINDS.contains(&self.kind.as_str())
    }

    fn stat(&self, key: &str) -> Option<&serde_json::Value> {
        self.stats.as_ref()?.get(key)
    }

    /// Registers read from the manual, and how many were found on their page.
    pub fn registers(&self) -> Option<(u64, u64)> {
        let total = self.stat("registers")?.as_u64()?;
        let verified = self
            .stat("registers_verified")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        Some((total, verified))
    }

    /// The device the manual describes: `Schneider Electric PM3200`.
    pub fn device(&self) -> Option<String> {
        let device = self.stat("device")?;
        let part = |key: &str| {
            device
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let name = format!("{} {}", part("manufacturer"), part("model"));
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// One line on where the document is: `Reading…`, `424 registers (424
    /// checked on their page)`, why it failed.
    pub fn state_line(&self) -> String {
        match self.status.as_str() {
            "queued" => "Waiting to be read…".to_owned(),
            "processing" => "Reading the pages and the register tables…".to_owned(),
            "failed" => format!(
                "Could not be read: {}",
                self.error.as_deref().unwrap_or("no reason given")
            ),
            "ready" => match self.registers() {
                Some((0, _)) => "No register table found".to_owned(),
                Some((total, verified)) => {
                    let pages = self
                        .pages
                        .map(|p| format!(", {p} pages"))
                        .unwrap_or_default();
                    format!("{total} registers ({verified} checked on their page){pages}")
                }
                None => "Ready".to_owned(),
            },
            other => other.to_owned(),
        }
    }
}

#[derive(Deserialize)]
struct Items<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

#[derive(Deserialize)]
struct OneDocument {
    document: Document,
}

/// Whether `path` may be uploaded: a PDF, at most [`MAX_UPLOAD_BYTES`].
pub fn check_upload(path: &Path, bytes: u64) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.to_ascii_lowercase().ends_with(".pdf") {
        return Err(format!("{name}: upload the manual as a PDF"));
    }
    if bytes == 0 {
        return Err(format!("{name} is empty"));
    }
    if bytes > MAX_UPLOAD_BYTES {
        return Err(format!(
            "{name} is {:.1} MB; manuals are limited to 24 MB (send the Modbus chapter on its own)",
            bytes as f64 / 1_048_576.0
        ));
    }
    Ok(())
}

// ── The needs form ─────────────────────────────────────────────────────

/// One meter as typed: name, address, port, unit id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeterInput {
    pub name: String,
    pub ip: String,
    pub port: String,
    pub unit_id: String,
}

/// The needs form as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsInput {
    pub site_name: String,
    pub meters: Vec<MeterInput>,
    /// Group ids of [`GROUPS`].
    pub groups: Vec<String>,
    pub alarms: bool,
    /// ± % around the nominal voltage (warning; critical at 1.5×).
    pub voltage_pct: String,
    /// Nominal line-to-neutral voltage.
    pub nominal_ln: String,
    pub pf_min: String,
    pub current_max: String,
    pub trends: bool,
    pub notes: String,
}

impl Default for NeedsInput {
    fn default() -> Self {
        Self {
            site_name: String::new(),
            meters: vec![MeterInput::default()],
            groups: GROUPS
                .iter()
                .filter(|group| group.default)
                .map(|group| group.id.to_owned())
                .collect(),
            alarms: true,
            voltage_pct: "10".into(),
            nominal_ln: "230".into(),
            pf_min: "0.85".into(),
            current_max: String::new(),
            trends: true,
            notes: String::new(),
        }
    }
}

fn valid_host(host: &str) -> bool {
    let ipv4 = host.split('.').count() == 4
        && host
            .split('.')
            .all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u8>().is_ok());
    let name = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    ipv4 || name
}

fn number(text: &str, what: &str) -> Result<Option<f64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.replace(',', ".").parse::<f64>() {
        Ok(value) if value.is_finite() && value > 0.0 => Ok(Some(value)),
        _ => Err(format!("{what} must be a positive number")),
    }
}

/// The `needs` of a generate request, checked as the service checks it
/// (`parseNeeds`): 1-100 meters with unique names without `/`, an IPv4
/// address or host name, port 1-65535, unit id 0-255; at least one value
/// group. IPs and unit ids only ever come from the engineer.
pub fn needs_json(input: &NeedsInput) -> Result<serde_json::Value, String> {
    let meters: Vec<&MeterInput> = input
        .meters
        .iter()
        .filter(|meter| *meter != &MeterInput::default())
        .collect();
    if meters.is_empty() {
        return Err("Add at least one meter: its name and IP address".into());
    }
    if meters.len() > 100 {
        return Err("At most 100 meters per generation".into());
    }
    let mut names = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (index, meter) in meters.iter().enumerate() {
        let n = index + 1;
        let name = meter.name.trim();
        if name.is_empty() || name.chars().count() > 60 || name.contains('/') {
            return Err(format!("Meter {n}: a name of 1-60 characters without /"));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(format!("Meter {n}: the name {name} is used twice"));
        }
        let ip = meter.ip.trim();
        if !valid_host(ip) {
            return Err(format!("Meter {n} ({name}): an IPv4 address or host name"));
        }
        let port = match meter.port.trim() {
            "" => 502,
            text => text
                .parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or_else(|| format!("Meter {n} ({name}): port 1-65535"))?,
        };
        let unit = match meter.unit_id.trim() {
            "" => 1,
            text => text
                .parse::<u8>()
                .map_err(|_| format!("Meter {n} ({name}): unit id 0-255"))?,
        };
        out.push(serde_json::json!({"name": name, "ip": ip, "port": port, "unit_id": unit}));
    }
    let groups: Vec<&str> = GROUPS
        .iter()
        .map(|group| group.id)
        .filter(|id| input.groups.iter().any(|chosen| chosen == id))
        .collect();
    if groups.is_empty() {
        return Err("Choose at least one value to monitor".into());
    }
    let alarms = if input.alarms {
        let ln = number(&input.nominal_ln, "The nominal voltage")?.unwrap_or(230.0);
        serde_json::json!({
            "voltage_pct": number(&input.voltage_pct, "The voltage band")?.unwrap_or(10.0),
            "nominal_voltage_ln": ln,
            "pf_min": number(&input.pf_min, "The lowest power factor")?,
            "current_max": number(&input.current_max, "The highest current")?,
        })
    } else {
        serde_json::json!({"voltage_pct": null, "pf_min": null})
    };
    let site = input.site_name.trim();
    Ok(serde_json::json!({
        "site_name": if site.is_empty() { "Power monitoring" } else { site },
        "meters": out,
        "values": groups,
        "alarms": alarms,
        "trends": input.trends,
        "notes": input.notes.trim(),
    }))
}

// ── The generated project ──────────────────────────────────────────────

/// What `POST /v1/scada/generate` answered.
#[derive(Debug, Clone)]
pub struct Generated {
    /// The project, `voltrus-project/1` in one document.
    pub site_yaml: String,
    pub generation: Generation,
    /// `generation.json` as the service wrote it, kept with the project.
    pub generation_json: serde_json::Value,
    /// The service's shape check against the project schema.
    pub validation: Validation,
    pub cost_usd: Option<f64>,
    /// One of the account's free imports paid for it.
    pub free_import: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Validation {
    #[serde(default)]
    pub valid: bool,
    #[serde(default)]
    pub errors: Vec<String>,
}

/// `generation.json` (`voltrus-ai-generation/1`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Generation {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub registers: Vec<CitedRegister>,
    #[serde(default)]
    pub missing: Vec<Missing>,
    #[serde(default)]
    pub alarms: Vec<AlarmLimits>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Source {
    #[serde(default)]
    pub document_id: String,
    #[serde(default)]
    pub document: String,
    #[serde(default)]
    pub device: SourceDevice,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SourceDevice {
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub numbering: String,
    #[serde(default)]
    pub word_order: String,
}

/// A role (`kw_total`, `voltage_l1n`) and the register the manual gives
/// for it, with the page and the line it was read from.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CitedRegister {
    pub role: String,
    #[serde(default)]
    pub register: i64,
    #[serde(default)]
    pub address: i64,
    #[serde(default)]
    pub area: String,
    #[serde(rename = "type", default)]
    pub data_type: Option<String>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub quote: Option<String>,
    /// The line was found on the page's text layer.
    #[serde(default)]
    pub verified: bool,
    /// `model` (picked by the AI) or `rules` (a name rule).
    #[serde(default)]
    pub chosen_by: String,
    #[serde(default)]
    pub reason: String,
    /// `kb:doc/<id>#p<page>`.
    #[serde(rename = "ref", default)]
    pub reference: String,
}

/// How far to trust a register's pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    /// From a scanned page: not checked against a text layer.
    Low,
    /// Checked on its page, chosen by a name rule.
    Medium,
    /// Checked on its page, chosen by the AI with its reason.
    High,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Self::High => "The line was found on the manual page; the AI chose it and says why.",
            Self::Medium => {
                "The line was found on the manual page; chosen by a name rule, check it is the right one."
            }
            Self::Low => {
                "From a scanned page: not checked against the page text. Read one value on the meter."
            }
        }
    }
}

impl CitedRegister {
    pub fn confidence(&self) -> Confidence {
        if !self.verified {
            Confidence::Low
        } else if self.chosen_by == "model" {
            Confidence::High
        } else {
            Confidence::Medium
        }
    }

    /// `3060 (address 3059), float32`.
    pub fn summary(&self) -> String {
        let mut text = format!("{} (address {})", self.register, self.address);
        if let Some(kind) = &self.data_type {
            text.push_str(", ");
            text.push_str(kind);
        }
        if let Some(scale) = self
            .scale
            .filter(|scale| (*scale - 1.0).abs() > f64::EPSILON)
        {
            text.push_str(&format!(" × {scale}"));
        }
        text
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Missing {
    pub role: String,
    #[serde(default)]
    pub why: String,
}

/// The alarm limits computed for a role, with the reason.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct AlarmLimits {
    pub role: String,
    #[serde(default)]
    pub warn: Option<f64>,
    #[serde(default)]
    pub crit: Option<f64>,
    #[serde(default)]
    pub low_warn: Option<f64>,
    #[serde(default)]
    pub low_crit: Option<f64>,
    #[serde(default)]
    pub reason: String,
}

impl AlarmLimits {
    /// `low 195.5 / 207 · high 253 / 264.5` (critical / warning).
    pub fn summary(&self) -> String {
        let num = |value: f64| {
            let text = format!("{value:.3}");
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        let pair = |warn: Option<f64>, crit: Option<f64>| match (warn, crit) {
            (Some(w), Some(c)) => Some(format!("{} warn, {} critical", num(w), num(c))),
            (Some(w), None) => Some(format!("{} warn", num(w))),
            (None, Some(c)) => Some(format!("{} critical", num(c))),
            (None, None) => None,
        };
        let mut parts = Vec::new();
        if let Some(low) = pair(self.low_warn, self.low_crit) {
            parts.push(format!("below {low}"));
        }
        if let Some(high) = pair(self.warn, self.crit) {
            parts.push(format!("above {high}"));
        }
        parts.join(" · ")
    }
}

/// Read a generate answer.
pub fn parse_generated(body: &str) -> Result<Generated, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|error| format!("The answer is unreadable: {error}"))?;
    let site_yaml = value
        .get("site_yaml")
        .and_then(|v| v.as_str())
        .ok_or("The answer has no project (site_yaml)")?
        .to_owned();
    let generation_json = value.get("generation").cloned().unwrap_or_default();
    let generation: Generation = serde_json::from_value(generation_json.clone())
        .map_err(|error| format!("generation.json is unreadable: {error}"))?;
    let validation = value
        .get("validation")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| format!("The validation is unreadable: {error}"))?
        .unwrap_or_default();
    Ok(Generated {
        site_yaml,
        generation,
        generation_json,
        validation,
        cost_usd: value
            .pointer("/usage/cost_usd")
            .and_then(serde_json::Value::as_f64),
        free_import: value
            .get("free_import")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}

/// A device the project creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedDevice {
    pub id: String,
    pub name: String,
    /// `10.0.3.11:502`, unit 1.
    pub address: String,
    pub unit_id: i64,
    pub registers: usize,
}

/// A tag the project creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedTag {
    pub key: String,
    pub device: String,
    pub name: String,
    pub unit: String,
    pub alarm: bool,
}

/// A screen the project creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedScreen {
    pub id: String,
    pub name: String,
    pub tags: usize,
}

/// What a generated project holds, for review.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    pub devices: Vec<ProposedDevice>,
    pub tags: Vec<ProposedTag>,
    pub screens: Vec<ProposedScreen>,
    pub equipment: usize,
    pub templates: usize,
}

#[derive(Deserialize)]
struct SiteDoc {
    #[serde(default)]
    format: String,
    #[serde(default)]
    modbus_devices: Vec<DeviceDoc>,
    #[serde(default)]
    tags: Vec<TagDoc>,
    #[serde(default)]
    screens: Vec<ScreenDoc>,
    #[serde(default)]
    equipment_instances: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    device_templates: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct DeviceDoc {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    port: Option<i64>,
    #[serde(default)]
    unit_id: Option<i64>,
    #[serde(default)]
    registers: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct TagDoc {
    #[serde(default)]
    key: String,
    #[serde(default)]
    device: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    alarm: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ScreenDoc {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    tags: Vec<serde::de::IgnoredAny>,
}

/// Read the devices, tags and screens of a `voltrus-project/1` document
/// (the generated one, or the engineer's edit of it).
pub fn proposal(site_yaml: &str) -> Result<Proposal, String> {
    let doc: SiteDoc = serde_yaml_neo::from_str(site_yaml)
        .map_err(|error| format!("The project is not valid YAML: {error}"))?;
    if doc.format != "voltrus-project/1" {
        return Err("The project must start with format: voltrus-project/1".into());
    }
    Ok(Proposal {
        devices: doc
            .modbus_devices
            .into_iter()
            .map(|device| ProposedDevice {
                address: format!("{}:{}", device.ip, device.port.unwrap_or(502)),
                unit_id: device.unit_id.unwrap_or(1),
                registers: device.registers.len(),
                id: device.id,
                name: device.name,
            })
            .collect(),
        tags: doc
            .tags
            .into_iter()
            .map(|tag| ProposedTag {
                key: tag.key,
                device: tag.device,
                name: tag.name,
                unit: tag.unit.unwrap_or_default(),
                alarm: tag.alarm.is_some(),
            })
            .collect(),
        screens: doc
            .screens
            .into_iter()
            .map(|screen| ProposedScreen {
                id: screen.id,
                name: screen.name,
                tags: screen.tags.len(),
            })
            .collect(),
        equipment: doc.equipment_instances.len(),
        templates: doc.device_templates.len(),
    })
}

/// Keep `generation.json` in the project: `ai/<time>-generation.json`.
pub fn save_generation(root: &Path, generation: &serde_json::Value) -> Result<PathBuf, String> {
    let dir = root.join(GENERATIONS_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Cannot create {}: {error}", dir.display()))?;
    let path = dir.join(format!("{}-generation.json", crate::studio::stamp()));
    let text = serde_json::to_string_pretty(generation).unwrap_or_default();
    std::fs::write(&path, text + "\n")
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    Ok(path)
}

// ── The client ─────────────────────────────────────────────────────────

/// The knowledge routes through the console, with a Connect access token.
#[derive(Clone)]
pub struct Client {
    base: String,
    http: reqwest::Client,
    /// Uploads of up to 24 MB and generation (a reasoning model call) take
    /// longer than a page load.
    slow: reqwest::Client,
}

impl Client {
    /// The client for the console at `console` (`connect::base()`).
    pub fn new(console: &str) -> Self {
        Self {
            base: kb_base(console),
            http: crate::tls::http_client(std::time::Duration::from_secs(60)),
            slow: crate::tls::http_client(std::time::Duration::from_secs(300)),
        }
    }

    async fn read<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T, KbError> {
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(refusal(status.as_u16(), &body));
        }
        serde_json::from_str(&body)
            .map_err(|error| KbError::Failed(format!("The answer is unreadable: {error}")))
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
    ) -> Result<T, KbError> {
        let resp = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(token)
            .send()
            .await?;
        Self::read(resp).await
    }

    /// The account's AI status (`GET /api/connect/ai/status`), with its
    /// 401 told apart so the token can be renewed.
    pub async fn status(&self, token: &str) -> Result<AiStatus, KbError> {
        let console = self.base.trim_end_matches("/kb");
        let resp = self
            .http
            .get(format!("{console}/status"))
            .bearer_auth(token)
            .send()
            .await?;
        Self::read(resp).await
    }

    pub async fn libraries(&self, token: &str) -> Result<Vec<Library>, KbError> {
        Ok(self.get::<Items<Library>>(token, "/libraries").await?.items)
    }

    /// Every library and the documents whose register tables are read,
    /// newest first.
    pub async fn library_documents(
        &self,
        token: &str,
    ) -> Result<(Vec<Library>, Vec<Document>), KbError> {
        let libraries = self.libraries(token).await?;
        let mut documents = Vec::new();
        for library in &libraries {
            let items = self
                .get::<Items<Document>>(token, &format!("/libraries/{}/documents", library.id))
                .await?
                .items;
            documents.extend(items.into_iter().filter(Document::has_registers_kind));
        }
        Ok((libraries, documents))
    }

    pub async fn document(&self, token: &str, id: &str) -> Result<Document, KbError> {
        Ok(self
            .get::<OneDocument>(token, &format!("/documents/{id}"))
            .await?
            .document)
    }

    /// Upload a manual to `library` (`default` or an id); the service reads
    /// it in the background (poll [`Client::document`]). The same file again
    /// in the same library is the existing document, at no cost.
    pub async fn upload(
        &self,
        token: &str,
        library: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Document, KbError> {
        let resp = self
            .slow
            .post(format!("{}/libraries/{library}/documents", self.base))
            .query(&[("name", name), ("kind", "manual")])
            .bearer_auth(token)
            .header("Content-Type", "application/pdf")
            .body(bytes)
            .send()
            .await?;
        Ok(Self::read::<OneDocument>(resp).await?.document)
    }

    /// `POST /v1/scada/generate`.
    pub async fn generate(
        &self,
        token: &str,
        document_id: &str,
        needs: &serde_json::Value,
        include_unverified: bool,
    ) -> Result<Generated, KbError> {
        let resp = self
            .slow
            .post(format!("{}/scada/generate", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "document_id": document_id,
                "include_unverified": include_unverified,
                "needs": needs,
            }))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(refusal(status.as_u16(), &body));
        }
        parse_generated(&body).map_err(KbError::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::FreeImports;

    const RECORDED: &str = include_str!("../tests/fixtures/manuals/generate-pm3200.json");

    fn status(json: &str) -> AiStatus {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn access_follows_the_consoles_status() {
        assert_eq!(access(false, None), Access::SignedOut);
        assert_eq!(access(true, None), Access::Checking);
        assert_eq!(
            access(true, Some(&status(r#"{"enabled": false}"#))),
            Access::Unavailable
        );
        let plus = status(
            r#"{"enabled": true, "entitled": true, "ai_plus": true, "grandfathered": false,
            "free_imports": {"used": 0, "limit": 3, "left": 3}}"#,
        );
        assert_eq!(
            access(true, Some(&plus)),
            Access::Plus {
                grandfathered: false
            }
        );
        let pro = status(
            r#"{"enabled": true, "entitled": true, "ai_plus": false, "grandfathered": true}"#,
        );
        assert_eq!(
            access(true, Some(&pro)),
            Access::Plus {
                grandfathered: true
            }
        );
        let free = status(
            r#"{"enabled": true, "entitled": false, "ai_plus": false,
            "free_imports": {"used": 1, "limit": 3, "left": 2}}"#,
        );
        let free = access(true, Some(&free));
        assert_eq!(free, Access::Free { left: 2, limit: 3 });
        assert!(free.can_upload() && free.can_generate() && !free.unlimited());
        // One left: generating from a manual already read, no upload.
        let last = Access::Free { left: 1, limit: 3 };
        assert!(last.can_generate() && !last.can_upload());
        let used =
            status(r#"{"enabled": true, "free_imports": {"used": 3, "limit": 3, "left": 0}}"#);
        let used = access(true, Some(&used));
        assert_eq!(used, Access::Locked { limit: 3 });
        assert!(!used.can_generate() && !used.can_upload());
        assert_eq!(
            status(r#"{"free_imports": {"used": 3, "limit": 3, "left": 0}}"#).free_imports,
            Some(FreeImports {
                used: 3,
                limit: 3,
                left: 0
            })
        );
    }

    #[test]
    fn free_uploads_go_to_the_personal_library() {
        let libraries: Vec<Library> = serde_json::from_str::<Items<Library>>(
            r#"{"items": [
                {"id": "lib_team", "kind": "team", "name": "Acme", "access": "write", "used_bytes": 0, "limit_bytes": 1},
                {"id": "lib_me", "kind": "personal", "name": "Mine", "access": "write"}]}"#,
        )
        .unwrap()
        .items;
        assert_eq!(
            upload_library(
                Access::Plus {
                    grandfathered: false
                },
                &libraries
            ),
            "default"
        );
        assert_eq!(
            upload_library(Access::Free { left: 3, limit: 3 }, &libraries),
            "lib_me"
        );
        assert_eq!(
            upload_library(Access::Free { left: 3, limit: 3 }, &[]),
            "default"
        );
    }

    #[test]
    fn refusals_read_the_services_error() {
        assert_eq!(refusal(401, ""), KbError::Unauthorized);
        let error = refusal(
            402,
            r#"{"error": "ai_plus_required", "message": "the 3 free AI imports are used"}"#,
        );
        assert_eq!(
            error.to_string(),
            "Voltrus AI Plus is needed: the 3 free AI imports are used"
        );
        let error = refusal(
            422,
            r#"{"error": "no_registers", "message": "no register table was found"}"#,
        );
        assert!(
            error
                .to_string()
                .starts_with("No register table was found in this manual")
        );
        assert_eq!(
            refusal(500, "oops").to_string(),
            "The knowledge service answered 500"
        );
        assert_eq!(
            kb_base("https://console.voltrus.id/"),
            "https://console.voltrus.id/api/connect/ai/kb"
        );
    }

    #[test]
    fn uploads_are_pdfs_up_to_24_mb() {
        let path = Path::new("/manuals/PM3200.PDF");
        assert!(check_upload(path, 3_379_785).is_ok());
        assert!(
            check_upload(path, MAX_UPLOAD_BYTES + 1)
                .unwrap_err()
                .contains("24 MB")
        );
        assert!(check_upload(path, 0).is_err());
        assert!(
            check_upload(Path::new("/manuals/list.xlsx"), 10)
                .unwrap_err()
                .contains("PDF")
        );
    }

    #[test]
    fn documents_say_where_they_are() {
        let doc: Document = serde_json::from_str(
            r#"{"id": "doc_1", "name": "PM3200.pdf", "kind": "manual", "status": "ready", "pages": 90,
                "stats": {"registers": 424, "registers_verified": 420,
                          "device": {"manufacturer": "Schneider Electric", "model": "PM3200"}}}"#,
        )
        .unwrap();
        assert!(doc.ready() && doc.settled() && doc.has_registers_kind());
        assert_eq!(
            doc.state_line(),
            "424 registers (420 checked on their page), 90 pages"
        );
        assert_eq!(doc.device().as_deref(), Some("Schneider Electric PM3200"));
        let failed: Document = serde_json::from_str(
            r#"{"id": "doc_2", "kind": "minutes", "status": "failed", "error": "encrypted PDF"}"#,
        )
        .unwrap();
        assert!(failed.settled() && !failed.ready() && !failed.has_registers_kind());
        assert_eq!(failed.state_line(), "Could not be read: encrypted PDF");
    }

    fn form() -> NeedsInput {
        NeedsInput {
            site_name: " Plant A main switchboard ".into(),
            meters: vec![
                MeterInput {
                    name: "MDP-1".into(),
                    ip: "10.0.3.11".into(),
                    port: String::new(),
                    unit_id: "1".into(),
                },
                MeterInput::default(),
                MeterInput {
                    name: "Chiller feeder".into(),
                    ip: "meter-3.plant.local".into(),
                    port: "1502".into(),
                    unit_id: "3".into(),
                },
            ],
            ..NeedsInput::default()
        }
    }

    #[test]
    fn the_needs_form_is_checked_as_the_service_checks_it() {
        let needs = needs_json(&form()).unwrap();
        assert_eq!(needs["site_name"], "Plant A main switchboard");
        assert_eq!(
            needs["meters"].as_array().unwrap().len(),
            2,
            "blank rows are left out"
        );
        assert_eq!(
            needs["meters"][0],
            serde_json::json!({"name": "MDP-1", "ip": "10.0.3.11", "port": 502, "unit_id": 1})
        );
        assert_eq!(needs["meters"][1]["port"], 1502);
        assert_eq!(
            needs["values"],
            serde_json::json!(["kw", "kvar", "kwh", "voltage", "current", "pf", "hz"])
        );
        assert_eq!(needs["alarms"]["voltage_pct"], 10.0);
        assert_eq!(needs["alarms"]["current_max"], serde_json::Value::Null);
        assert_eq!(needs["trends"], true);

        let mut no_alarms = form();
        no_alarms.alarms = false;
        let needs = needs_json(&no_alarms).unwrap();
        assert_eq!(
            needs["alarms"],
            serde_json::json!({"voltage_pct": null, "pf_min": null})
        );

        let mut bad = form();
        bad.meters[2].name = "mdp-1".into();
        assert!(needs_json(&bad).unwrap_err().contains("used twice"));
        let mut bad = form();
        bad.meters[0].ip = "10.0.3.300".into();
        assert!(
            needs_json(&bad).is_ok(),
            "a host name of digits is a host name"
        );
        bad.meters[0].ip = "10.0.3.11/24".into();
        assert!(needs_json(&bad).unwrap_err().contains("IPv4"));
        let mut bad = form();
        bad.meters[0].unit_id = "256".into();
        assert!(needs_json(&bad).unwrap_err().contains("unit id"));
        let mut bad = form();
        bad.meters[0].name = "MDP/1".into();
        assert!(needs_json(&bad).unwrap_err().contains("without /"));
        let mut bad = form();
        bad.groups.clear();
        assert!(needs_json(&bad).unwrap_err().contains("at least one value"));
        let mut bad = form();
        bad.pf_min = "-1".into();
        assert!(needs_json(&bad).unwrap_err().contains("power factor"));
        assert!(
            needs_json(&NeedsInput::default())
                .unwrap_err()
                .contains("at least one meter")
        );
    }

    #[test]
    fn a_recorded_generation_reads_with_a_citation_for_every_register() {
        let generated = parse_generated(RECORDED).unwrap();
        assert!(generated.validation.valid);
        assert!(!generated.free_import);
        assert!(generated.cost_usd.unwrap() > 0.0);
        let generation = &generated.generation;
        assert_eq!(generation.format, "voltrus-ai-generation/1");
        assert_eq!(generation.source.device.manufacturer, "Schneider Electric");
        assert_eq!(generation.registers.len(), 18);
        for register in &generation.registers {
            assert!(register.page > 0, "{} cites a page", register.role);
            assert!(
                register.reference.starts_with("kb:doc/"),
                "{}",
                register.reference
            );
            assert!(register.quote.as_deref().is_some_and(|q| !q.is_empty()));
        }
        let l1 = &generation.registers[0];
        assert_eq!(l1.role, "current_l1");
        assert_eq!(l1.summary(), "3000 (address 2999), float32");
        assert_eq!(l1.confidence(), Confidence::High);
        let mut rule = l1.clone();
        rule.chosen_by = "rules".into();
        assert_eq!(rule.confidence(), Confidence::Medium);
        rule.verified = false;
        assert_eq!(rule.confidence(), Confidence::Low);
        let voltage = generation
            .alarms
            .iter()
            .find(|a| a.role == "voltage_l1n")
            .unwrap();
        assert_eq!(
            voltage.summary(),
            "below 207 warn, 195.5 critical · above 253 warn, 264.5 critical"
        );
        assert_eq!(
            generated.generation_json["format"],
            "voltrus-ai-generation/1"
        );
    }

    #[test]
    fn the_proposal_lists_devices_tags_and_screens() {
        let generated = parse_generated(RECORDED).unwrap();
        let proposal = proposal(&generated.site_yaml).unwrap();
        assert_eq!(proposal.devices.len(), 3);
        assert_eq!(proposal.devices[0].id, "mdp_1");
        assert_eq!(proposal.devices[0].address, "10.0.3.11:502");
        assert_eq!(proposal.devices[2].unit_id, 3);
        assert_eq!(
            proposal.devices[0].registers, 18,
            "the anchored register list"
        );
        assert_eq!(proposal.tags.len(), 54);
        assert!(
            proposal
                .tags
                .iter()
                .any(|tag| tag.key == "voltage_l1n" && tag.alarm)
        );
        assert_eq!(proposal.screens.len(), 4);
        assert_eq!(proposal.screens[0].name, "Plant A main switchboard");
        assert_eq!(proposal.equipment, 3);
        assert_eq!(proposal.templates, 1);
        assert!(super::proposal("format: other/1\n").is_err());
        assert!(super::proposal("tags: [").is_err());
    }

    #[test]
    fn the_generation_is_kept_in_the_project() {
        let dir = std::env::temp_dir().join(format!("voltrus-kb-gen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = save_generation(
            &dir,
            &serde_json::json!({"format": "voltrus-ai-generation/1"}),
        )
        .unwrap();
        assert!(path.starts_with(dir.join(GENERATIONS_DIR)));
        assert!(path.to_string_lossy().ends_with("-generation.json"));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("voltrus-ai-generation/1")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
