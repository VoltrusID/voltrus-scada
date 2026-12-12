//! Driver isolation, writes (`src/driver_host.rs`): a test binary of its own, so the
//! process-wide driver registry is not shared with the polling tests.
#![cfg(all(unix, feature = "modbus"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voltrus::cache::DeviceCache;
use voltrus::driver_host::{DriverIsolationConfig, processes};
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

fn signal(pid: u32, sig: &str) {
    let ok = std::process::Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "kill {sig} {pid}");
}

/// Writes of an isolated protocol go to its driver process: they reach the
/// device, and a driver process that hangs during a write fails the write
/// without holding up the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_run_in_the_driver_process_and_a_hung_one_never_blocks_the_server() {
    let value = Arc::new(AtomicU16::new(7));
    let port = device(value.clone()).await;
    let cache = DeviceCache::new();
    let pm = PollerManager::new(
        cache.clone(),
        Storage::new_in_memory().unwrap(),
        voltrus::network::NetworkManager::new(Vec::new()),
    )
    .with_driver_isolation(&DriverIsolationConfig {
        protocols: vec!["modbus".into()],
        executable: Some(env!("CARGO_BIN_EXE_voltrus").into()),
    });
    let config: voltrus::models::DeviceConfig = serde_yaml_neo::from_str(&format!(
        "id: wplc\nip: 127.0.0.1\nport: {port}\nunit_id: 1\ninterval_ms: 50\nregisters:\n  - name: sp\n    address: 0\n    type: uint16\n"
    ))
    .unwrap();
    let register = config.registers[0].clone();
    pm.start(config.clone()).await;
    wait_for("the device online", Duration::from_secs(15), async || {
        cache.get_device_metric("wplc", "sp").await == Some(7.0)
    })
    .await;
    let host = voltrus::driver_host::host_for("modbus").expect("modbus is isolated");

    // ── a write through the child reaches the device and reads back ──
    let t = Instant::now();
    let r = host
        .write(voltrus::driver_host::WriteOp::Modbus {
            config: config.clone(),
            register: register.clone(),
            value: 1234.0,
        })
        .await;
    let took = t.elapsed();
    assert!(r.success, "write failed: {:?}", r.error);
    assert_eq!(value.load(Ordering::Relaxed), 1234);
    wait_for(
        "the written value read back",
        Duration::from_secs(5),
        async || cache.get_device_metric("wplc", "sp").await == Some(1234.0),
    )
    .await;
    println!(
        "MEASURED write through the driver process: {} ms round trip",
        took.as_millis()
    );
    // The same write in the server process, for comparison (median of 20 each).
    let pool = voltrus::modbus::ModbusPool::new();
    let mut inproc = Vec::new();
    let mut viachild = Vec::new();
    for i in 0..20 {
        let t = Instant::now();
        let r = voltrus::modbus::write_tag(&pool, &config, &register, 2000.0 + i as f64).await;
        inproc.push(t.elapsed());
        assert!(r.success);
        let t = Instant::now();
        let r = host
            .write(voltrus::driver_host::WriteOp::Modbus {
                config: config.clone(),
                register: register.clone(),
                value: 3000.0 + i as f64,
            })
            .await;
        viachild.push(t.elapsed());
        assert!(r.success);
    }
    inproc.sort();
    viachild.sort();
    println!(
        "MEASURED write median (20 each): in the server process {} us, through the driver process {} us",
        inproc[10].as_micros(),
        viachild[10].as_micros()
    );

    // ── the driver process hangs (SIGSTOP) with a write in flight ──
    let pid = processes()
        .into_iter()
        .find(|(p, _)| *p == "modbus")
        .map(|(_, pid)| pid)
        .unwrap();
    signal(pid, "-STOP");
    let write = {
        let host = host.clone();
        let (config, register) = (config.clone(), register.clone());
        tokio::spawn(async move {
            let t = Instant::now();
            let r = host
                .write(voltrus::driver_host::WriteOp::Modbus {
                    config,
                    register,
                    value: 99.0,
                })
                .await;
            (r, t.elapsed())
        })
    };
    // The server keeps its pace meanwhile: a 10 ms ticker never falls behind.
    let mut worst = Duration::ZERO;
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last = Instant::now();
    while !write.is_finished() {
        tick.tick().await;
        let gap = last.elapsed();
        worst = worst.max(gap);
        last = Instant::now();
    }
    let (r, took) = write.await.unwrap();
    assert!(!r.success, "a write to a hung driver must fail");
    assert!(
        r.error.as_deref().unwrap_or("").contains("driver process"),
        "{:?}",
        r.error
    );
    assert_ne!(
        value.load(Ordering::Relaxed),
        99,
        "the hung child never wrote"
    );
    assert!(
        worst < Duration::from_millis(200),
        "the server stalled for {worst:?}"
    );
    println!(
        "MEASURED write to a hung driver failed after {} ms (hang timeout + kill); the server's 10 ms ticker was at most {} ms late",
        took.as_millis(),
        worst.as_millis().saturating_sub(10)
    );
    // And the restarted child writes again.
    wait_for(
        "polling after the restart",
        Duration::from_secs(20),
        async || cache.is_device_online("wplc").await,
    )
    .await;
    let r = host
        .write(voltrus::driver_host::WriteOp::Modbus {
            config,
            register,
            value: 55.0,
        })
        .await;
    assert!(r.success, "{:?}", r.error);
    assert_eq!(value.load(Ordering::Relaxed), 55);
    pm.stop("wplc").await;
}
