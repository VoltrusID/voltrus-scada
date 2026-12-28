pub mod feed;
pub mod feed_instantiator;
pub mod health;

use crate::api::{AppError, AppState, AuthUser, Rejected};
use crate::models::ModbusRegisterInput;
use crate::storage::Storage;
use crate::vertical_templates::instantiator::{Instantiator, instance_device_id};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The most tags one scan adds: a dashboard with more is of no use, and each
/// one is polled and recorded.
pub const MAX_SCAN_TAGS: usize = 200;

/// The protocols the wizard sets a device up for.
pub const PROTOCOLS: [&str; 7] = [
    "modbus",
    "opcua",
    "s7",
    "ethernet_ip",
    "dnp3",
    "bacnet",
    "simulation",
];

/// Combined wizard configuration — what the user provides through the wizard UI
#[derive(Debug, Clone, Deserialize)]
pub struct WizardConfig {
    /// Template ID from vertical_templates or feed_templates
    pub template_id: Option<String>,

    /// Template source: "vertical" (v0.37) or "feed" (FEED template)
    pub template_source: Option<String>,

    /// Industry the user selected
    pub industry: Option<String>,

    /// Device configuration
    pub device: WizardDeviceConfig,

    /// Number of equipment instances (e.g., 4 pumps, 2 chillers)
    #[serde(default = "default_instance_counts")]
    pub instance_counts: HashMap<String, u32>,

    /// Whether to generate dashboards
    #[serde(default = "default_true")]
    pub generate_dashboard: bool,

    /// Whether to generate alarms
    #[serde(default = "default_true")]
    pub generate_alarms: bool,

    /// Whether to generate OEE configuration
    #[serde(default)]
    pub generate_oee: bool,
}

fn default_instance_counts() -> HashMap<String, u32> {
    let mut m = HashMap::new();
    m.insert("n".into(), 2);
    m
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct WizardDeviceConfig {
    /// Device ID (auto-generated if empty)
    pub id: Option<String>,

    /// Protocol: modbus, opcua, s7, ethernet_ip, dnp3, bacnet, simulation
    pub protocol: String,

    /// IP address or hostname
    pub address: String,

    /// Port number
    #[serde(default = "default_port")]
    pub port: u16,

    /// Modbus unit ID (only for Modbus)
    #[serde(default)]
    pub unit_id: u8,

    /// The number other protocols need: the S7 slot, the DNP3 outstation
    /// address or the BACnet device instance
    #[serde(default)]
    pub station: Option<u32>,

    /// Scan: whether to auto-discover tags on this device
    pub auto_scan: bool,

    /// Auto-scan configuration
    #[serde(default)]
    pub scan: Option<WizardScanConfig>,
}

fn default_port() -> u16 {
    502
}

#[derive(Debug, Clone, Deserialize)]
pub struct WizardScanConfig {
    pub register_area: String, // holding, input, coil, discrete
    pub start_address: u16,
    pub end_address: u16,
    pub scan_delay_ms: u64,
    /// Also make tags of registers that read 0 (left out by default: most
    /// PLCs answer 0 for addresses they do not use).
    #[serde(default)]
    pub include_zero: bool,
}

impl Default for WizardScanConfig {
    fn default() -> Self {
        Self {
            register_area: "holding".into(),
            start_address: 0,
            end_address: 499,
            scan_delay_ms: 10,
            include_zero: false,
        }
    }
}

/// Result of wizard execution
#[derive(Debug, Clone, Serialize)]
pub struct WizardResult {
    /// False when something asked for was not set up: `warnings` say what.
    pub success: bool,
    pub device_id: String,
    /// The dashboard to open; `None` when no screen was made.
    pub screen_id: Option<String>,
    pub tags_created: u32,
    pub alarms_created: u32,
    pub flows_created: u32,
    pub screens_created: u32,
    /// Values the auto-scan found; more than were created when it found over
    /// [`MAX_SCAN_TAGS`].
    pub tags_discovered: u32,
    pub warnings: Vec<String>,
    pub next_steps: Vec<String>,
}

/// A value the auto-scan found, as the register to poll it from.
#[derive(Debug, Clone)]
pub struct FoundRegister {
    register: ModbusRegisterInput,
    value: f64,
}

/// What the auto-scan found.
#[derive(Debug, Clone, Default)]
pub struct Discovery {
    /// The values worth a tag.
    found: Vec<FoundRegister>,
    /// Registers left out because they read 0.
    zeros: usize,
    /// The device that already polls this PLC: kept as it is.
    existing: Option<String>,
    /// The name of the vertical template's instance; its tags read from the
    /// Modbus device [`instance_device_id`] of it.
    instance: Option<String>,
    /// Why there is nothing to add, when the project is set up anyway.
    problem: Option<String>,
}

fn refused(status: axum::http::StatusCode, message: String) -> AppError {
    AppError(anyhow::Error::new(Rejected(status, message)))
}

/// Check the device and run the auto-scan, before anything is written.
///
/// Without a template the scan is all the wizard is asked for: a device that
/// cannot be reached, or a range with nothing in it, is an error and nothing
/// is set up. With a template the project is still made, and the result says
/// what is missing.
pub async fn discover(storage: &Storage, config: &WizardConfig) -> Result<Discovery, AppError> {
    let device = &config.device;
    let protocol = device.protocol.as_str();
    if !PROTOCOLS.contains(&protocol) {
        return Err(AppError::bad_request(format!(
            "The wizard cannot connect '{protocol}' devices. It connects {}.",
            PROTOCOLS.join(", ")
        )));
    }
    let vertical = vertical_template(config)?;
    if vertical.is_some() && !matches!(protocol, "modbus" | "simulation") {
        return Err(AppError::bad_request(format!(
            "The tags of a vertical template are Modbus tags and cannot be read from a {protocol} device. Leave the template out, or choose Modbus or Simulation."
        )));
    }
    if protocol == "modbus" && device.address.parse::<std::net::Ipv4Addr>().is_err() {
        return Err(AppError::bad_request(format!(
            "'{}' is not an IPv4 address, e.g. 192.168.1.100",
            device.address
        )));
    }
    let devices = storage.list_modbus_devices().await?;
    let same_plc = |d: &&crate::models::ModbusDevice| {
        protocol == "modbus"
            && d.ip == device.address
            && d.port == device.port
            && d.unit_id == device.unit_id
    };

    let mut discovery = Discovery::default();
    if let Some(template) = vertical {
        // The template's tags read from one PLC: for another one, the
        // project gets the next free name.
        let base = explicit_id(config)
            .or(industry(config))
            .unwrap_or("Project")
            .replace('/', " ");
        let mut name = base.clone();
        let mut n = 1;
        let taken = loop {
            let id = instance_device_id(&name);
            match devices.iter().find(|d| d.id == id) {
                Some(d) if !same_plc(&d) => {
                    n += 1;
                    name = format!("{base} {n}");
                }
                found => break found,
            }
        };
        Instantiator::new(
            storage,
            template,
            name.clone(),
            config.instance_counts.clone(),
        )
        .check_limits()
        .map_err(AppError::bad_request)?;
        discovery.instance = Some(name);
        discovery.existing = taken.map(|d| d.id.clone());
    } else if protocol == "modbus" {
        if let Some(id) = explicit_id(config) {
            if devices.iter().any(|d| d.id == id) || storage.device_exists(id).await? {
                return Err(AppError::conflict(format!(
                    "There is already a device or screen '{id}'. Choose another device ID."
                )));
            }
        } else if let Some(d) = devices.iter().find(same_plc) {
            // A FEED template for the same PLC: nothing to add to the device.
            if config.template_id.is_none() {
                return Err(AppError::conflict(format!(
                    "This PLC is already set up as '{}' ({}). Add registers to it in the Data Manager, or delete it there first.",
                    d.name, d.id
                )));
            }
            discovery.existing = Some(d.id.clone());
        }
    }
    if protocol != "modbus" || !device.auto_scan || discovery.existing.is_some() {
        return Ok(discovery);
    }
    match scan(device).await {
        Ok(scanned) => {
            discovery.found = scanned.found;
            discovery.zeros = scanned.zeros;
        }
        Err(Rejected(_, problem)) if config.template_id.is_some() => {
            discovery.problem = Some(problem);
        }
        Err(Rejected(status, problem)) => {
            return Err(refused(status, format!("{problem} Nothing was set up.")));
        }
    }
    Ok(discovery)
}

/// The vertical template the wizard was given, if any.
fn vertical_template(
    config: &WizardConfig,
) -> Result<Option<crate::vertical_templates::definitions::VerticalTemplate>, AppError> {
    let Some(id) = config.template_id.as_deref() else {
        return Ok(None);
    };
    if config.template_source.as_deref().unwrap_or("vertical") != "vertical" {
        return Ok(None);
    }
    crate::vertical_templates::definitions::get_template(id)
        .map(Some)
        .ok_or_else(|| AppError::bad_request(format!("There is no vertical template '{id}'.")))
}

fn industry(config: &WizardConfig) -> Option<&str> {
    config
        .industry
        .as_deref()
        .map(str::trim)
        .filter(|i| !i.is_empty())
}

async fn scan(device: &WizardDeviceConfig) -> Result<Discovery, Rejected> {
    use axum::http::StatusCode;

    let scan = device.scan.clone().unwrap_or_default();
    let area = scan.register_area.as_str();
    if !crate::device_templates::MODBUS_AREAS.contains(&area) {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            format!("Unknown register area '{area}'."),
        ));
    }
    if scan.end_address < scan.start_address {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "The end address comes before the start.".into(),
        ));
    }
    let plc = format!(
        "{}:{} (unit {})",
        device.address, device.port, device.unit_id
    );
    let range = format!("{area} {}–{}", scan.start_address, scan.end_address);
    let registers = crate::modbus::scan_registers(
        &device.address,
        device.port,
        device.unit_id,
        scan.start_address,
        scan.end_address,
        &crate::models::Endianness::Big,
        area,
        scan.scan_delay_ms,
    )
    .await
    .map_err(|e| {
        Rejected(
            StatusCode::BAD_GATEWAY,
            format!("Could not read the PLC at {plc}: {e:#}. Check the address, port and unit ID."),
        )
    })?;

    let readable: Vec<_> = registers.into_iter().filter(|r| r.readable).collect();
    if readable.is_empty() {
        return Err(Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "The PLC at {plc} answered, but does not let {range} be read. Check the unit ID, the register area and the addresses in its manual."
            ),
        ));
    }
    let total = readable.len();
    let found: Vec<FoundRegister> = readable
        .into_iter()
        .filter(|r| {
            scan.include_zero
                || r.changed
                || r.raw_value != Some(0)
                || r.interpreted_value.is_some_and(|v| v != 0.0)
        })
        .map(|r| {
            let offset = r.address.wrapping_sub(crate::modbus::reference_base(area));
            FoundRegister {
                value: r.interpreted_value.unwrap_or(0.0),
                register: ModbusRegisterInput {
                    name: format!("{area}_{offset}"),
                    address: None,
                    offset: Some(offset),
                    zero_based: true,
                    register_type: r.likely_type,
                    scale: 1.0,
                    register_area: area.to_string(),
                },
            }
        })
        .collect();
    if found.is_empty() {
        return Err(Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "The PLC at {plc} answered, but everything in {range} reads 0. Scan the addresses its manual lists, or include registers that read 0."
            ),
        ));
    }
    Ok(Discovery {
        zeros: total - found.len(),
        found,
        ..Discovery::default()
    })
}

/// The device ID the user typed, if any.
fn explicit_id(config: &WizardConfig) -> Option<&str> {
    config
        .device
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// `text` as part of an ID: lower case, everything else than letters and
/// digits as single underscores.
fn slug(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// An ID and name for a new device that no device, screen or tag uses. Tags
/// count too: those left by a deleted device would come back to life on the
/// new one.
async fn free_id(storage: &Storage, id: &str, name: &str) -> anyhow::Result<(String, String)> {
    let tags = storage.list_data_sources(None).await?;
    let devices = storage.list_modbus_devices().await?;
    let screens = storage.list_devices().await?;
    let taken = |id: &str| {
        devices.iter().any(|d| d.id == id)
            || screens.iter().any(|s| s.id == id)
            || tags.iter().any(|t| t.device_id == id)
    };
    if !taken(id) {
        return Ok((id.to_string(), name.to_string()));
    }
    let n = (2..).find(|n| !taken(&format!("{id}_{n}"))).unwrap_or(2);
    Ok((format!("{id}_{n}"), format!("{name} ({n})")))
}

/// A gauge range for a tag that read `value` once: 0–100, or the next of 200,
/// 500, 1000, 2000… that leaves it half again as much room to rise, down to
/// the same below zero for a negative value.
fn gauge_range(value: f64) -> (f64, f64) {
    let mut max = 100.0;
    for step in [2.0, 2.5, 2.0].into_iter().cycle() {
        if !value.is_finite() || value.abs() * 1.5 <= max {
            break;
        }
        max *= step;
    }
    (if value < 0.0 { -max } else { 0.0 }, max)
}

/// Create the tags of `found` on device `device_id`, with the keys the live
/// values are looked up by (`crate::alarm_eval::cache_location`). Returns
/// their ids.
async fn create_scan_tags(
    storage: &Storage,
    device_id: &str,
    found: &[FoundRegister],
) -> anyhow::Result<Vec<i64>> {
    let first = storage.max_data_source_sort_order().await? + 1;
    let mut ids = Vec::with_capacity(found.len());
    for (i, FoundRegister { register, value }) in found.iter().enumerate() {
        let (min, max) = gauge_range(*value);
        let decimals = if register.register_type.starts_with("float") {
            2
        } else {
            0
        };
        let id = storage
            .create_data_source(
                &format!("{device_id}.{}", register.name),
                &register.name,
                "",        // unit
                "#3b82f6", // color
                min,
                max,
                0.0, // no high warning limit until one is configured
                0.0, // no high critical limit until one is configured
                0.0, // base_val
                first + i as i64,
                decimals,
                "modbus",
                "{}",
                device_id,
                None,
                "gauge",
            )
            .await?;
        ids.push(id);
    }
    Ok(ids)
}

/// Execute the project creation wizard with what [`discover`] found.
pub async fn execute_wizard(
    state: &AppState,
    user: &AuthUser,
    config: WizardConfig,
    discovery: Discovery,
) -> Result<WizardResult, AppError> {
    let storage = &state.storage;
    let mut success = true;
    let mut warnings = Vec::new();
    let mut next_steps = Vec::new();
    let mut tags_created = 0u32;
    let mut alarms_created = 0u32;
    let mut flows_created = 0u32;
    let mut screens_created = 0u32;
    let mut screen_id = None;

    // 1. The device
    let protocol = config.device.protocol.as_str();
    let industry = industry(&config);
    let device_name = match industry {
        Some(industry) => format!("{industry} — {}", protocol.to_uppercase()),
        None if protocol == "modbus" => format!("Modbus {}", config.device.address),
        None => format!("Project — {}", protocol.to_uppercase()),
    };
    let default_id = match industry {
        Some(industry) => format!("{protocol}_{}", slug(industry)),
        None if protocol == "modbus" => format!("modbus_{}", slug(&config.device.address)),
        None => format!("{protocol}_device"),
    };
    let mut found = discovery.found;
    let tags_discovered = found.len() as u32;
    let (device_id, device_name) = if let Some(id) = discovery.existing {
        next_steps.push(format!(
            "This PLC is already set up as '{id}': that device was left as it is and not scanned again."
        ));
        (id, device_name)
    } else if protocol == "modbus" {
        let (id, name) = match (&discovery.instance, explicit_id(&config)) {
            (Some(instance), _) => (instance_device_id(instance), device_name),
            (None, Some(id)) => (id.to_string(), device_name),
            (None, None) => free_id(storage, &default_id, &device_name).await?,
        };
        if found.len() > MAX_SCAN_TAGS {
            warnings.push(format!(
                "The scan found {tags_discovered} values and added the first {MAX_SCAN_TAGS}, the most one scan adds. Add the others you need to the device in the Data Manager."
            ));
            found.truncate(MAX_SCAN_TAGS);
        }
        let registers: Vec<_> = found.iter().map(|f| f.register.clone()).collect();
        crate::api::modbus_devices::add_modbus_device(
            state,
            &user.username,
            &id,
            &name,
            &config.device.address,
            config.device.port,
            config.device.unit_id,
            crate::device_templates::DEFAULT_INTERVAL_MS,
            "big",
            &registers,
        )
        .await?;
        (id, name)
    } else if protocol == "simulation" {
        let id = explicit_id(&config).unwrap_or(&default_id).to_string();
        if !storage.device_exists(&id).await? {
            storage.create_device(&id, &device_name, 0).await?;
        }
        (id, device_name)
    } else {
        let name = match explicit_id(&config) {
            Some(id) => id.to_string(),
            // With the protocol: one PLC can answer to several.
            None => slug(&format!(
                "{} {protocol} {}",
                industry.unwrap_or_default(),
                config.device.address
            )),
        };
        let device =
            crate::api::wizard::add_protocol_device(state, user, &name, &config.device).await?;
        if let Some(problem) = device.problem {
            success = false;
            warnings.push(problem);
        }
        next_steps.push(format!(
            "The {} device '{name}' is saved. Add its tags in the Data Manager and start it there: it is read from then on.",
            device.protocol
        ));
        (device.id, name)
    };

    // 2. Instantiate template if provided
    if let Some(template_id) = &config.template_id {
        let source = config.template_source.as_deref().unwrap_or("vertical");

        if source == "vertical" {
            if let Some(template) = vertical_template(&config)? {
                let template_name = template.name.clone();
                let instance = discovery.instance.unwrap_or_else(|| "Project".into());
                let instantiator =
                    Instantiator::new(storage, template, instance, config.instance_counts.clone());
                let result = instantiator.instantiate().await?;
                tags_created = result.tags_created as u32;
                alarms_created = result.alarms_created as u32;
                flows_created = result.flows_created as u32;
                screen_id = Some(result.screen_id);

                if tags_created == 0 {
                    warnings.push(format!(
                        "Template '{template_name}' instantiated but created 0 tags. Tags may already exist."
                    ));
                }
                let tags: Vec<_> = storage
                    .list_data_sources(None)
                    .await?
                    .into_iter()
                    .filter(|ds| ds.device_id == result.device_id && ds.source_type == "modbus")
                    .collect();
                if protocol == "simulation" {
                    for ds in tags {
                        let as_simulated = serde_json::json!({"source_type": "simulation"});
                        storage.update_data_source(ds.id, &as_simulated).await?;
                    }
                } else {
                    let registers = storage.list_modbus_registers(&result.device_id).await?;
                    let unlinked = tags
                        .iter()
                        .filter_map(crate::alarm_eval::cache_location)
                        .filter(|(_, metric)| !registers.iter().any(|r| r.name == *metric))
                        .count();
                    if unlinked > 0 {
                        success = false;
                        warnings.push(format!(
                            "{unlinked} tags of '{template_name}' have no register address yet and show no value: a template does not know your PLC's addresses. Enter them here, or later on device '{}' in the Data Manager under Modbus.",
                            result.device_id
                        ));
                    }
                }
            }
        } else if source == "feed" {
            // FEED template instantiation — creates tags, alarms, and dashboard from I/O list
            if let Some(template) = crate::wizard::feed::get_feed_template(template_id) {
                let template_name = template.name.clone();
                let instantiator = feed_instantiator::FeedInstantiator::new(
                    storage,
                    template,
                    config.industry.clone().unwrap_or_else(|| "Project".into()),
                    config.instance_counts.clone(),
                );
                let result = instantiator.instantiate().await?;
                tags_created = result.tags_created as u32;
                alarms_created = result.alarms_created as u32;
                screens_created = result.screens_created as u32;
                screen_id = Some(result.screen_id).filter(|id| !id.is_empty());

                if tags_created == 0 {
                    warnings.push(format!(
                        "FEED template '{}' instantiated but created 0 tags. Tags may already exist.",
                        template_name
                    ));
                }
                next_steps.push(format!(
                    "FEED template '{}' created {} tags, {} alarms, {} screen(s), {} equipment blocks, and {} connections. Connect your PLC protocol (Modbus, OPC UA, etc.) to the data sources and adjust register addresses.",
                    template_name, tags_created, alarms_created, screens_created,
                    result.equipment_created, result.connections_created
                ));
            } else {
                warnings.push(format!(
                    "FEED template '{}' not found — skipping template instantiation",
                    template_id
                ));
            }
        }
    } else if !config.device.auto_scan && matches!(protocol, "modbus" | "simulation") {
        warnings.push("No template selected and auto-scan disabled. Device will be created empty — add tags manually or re-run with a template.".into());
    }

    // 3. The scanned registers' tags, on a screen of their own
    if let Some(problem) = discovery.problem {
        success = false;
        warnings.push(problem);
    }
    if !found.is_empty() {
        let ids = create_scan_tags(storage, &device_id, &found).await?;
        tags_created += ids.len() as u32;
        if config.generate_dashboard {
            // A template's instance has its screen already.
            if !storage.device_exists(&device_id).await? {
                let order = storage.max_device_sort_order().await? + 1;
                storage
                    .create_device(&device_id, &device_name, order)
                    .await?;
            }
            for (i, id) in ids.iter().enumerate() {
                storage
                    .add_screen_data_source(&device_id, *id, i as i64)
                    .await?;
            }
            screen_id = Some(device_id.clone());
            screens_created += 1;
        }
        if discovery.zeros > 0 {
            next_steps.push(format!(
                "{} registers that read 0 were left out.",
                discovery.zeros
            ));
        }
        next_steps.push(
            "The names and number types are guesses from the values read: check them against the PLC's manual, then set units and alarm limits.".into(),
        );
    }
    if config.device.auto_scan && protocol != "modbus" {
        warnings.push(format!(
            "Auto-scan is only supported for Modbus devices, not {protocol}."
        ));
    }
    if config.generate_dashboard && tags_created > 0 && screens_created == 0 {
        screens_created = 1;
    }

    Ok(WizardResult {
        success,
        device_id,
        screen_id,
        tags_created,
        alarms_created,
        flows_created,
        screens_created,
        tags_discovered,
        warnings,
        next_steps,
    })
}

#[cfg(test)]
mod tests {
    use super::gauge_range;

    #[test]
    fn a_gauge_has_room_above_the_scanned_value() {
        assert_eq!(gauge_range(0.0), (0.0, 100.0));
        assert_eq!(gauge_range(50.0), (0.0, 100.0));
        // Read 98.0 when scanned and 105.55 later.
        assert_eq!(gauge_range(98.0), (0.0, 200.0));
        assert_eq!(gauge_range(105.55), (0.0, 200.0));
        assert_eq!(gauge_range(230.0), (0.0, 500.0));
        assert_eq!(gauge_range(400.0), (0.0, 1000.0));
        assert_eq!(gauge_range(-90.0), (-200.0, 200.0));
        assert_eq!(gauge_range(f64::INFINITY), (0.0, 100.0));
    }
}
