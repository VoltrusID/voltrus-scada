use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;

use crate::cache::DeviceCache;
#[cfg(feature = "modbus")]
use crate::models::DeviceConfig;
use crate::models::DeviceStatus;
#[cfg(feature = "dnp3")]
use crate::models::Dnp3DeviceConfig;
#[cfg(feature = "ethernet-ip")]
use crate::models::EnipDeviceConfig;
#[cfg(feature = "opcua")]
use crate::models::OpcUaDeviceConfig;
use crate::models::PollerStatus;
#[cfg(feature = "s7")]
use crate::s7::S7DeviceConfig;
use crate::storage::Storage;
use crate::voltrus_plc::VoltrusPlcDeviceConfig;

#[derive(Clone)]
pub struct PollerManager {
    handles: Arc<RwLock<HashMap<String, JoinHandle<()>>>>,
    cache: DeviceCache,
    storage: Storage,
    network_manager: crate::network::NetworkManager,
    /// `simulate_devices` of the config: every Modbus device without a
    /// simulation of its own is simulated instead of polled.
    simulate_devices: bool,
    /// Protocols polled in supervised child processes (`crate::driver_host`).
    isolation: Option<crate::driver_host::Isolation>,
}

impl PollerManager {
    pub fn new(
        cache: DeviceCache,
        storage: Storage,
        network_manager: crate::network::NetworkManager,
    ) -> Self {
        Self {
            handles: Arc::new(RwLock::new(HashMap::new())),
            cache,
            storage,
            network_manager,
            simulate_devices: false,
            isolation: None,
        }
    }

    /// Poll the protocols `config` lists in supervised child processes.
    pub fn with_driver_isolation(
        mut self,
        config: &crate::driver_host::DriverIsolationConfig,
    ) -> Self {
        self.isolation = crate::driver_host::Isolation::new(config, self.cache.clone());
        self
    }

    /// Hold `start` in the child process of `host` while the task lives.
    fn spawn_isolated(
        host: Arc<crate::driver_host::Host>,
        start: crate::driver_host::ToChild,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let _lease = host.lease(start);
            std::future::pending::<()>().await;
        })
    }

    /// Simulate every device that has no simulation of its own
    /// (`simulate_devices: true` in the config, Studio's *Simulate devices*).
    pub fn with_simulated_devices(mut self, on: bool) -> Self {
        self.simulate_devices = on;
        self
    }

    /// The runtime-wide simulation of device `device_id`: one entry per tag of
    /// the device, `key: [min, max]`, read by `sim_engine::device_value`.
    async fn device_simulation(&self, device_id: &str) -> crate::sim_engine::SimConfig {
        let params = self
            .storage
            .list_data_sources(None)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|ds| ds.device_id == device_id)
            .map(|ds| (ds.key, serde_json::json!([ds.min_val, ds.max_val])))
            .collect();
        crate::sim_engine::SimConfig {
            data_type: crate::sim_engine::DEVICE_SIM.to_string(),
            params,
        }
    }

    /// Check if device is in simulation mode and return config.
    pub async fn get_simulation_config(
        &self,
        device_id: &str,
    ) -> Option<crate::sim_engine::SimConfig> {
        let stored = self
            .storage
            .get_device_simulation(device_id)
            .await
            .ok()
            .flatten();
        let Some((true, profile_id, sim_config)) = stored else {
            if self.simulate_devices {
                return Some(self.device_simulation(device_id).await);
            }
            return None;
        };

        // Load profile if specified
        let mut _config_str = sim_config.as_deref().unwrap_or("{}").to_string();

        if let Some(pid) = profile_id
            && let Ok(Some(profile)) = self.storage.get_sim_profile(pid).await
        {
            // Merge profile config with device overrides
            let mut base: serde_json::Value =
                serde_json::from_str(&profile.config).unwrap_or_default();
            if let Some(override_cfg) = &sim_config
                && let Ok(overrides) = serde_json::from_str::<serde_json::Value>(override_cfg)
                && let (Some(base_obj), Some(over_obj)) =
                    (base.as_object_mut(), overrides.as_object())
            {
                for (k, v) in over_obj {
                    base_obj.insert(k.clone(), v.clone());
                }
            }
            _config_str = base.to_string();

            let data_type = profile.data_type.clone();
            let params: std::collections::HashMap<String, serde_json::Value> = base
                .as_object()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            return Some(crate::sim_engine::SimConfig { data_type, params });
        }

        // Parse sim config directly
        let parsed: serde_json::Value = serde_json::from_str(&_config_str).unwrap_or_default();
        let data_type = parsed
            .get("data_type")
            .and_then(|v| v.as_str())
            .unwrap_or("constant")
            .to_string();
        let params: std::collections::HashMap<String, serde_json::Value> = parsed
            .as_object()
            .map(|m| {
                m.iter()
                    .filter(|(k, _)| *k != "data_type")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();

        Some(crate::sim_engine::SimConfig { data_type, params })
    }

    #[cfg(feature = "modbus")]
    pub async fn start(&self, config: DeviceConfig) {
        let device_id = config.id.clone();
        self.cache.register_protocol(&device_id, "modbus").await;
        self.cache
            .register_poll_interval(&device_id, config.interval_ms)
            .await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }

        let bind_addr = if let Some(ref net_id) = config.network {
            self.network_manager.get_bind_address(net_id).await
        } else {
            None
        };

        let cache = self.cache.clone();
        let pool = Arc::new(crate::modbus::ModbusPool::new().with_traffic(cache.traffic().clone()));
        let sim_config = self.get_simulation_config(&device_id).await;
        // Simulated devices and devices bound to a network interface stay in-process.
        if sim_config.is_none()
            && bind_addr.is_none()
            && let Some(host) = self.isolation.as_ref().and_then(|i| i.host("modbus"))
        {
            let handle =
                Self::spawn_isolated(host, crate::driver_host::ToChild::StartModbus { config });
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let handle = tokio::spawn(async move {
            crate::modbus::poll_device(config, cache, pool, bind_addr, sim_config).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    #[cfg(feature = "opcua")]
    pub async fn start_opcua(&self, config: OpcUaDeviceConfig) {
        let device_id = config.id.clone();
        self.cache.register_protocol(&device_id, "opcua").await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("opcua")) {
            let handle =
                Self::spawn_isolated(host, crate::driver_host::ToChild::StartOpcua { config });
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::opcua::poll_opcua_device(config, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    #[cfg(feature = "s7")]
    pub async fn start_s7(&self, config: S7DeviceConfig) {
        let device_id = config.id.clone();
        self.cache.register_protocol(&device_id, "s7").await;
        self.cache
            .register_poll_interval(&device_id, config.interval_ms)
            .await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("s7")) {
            let handle =
                Self::spawn_isolated(host, crate::driver_host::ToChild::StartS7 { config });
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::s7::poll_s7_device(config, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    #[cfg(feature = "ethernet-ip")]
    pub async fn start_ethernet_ip(&self, config: EnipDeviceConfig) {
        let device_id = config.id.clone();
        self.cache
            .register_protocol(&device_id, "ethernet_ip")
            .await;
        self.cache
            .register_poll_interval(&device_id, config.interval_ms)
            .await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        let runtime = crate::ethernet_ip::EnipDeviceRuntimeConfig {
            id: config.id,
            url: config.url,
            slot: config.slot,
            interval_ms: config.interval_ms,
            tags: config.tags,
        };
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("ethernet_ip")) {
            let handle = Self::spawn_isolated(
                host,
                crate::driver_host::ToChild::StartEnip { config: runtime },
            );
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::ethernet_ip::poll_enip_device(runtime, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    #[cfg(feature = "dnp3")]
    pub async fn start_dnp3(&self, config: Dnp3DeviceConfig) {
        let device_id = config.id.clone();
        self.cache.register_protocol(&device_id, "dnp3").await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("dnp3")) {
            let handle =
                Self::spawn_isolated(host, crate::driver_host::ToChild::StartDnp3 { config });
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::dnp3::poll_dnp3_device(config, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    /// Start (or restart) the poller of an IEC 104 station. Values are reported by exception, so
    /// no poll interval is registered: they are fresh while the connection is up, and the whole
    /// station goes offline when it drops.
    #[cfg(feature = "iec104")]
    pub async fn start_iec104(&self, device: &crate::models::Iec104Device) {
        let device_id = device.cache_id();
        self.cache.register_protocol(&device_id, "iec104").await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("iec104")) {
            let handle = Self::spawn_isolated(
                host,
                crate::driver_host::ToChild::StartIec104 {
                    id: device_id.clone(),
                    station: device.station.clone(),
                },
            );
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let station = device.station.clone();
        let id = device_id.clone();
        let handle = tokio::spawn(async move {
            crate::iec104::poll_iec104_device(id, station, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    #[cfg(feature = "bacnet")]
    pub async fn start_bacnet(&self, config: crate::models::BacnetDeviceConfig) {
        let device_id = config.id.clone();
        self.cache.register_protocol(&device_id, "bacnet").await;
        self.cache
            .register_poll_interval(&device_id, config.interval_ms)
            .await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("bacnet")) {
            let handle =
                Self::spawn_isolated(host, crate::driver_host::ToChild::StartBacnet { config });
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::bacnet::poll_bacnet_device(config, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    pub async fn start_voltrus_plc(&self, config: VoltrusPlcDeviceConfig) {
        let device_id = config.id.clone();
        self.cache
            .register_protocol(&device_id, "voltrus_plc")
            .await;
        self.cache
            .register_poll_interval(&device_id, config.interval_ms)
            .await;
        if self.is_running(&device_id).await {
            self.stop(&device_id).await;
        }
        if let Some(host) = self.isolation.as_ref().and_then(|i| i.host("voltrus_plc")) {
            let handle = Self::spawn_isolated(
                host,
                crate::driver_host::ToChild::StartVoltrusPlc { config },
            );
            self.handles.write().await.insert(device_id, handle);
            return;
        }
        let cache = self.cache.clone();
        let handle = tokio::spawn(async move {
            crate::voltrus_plc::poll_voltrus_plc_device(config, cache).await;
        });
        self.handles.write().await.insert(device_id, handle);
    }

    /// Stop a device's poller. Its cached values stay visible but are marked
    /// offline (bad quality): nothing refreshes them any more, so alarms,
    /// history and the screens must not keep treating them as current.
    pub async fn stop(&self, device_id: &str) {
        let handle = self.handles.write().await.remove(device_id);
        if let Some(handle) = handle {
            handle.abort();
            // Wait for the task to end so a cache write it had in progress
            // cannot land after the status below.
            let _ = handle.await;
            self.cache
                .set_status(device_id, DeviceStatus::Offline)
                .await;
        }
    }

    #[cfg(feature = "modbus")]
    pub async fn restart(&self, config: DeviceConfig) {
        self.stop(&config.id).await;
        self.start(config).await;
    }

    pub async fn stop_all(&self) {
        let stopped: Vec<(String, JoinHandle<()>)> = self.handles.write().await.drain().collect();
        for (_, handle) in &stopped {
            handle.abort();
        }
        for (id, handle) in stopped {
            let _ = handle.await;
            self.cache.set_status(&id, DeviceStatus::Offline).await;
        }
    }

    pub async fn get_statuses(&self) -> Vec<PollerStatus> {
        let handles = self.handles.read().await;
        let cache_statuses = self.cache.get_statuses().await;
        handles
            .keys()
            .map(|id| {
                let status = cache_statuses
                    .get(id)
                    .map(|s| s.as_str())
                    .unwrap_or("offline");
                PollerStatus {
                    device_id: id.clone(),
                    running: status == "online",
                    status: status.to_string(),
                }
            })
            .collect()
    }

    pub async fn is_running(&self, device_id: &str) -> bool {
        self.handles.read().await.contains_key(device_id)
    }

    /// Ids of the pollers that exist right now, whether or not their device is
    /// answering. A node that takes the devices over starts the same set.
    pub async fn running_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.handles.read().await.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Stop every poller and drop the live values they left in the cache, so a
    /// node that hands the devices to its peer does not keep showing stale
    /// readings as current.
    pub async fn release_all(&self) {
        let ids = self.running_ids().await;
        self.stop_all().await;
        for id in ids {
            self.cache.remove(&id).await;
        }
    }

    /// Start a poller for every enabled device of every protocol, as a node
    /// that polls does at boot. Returns how many pollers were started.
    pub async fn start_all_enabled(&self) -> anyhow::Result<usize> {
        self.start_enabled(None).await
    }

    /// Start the pollers this node owns from the stored device configuration,
    /// when it takes the devices over from its peer.
    ///
    /// Every enabled Modbus and OPC-UA device starts. Devices of the other
    /// protocols start only when their poller id is in `also_running`, the set
    /// the previous owner was running, so one an operator stopped stays
    /// stopped. Returns how many pollers were started.
    pub async fn start_configured(&self, also_running: &HashSet<String>) -> anyhow::Result<usize> {
        self.start_enabled(Some(also_running)).await
    }

    /// Start enabled devices; with `only`, devices other than Modbus and
    /// OPC-UA start only when their poller id is in it.
    async fn start_enabled(&self, only: Option<&HashSet<String>>) -> anyhow::Result<usize> {
        let wanted = |id: &str| only.is_none_or(|ids| ids.contains(id));
        let mut started = 0usize;
        #[cfg(feature = "modbus")]
        for config in self.storage.get_all_device_configs().await? {
            self.start(config).await;
            started += 1;
        }
        #[cfg(feature = "opcua")]
        for config in self.storage.get_all_opcua_device_configs().await? {
            self.start_opcua(config).await;
            started += 1;
        }
        #[cfg(feature = "s7")]
        for config in self.storage.get_all_s7_device_configs().await? {
            if wanted(&config.id) {
                self.start_s7(config).await;
                started += 1;
            }
        }
        #[cfg(feature = "ethernet-ip")]
        for config in self.storage.get_all_enip_device_configs().await? {
            if wanted(&config.id) {
                self.start_ethernet_ip(config).await;
                started += 1;
            }
        }
        for config in self.storage.get_all_voltrus_plc_device_configs().await? {
            if wanted(&config.id) {
                self.start_voltrus_plc(config).await;
                started += 1;
            }
        }
        #[cfg(feature = "dnp3")]
        for device in self.storage.list_dnp3_devices().await? {
            if !device.enabled || !wanted(&format!("dnp3_{}", device.id)) {
                continue;
            }
            let points = self.storage.list_dnp3_points(device.id).await?;
            if !points.is_empty() {
                self.start_dnp3(Dnp3DeviceConfig::from_rows(&device, &points))
                    .await;
                started += 1;
            }
        }
        // IEC 104 stations always start on a node that takes over: a takeover must never leave
        // substations unmonitored (docs/specs/iec104-driver.md section 5).
        #[cfg(feature = "iec104")]
        for device in self.storage.list_iec104_devices().await? {
            if device.station.enabled && !device.station.points.is_empty() {
                self.start_iec104(&device).await;
                started += 1;
            }
        }
        #[cfg(feature = "bacnet")]
        for device in self.storage.list_bacnet_devices().await? {
            if !device.enabled || !wanted(&format!("bacnet_{}", device.id)) {
                continue;
            }
            let objects = self.storage.list_bacnet_objects(device.id).await?;
            if !objects.is_empty() {
                self.start_bacnet(crate::models::BacnetDeviceConfig::from_rows(
                    &device, &objects,
                ))
                .await;
                started += 1;
            }
        }
        let _ = wanted;
        Ok(started)
    }
}

#[cfg(all(test, feature = "s7", feature = "ethernet-ip"))]
mod tests {
    use super::*;

    async fn manager_with_devices() -> PollerManager {
        let storage = Storage::new_in_memory().unwrap();
        // Port 1 refuses connections; the pollers only retry in the background.
        storage
            .create_s7_device("on", "127.0.0.1:1", 0, 1, 1000, true)
            .await
            .unwrap();
        storage
            .create_s7_device("off", "127.0.0.1:1", 0, 1, 1000, false)
            .await
            .unwrap();
        storage
            .create_enip_device("line", "127.0.0.1:1", 0, 1000, true, 0)
            .await
            .unwrap();
        PollerManager::new(
            DeviceCache::new(),
            storage,
            crate::network::NetworkManager::new(Vec::new()),
        )
    }

    #[tokio::test]
    async fn boot_starts_every_enabled_device() {
        let manager = manager_with_devices().await;
        manager.start_all_enabled().await.unwrap();
        let running = manager.running_ids().await;
        assert!(running.contains(&"s7_1".to_string()), "{running:?}");
        assert!(running.contains(&"enip_1".to_string()), "{running:?}");
        assert!(
            !running.contains(&"s7_2".to_string()),
            "disabled: {running:?}"
        );
        manager.stop_all().await;
    }

    #[tokio::test]
    async fn takeover_keeps_operator_stopped_devices_stopped() {
        let manager = manager_with_devices().await;
        let previously_running = HashSet::from(["enip_1".to_string()]);
        manager.start_configured(&previously_running).await.unwrap();
        let running = manager.running_ids().await;
        assert_eq!(running, vec!["enip_1".to_string()]);
        manager.stop_all().await;
    }

    #[tokio::test]
    async fn a_stopped_device_goes_offline_with_bad_values() {
        let manager = manager_with_devices().await;
        manager.start_all_enabled().await.unwrap();
        // As if the poller had read a good value.
        manager
            .cache
            .update(
                "enip_1",
                std::collections::HashMap::from([("flow".into(), 12.0)]),
                false,
            )
            .await;
        manager
            .cache
            .set_status("enip_1", DeviceStatus::Online)
            .await;
        manager.stop("enip_1").await;
        let snap = manager
            .cache
            .get_all()
            .await
            .into_iter()
            .find(|s| s.device_id == "enip_1")
            .unwrap();
        assert_eq!(snap.status, DeviceStatus::Offline);
        assert!(snap.quality_of("flow").is_bad());
        manager.stop_all().await;
    }
}
