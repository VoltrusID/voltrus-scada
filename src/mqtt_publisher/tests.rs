//! The publisher against a small fake broker: order, QoS 1 acknowledgements,
//! store-and-forward through an outage and a restart.

use super::*;
use std::sync::Mutex as StdMutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A broker that records every PUBLISH (topic, payload) and acknowledges it.
struct FakeBroker {
    port: u16,
    got: Arc<StdMutex<Vec<(String, String)>>>,
    task: tokio::task::JoinHandle<()>,
    sessions: Arc<StdMutex<Vec<tokio::task::AbortHandle>>>,
}

impl FakeBroker {
    async fn start(port: u16, got: Arc<StdMutex<Vec<(String, String)>>>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let g = got.clone();
        let sessions = Arc::new(StdMutex::new(Vec::new()));
        let sess = sessions.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                let g = g.clone();
                let h = tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Ok(Some(p)) = packet::parse(&mut buf) {
                            match p.kind {
                                0x10 => s.write_all(&[0x20, 2, 0, 0]).await.unwrap(),
                                0x30 => {
                                    let tl = u16::from_be_bytes([p.body[0], p.body[1]]) as usize;
                                    let topic =
                                        String::from_utf8(p.body[2..2 + tl].to_vec()).unwrap();
                                    let pkid = &p.body[2 + tl..4 + tl];
                                    let payload =
                                        String::from_utf8(p.body[4 + tl..].to_vec()).unwrap();
                                    g.lock().unwrap().push((topic, payload));
                                    s.write_all(&[0x40, 2, pkid[0], pkid[1]]).await.unwrap();
                                }
                                0xC0 => s.write_all(&[0xD0, 0]).await.unwrap(),
                                _ => {}
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
                sess.lock().unwrap().push(h.abort_handle());
            }
        });
        Self {
            port,
            got,
            task,
            sessions,
        }
    }

    /// Cut the broker: stop listening and drop every open session.
    fn stop(self) {
        self.task.abort();
        for s in self.sessions.lock().unwrap().iter() {
            s.abort();
        }
    }
}

fn config(port: u16) -> MqttPublisherConfig {
    serde_yaml_neo::from_str(&format!(
        "host: 127.0.0.1\nport: {port}\ntopic_prefix: plant"
    ))
    .unwrap()
}

fn msg(i: usize) -> Message {
    Message {
        topic: format!("plant/t{}", i % 3),
        payload: format!("{i}").into_bytes(),
    }
}

fn shared_with(journal: Journal<Message>, ack: Option<PathBuf>) -> Arc<Shared> {
    Arc::new(Shared {
        journal: Mutex::new(journal),
        wake: tokio::sync::Notify::new(),
        ack_path: ack,
        delivered: Mutex::new((0, false)),
    })
}

async fn wait_for(got: &Arc<StdMutex<Vec<(String, String)>>>, n: usize) {
    for _ in 0..200 {
        if got.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("broker got {} of {n}", got.lock().unwrap().len());
}

#[tokio::test]
async fn messages_queued_while_the_broker_is_away_arrive_in_order_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let spool = dir.path().join("d.mqtt.spool");
    let ack = dir.path().join("d.mqtt.ack");

    // Broker away: a free port nobody listens on.
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);

    let mut j = Journal::<Message>::open("t", &spool, false, 1_000).unwrap();
    j.restore(read_mark(&ack));
    let shared = shared_with(j, Some(ack.clone()));
    let cfg = Arc::new(config(port));
    let session = tokio::spawn(session::run(cfg.clone(), shared.clone()));
    for i in 0..30 {
        shared.push(vec![msg(i)]);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Voltrus dies while the broker is away.
    session.abort();
    drop(shared);

    let got = Arc::new(StdMutex::new(Vec::new()));
    let broker = FakeBroker::start(port, got.clone()).await;
    let mut j = Journal::<Message>::open("t", &spool, false, 1_000).unwrap();
    assert_eq!(j.restore(read_mark(&ack)), 30);
    let shared = shared_with(j, Some(ack.clone()));
    let session = tokio::spawn(session::run(cfg, shared.clone()));
    shared.push(vec![msg(30)]);
    wait_for(&got, 31).await;
    let payloads: Vec<usize> = got
        .lock()
        .unwrap()
        .iter()
        .map(|(_, p)| p.parse().unwrap())
        .collect();
    assert_eq!(
        payloads,
        (0..31).collect::<Vec<_>>(),
        "all of them, oldest first"
    );
    shared.save_mark();
    assert_eq!(read_mark(&ack), 31);
    session.abort();
    broker.stop();
}

#[tokio::test]
async fn a_broker_cut_mid_run_loses_nothing() {
    let got = Arc::new(StdMutex::new(Vec::new()));
    let broker = FakeBroker::start(0, got.clone()).await;
    let port = broker.port;
    let shared = shared_with(Journal::in_memory("t", 1_000), None);
    let session = tokio::spawn(session::run(Arc::new(config(port)), shared.clone()));
    for i in 0..10 {
        shared.push(vec![msg(i)]);
    }
    wait_for(&got, 10).await;
    broker.stop();
    tokio::time::sleep(Duration::from_millis(100)).await;
    for i in 10..20 {
        shared.push(vec![msg(i)]);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        got.lock().unwrap().len(),
        10,
        "nothing reached a dead broker"
    );
    let got2 = Arc::new(StdMutex::new(Vec::new()));
    let broker2 = FakeBroker::start(port, got2.clone()).await;
    // Everything 0..20 reached one broker or the other, in order on each.
    for _ in 0..200 {
        let all: std::collections::BTreeSet<usize> = got
            .lock()
            .unwrap()
            .iter()
            .chain(got2.lock().unwrap().iter())
            .map(|(_, p)| p.parse().unwrap())
            .collect();
        if all.len() == 20 {
            let second: Vec<usize> = got2
                .lock()
                .unwrap()
                .iter()
                .map(|(_, p)| p.parse().unwrap())
                .collect();
            assert_eq!(
                second,
                (10..20).collect::<Vec<_>>(),
                "in order after the cut"
            );
            session.abort();
            broker2.stop();
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not every message arrived");
}

fn tag(key: &str, path: Option<&str>) -> crate::models::DataSource {
    serde_json::from_value(serde_json::json!({
        "id": 1, "key": key, "name": key, "unit": "", "color": "",
        "min_val": 0.0, "max_val": 100.0, "warn_val": 80.0, "crit_val": 90.0,
        "base_val": 0.0, "sort_order": 0, "decimals": 1,
        "source_type": "modbus", "source_config": "{}",
        "device_id": "plc", "equipment_id": null, "chart_type": "sparkline",
        "path": path
    }))
    .unwrap()
}

#[test]
fn topics_come_from_the_path_or_the_key() {
    let mut cfg = config(1883);
    cfg.include = vec!["plc.*".into()];
    let t = select_tags(
        &cfg,
        &[
            tag("plc.flow", Some("Line1/Filler/flow")),
            tag("plc.temp", None),
            tag("other.x", None),
        ],
    );
    assert_eq!(t.get("plc.flow").unwrap(), "plant/Line1/Filler/flow");
    assert_eq!(t.get("plc.temp").unwrap(), "plant/plc.temp");
    assert!(!t.contains_key("other.x"));
}
