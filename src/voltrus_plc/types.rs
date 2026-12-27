use crate::models::VoltrusPlcTag;

/// The source type of the data sources made for a Voltrus PLC device's tags.
pub const SOURCE_TYPE: &str = "voltrus-plc";

/// Whether `source_type` is a Voltrus PLC tag (both spellings are in use:
/// the protocol is called `voltrus_plc` everywhere else).
pub fn is_source_type(source_type: &str) -> bool {
    matches!(source_type, SOURCE_TYPE | "voltrus_plc")
}

/// The metric each of a device's tags is cached and stored under, in the
/// order of `tags`: its display name, else its variable name. A display name
/// that an earlier tag has too, or that is another tag's variable, would put
/// two values under one name, so that tag goes by its variable name.
pub fn metric_names(tags: &[VoltrusPlcTag]) -> Vec<String> {
    tags.iter()
        .map(|tag| {
            let name = &tag.display_name;
            let taken = tags.iter().any(|t| {
                t.variable_name != tag.variable_name
                    && (t.variable_name == *name || (t.id < tag.id && t.display_name == *name))
            });
            if name.is_empty() || taken {
                tag.variable_name.clone()
            } else {
                name.clone()
            }
        })
        .collect()
}

/// Runtime state of a Voltrus PLC (mirrors the gRPC RuntimeState).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum PlcRuntimeState {
    Stopped,
    Running,
    Paused,
    Error,
}

#[derive(Debug, serde::Deserialize)]
pub struct CreateVoltrusPlcDeviceRequest {
    pub name: String,
    pub url: String,
    #[serde(default = "default_transport")]
    pub transport: String,
    #[serde(default = "default_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, serde::Deserialize)]
pub struct UpdateVoltrusPlcDeviceRequest {
    pub name: Option<String>,
    pub url: Option<String>,
    pub transport: Option<String>,
    pub interval_ms: Option<u64>,
    pub enabled: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
pub struct CreateVoltrusPlcTagRequest {
    pub variable_name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub data_type: String,
}

/// Runtime config for a Voltrus PLC device, used by the poller.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VoltrusPlcDeviceConfig {
    pub id: String,
    pub url: String,
    pub transport: String,
    pub interval_ms: u64,
    pub tags: Vec<VoltrusPlcTag>,
}

fn default_transport() -> String {
    "grpc".to_string()
}

fn default_interval_ms() -> u64 {
    1000
}

fn default_true() -> bool {
    true
}
