#![allow(dead_code)]
use serde::{Deserialize, Serialize};

// ── Config types ──

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub devices: Vec<DeviceConfig>,
    #[serde(default = "default_server_port")]
    pub server_port: u16,
    /// Interface to listen on. Default all interfaces; "127.0.0.1" keeps it behind a reverse proxy or tunnel.
    #[serde(default = "default_server_host")]
    pub server_host: String,
    #[serde(default = "default_db_path")]
    pub db_path: String,
    #[serde(default = "default_persist_interval")]
    pub persist_interval_secs: u64,
    /// Samples kept in memory while the database refuses writes, written as
    /// soon as it accepts them again (store-and-forward). Oldest go first when full.
    #[serde(default = "default_history_buffer_max_rows")]
    pub history_buffer_max_rows: usize,
    /// Mirror the historian's queue in `<db_path>.historian.spool`, so samples
    /// survive a crash of the process (default on).
    #[serde(default = "default_true_spool")]
    pub historian_spool: bool,
    /// Flush every spool append to the disk (`fdatasync`), so a power cut keeps
    /// it too (default on; one sync per persistence pass).
    #[serde(default = "default_true_spool")]
    pub historian_spool_sync: bool,
    /// Publish tag values to an external MQTT broker with store-and-forward
    /// (see `crate::mqtt_publisher`).
    #[serde(default)]
    pub mqtt_publisher: Option<crate::mqtt_publisher::MqttPublisherConfig>,
    /// Protocols polled in supervised child processes (see `crate::driver_host`).
    #[serde(default)]
    pub driver_isolation: crate::driver_host::DriverIsolationConfig,
    /// On a stop, how long the server keeps serving after the readiness probe
    /// turned 503, so a load balancer or Kubernetes Service stops routing here
    /// first. 0 (default) for a single machine; the Helm chart sets 5000.
    /// `VOLTRUS_SHUTDOWN_DELAY_MS` overrides it.
    #[serde(default)]
    pub shutdown_delay_ms: u64,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub auth_secret: Option<String>,
    #[serde(default)]
    pub cors_origin: Option<String>,
    /// `Secure` attribute of the login cookies: `true`, `false` or `auto` (default).
    #[serde(default)]
    pub cookie_secure: CookieSecure,
    /// Built-in HTTPS on `server_port` (docs/https.md); plain HTTP without it.
    #[serde(default)]
    pub tls: Option<crate::tls_listener::TlsConfig>,
    /// Usernames shared with many people (a public demo's `guest`): their
    /// password and preferences can't be changed and wrong passwords never lock them.
    #[serde(default)]
    pub shared_accounts: Vec<String>,
    /// Plain-text line shown under the sign-in form, at most
    /// [`LOGIN_HINT_MAX_CHARS`] characters.
    #[serde(default)]
    pub login_hint: Option<String>,
    #[serde(default)]
    pub retention: RetentionConfig,
    #[serde(default)]
    pub oidc_enabled: bool,
    #[serde(default)]
    pub oidc_issuer: String,
    #[serde(default)]
    pub oidc_audience: String,
    #[serde(default)]
    pub oidc_jwks_url: String,
    #[serde(default)]
    pub oidc_role_claim: String,
    #[serde(default)]
    pub oidc_admin_role: String,
    /// Encrypts the database only in a SQLCipher build. The standard build
    /// uses plain SQLite and logs an error at start that the key is ignored.
    #[serde(default)]
    pub db_encryption_key: Option<String>,
    #[serde(default)]
    pub smtp: Option<super::notification_types::SmtpConfig>,
    #[serde(default)]
    pub mqtt_broker: MqttBrokerConfig,
    #[serde(default)]
    pub ha: HaConfig,
    #[serde(default)]
    pub watchdog: WatchdogConfig,
    #[serde(default)]
    pub networks: Vec<NetworkConfig>,
    #[serde(default)]
    pub device_templates: DeviceTemplatesConfig,
    #[serde(default)]
    pub mcp: McpConfig,
    /// Where webhooks and flow HTTP nodes may send requests
    /// (`crate::security::outbound`).
    #[serde(default)]
    pub outbound_http: crate::security::outbound::OutboundPolicy,
    /// The reverse proxy or tunnel whose header names the client address.
    /// Default: `X-Forwarded-For` from this machine (127.0.0.1, ::1).
    #[serde(default)]
    pub trusted_proxy: crate::security::TrustedProxy,
    /// Simulate every Modbus device that has no simulation of its own instead
    /// of polling it (Studio's *Simulate devices*, docs/studio.md). A runtime
    /// setting: it is not part of a project and never deployed.
    #[serde(default)]
    pub simulate_devices: bool,
    /// The project folder a Studio runtime serves (docs/studio.md): its
    /// `playbook/` (the naming rule the rename wizard targets) is read from
    /// there. A runtime setting, written by Studio, never in a project.
    #[serde(default)]
    pub project_dir: Option<String>,
    /// Custom web pages and their live endpoint (docs/custom-web-ui.md).
    #[serde(default)]
    pub custom_ui: CustomUiConfig,
    /// Bounds on history queries (Trends, CSV export, MCP read_history):
    /// points per answer, queries at once, and stricter limits per role
    /// (docs/historian.md, "Query limits").
    #[serde(default)]
    pub history: HistoryLimitsConfig,
}

/// `history:` in the config file. Every history answer (`GET /api/v1/history`,
/// `GET /api/v1/export/csv`, MCP `read_history`) is thinned to `max_points`
/// points, all tags together, and at most `max_concurrent` of them run at
/// once. `roles` sets stricter limits for a role, e.g. the viewer of a public
/// demo.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HistoryLimitsConfig {
    /// Most points in one answer, all its tags together. Each tag gets an
    /// equal share (never fewer than `MIN_POINTS_PER_TAG`, never more than
    /// the per-tag cap of the detail asked for).
    pub max_points: usize,
    /// History queries running at once, all users together. More wait for a
    /// free slot, up to 30 s, then are answered 503.
    pub max_concurrent: usize,
    /// Stricter limits by role name (`viewer`, `operator`, ...).
    pub roles: std::collections::HashMap<String, RoleHistoryLimits>,
}

/// Fewest points a tag gets in an answer, however many tags it has.
pub const MIN_POINTS_PER_TAG: usize = 10;

impl Default for HistoryLimitsConfig {
    fn default() -> Self {
        Self {
            max_points: 200_000,
            max_concurrent: 4,
            roles: Default::default(),
        }
    }
}

/// `history.roles.<role>`: limits on top of the server-wide ones. Unset
/// fields do not limit.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleHistoryLimits {
    /// Most tags in one query; more is refused with a message.
    pub max_tags: Option<usize>,
    /// Longest window in hours; longer is refused with a message.
    pub max_window_hours: Option<u32>,
    /// Most points in one answer (lower than `history.max_points` to matter).
    pub max_points: Option<usize>,
    /// Queries of users with this role running at once. Another waits up to
    /// 5 s for one to finish, then is answered 429.
    pub max_concurrent: Option<usize>,
}

/// `custom_ui:` in the config file: customer pages served under `/custom/`
/// and the JSON live endpoint they use (docs/custom-web-ui.md).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CustomUiConfig {
    /// Serve pages and accept live connections. On by default; pages are
    /// served only when the folder exists.
    pub enabled: bool,
    /// The folder served at `/custom/`. Default: `custom` in the project
    /// folder of a Studio runtime (`project_dir`), else `./custom`.
    pub dir: Option<String>,
    /// Origins (`https://hmi.example.com`) whose pages may open the live
    /// endpoint besides this server's own. Empty: same origin only.
    pub allowed_origins: Vec<String>,
    /// Seconds a page token is valid for opening a connection.
    pub token_ttl_secs: u64,
    /// Live connections open at once, all users together.
    pub max_connections: usize,
}

impl Default for CustomUiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            allowed_origins: Vec::new(),
            token_ttl_secs: 300,
            max_connections: 200,
        }
    }
}

/// Longest accepted `login_hint`.
pub const LOGIN_HINT_MAX_CHARS: usize = 200;

/// `mcp:` in the config file: guardrails on the MCP endpoint.
#[derive(Debug, Clone, Deserialize)]
pub struct McpConfig {
    /// Hide and refuse every tool that changes something. An admin can also
    /// switch this on at runtime (`PUT /api/v1/settings/mcp`); the config value
    /// cannot be overridden from there.
    #[serde(default)]
    pub read_only: bool,
    /// Which write tools answer with a proposal and a confirmation token
    /// instead of acting: `true` (default) = write_tag and the destructive
    /// tools, `all` = every write tool, `false` = none.
    #[serde(default)]
    pub require_confirmation: ConfirmationMode,
    /// Seconds a confirmation token stays valid.
    #[serde(default = "default_mcp_confirmation_ttl")]
    pub confirmation_ttl_secs: u64,
    /// Tool calls per minute per credential (0 = unlimited).
    #[serde(default = "default_mcp_calls_per_minute")]
    pub calls_per_minute: u32,
    /// Of those, calls that change something (0 = unlimited).
    #[serde(default = "default_mcp_writes_per_minute")]
    pub writes_per_minute: u32,
    /// Notes for AI clients about this plant (what the areas are, what a stop
    /// code means, which tags matter). Added to the `initialize` instructions
    /// and returned by `server_info` as `plant_notes`. At most 4000 characters.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Anonymous read-only access for a public demo (`mcp.public`). Off by default.
    #[serde(default)]
    pub public: McpPublicConfig,
}

/// Longest accepted `mcp.instructions`.
pub const MCP_INSTRUCTIONS_MAX_CHARS: usize = 4000;

/// `mcp.public`: lets a request with no credentials use the MCP endpoint as an
/// anonymous viewer, for a public demo. Only the tools in `tools` are offered,
/// every one of them read-only, and calls are limited per client address, in
/// number running at once, in history window and in answer size.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct McpPublicConfig {
    pub enabled: bool,
    /// Tool calls per minute per client IP address.
    pub calls_per_minute: u32,
    /// Public tool calls running at once, all clients together.
    pub max_concurrent: usize,
    /// Largest answer (the JSON text of one tool result) in bytes.
    pub max_response_bytes: usize,
    /// Longest history window in hours (read_history, explain_stop).
    pub max_history_hours: u32,
    /// Most tags in one read_history call.
    pub max_history_keys: usize,
    /// Most rows a list tool returns (list_tags, list_alarms).
    pub max_list_rows: u32,
    /// The tools offered. Write tools are never offered, even when listed.
    pub tools: Vec<String>,
}

/// Tools a public endpoint offers when `mcp.public.tools` is not set.
pub const MCP_PUBLIC_DEFAULT_TOOLS: &[&str] = &[
    "server_info",
    "list_screens",
    "list_devices",
    "list_tags",
    "read_live_values",
    "read_history",
    "list_alarms",
    "alarm_summary",
    "explain_stop",
];

impl Default for McpPublicConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            calls_per_minute: 20,
            max_concurrent: 4,
            max_response_bytes: 96 * 1024,
            max_history_hours: 24,
            max_history_keys: 8,
            max_list_rows: 100,
            tools: MCP_PUBLIC_DEFAULT_TOOLS
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

fn default_mcp_confirmation_ttl() -> u64 {
    300
}
fn default_mcp_calls_per_minute() -> u32 {
    60
}
fn default_mcp_writes_per_minute() -> u32 {
    10
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            read_only: false,
            require_confirmation: ConfirmationMode::default(),
            confirmation_ttl_secs: default_mcp_confirmation_ttl(),
            calls_per_minute: default_mcp_calls_per_minute(),
            writes_per_minute: default_mcp_writes_per_minute(),
            instructions: None,
            public: McpPublicConfig::default(),
        }
    }
}

/// `mcp.require_confirmation`: a boolean or `"all"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConfirmationMode {
    Off,
    /// write_tag and the tools flagged destructive.
    #[default]
    Destructive,
    All,
}

impl<'de> Deserialize<'de> for ConfirmationMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Bool(true) => Ok(Self::Destructive),
            Raw::Bool(false) => Ok(Self::Off),
            Raw::Text(t) => match t.to_ascii_lowercase().as_str() {
                "all" => Ok(Self::All),
                "true" | "destructive" => Ok(Self::Destructive),
                "false" | "off" | "none" => Ok(Self::Off),
                other => Err(serde::de::Error::custom(format!(
                    "mcp.require_confirmation must be true, false or \"all\", not {other:?}"
                ))),
            },
        }
    }
}

/// `device_templates:` in the config file.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DeviceTemplatesConfig {
    /// Catalog index URL, written to the `device_templates.catalog_url` setting at startup.
    /// Default: the public VoltrusID catalog.
    #[serde(default)]
    pub catalog_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MqttBrokerConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    #[serde(default = "default_mqtt_max_connections")]
    pub max_connections: u32,
    #[serde(default)]
    pub auth: MqttAuthConfig,
    /// Topics the broker page keeps last values for. Past this, the topic
    /// updated longest ago is forgotten to make room for a new one.
    #[serde(default = "default_mqtt_max_tracked_topics")]
    pub max_tracked_topics: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MqttAuthConfig {
    #[serde(default = "default_mqtt_auth_mode")]
    pub mode: String,
    #[serde(default)]
    pub users: Vec<MqttUser>,
}

impl Default for MqttAuthConfig {
    fn default() -> Self {
        Self {
            mode: default_mqtt_auth_mode(),
            users: vec![],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MqttUser {
    pub username: String,
    pub password: String,
}

impl Default for MqttBrokerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_mqtt_port(),
            max_connections: default_mqtt_max_connections(),
            auth: MqttAuthConfig::default(),
            max_tracked_topics: default_mqtt_max_tracked_topics(),
        }
    }
}

fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_max_connections() -> u32 {
    100
}
pub fn default_mqtt_max_tracked_topics() -> usize {
    10_000
}
fn default_mqtt_auth_mode() -> String {
    "none".to_string()
}

/// Historian retention and compaction, plus retention of the event and audit
/// tables.
///
/// Tiers, newest to oldest:
///
/// * `raw`: full resolution. Samples older than `pack_after_secs` are packed
///   into Gorilla/RLE blocks (about 1 to 3 bytes per sample for typical
///   signals instead of ~50 for a plain row). Kept for the tier's `keep`
///   seconds, then rolled into hourly aggregates (and exported to
///   `archive_dir` first when the tier has `archive: true`).
/// * `hourly`: min/avg/max per hour, kept for `keep` seconds beyond the raw
///   window, then rolled into daily aggregates.
/// * `daily`: min/avg/max per day, kept for `keep` seconds beyond the hourly
///   window (`null` = forever).
///
/// The `*_keep_secs` keys bound the tables that grow with plant events. Each
/// is a number of seconds; `0` or `null` keeps the rows forever. Expired
/// refresh tokens are always removed and have no key.
///
/// * `event_keep_secs` (default 2 years): cleared alarms with their journal,
///   and downtime events. Active, acknowledged-but-not-cleared and shelved
///   alarms are never removed.
/// * `security_keep_secs` (default 2 years): the security event log. Kept
///   forever, whatever this says, when the licence includes IEC 62443 mode.
/// * `audit_keep_secs` (default forever): the audit trails (`audit_log`,
///   `alarm_audit_log`, finished commands with their `command_audit_log`).
///   Kept forever, whatever this says, when the licence includes 21 CFR
///   Part 11 or IEC 62443 mode. Electronic signature records are never
///   removed.
/// * `run_log_keep_secs` (default 90 days): flow run and script execution
///   history, which only exists for debugging.
#[derive(Debug, Clone, Deserialize)]
pub struct RetentionConfig {
    #[serde(default = "default_retention_enabled")]
    pub enabled: bool,
    #[serde(default = "default_run_interval")]
    pub run_interval_secs: u64,
    #[serde(default = "default_archive_dir")]
    pub archive_dir: String,
    #[serde(default = "default_tiers")]
    pub tiers: Vec<RetentionTier>,
    /// Pack full-resolution samples into compressed blocks. When false the
    /// samples stay as plain rows until they expire.
    #[serde(default = "default_pack_enabled")]
    pub pack_enabled: bool,
    /// Complete hours that ended at least this long ago are packed; younger
    /// samples stay as plain rows so inserts and the live trend stay cheap.
    #[serde(default = "default_pack_after")]
    pub pack_after_secs: u64,
    /// How often the compaction worker looks for hours to pack.
    #[serde(default = "default_pack_interval")]
    pub pack_interval_secs: u64,
    #[serde(default = "default_event_keep")]
    pub event_keep_secs: Option<u64>,
    #[serde(default = "default_security_keep")]
    pub security_keep_secs: Option<u64>,
    #[serde(default)]
    pub audit_keep_secs: Option<u64>,
    #[serde(default = "default_run_log_keep")]
    pub run_log_keep_secs: Option<u64>,
    /// Rows deleted per transaction. A large first purge runs as many short
    /// transactions with a pause between them, so the writers that share the
    /// database connection are never held up for long.
    #[serde(default = "default_purge_batch_rows")]
    pub purge_batch_rows: u32,
    /// Free pages handed back to the filesystem per step after a purge
    /// (databases created with `auto_vacuum=INCREMENTAL` only).
    #[serde(default = "default_vacuum_step_pages")]
    pub vacuum_step_pages: u32,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            enabled: default_retention_enabled(),
            run_interval_secs: default_run_interval(),
            archive_dir: default_archive_dir(),
            tiers: default_tiers(),
            pack_enabled: default_pack_enabled(),
            pack_after_secs: default_pack_after(),
            pack_interval_secs: default_pack_interval(),
            event_keep_secs: default_event_keep(),
            security_keep_secs: default_security_keep(),
            audit_keep_secs: None,
            run_log_keep_secs: default_run_log_keep(),
            purge_batch_rows: default_purge_batch_rows(),
            vacuum_step_pages: default_vacuum_step_pages(),
        }
    }
}

/// Which retention keys the licence forbids from deleting anything.
///
/// The core cannot see how an add-on runs its compliance modes, but it does
/// see the entitlements the add-on resolves: a licence that includes 21 CFR
/// Part 11 or IEC 62443 mode means the site may be audited against it, so the
/// trails those modes depend on are kept whatever `retention:` says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComplianceHold {
    /// `audit_log`, `alarm_audit_log`, finished commands and their audit.
    pub audit: bool,
    /// The security event log.
    pub security: bool,
}

impl ComplianceHold {
    pub fn from_tier(tier: &crate::license::LicenseTier) -> Self {
        Self {
            audit: tier.cfr_part_11() || tier.iec_62443(),
            security: tier.iec_62443(),
        }
    }
}

/// How long each class of event data is kept once the compliance hold is
/// applied. `None` keeps it forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveKeep {
    pub events: Option<u64>,
    pub security: Option<u64>,
    pub audit: Option<u64>,
    pub run_logs: Option<u64>,
}

impl RetentionConfig {
    /// The keep values in force: `0` and `null` mean forever, and a class the
    /// licence holds is forever regardless of the configured value.
    pub fn effective_keep(&self, hold: ComplianceHold) -> EffectiveKeep {
        let bounded = |keep: Option<u64>| keep.filter(|&secs| secs > 0);
        EffectiveKeep {
            events: bounded(self.event_keep_secs),
            security: if hold.security {
                None
            } else {
                bounded(self.security_keep_secs)
            },
            audit: if hold.audit {
                None
            } else {
                bounded(self.audit_keep_secs)
            },
            run_logs: bounded(self.run_log_keep_secs),
        }
    }

    /// Seconds a tier keeps its data, if it is bounded.
    pub fn tier_keep(&self, name: &str) -> Option<u64> {
        self.tiers
            .iter()
            .find(|t| t.name == name)
            .and_then(|t| t.keep)
    }

    /// Whether expiring data of this tier is exported to `archive_dir` first.
    pub fn tier_archive(&self, name: &str) -> bool {
        self.tiers
            .iter()
            .find(|t| t.name == name)
            .is_some_and(|t| t.archive)
    }

    /// Length of the full-resolution window in seconds; an unbounded tier
    /// counts as a century so cutoffs stay plain subtraction.
    pub fn raw_window_secs(&self) -> i64 {
        self.window_secs("raw", 7_776_000)
    }

    /// Length of the hourly window (counted past the raw window) in seconds.
    pub fn hourly_window_secs(&self) -> i64 {
        self.window_secs("hourly", 7_776_000)
    }

    fn window_secs(&self, name: &str, missing: i64) -> i64 {
        const CENTURY: i64 = 3_155_760_000;
        match self.tiers.iter().find(|t| t.name == name) {
            Some(t) => t.keep.map_or(CENTURY, |k| (k as i64).min(CENTURY)),
            None => missing,
        }
    }
}

fn default_retention_enabled() -> bool {
    true
}
fn default_run_interval() -> u64 {
    21600
}
fn default_archive_dir() -> String {
    "./archive".to_string()
}
fn default_pack_enabled() -> bool {
    true
}
fn default_pack_after() -> u64 {
    3600
}
fn default_pack_interval() -> u64 {
    600
}

/// Two years: long enough for two annual audit cycles and a year-over-year
/// comparison of alarm rates, short enough to bound a plant that chatters.
const TWO_YEARS_SECS: u64 = 2 * 365 * 86_400;

fn default_event_keep() -> Option<u64> {
    Some(TWO_YEARS_SECS)
}
fn default_security_keep() -> Option<u64> {
    Some(TWO_YEARS_SECS)
}
/// Flow and script run history is a debugging aid; the UI shows the last 20 runs.
fn default_run_log_keep() -> Option<u64> {
    Some(90 * 86_400)
}
fn default_purge_batch_rows() -> u32 {
    5_000
}
fn default_vacuum_step_pages() -> u32 {
    2_000
}

/// Full resolution for 90 days (packed, so cheap), hourly aggregates for the 90
/// days after that, daily aggregates for good. Archiving is opt-in: it writes
/// a CSV copy of everything that leaves the raw tier, which is a lot of disk.
fn default_tiers() -> Vec<RetentionTier> {
    vec![
        RetentionTier {
            name: "raw".into(),
            keep: Some(7_776_000),
            downsample_to: Some("hourly".into()),
            archive: false,
        },
        RetentionTier {
            name: "hourly".into(),
            keep: Some(7_776_000),
            downsample_to: Some("daily".into()),
            archive: false,
        },
        RetentionTier {
            name: "daily".into(),
            keep: None,
            downsample_to: None,
            archive: false,
        },
    ]
}

#[derive(Debug, Clone, Deserialize)]
pub struct RetentionTier {
    pub name: String,
    pub keep: Option<u64>,
    pub downsample_to: Option<String>,
    #[serde(default)]
    pub archive: bool,
}

/// When the login cookies carry the `Secure` attribute.
///
/// A browser drops a `Secure` cookie that arrives over plain HTTP, except from
/// `localhost`, so a first run at `http://<lan-ip>:3000` could never log in with
/// an unconditional `Secure`. `Auto` sets it exactly when the request came in
/// over HTTPS, which the server itself does not terminate, so that means a
/// loopback reverse proxy or tunnel announcing it (`X-Forwarded-Proto: https` or
/// `CF-Visitor` with scheme https). `Always` and `Never` ignore the request; use
/// `Always` behind a proxy that is not on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CookieSecure {
    Always,
    Never,
    #[default]
    Auto,
}

impl CookieSecure {
    /// Whether the cookie gets `Secure`, given whether the request was HTTPS.
    pub fn resolve(self, request_is_https: bool) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => request_is_https,
        }
    }
}

impl<'de> Deserialize<'de> for CookieSecure {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Flag(bool),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Flag(true) => Ok(Self::Always),
            Raw::Flag(false) => Ok(Self::Never),
            Raw::Text(t) => match t.trim().to_ascii_lowercase().as_str() {
                "auto" => Ok(Self::Auto),
                "true" | "always" => Ok(Self::Always),
                "false" | "never" => Ok(Self::Never),
                other => Err(serde::de::Error::custom(format!(
                    "cookie_secure must be true, false or auto, got '{other}'"
                ))),
            },
        }
    }
}

fn default_server_port() -> u16 {
    3000
}
fn default_server_host() -> String {
    "0.0.0.0".to_string()
}
fn default_db_path() -> String {
    "data.db".to_string()
}
fn default_persist_interval() -> u64 {
    5
}

fn default_true_spool() -> bool {
    true
}

fn default_history_buffer_max_rows() -> usize {
    100_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub id: String,
    pub ip: String,
    #[serde(default = "default_modbus_port")]
    pub port: u16,
    #[serde(default = "default_unit_id")]
    pub unit_id: u8,
    #[serde(default = "default_interval")]
    pub interval_ms: u64,
    #[serde(default)]
    pub endianness: Endianness,
    pub registers: Vec<RegisterConfig>,
    #[serde(default)]
    pub readback: Option<ReadbackConfig>,
    #[serde(default)]
    pub network: Option<String>,
}

pub fn default_modbus_port() -> u16 {
    502
}
pub fn default_unit_id() -> u8 {
    1
}
pub fn default_interval() -> u64 {
    1000
}

/// Register order of 32- and 64-bit Modbus values (docs/device-templates.md).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Endianness {
    #[default]
    Big,
    Little,
    Swapped,
    /// As `little` for 32-bit values; 64-bit values high dword first, each
    /// dword low word first. How `little` read float64 up to v0.51.
    LittleDword,
    /// As `swapped` for 32-bit values; 64-bit values high dword first, each
    /// dword byte-reversed. How `swapped` read float64 up to v0.51.
    SwappedDword,
}

impl Endianness {
    /// Every name, as stored and accepted.
    pub const NAMES: [&'static str; 5] =
        ["big", "little", "swapped", "little_dword", "swapped_dword"];

    /// The order a stored name stands for; anything unknown is `big`.
    pub fn from_name(name: &str) -> Self {
        match name {
            "little" => Self::Little,
            "swapped" => Self::Swapped,
            "little_dword" => Self::LittleDword,
            "swapped_dword" => Self::SwappedDword,
            _ => Self::Big,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Big => "big",
            Self::Little => "little",
            Self::Swapped => "swapped",
            Self::LittleDword => "little_dword",
            Self::SwappedDword => "swapped_dword",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegisterConfig {
    pub name: String,
    pub address: u16,
    #[serde(default = "default_reg_type", rename = "type")]
    pub reg_type: RegisterType,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default = "default_register_area")]
    pub register_area: String,
    /// `address` is the 0-based offset on the wire, whatever its value. When false (the default),
    /// an address of 30001 or more is a 5-digit reference (30001 input, 40001 holding) and is converted.
    #[serde(default)]
    pub zero_based: bool,
}

pub fn default_register_area() -> String {
    "holding".to_string()
}

pub fn default_reg_type() -> RegisterType {
    RegisterType::Float32
}
pub fn default_scale() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RegisterType {
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Float32,
    Float64,
}

impl RegisterType {
    /// The names the Modbus driver reads, as stored in `modbus_registers.register_type`.
    pub const NAMES: [&'static str; 8] = [
        "int16", "uint16", "int32", "uint32", "int64", "uint64", "float32", "float64",
    ];

    /// The type a stored name stands for.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "int16" => Self::Int16,
            "uint16" => Self::Uint16,
            "int32" => Self::Int32,
            "uint32" => Self::Uint32,
            "int64" => Self::Int64,
            "uint64" => Self::Uint64,
            "float32" => Self::Float32,
            "float64" => Self::Float64,
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Int16 => "int16",
            Self::Uint16 => "uint16",
            Self::Int32 => "int32",
            Self::Uint32 => "uint32",
            Self::Int64 => "int64",
            Self::Uint64 => "uint64",
            Self::Float32 => "float32",
            Self::Float64 => "float64",
        }
    }

    /// 16-bit registers a value of this type spans.
    pub fn width(&self) -> u16 {
        match self {
            Self::Int16 | Self::Uint16 => 1,
            Self::Int32 | Self::Uint32 | Self::Float32 => 2,
            Self::Int64 | Self::Uint64 | Self::Float64 => 4,
        }
    }
}

/// 16-bit registers a value of the type named `name` spans; an unknown name
/// counts as the default `float32`.
pub fn register_type_width(name: &str) -> u16 {
    RegisterType::from_name(name)
        .unwrap_or(RegisterType::Float32)
        .width()
}

/// The register areas the Modbus driver reads (`modbus_registers.register_area`).
pub const REGISTER_AREAS: [&str; 4] = ["holding", "input", "coil", "discrete"];

impl RegisterConfig {
    pub fn register_count(&self) -> u16 {
        self.reg_type.width()
    }

    /// The 0-based address sent on the wire. A zero-based register is used as is; otherwise a Modbus
    /// 5-digit reference (e.g. 40001) is converted and anything below 30001 is already 0-based.
    pub fn protocol_address(&self) -> u16 {
        protocol_address(self.address, self.zero_based)
    }
}

/// The 0-based wire address of a stored register address (see
/// `RegisterConfig::protocol_address`).
pub fn protocol_address(address: u16, zero_based: bool) -> u16 {
    if zero_based {
        address
    } else if address >= 40001 {
        address - 40001
    } else if address >= 30001 {
        address - 30001
    } else {
        address
    }
}

// ── HA / Reliability config (v0.33) ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HaConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ha_role")]
    pub role: String,
    #[serde(default = "default_node_id")]
    pub node_id: String,
    #[serde(default = "default_ha_bind_address")]
    pub bind_address: String,
    #[serde(default)]
    pub peer_address: String,
    #[serde(default = "default_heartbeat_ms")]
    pub heartbeat_interval_ms: u64,
    #[serde(default = "default_failover_missed")]
    pub failover_after_missed: u32,
    #[serde(default)]
    pub tls: Option<TlsConfig>,
    /// Pre-shared secret that authenticates the link between the two nodes.
    /// Identical on both nodes, at least 32 characters. The environment
    /// variable `VOLTRUS_HA_SECRET` overrides it. Never serialised.
    #[serde(default, skip_serializing)]
    pub shared_secret: String,
    /// How often the active node ships changes to its standby, in milliseconds.
    #[serde(default = "default_ha_sync_interval_ms")]
    pub sync_interval_ms: u64,
    /// Keep device pollers running on the standby for live read-only values.
    /// The standby still never writes to devices and never stores samples.
    #[serde(default)]
    pub standby_polling: bool,
    /// Optional third party that keeps a network partition from promoting a
    /// second active node.
    #[serde(default)]
    pub witness: Option<HaWitnessConfig>,
}

impl Default for HaConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            role: default_ha_role(),
            node_id: default_node_id(),
            bind_address: default_ha_bind_address(),
            peer_address: String::new(),
            heartbeat_interval_ms: default_heartbeat_ms(),
            failover_after_missed: default_failover_missed(),
            tls: None,
            shared_secret: String::new(),
            sync_interval_ms: default_ha_sync_interval_ms(),
            standby_polling: false,
            witness: None,
        }
    }
}

/// `ha.witness:` in the config file.
///
/// * `arbiter`: a `voltrus ha-witness` process (any third machine) that grants
///   the active role as a lease. Prevents two active nodes under any partition.
/// * `tcp`: a TCP connect to `address` (a gateway, a PLC). The standby promotes
///   only if it can reach it; an active node that loses both its peer and the
///   witness stops.
/// * `http`: the same with an HTTP GET to the URL in `address`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HaWitnessConfig {
    #[serde(default = "default_ha_witness_kind")]
    pub kind: String,
    #[serde(default)]
    pub address: String,
    #[serde(default = "default_ha_witness_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TlsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub cert_path: String,
    #[serde(default)]
    pub key_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_check_interval")]
    pub health_check_interval_secs: u64,
    #[serde(default = "default_restart_failures")]
    pub restart_after_failures: u32,
    #[serde(default = "default_cooldown")]
    pub restart_cooldown_secs: u64,
    #[serde(default = "default_max_restarts")]
    pub max_restart_attempts: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            health_check_interval_secs: default_check_interval(),
            restart_after_failures: default_restart_failures(),
            restart_cooldown_secs: default_cooldown(),
            max_restart_attempts: default_max_restarts(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub interface: String,
    pub bind_address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadbackConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_readback_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "default_readback_retries")]
    pub retry_count: u32,
    #[serde(default = "default_readback_interval")]
    pub poll_interval_ms: u64,
}

impl Default for ReadbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            timeout_ms: default_readback_timeout(),
            retry_count: default_readback_retries(),
            poll_interval_ms: default_readback_interval(),
        }
    }
}

fn default_ha_role() -> String {
    "auto".to_string()
}
fn default_node_id() -> String {
    "voltrus-1".to_string()
}
fn default_ha_bind_address() -> String {
    "0.0.0.0:8443".to_string()
}
fn default_heartbeat_ms() -> u64 {
    1000
}
fn default_failover_missed() -> u32 {
    3
}
fn default_ha_sync_interval_ms() -> u64 {
    200
}
fn default_ha_witness_kind() -> String {
    "arbiter".to_string()
}
fn default_ha_witness_timeout_ms() -> u64 {
    1500
}
fn default_check_interval() -> u64 {
    10
}
fn default_restart_failures() -> u32 {
    3
}
fn default_cooldown() -> u64 {
    30
}
fn default_max_restarts() -> u32 {
    5
}
fn default_readback_timeout() -> u64 {
    5000
}
fn default_readback_retries() -> u32 {
    2
}
fn default_readback_interval() -> u64 {
    500
}
