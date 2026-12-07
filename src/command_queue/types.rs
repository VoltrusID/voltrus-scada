use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::cache::DeviceCache;
#[cfg(feature = "modbus")]
use crate::modbus::ModbusPool;
use crate::storage::Storage;
use crate::ws_manager::WsManager;

pub const COMMAND_EXPIRY_SECS: i64 = 1800; // 30 minutes
/// Delivery window of a telecontrol command (see [`is_telecontrol`]): a
/// breaker command that cannot reach its station within seconds must not
/// land later, when the operator has moved on.
pub const TELECONTROL_EXPIRY_SECS: i64 = 10;
/// Automatic retries of an ordinary write that the device refused or did not
/// answer.
pub const DEFAULT_MAX_RETRIES: i32 = 3;
pub const POLL_INTERVAL_MS: u64 = 500;
/// Longest a single write may take, whatever the protocol, before it counts
/// as failed and the device is released.
pub const WRITE_TIMEOUT_SECS: u64 = 30;
/// Attempts at recording that the device acknowledged a write.
pub const ACK_RECORD_ATTEMPTS: u32 = 4;

#[derive(Clone)]
pub struct CommandQueue {
    pub(super) storage: Storage,
    pub(super) cache: DeviceCache,
    pub(super) in_flight: Arc<RwLock<HashSet<i64>>>,
    pub(super) ws_manager: Option<Arc<WsManager>>,
    /// Acknowledged writes waiting for a poll to read them back, by command id.
    pub(super) readback_trackers:
        Arc<RwLock<std::collections::HashMap<String, super::readback::PendingReadback>>>,
    #[cfg(feature = "modbus")]
    pub(super) modbus_pool: Arc<ModbusPool>,
    /// Embedded MQTT broker handle for MQTT command writes (publish). Shared
    /// via an `Arc<RwLock<Option<…>>>` so main.rs can populate it after the
    /// broker starts, even though the queue task is already running.
    #[cfg(feature = "mqtt-broker")]
    pub(super) mqtt_broker: Arc<RwLock<Option<crate::mqtt_broker::MqttBrokerState>>>,
}

/// Whether writes of `protocol` are telecontrol commands (breakers, switches,
/// set points to a station). They are sent once and only within
/// [`TELECONTROL_EXPIRY_SECS`]: a retry after a refusal (interlock, local
/// mode) or after a timeout whose outcome is unknown could operate the
/// equipment twice, and a late command is worse than a failed one.
pub fn is_telecontrol(protocol: &str) -> bool {
    matches!(protocol, "dnp3" | "iec104")
}

/// Automatic retries for a new command of `protocol`.
pub fn max_retries_for(protocol: &str) -> i32 {
    if is_telecontrol(protocol) {
        0
    } else {
        DEFAULT_MAX_RETRIES
    }
}

/// How long a command of `protocol` may wait for delivery, in seconds.
pub fn expiry_secs_for(protocol: &str) -> i64 {
    if is_telecontrol(protocol) {
        TELECONTROL_EXPIRY_SECS
    } else {
        COMMAND_EXPIRY_SECS
    }
}
