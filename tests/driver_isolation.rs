//! Driver isolation (`src/driver_host.rs`): Modbus devices polled by a child
//! process of the real `voltrus` binary. A crashed (`kill -9`) or hung (SIGSTOP)
//! child must not touch the server: its devices go offline, the child is
//! restarted and polling resumes.
#![cfg(all(unix, feature = "modbus"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, processes, restarts_of};
use voltrus::poller_manager::PollerManager;
use voltrus::storage::Storage;

/// A Modbus TCP server: function 3 reads `value` from every register; functions 6
/// and 16 write it.
async fn device(value: Arc<AtomicU16>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let value = value.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 7];
                loop {
                    if s.read_exact(&mut head).await.is_err() {
                        return;
                    }
                    let len = u16::from_be_bytes([head[4], head[5]]) as usize;
                    let mut pdu = vec![0u8; len - 1];
                    if s.read_exact(&mut pdu).await.is_err() {
                        return;
                    }
                    let body = match pdu[0] {
                        // Write single register: store it, echo the request.
                        6 => {
                            value.store(u16::from_be_bytes([pdu[3], pdu[4]]), Ordering::Relaxed);
                            pdu.clone()
                        }
                        // Write multiple registers: store the first, answer address and count.
                        16 => {
                            value.store(u16::from_be_bytes([pdu[6], pdu[7]]), Ordering::Relaxed);
                            pdu[..5].to_vec()
                        }
                        _ => {
                            let qty = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
                            let mut body = vec![pdu[0], (qty * 2) as u8];
                            for _ in 0..qty {
                                body.extend_from_slice(
                                    &value.load(Ordering::Relaxed).to_be_bytes(),
                                );
                            }
                            body
                        }
                    };
                    let mut out = head[..4].to_vec();
                    out.extend_from_slice(&((body.len() + 1) as u16).to_be_bytes());
                    out.push(head[6]);
                    out.extend_from_slice(&body);
                    if s.write_all(&out).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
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

fn child_pid() -> u32 {
    processes()
        .into_iter()
        .find(|(p, _)| *p == "modbus")
        .map(|(_, pid)| pid)
        .expect("a modbus driver process")
}

fn signal(pid: u32, sig: &str) {
    let ok = std::process::Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "kill {sig} {pid}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crashed_or_hung_driver_process_is_restarted_and_the_server_keeps_running() {
    let value = Arc::new(AtomicU16::new(42));
    let port = device(value.clone()).await;
    let cache = DeviceCache::new();
    let storage = Storage::new_in_memory().unwrap();
    let pm = PollerManager::new(
        cache.clone(),
        storage,
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["modbus".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::models::DeviceConfig = serde_yaml_neo::from_str(&format!(
        "id: plc\nip: 127.0.0.1\nport: {port}\nunit_id: 1\ninterval_ms: 50\nregisters:\n  - name: v\n    address: 0\n    type: uint16\n"
    ))
    .unwrap();
    pm.start(config).await;
    let restarts_before = restarts_of("modbus");

    let reads = async |want: f64| {
        cache.get_device_metric("plc", "v").await == Some(want)
            && cache.is_device_online("plc").await
    };
    let first = wait_for("the first value", Duration::from_secs(15), async || {
        reads(42.0).await
    })
    .await;
    println!(
        "MEASURED first value through the child after {} ms",
        first.as_millis()
    );

    // ── kill -9 the driver process ──
    let pid = child_pid();
    signal(pid, "-KILL");
    wait_for(
        "the device to go offline",
        Duration::from_secs(5),
        async || !cache.is_device_online("plc").await,
    )
    .await;
    value.store(43, Ordering::Relaxed);
    let back = wait_for("polling to resume", Duration::from_secs(15), async || {
        reads(43.0).await
    })
    .await;
    assert_ne!(child_pid(), pid, "a new process");
    assert_eq!(restarts_of("modbus") - restarts_before, 1);
    println!(
        "MEASURED kill -9 of the driver: values again {} ms after the device went offline",
        back.as_millis()
    );

    // ── hang it (SIGSTOP): killed after the hang timeout and restarted ──
    let pid = child_pid();
    signal(pid, "-STOP");
    let t = Instant::now();
    value.store(44, Ordering::Relaxed);
    wait_for(
        "the hung driver to be replaced",
        Duration::from_secs(30),
        async || reads(44.0).await,
    )
    .await;
    assert_ne!(child_pid(), pid);
    assert_eq!(restarts_of("modbus") - restarts_before, 2);
    println!(
        "MEASURED hung driver (SIGSTOP): values again after {} ms",
        t.elapsed().as_millis()
    );
    // The stopped process was killed, not left behind.
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
            || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| s.contains(") Z")),
        "the hung child is gone"
    );

    // ── stopping the device stops it in the child ──
    pm.stop("plc").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !cache.is_device_online("plc").await,
        "stays offline once stopped"
    );
}

/// S7 polling in the child against the repository's S7 simulator (`s7-sim`):
/// a value comes through, and a `kill -9` of the child is survived.
#[cfg(feature = "s7")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_polling_runs_in_the_child_and_survives_its_crash() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut sim = std::process::Command::new(env!("CARGO_BIN_EXE_s7-sim"))
        .args(["--port", &port.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let cache = DeviceCache::new();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["s7".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::s7::S7DeviceConfig = serde_json::from_value(serde_json::json!({
        "id": "s7plc", "url": format!("127.0.0.1:{port}"), "rack": 0, "slot": 1, "interval_ms": 200,
        "tags": [{"area": "d_b", "db_number": 1, "offset": 0, "bit_offset": 0,
                  "data_type": "real", "length": 1, "name": "v"}]
    }))
    .unwrap();
    pm.start_s7(config).await;
    let reads = async || {
        cache.is_device_online("s7plc").await
            && cache
                .get_device_metric("s7plc", "v")
                .await
                .is_some_and(|v| v > 100.0)
    };
    let first = wait_for("an S7 value", Duration::from_secs(20), async || {
        reads().await
    })
    .await;
    println!(
        "MEASURED first S7 value through the child after {} ms",
        first.as_millis()
    );
    let pid = processes()
        .into_iter()
        .find(|(p, _)| *p == "s7")
        .map(|(_, pid)| pid)
        .expect("an s7 driver process");
    signal(pid, "-KILL");
    wait_for(
        "the S7 device to go offline",
        Duration::from_secs(5),
        async || !cache.is_device_online("s7plc").await,
    )
    .await;
    let back = wait_for(
        "S7 polling to resume",
        Duration::from_secs(20),
        async || reads().await,
    )
    .await;
    println!(
        "MEASURED kill -9 of the S7 driver: values again {} ms after the device went offline",
        back.as_millis()
    );
    pm.stop("s7plc").await;
    sim.kill().ok();
    sim.wait().ok();
}
