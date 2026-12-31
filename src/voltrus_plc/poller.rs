use std::collections::HashMap;

use crate::cache::DeviceCache;
use crate::models::DeviceStatus;

use super::client::PlcRuntimeClient;
use super::types::{VoltrusPlcDeviceConfig, metric_names};

/// Poll a Voltrus PLC Runtime in a loop. Intended to be spawned as a tokio task.
///
/// Follows the same pattern as poll_s7_device / poll_device:
/// - Connect with backoff/retry
/// - Read variables each cycle
/// - Update the device cache for WebSocket broadcast to SCADA clients
///
/// A device on gRPC pushes its values instead (`grpc.rs`).
pub async fn poll_voltrus_plc_device(config: VoltrusPlcDeviceConfig, cache: DeviceCache) {
    if config.transport == "grpc" {
        return super::grpc::poll(config, cache).await;
    }
    let device_id = config.id.clone();
    let mut backoff = Backoff::new();
    let names = metric_names(&config.tags);

    loop {
        let client = PlcRuntimeClient::new(&config.url, &config.transport);

        match client.connect().await {
            Ok(()) => {
                tracing::info!("Voltrus PLC {} connected ({})", device_id, config.transport);
                backoff.reset();
                cache.set_status(&device_id, DeviceStatus::Online).await;

                let mut pace = crate::poll_pace::Pace::new(config.interval_ms);
                loop {
                    match client.read_variables().await {
                        Ok(variables) => {
                            // Convert variable values to metrics map for cache
                            let mut metrics = HashMap::new();
                            for (tag, name) in config.tags.iter().zip(&names) {
                                if let Some(value) = variables.get(&tag.variable_name) {
                                    metrics.insert(name.clone(), *value);
                                }
                            }
                            cache.update(&device_id, metrics, false).await;
                        }
                        Err(e) => {
                            tracing::warn!("Voltrus PLC {} read error: {}", device_id, e);
                            cache.set_status(&device_id, DeviceStatus::Offline).await;
                            break; // Reconnect
                        }
                    }

                    pace.wait().await;
                }
            }
            Err(e) => {
                let delay = backoff.next();
                tracing::warn!(
                    "Voltrus PLC {} connection failed: {}, retrying in {}ms",
                    device_id,
                    e,
                    delay
                );
                cache.set_status(&device_id, DeviceStatus::Offline).await;
            }
        }

        let delay = backoff.next();
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
}

/// [`write_tag`], in the driver process when Voltrus PLC is isolated.
pub async fn write(
    url: &str,
    transport: &str,
    variable: &str,
    value: f64,
) -> crate::models::WriteResult {
    match crate::driver_host::host_for("voltrus_plc") {
        Some(host) => {
            host.write(crate::driver_host::WriteOp::VoltrusPlc {
                url: url.to_string(),
                transport: transport.to_string(),
                variable: variable.to_string(),
                value,
            })
            .await
        }
        None => write_tag(url, transport, variable, value).await,
    }
}

/// Write a value to a variable on a Voltrus PLC Runtime.
pub async fn write_tag(
    url: &str,
    transport: &str,
    variable_name: &str,
    value: f64,
) -> crate::models::WriteResult {
    if !crate::node_role::is_active() {
        return crate::models::WriteResult::refused_passive();
    }
    let start = std::time::Instant::now();
    let client = PlcRuntimeClient::new(url, transport);

    match client.write_variable(variable_name, value).await {
        Ok(result) => result,
        Err(e) => crate::models::WriteResult {
            success: false,
            device_response: None,
            error: Some(e.to_string()),
            latency_ms: start.elapsed().as_millis() as u64,
        },
    }
}

/// Simple exponential backoff (mirrors the modbus Backoff pattern).
pub(super) struct Backoff {
    attempt: u32,
    max_delay_ms: u64,
}

impl Backoff {
    pub(super) fn new() -> Self {
        Self {
            attempt: 0,
            max_delay_ms: 30_000,
        }
    }

    pub(super) fn reset(&mut self) {
        self.attempt = 0;
    }

    pub(super) fn next(&mut self) -> u64 {
        // Capped: a PLC that is off for a while must not overflow the power.
        let delay = 1000 * 2u64.pow(self.attempt.min(30));
        self.attempt = self.attempt.saturating_add(1);
        delay.min(self.max_delay_ms)
    }
}
