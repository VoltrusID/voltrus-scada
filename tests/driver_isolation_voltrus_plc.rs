//! Voltrus PLC in a driver process (`src/driver_host.rs`) against a small fake
//! PLC runtime (its HTTP API: health, variables, write): values and a write
//! through the driver process, and a `kill -9` of the driver. A test binary of
//! its own: the driver registry is process-wide.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, WriteOp, host_for, processes};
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

async fn wait_for(what: &str, within: Duration, mut f: impl AsyncFnMut() -> bool) -> Duration {
    let t = Instant::now();
    while t.elapsed() < within {
        if f().await {
            return t.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voltrus_plc_runs_in_the_driver_process_and_survives_its_crash() {
    let vars: Vars = Arc::new(Mutex::new([("speed".to_string(), 12.0)].into()));
    let port = runtime(vars.clone()).await;
    let cache = DeviceCache::new();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["voltrus_plc".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::voltrus_plc::VoltrusPlcDeviceConfig = serde_json::from_value(serde_json::json!({
        "id": "vplc_1", "url": format!("127.0.0.1:{port}"), "transport": "websocket", "interval_ms": 100,
        "tags": [{"id": 1, "device_id": 1, "variable_name": "speed", "display_name": "speed",
                  "data_type": "REAL", "created_at": 0}]
    }))
    .unwrap();
    pm.start_voltrus_plc(config).await;
    let first = wait_for("a PLC value", Duration::from_secs(15), async || {
        cache.get_device_metric("vplc_1", "speed").await == Some(12.0)
    })
    .await;
    println!(
        "MEASURED first Voltrus PLC value through the driver process after {} ms",
        first.as_millis()
    );

    let host = host_for("voltrus_plc").expect("voltrus_plc is isolated");
    let r = host
        .write(WriteOp::VoltrusPlc {
            url: format!("127.0.0.1:{port}"),
            transport: "websocket".into(),
            variable: "speed".into(),
            value: 40.5,
        })
        .await;
    assert!(r.success, "{:?}", r.error);
    assert_eq!(vars.lock().unwrap()["speed"], 40.5);
    wait_for(
        "the written value read back",
        Duration::from_secs(5),
        async || cache.get_device_metric("vplc_1", "speed").await == Some(40.5),
    )
    .await;

    let pid = processes()
        .into_iter()
        .find(|(p, _)| *p == "voltrus_plc")
        .map(|(_, pid)| pid)
        .unwrap();
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_for("the PLC offline", Duration::from_secs(5), async || {
        !cache.is_device_online("vplc_1").await
    })
    .await;
    let back = wait_for("polling again", Duration::from_secs(20), async || {
        cache.is_device_online("vplc_1").await
            && cache.get_device_metric("vplc_1", "speed").await == Some(40.5)
    })
    .await;
    println!(
        "MEASURED kill -9 of the Voltrus PLC driver: values again {} ms after the device went offline",
        back.as_millis()
    );
    pm.stop("vplc_1").await;
}
