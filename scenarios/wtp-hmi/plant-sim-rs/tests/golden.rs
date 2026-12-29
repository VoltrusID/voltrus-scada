//! Golden tests: the model and the wire protocols against fixtures recorded from the original Python simulator
//! (plant-sim.py, retired in plant-sim 0.2.0), of which this crate was a byte-exact port.
//!
//! Both run deterministically (`--test-steps N --test-epoch E`: no noise, wall clock fixed at E, WTP clock at
//! step x 0.5 s). values-<epoch>-<steps>.txt holds every model value after N steps (compared to 1e-12, for libm
//! differences in the last bit). battery-<epoch>-<steps>.txt holds Modbus, S7comm and EtherNet/IP exchanges
//! (valid, invalid, writes followed by reads, malformed frames that must close the connection) as
//! `<port index> <connection> <kind> <request hex> <response hex>`; every response must be identical.
//!
//! A deliberate model or protocol change: rerun with UPDATE_FIXTURES=1 and review the fixture diff.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_voltrus-plant-sim");

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn update() -> bool {
    std::env::var_os("UPDATE_FIXTURES").is_some()
}

fn header(text: &str) -> (String, String) {
    let mut it = text.lines().next().unwrap().trim_start_matches("# ").split(' ');
    (it.next().unwrap().to_string(), it.next().unwrap().to_string())
}

fn dump(epoch: &str, steps: &str) -> String {
    let out = Command::new(BIN).args(["--test-steps", steps, "--test-epoch", epoch, "--dump"]).output().unwrap();
    assert!(out.status.success());
    let mut lines: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect();
    lines.sort();
    lines.join("\n")
}

fn parse_values(text: &str) -> Vec<(String, f64)> {
    let mut v: Vec<(String, f64)> = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let (k, x) = l.split_once(' ').unwrap();
            (k.to_string(), x.parse::<f64>().unwrap())
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn fixture_files(prefix: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with(prefix))
        .collect();
    v.sort();
    assert!(!v.is_empty(), "no {prefix} fixtures");
    v
}

#[test]
fn model_values_match_the_fixtures() {
    let mut failures = Vec::new();
    for path in fixture_files("values-") {
        let text = std::fs::read_to_string(&path).unwrap();
        let (epoch, steps) = header(&text);
        let got_text = dump(&epoch, &steps);
        if update() {
            let body: String = parse_values(&got_text).iter().map(|(k, x)| format!("{k} {x:?}\n")).collect();
            std::fs::write(&path, format!("# {epoch} {steps}\n{body}")).unwrap();
            continue;
        }
        let (want, got) = (parse_values(&text), parse_values(&got_text));
        let wk: Vec<&String> = want.iter().map(|x| &x.0).collect();
        let gk: Vec<&String> = got.iter().map(|x| &x.0).collect();
        if wk != gk {
            failures.push(format!("{}: keys differ", path.display()));
            continue;
        }
        for ((k, a), (_, b)) in want.iter().zip(&got) {
            let same = a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() <= 1e-12 * a.abs().max(b.abs());
            if !same {
                failures.push(format!("{} {k}: want {a:?} got {b:?}", path.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    assert!(failures.is_empty(), "{} values differ:\n{}", failures.len(), failures[..failures.len().min(20)].join("\n"));
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_ports() -> [u16; 4] {
    let socks: Vec<TcpListener> = (0..4).map(|_| TcpListener::bind("127.0.0.1:0").unwrap()).collect();
    let p: Vec<u16> = socks.iter().map(|s| s.local_addr().unwrap().port()).collect();
    [p[0], p[1], p[2], p[3]]
}

fn wait_port(p: u16) {
    let t0 = Instant::now();
    while TcpStream::connect(("127.0.0.1", p)).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(10), "port {p} never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Exactly `n` bytes, or what came before EOF followed by the marker `<EOF>`.
fn exact(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        match s.read(&mut buf[got..]) {
            Ok(0) | Err(_) => {
                buf.truncate(got);
                buf.extend_from_slice(b"<EOF>");
                return buf;
            }
            Ok(k) => got += k,
        }
    }
    buf
}

fn reply(s: &mut TcpStream, kind: &str) -> Vec<u8> {
    let framed = |s: &mut TcpStream, head: usize, len: fn(&[u8]) -> usize| {
        let h = exact(s, head);
        if h.len() != head {
            return h;
        }
        let rest = exact(s, len(&h));
        [h, rest].concat()
    };
    match kind {
        "modbus" => framed(s, 7, |h| u16::from_be_bytes([h[4], h[5]]) as usize - 1),
        "s7" | "s7cc" => framed(s, 4, |h| u16::from_be_bytes([h[2], h[3]]) as usize - 4),
        "enip" => framed(s, 24, |h| u16::from_le_bytes([h[2], h[3]]) as usize),
        _ => {
            // malformed frame: the server must close the connection (empty read), not answer or hang
            let mut b = [0u8; 100];
            match s.read(&mut b) {
                Ok(k) => b[..k].to_vec(),
                Err(_) => b"<open>".to_vec(),
            }
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn protocol_responses_match_the_fixtures() {
    let mut failures = Vec::new();
    for path in fixture_files("battery-") {
        let text = std::fs::read_to_string(&path).unwrap();
        let (epoch, steps) = header(&text);
        let ports = free_ports();
        let _srv = Server(
            Command::new(BIN)
                .args(["--test-steps", &steps, "--test-epoch", &epoch])
                .args(["--port", &ports[0].to_string(), "--s7-filler", &ports[1].to_string()])
                .args(["--s7-packer", &ports[2].to_string(), "--enip", &ports[3].to_string()])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        for p in ports {
            wait_port(p);
        }
        let mut out = format!("# {epoch} {steps}\n");
        let mut conn: Option<(String, TcpStream)> = None;
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split(' ').collect();
            let (pi, cid, kind, req, want) = (f[0].parse::<usize>().unwrap(), f[1], f[2], f[3], f.get(4).copied().unwrap_or(""));
            if conn.as_ref().map(|c| c.0.as_str()) != Some(cid) {
                let s = TcpStream::connect(("127.0.0.1", ports[pi])).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                conn = Some((cid.to_string(), s));
            }
            let s = &mut conn.as_mut().unwrap().1;
            s.write_all(&unhex(req)).unwrap();
            let got = hex(&reply(s, kind));
            if got != want {
                failures.push(format!("{} {kind} req {req}\n  want {want}\n  got  {got}", path.file_name().unwrap().to_string_lossy()));
            }
            out.push_str(&format!("{pi} {cid} {kind} {req} {got}\n"));
        }
        if update() {
            std::fs::write(&path, out).unwrap();
        }
    }
    if !update() {
        assert!(failures.is_empty(), "{} exchanges differ:\n{}", failures.len(), failures[..failures.len().min(10)].join("\n"));
    }
}
