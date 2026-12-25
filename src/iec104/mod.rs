//! IEC 60870-5-104 master driver (docs/iec104.md, docs/specs/iec104-driver.md).
//!
//! One task per controlled station: connect (trying each endpoint in turn), STARTDT only while
//! this node is the active one, general interrogation on start and periodically, values into the
//! cache with quality detail and the station's time, every change into the events table.

pub mod commands;
pub mod mapping;

use std::time::Duration;

use mt_iec104::elements::{Cp56Time2a, qoi};
use mt_iec104::{Master, MasterConfig, MasterEvent, SessionConfig, Sizes, TypeId};
use tokio::time::Instant;

use crate::cache::DeviceCache;
use crate::models::{DeviceStatus, Iec104Station, split_endpoint};

/// Run the station's connection for ever (the poller manager aborts the task to stop it).
pub async fn poll_iec104_device(cache_id: String, station: Iec104Station, cache: DeviceCache) {
    let mut endpoint = 0usize;
    let mut attempt: u32 = 0;
    loop {
        let reason =
            match split_endpoint(&station.endpoints[endpoint % station.endpoints.len().max(1)]) {
                None => "endpoint is not host:port".to_string(),
                Some((host, port)) => {
                    run_connection(&cache_id, &station, &cache, &host, port).await
                }
            };
        tracing::warn!("IEC 104 station {} ({cache_id}): {reason}", station.name);
        cache.set_status(&cache_id, DeviceStatus::Offline).await;
        endpoint = endpoint.wrapping_add(1);
        attempt = attempt.saturating_add(1);
        let delay = (1000u64 << attempt.min(5)).min(30_000);
        tokio::time::sleep(Duration::from_millis(delay)).await;
        if attempt > 8 {
            attempt = 4; // keep retrying every ~16-30 s
        }
    }
}

fn master_config(station: &Iec104Station, host: &str, port: u16) -> MasterConfig {
    MasterConfig {
        host: host.to_string(),
        port,
        session: SessionConfig {
            k: station.k,
            w: station.w,
            t0_ms: station.t0_secs * 1000,
            t1_ms: station.t1_secs * 1000,
            t2_ms: station.t2_secs * 1000,
            t3_ms: station.t3_secs * 1000,
            strict: station.strict,
        },
        sizes: Sizes::IEC104,
        originator: station.originator_address,
        // STARTDT is sent by the loop below, only while this node is the active one.
        auto_start: false,
    }
}

/// One connection, until it ends; returns why.
async fn run_connection(
    cache_id: &str,
    station: &Iec104Station,
    cache: &DeviceCache,
    host: &str,
    port: u16,
) -> String {
    let (master, mut events) = match Master::connect(master_config(station, host, port), None).await
    {
        Ok(x) => x,
        Err(e) => return e.to_string(),
    };
    tracing::info!(
        "IEC 104 station {} ({cache_id}) connected to {host}:{port}",
        station.name
    );
    let _registration = commands::register(cache_id, master.clone());
    let mut start_requested = false;
    let mut started = false;
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let every = |secs: u64| (secs > 0).then(|| Duration::from_secs(secs));
    let mut next_gi = every(station.gi_interval_secs).map(|d| Instant::now() + d);
    let mut next_ci = every(station.counter_interrogation_secs).map(|d| Instant::now() + d);
    let mut next_cs = every(station.clock_sync_secs).map(|_| Instant::now());
    let interrogate = |master: &Master| {
        for &ca in &station.common_addresses {
            if let Err(e) = master.interrogation(ca, qoi::STATION) {
                tracing::warn!("IEC 104 {cache_id}: interrogation of CA {ca}: {e}");
            }
        }
    };
    loop {
        tokio::select! {
            event = events.recv() => match event {
                None => return "connection task ended".into(),
                Some(MasterEvent::Closed { reason }) => return reason,
                Some(MasterEvent::Started) => {
                    started = true;
                    if station.gi_on_connect {
                        interrogate(&master);
                    }
                }
                Some(MasterEvent::Stopped) => started = false,
                Some(MasterEvent::Asdu(asdu)) => {
                    if asdu.type_id == TypeId::M_EI_NA_1 && station.gi_on_connect {
                        // The station (re)initialised: its data must be read again.
                        let _ = master.interrogation(asdu.ca, qoi::STATION);
                    }
                    if asdu.cot.negative && asdu.type_id.is_command() {
                        tracing::warn!("IEC 104 {cache_id}: {} refused ({})", asdu.type_id, asdu.cot);
                    }
                    let (readings, records) = mapping::map_asdu(station, cache_id, &asdu, crate::timeutil::now_millis());
                    if !readings.is_empty() {
                        // An event older than the value already shown (buffered by the station
                        // while disconnected, sent after the GI answer) goes to the events table
                        // only: the current value does not go back in time.
                        let older = cache
                            .merge_detailed(
                                cache_id,
                                readings.iter().map(|r| (r.name.as_str(), r.value, r.quality, r.detail, r.source_ms)),
                                station.max_clock_skew_secs as i64 * 1000,
                            )
                            .await;
                        if older > 0 {
                            tracing::debug!("IEC 104 {cache_id}: {older} value(s) older than the current one kept as events only");
                        }
                    }
                    crate::events::record(records);
                }
                Some(MasterEvent::Warning { message }) => tracing::warn!("IEC 104 {cache_id}: {message}"),
                Some(MasterEvent::Undecodable { error }) => tracing::warn!("IEC 104 {cache_id}: undecodable ASDU: {error}"),
                Some(MasterEvent::State(_)) => {}
            },
            _ = tick.tick() => {
                // Only the active node of a redundant pair has a started connection. A node that
                // becomes passive stops data transfer first (STOPDT), then holds the stopped
                // connection (docs/specs/iec104-driver.md section 5).
                let active = crate::node_role::is_active();
                if active && !start_requested {
                    start_requested = master.start_dt().is_ok();
                } else if !active && start_requested {
                    let _ = master.stop_dt();
                    start_requested = false;
                }
                if !(active && started) {
                    continue;
                }
                let now = Instant::now();
                if let Some(at) = next_gi && now >= at {
                    interrogate(&master);
                    next_gi = every(station.gi_interval_secs).map(|d| now + d);
                }
                if let Some(at) = next_ci && now >= at {
                    for &ca in &station.common_addresses {
                        let _ = master.counter_interrogation(ca, mt_iec104::CounterQualifier { rqt: 5, frz: 0 }.to_byte());
                    }
                    next_ci = every(station.counter_interrogation_secs).map(|d| now + d);
                }
                if let Some(at) = next_cs && now >= at {
                    let time = Cp56Time2a::from_unix_ms(crate::timeutil::now_millis(), station.station_utc_offset_minutes);
                    for &ca in &station.common_addresses {
                        let m = master.clone();
                        let id = cache_id.to_string();
                        tokio::spawn(async move {
                            if let Err(e) = m.clock_sync(ca, time, 15_000).await {
                                tracing::warn!("IEC 104 {id}: clock sync of CA {ca}: {e}");
                            }
                        });
                    }
                    next_cs = every(station.clock_sync_secs).map(|d| now + d);
                }
            }
        }
    }
}

#[cfg(test)]
mod integration_tests;
