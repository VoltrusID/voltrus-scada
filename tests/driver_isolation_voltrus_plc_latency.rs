//! What the driver process costs a Voltrus PLC value on its way to the server's
//! cache: a variable changed on a fake PLC runtime, timed until the cache shows
//! it, polling every 50 ms, in the server process and in a driver process.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use voltrus::cache::DeviceCache;
use voltrus::driver_host::DriverIsolationConfig;
use voltrus::poller_manager::PollerManager;
use voltrus::storage::Storage;

type Vars = Arc<Mutex<std::collections::HashMap<String, f64>>>;

async fn runtime(vars: Vars) -> u16 {
    let app = Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .route(
            "/api/variables",
            get(|State(v): State<Vars>| async move { Json(v.lock().unwrap().clone()) }),
        )
        .route(
            "/api/variables/{name}",
            post(
                |State(v): State<Vars>,
                 Path(name): Path<String>,
                 Json(body): Json<serde_json::Value>| async move {
                    v.lock()
                        .unwrap()
                        .insert(name, body["value"].as_f64().unwrap_or(0.0));
                    "ok"
                },
            ),
        )
        .with_state(vars);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

fn config(port: u16) -> voltrus::voltrus_plc::VoltrusPlcDeviceConfig {
    serde_json::from_value(serde_json::json!({
        "id": "vplc_l", "url": format!("127.0.0.1:{port}"), "transport": "websocket", "interval_ms": 50,
        "tags": [{"id": 1, "device_id": 1, "variable_name": "speed", "display_name": "speed",
                  "data_type": "REAL", "created_at": 0}]
    }))
    .unwrap()
}

async fn median(cache: &DeviceCache, vars: &Vars, n: usize) -> Duration {
    let mut t = Vec::new();
    for i in 1..=n {
        let v = 100.0 + i as f64;
        let start = Instant::now();
        vars.lock().unwrap().insert("speed".into(), v);
        loop {
            if cache.get_device_metric("vplc_l", "speed").await == Some(v) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        t.push(start.elapsed());
    }
    t.sort();
    t[n / 2]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn voltrus_plc_change_to_cache_in_process_and_in_a_driver_process() {
    let net = || voltrus::network::NetworkManager::new(Vec::new());
    let vars_a: Vars = Arc::new(Mutex::new([("speed".to_string(), 1.0)].into()));
    let port_a = runtime(vars_a.clone()).await;
    let cache_a = DeviceCache::new();
    let pm_a = PollerManager::new(cache_a.clone(), Storage::new_in_memory().unwrap(), net());
    pm_a.start_voltrus_plc(config(port_a)).await;
    for _ in 0..1000 {
        if cache_a.get_device_metric("vplc_l", "speed").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let inproc = median(&cache_a, &vars_a, 40).await;
    pm_a.stop("vplc_l").await;

    let vars_b: Vars = Arc::new(Mutex::new([("speed".to_string(), 1.0)].into()));
    let port_b = runtime(vars_b.clone()).await;
    let cache_b = DeviceCache::new();
    let pm_b = PollerManager::new(cache_b.clone(), Storage::new_in_memory().unwrap(), net())
        .with_driver_isolation(&DriverIsolationConfig {
            protocols: vec!["voltrus_plc".into()],
            executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
        });
    pm_b.start_voltrus_plc(config(port_b)).await;
    for _ in 0..1000 {
        if cache_b.get_device_metric("vplc_l", "speed").await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let isolated = median(&cache_b, &vars_b, 40).await;
    pm_b.stop("vplc_l").await;
    println!(
        "MEASURED Voltrus PLC change -> server cache (50 ms poll), median of 40: in the server process {} us, through a driver process {} us",
        inproc.as_micros(),
        isolated.as_micros()
    );
}
