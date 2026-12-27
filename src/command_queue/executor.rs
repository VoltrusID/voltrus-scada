use super::*;
use crate::models::WriteResult;

impl CommandQueue {
    pub(crate) async fn execute_write(&self, cmd: &crate::models::Command) -> WriteResult {
        let value: f64 = match cmd.value.parse() {
            Ok(v) => v,
            Err(_) => {
                return WriteResult {
                    success: false,
                    device_response: None,
                    error: Some(format!("Invalid value: '{}'", cmd.value)),
                    latency_ms: 0,
                };
            }
        };

        match cmd.protocol.as_str() {
            #[cfg(feature = "modbus")]
            "modbus" => self.execute_modbus_write(cmd, value).await,
            #[cfg(feature = "s7")]
            "s7" => self.execute_s7_write(cmd, value).await,
            #[cfg(feature = "opcua")]
            "opcua" => self.execute_opcua_write(cmd, value).await,
            #[cfg(feature = "ethernet-ip")]
            // Tags created on an EtherNet/IP device have source type "enip".
            "ethernet_ip" | "enip" => self.execute_enip_write(cmd, value).await,
            // MQTT is fire-and-forget publish, not request/response. Publish to
            // the topic in source_config via the embedded broker (see
            // execute_mqtt_write); without the broker feature it fails explicitly.
            "mqtt" => self.execute_mqtt_write(cmd, value).await,
            #[cfg(feature = "dnp3")]
            "dnp3" => self.execute_dnp3_write(cmd, value).await,
            #[cfg(feature = "iec104")]
            "iec104" => self.execute_iec104_write(cmd, value).await,
            #[cfg(feature = "bacnet")]
            "bacnet" => self.execute_bacnet_write(cmd, value).await,
            p if crate::voltrus_plc::is_source_type(p) => {
                self.execute_voltrus_plc_write(cmd, value).await
            }
            crate::alarm_eval::INTERNAL => self.execute_internal_write(cmd, value).await,
            _ => WriteResult {
                success: false,
                device_response: None,
                error: Some(format!("Unsupported protocol: '{}'", cmd.protocol)),
                latency_ms: 0,
            },
        }
    }
}

impl CommandQueue {
    /// An internal tag: the value is stored; the queue puts it into the cache
    /// once the command is acknowledged (see `processor`).
    async fn execute_internal_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let started = std::time::Instant::now();
        match crate::internal_tags::store(&self.storage, &ds.key, value).await {
            Ok(_) => WriteResult {
                success: true,
                device_response: Some("stored".into()),
                error: None,
                latency_ms: started.elapsed().as_millis() as u64,
            },
            Err(e) => failed(format!("Storing internal tag {}: {e}", ds.key)),
        }
    }
}

fn failed(error: impl Into<String>) -> WriteResult {
    WriteResult {
        success: false,
        device_response: None,
        error: Some(error.into()),
        latency_ms: 0,
    }
}

impl CommandQueue {
    async fn command_data_source(
        &self,
        cmd: &crate::models::Command,
    ) -> Result<crate::models::DataSource, WriteResult> {
        match self.storage.get_data_source_by_id(cmd.data_source_id).await {
            Ok(Some(ds)) => Ok(ds),
            Ok(None) => Err(failed("Data source not found")),
            Err(e) => Err(failed(format!("Data source lookup failed: {e}"))),
        }
    }
}

impl CommandQueue {
    async fn execute_voltrus_plc_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let device = match self.storage.get_voltrus_plc_device(cmd.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("Voltrus PLC device {} not found", cmd.device_id)),
        };
        let tags = match self.storage.list_voltrus_plc_tags(device.id).await {
            Ok(t) => t,
            Err(e) => return failed(format!("Tags of Voltrus PLC {}: {e}", device.id)),
        };
        let variable = match super::resolve::voltrus_plc_variable(
            &ds.key,
            &ds.device_id,
            &ds.source_config,
            &tags,
        ) {
            Ok(v) => v,
            Err(e) => return failed(e),
        };
        crate::voltrus_plc::write(&device.url, &device.transport, &variable, value).await
    }
}

#[cfg(feature = "modbus")]
impl CommandQueue {
    pub(super) async fn execute_modbus_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };

        let device = match self.storage.get_modbus_device(&ds.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("Modbus device '{}' not found", ds.device_id)),
        };
        let registers = match self.storage.list_modbus_registers(&device.id).await {
            Ok(r) => r,
            Err(e) => return failed(format!("Modbus registers of '{}': {e}", device.id)),
        };
        // The same register config the poller reads with.
        let config = device.to_device_config(&registers);

        let register = match super::resolve::modbus_register(
            &ds.key,
            &ds.device_id,
            &ds.source_config,
            &config.registers,
        ) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        if let Some(host) = crate::driver_host::host_for("modbus") {
            return host
                .write(crate::driver_host::WriteOp::Modbus {
                    config,
                    register,
                    value,
                })
                .await;
        }
        crate::modbus::write_tag(&self.modbus_pool, &config, &register, value).await
    }
}

#[cfg(feature = "s7")]
impl CommandQueue {
    pub(super) async fn execute_s7_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let device = match self.storage.get_s7_device(cmd.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("S7 device {} not found", cmd.device_id)),
        };
        let tags = match self.storage.list_s7_tags(device.id).await {
            Ok(t) => t,
            Err(e) => return failed(format!("S7 tags of device {}: {e}", device.id)),
        };
        let tag = match super::resolve::s7_tag(&ds.key, &ds.device_id, &ds.source_config, &tags) {
            Ok(t) => t,
            Err(e) => return failed(e),
        };

        let (ip, port) = Self::parse_ip_port(&device.url, 102);
        let url = format!("{ip}:{port}");
        if let Some(host) = crate::driver_host::host_for("s7") {
            return host
                .write(crate::driver_host::WriteOp::S7 {
                    url,
                    rack: device.rack,
                    slot: device.slot,
                    tag,
                    value,
                })
                .await;
        }
        crate::s7::write_tag(&url, device.rack, device.slot, &tag, value).await
    }
}

#[cfg(feature = "opcua")]
impl CommandQueue {
    pub(super) async fn execute_opcua_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let device = match self.storage.get_opcua_device(cmd.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("OPC UA device {} not found", cmd.device_id)),
        };
        let nodes = match self.storage.list_opcua_nodes(device.id).await {
            Ok(n) => n,
            Err(e) => return failed(format!("OPC UA nodes of device {}: {e}", device.id)),
        };
        let node_id = match super::resolve::opcua_node_id(
            &ds.key,
            &ds.device_id,
            &ds.source_config,
            &nodes,
        ) {
            Ok(id) => id,
            Err(e) => return failed(e),
        };

        // The poller's session, keyed like its cache entries: in the driver
        // process when OPC UA is isolated.
        let session = format!("opcua_{}", device.id);
        if let Some(host) = crate::driver_host::host_for("opcua") {
            return host
                .write(crate::driver_host::WriteOp::Opcua {
                    session,
                    node_id,
                    value,
                })
                .await;
        }
        crate::opcua::write_tag(&session, &node_id, value).await
    }
}

#[cfg(feature = "ethernet-ip")]
impl CommandQueue {
    pub(super) async fn execute_enip_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let device = match self.storage.get_enip_device(cmd.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("EtherNet/IP device {} not found", cmd.device_id)),
        };
        let tags = match self.storage.list_enip_tags(device.id).await {
            Ok(t) => t,
            Err(e) => return failed(format!("EtherNet/IP tags of device {}: {e}", device.id)),
        };
        let (tag_name, data_type) =
            match super::resolve::enip_tag(&ds.key, &ds.device_id, &ds.source_config, &tags) {
                Ok(t) => t,
                Err(e) => return failed(e),
            };

        let (ip, port) = Self::parse_ip_port(&device.url, 44818);
        let addr = format!("{ip}:{port}");
        if let Some(host) = crate::driver_host::host_for("ethernet_ip") {
            return host
                .write(crate::driver_host::WriteOp::Enip {
                    addr,
                    tag_name,
                    data_type,
                    value,
                })
                .await;
        }
        crate::ethernet_ip::write_tag(&addr, &tag_name, &data_type, value).await
    }
}

#[cfg(feature = "dnp3")]
impl CommandQueue {
    pub(super) async fn execute_dnp3_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        // Before anything else: a passive node must not even open a second
        // session to the outstation. `operate` checks again per request.
        if !crate::node_role::is_active() {
            return WriteResult::refused_passive();
        }
        let ds = match self.storage.get_data_source_by_id(cmd.data_source_id).await {
            Ok(Some(ds)) => ds,
            _ => {
                return WriteResult {
                    success: false,
                    device_response: None,
                    error: Some("Data source not found".to_string()),
                    latency_ms: 0,
                };
            }
        };

        // The device's address, for a session of its own when no poller is connected.
        let endpoint = match self.storage.get_dnp3_device(cmd.device_id).await {
            Ok(Some(d)) => Some(crate::dnp3::commands::Endpoint {
                ip: d.ip,
                port: d.port,
                master_address: d.master_address,
                outstation_address: d.outstation_address,
            }),
            _ => None,
        };
        let device_key = format!("dnp3_{}", cmd.device_id);
        if let Some(host) = crate::driver_host::host_for("dnp3") {
            return host
                .write(crate::driver_host::WriteOp::Dnp3 {
                    device_key,
                    source_config: ds.source_config,
                    value,
                    endpoint,
                })
                .await;
        }
        crate::dnp3::commands::write_value(&device_key, &ds.source_config, value, endpoint).await
    }
}

#[cfg(feature = "iec104")]
impl CommandQueue {
    /// A command to an IEC 104 station, on the station's own connection (src/iec104/commands.rs).
    pub(super) async fn execute_iec104_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let cache_id = format!("iec104_{}", cmd.device_id);
        if let Some(host) = crate::driver_host::host_for("iec104") {
            return host
                .write(crate::driver_host::WriteOp::Iec104 {
                    cache_id,
                    source_config: ds.source_config,
                    value,
                })
                .await;
        }
        crate::iec104::commands::execute(&cache_id, &ds.source_config, value).await
    }
}

#[cfg(feature = "bacnet")]
impl CommandQueue {
    pub(super) async fn execute_bacnet_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        let ds = match self.command_data_source(cmd).await {
            Ok(ds) => ds,
            Err(r) => return r,
        };
        let device = match self.storage.get_bacnet_device(cmd.device_id).await {
            Ok(Some(d)) => d,
            _ => return failed(format!("BACnet device {} not found", cmd.device_id)),
        };
        let objects = match self.storage.list_bacnet_objects(device.id).await {
            Ok(o) => o,
            Err(e) => return failed(format!("BACnet objects of device {}: {e}", device.id)),
        };
        let point =
            match super::resolve::bacnet_point(&ds.key, &ds.device_id, &ds.source_config, &objects)
            {
                Ok(p) => p,
                Err(e) => return failed(e),
            };

        if let Some(host) = crate::driver_host::host_for("bacnet") {
            return host
                .write(crate::driver_host::WriteOp::Bacnet {
                    ip: device.ip,
                    port: device.port,
                    object_type: point.object_type,
                    object_instance: point.object_instance,
                    property: point.property,
                    value,
                    priority: point.priority,
                })
                .await;
        }
        crate::bacnet::write_property(
            &device.ip,
            device.port,
            &point.object_type,
            point.object_instance,
            &point.property,
            value,
            point.priority,
        )
        .await
    }
}

#[cfg(feature = "mqtt-broker")]
impl CommandQueue {
    /// Publish the command value to the MQTT topic in the data source's
    /// `source_config` (`{"topic": "..."}`). MQTT has no device ACK, so success
    /// means "the broker accepted the publish", not "the device acted on it" —
    /// the closest faithful analogue of the request/response protocols' ACK.
    pub(super) async fn execute_mqtt_write(
        &self,
        cmd: &crate::models::Command,
        value: f64,
    ) -> WriteResult {
        if !crate::node_role::is_active() {
            return WriteResult::refused_passive();
        }
        let ds = match self.storage.get_data_source_by_id(cmd.data_source_id).await {
            Ok(Some(ds)) => ds,
            _ => {
                return WriteResult {
                    success: false,
                    device_response: None,
                    error: Some("Data source not found".to_string()),
                    latency_ms: 0,
                };
            }
        };

        let topic = match Self::parse_mqtt_topic(&ds.source_config) {
            Some(t) => t,
            None => {
                return WriteResult {
                    success: false,
                    device_response: None,
                    error: Some("Could not parse MQTT topic from source_config".to_string()),
                    latency_ms: 0,
                };
            }
        };

        let payload = Self::mqtt_payload(&ds.source_config, value);
        let started = std::time::Instant::now();
        let broker = self.mqtt_broker.read().await;
        match broker.as_ref() {
            Some(b) => match b.publish_sync(&topic, payload.as_bytes()) {
                Ok(_) => WriteResult {
                    success: true,
                    device_response: Some(format!("published {} bytes to {topic}", payload.len())),
                    error: None,
                    latency_ms: started.elapsed().as_millis() as u64,
                },
                Err(e) => WriteResult {
                    success: false,
                    device_response: None,
                    error: Some(format!("MQTT publish failed: {e}")),
                    latency_ms: started.elapsed().as_millis() as u64,
                },
            },
            None => WriteResult {
                success: false,
                device_response: None,
                error: Some("MQTT broker is not running; cannot publish command".to_string()),
                latency_ms: 0,
            },
        }
    }
}

#[cfg(not(feature = "mqtt-broker"))]
impl CommandQueue {
    pub(super) async fn execute_mqtt_write(
        &self,
        _cmd: &crate::models::Command,
        _value: f64,
    ) -> WriteResult {
        WriteResult {
            success: false,
            device_response: None,
            error: Some("MQTT broker feature is not enabled in this build".to_string()),
            latency_ms: 0,
        }
    }
}
