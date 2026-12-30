//! The command-line client (docs/cli.md) against a real server: a `voltrus`
//! server process on a free port, driven by `voltrus <command>` processes
//! the way a person or a CI job would.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const PASSWORD: &str = "Cli-Test-Pass-2026!";

struct Server {
    child: Child,
    url: String,
    dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_server() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let cfg = dir.path().join("config.yaml");
    std::fs::write(
        &cfg,
        format!(
            "db_path: \"{}\"\nserver_host: \"127.0.0.1\"\nserver_port: {port}\n",
            dir.path()
                .join("data.db")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_voltrus"))
        .arg(&cfg)
        .current_dir(dir.path())
        .env("RUST_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the server");
    let url = format!("http://127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "the server did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    Server { child, url, dir }
}

/// The first admin password must be changed before anything else.
async fn set_admin_password(s: &Server) {
    let initial = std::fs::read_to_string(s.dir.path().join("initial-admin-password"))
        .expect("initial admin password file");
    let initial = initial.trim();
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{}/api/v1/auth/login", s.url))
        .json(&serde_json::json!({"username": "admin", "password": initial}))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let cookie: String = resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .filter_map(|h| h.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    let resp = http
        .post(format!("{}/api/v1/auth/change-password", s.url))
        .header(reqwest::header::COOKIE, cookie)
        .json(&serde_json::json!({"old_password": initial, "new_password": PASSWORD}))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "{}", resp.text().await.unwrap());
}

/// A client run: a fresh profile file, nothing from the caller's environment.
struct Cli {
    config: PathBuf,
    dir: PathBuf,
}

impl Cli {
    fn new(dir: &Path) -> Self {
        Self {
            config: dir.join("cli.toml"),
            dir: dir.to_path_buf(),
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_voltrus"));
        c.args(args)
            .current_dir(&self.dir)
            .env("VOLTRUS_CLI_CONFIG", &self.config)
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null());
        for v in [
            "VOLTRUS_SERVER",
            "VOLTRUS_TOKEN",
            "VOLTRUS_PROFILE",
            "VOLTRUS_USER",
            "VOLTRUS_PASSWORD",
            "VOLTRUS_OUTPUT",
        ] {
            c.env_remove(v);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().expect("run voltrus")
    }

    fn run_stdin(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .cmd(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Run, expect exit code `code`, return stdout.
    fn ok(&self, args: &[&str]) -> String {
        self.expect(args, 0)
    }

    fn expect(&self, args: &[&str], code: i32) -> String {
        let out = self.run(args);
        check(&out, args, code)
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.extend(["-o", "json"]);
        let text = self.ok(&a);
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{args:?}: not JSON ({e}): {text}"))
    }
}

fn check(out: &Output, args: &[&str], code: i32) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(code),
        "voltrus {args:?}\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(300));
    }
}

const ALARM_TAG: &str = "\
format: voltrus-project/1
tags:
- key: cli_level
  device: internal
  name: CLI test level
  unit: '%'
  decimals: 1
  min: 0.0
  max: 100.0
  source_type: internal
  path: test/cli/level
  write:
    writable: true
    min: 0.0
    max: 100.0
  alarm:
    warn: 80.0
    crit: 90.0
";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_runs_a_site_from_the_command_line() {
    let server = start_server();
    set_admin_password(&server).await;
    let work = tempfile::tempdir().unwrap();
    let cli = Cli::new(work.path());
    let url = server.url.as_str();

    // ── Sign in: the profile file holds a session, never the password ──
    let out = cli.run_stdin(
        &[
            "login",
            "--server",
            url,
            "--user",
            "admin",
            "--password-stdin",
        ],
        &format!("{PASSWORD}\n"),
    );
    check(&out, &["login"], 0);
    let saved = std::fs::read_to_string(&cli.config).unwrap();
    assert!(!saved.contains(PASSWORD), "the password was saved");
    assert!(saved.contains("refresh_token"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cli.config).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let me = cli.json(&["whoami"]);
    assert_eq!(me["username"], "admin");
    assert_eq!(me["role"], "admin");
    let remotes = cli.json(&["remote", "list"]);
    assert_eq!(remotes[0]["credential"], "session");
    assert_eq!(remotes[0]["default"], true);

    // ── Infrastructure as code: a template applied with diff/apply ──
    cli.ok(&["project", "template", "liquid-food", "plant.yaml"]);
    cli.expect(&["project", "diff", "plant.yaml"], 3);
    // No terminal and no --yes: nothing is applied.
    cli.expect(&["project", "apply", "plant.yaml"], 2);
    let plan = cli.json(&["project", "apply", "plant.yaml", "--dry-run"]);
    assert_eq!(plan["dry_run"], true);
    cli.ok(&["project", "apply", "plant.yaml", "--yes"]);
    cli.ok(&["project", "diff", "plant.yaml"]);
    std::fs::write(work.path().join("level.yaml"), ALARM_TAG).unwrap();
    cli.ok(&["project", "apply", "level.yaml", "--yes", "-q"]);

    // ── Tags ──
    wait_until("live values", || {
        let v = cli.json(&["tags", "read", "food/ac903_pt"]);
        v[0]["value"].is_number()
    });
    let list = cli.ok(&["tags", "list", "--search", "ammonia", "-o", "csv"]);
    assert!(
        list.starts_with("id,ref,name,unit,source_type,path"),
        "{list}"
    );
    assert!(list.contains("food/nh3_max_ppm"));
    let tag = cli.json(&["tags", "get", "ac903_pt"]);
    assert_eq!(tag["ref"], "food/ac903_pt");
    assert!(tag["value"].is_number());
    cli.expect(&["tags", "get", "no_such_tag"], 6);
    let table = cli.ok(&["tags", "read", "--device", "food"]);
    assert!(table.starts_with("TAG"), "{table}");
    let watch = cli.ok(&[
        "tags",
        "watch",
        "food/ac903_pt",
        "--count",
        "2",
        "-o",
        "json",
    ]);
    let lines: Vec<Value> = watch
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{watch}");
    assert_eq!(lines[0]["tag"], "food/ac903_pt");
    cli.ok(&["tags", "watch", "--duration", "2s", "-q"]);

    // ── Writes ask first; --yes --wait waits for the device ──
    cli.expect(&["tags", "write", "internal/cli_level", "95"], 2);
    cli.expect(&["tags", "write", "internal/cli_level", "lots", "--yes"], 2);
    let w = cli.json(&[
        "tags",
        "write",
        "internal/cli_level",
        "95",
        "--yes",
        "--wait",
        "--reason",
        "cli test",
    ]);
    assert_eq!(w["status"], "acked", "{w}");

    // ── Alarms ──
    // The simulated plant raises alarms of its own: wait for this one.
    let find = || {
        cli.json(&["alarms", "active"])
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["source_key"] == "cli_level")
            .cloned()
    };
    wait_until("the cli_level alarm", || find().is_some());
    let alarm = find().unwrap();
    assert_eq!(
        cli.run(&["alarms", "active", "--check", "-q"])
            .status
            .code(),
        Some(3)
    );
    let id = alarm["id"].as_i64().unwrap().to_string();
    cli.ok(&[
        "alarms", "shelve", &id, "--for", "10m", "--reason", "cli test",
    ]);
    let shelved = cli.json(&["alarms", "list", "--status", "shelved"]);
    assert!(
        shelved.as_array().unwrap().iter().any(|a| a["id"]
            .as_i64()
            .map(|n| n.to_string())
            .as_deref()
            == Some(id.as_str()))
    );
    cli.ok(&["alarms", "unshelve", &id]);
    cli.ok(&["alarms", "ack", &id]);
    cli.expect(&["alarms", "ack", "987654"], 6);
    let journal = cli.json(&["alarms", "journal", &id]);
    let events: Vec<&str> = journal
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["event"].as_str())
        .collect();
    assert!(
        events.contains(&"shelved") && events.contains(&"acknowledged"),
        "{events:?}"
    );
    let summary = cli.json(&["alarms", "summary"]);
    assert!(summary["recent_24h"].as_i64().unwrap() >= 1);
    assert!(cli.ok(&["alarms", "list", "-o", "csv"]).starts_with("id,"));
    cli.ok(&["alarms", "watch", "--duration", "1s", "-q"]);

    // ── History ──
    wait_until("stored history", || {
        let v = cli.json(&["history", "food/ac903_pt", "--last", "10m", "-q"]);
        !v.as_array().unwrap().is_empty()
    });
    let csv = cli.ok(&[
        "history",
        "food/ac903_pt",
        "--last",
        "10m",
        "-o",
        "csv",
        "-q",
    ]);
    assert!(
        csv.starts_with("timestamp,time,tag,device,metric,value"),
        "{csv}"
    );
    let agg = cli.json(&[
        "history",
        "food/ac903_pt",
        "--last",
        "10m",
        "--agg",
        "max",
        "--interval",
        "1m",
        "-q",
    ]);
    assert!(agg[0]["value"].is_number(), "{agg}");
    let wide = cli.ok(&[
        "history",
        "food/ac903_pt",
        "food/at701_ppm",
        "--last",
        "10m",
        "--wide",
        "-o",
        "csv",
        "-q",
    ]);
    assert!(
        wide.starts_with("time,food/ac903_pt,food/at701_ppm"),
        "{wide}"
    );
    cli.ok(&[
        "history", "ac903_pt", "--last", "10m", "-o", "csv", "--file", "h.csv", "-q",
    ]);
    assert!(work.path().join("h.csv").exists());
    cli.expect(&["history", "ac903_pt", "--agg", "median"], 2);

    // ── Events, audit, devices, status ──
    assert!(cli.json(&["events", "--since", "1h"]).is_array());
    let audit = cli.json(&["audit", "--limit", "50"]);
    assert!(
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "project_import"),
        "{audit}"
    );
    let devices = cli.json(&["devices", "list"]);
    assert!(
        devices
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "food")
    );
    let food = cli.json(&["devices", "get", "food"]);
    assert!(food["tags"].as_u64().unwrap() > 0);
    cli.expect(&["devices", "get", "no-such-device"], 6);
    let status = cli.json(&["status", "--check"]);
    assert_eq!(status["status"], "ok");
    assert_eq!(status["signed_in"], true);

    // ── Users ──
    let out = cli.run_stdin(
        &[
            "users",
            "add",
            "op1",
            "--role",
            "operator",
            "--password-stdin",
        ],
        "Op1-Pass-2026-long!\n",
    );
    check(&out, &["users", "add"], 0);
    cli.ok(&["users", "disable", "op1"]);
    let users = cli.json(&["users", "list"]);
    let op1 = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "op1")
        .unwrap();
    assert_eq!(op1["disabled"], true);
    cli.ok(&["users", "enable", "op1"]);
    cli.ok(&["users", "set-role", "op1", "viewer"]);
    let out = cli.run_stdin(
        &["users", "passwd", "op1", "--password-stdin"],
        "Op1-New-Pass-2026!\n",
    );
    check(&out, &["users", "passwd"], 0);
    cli.expect(&["users", "remove", "op1"], 2);
    cli.ok(&["users", "remove", "op1", "--yes"]);
    cli.expect(&["users", "disable", "op1"], 6);

    // ── Screens ──
    let screens = cli.json(&["screens", "list"]);
    let first = screens[0]["id"].as_str().unwrap().to_string();
    let yaml = cli.ok(&["screens", "export", &first]);
    assert!(yaml.contains("format: voltrus-project/1") && yaml.contains(&format!("id: {first}")));
    cli.expect(&["screens", "export", "no-such-screen"], 6);

    // ── project pull writes files the local commands read back ──
    cli.ok(&["project", "pull", "site", "-q"]);
    cli.ok(&["project", "validate", "site"]);
    cli.ok(&["project", "diff", "site"]);

    // ── The raw API ──
    let count = cli.json(&["api", "alarms/active/count"]);
    assert!(count["count"].is_number());

    // ── API keys: roles are the server's ──
    let key = cli.json(&[
        "api",
        "-X",
        "POST",
        "api-keys",
        "-d",
        r#"{"name":"cli-read","role":"api"}"#,
    ]);
    let key = key["key"].as_str().unwrap().to_string();
    let key_cli = Cli::new(&work.path().join("k"));
    std::fs::create_dir_all(&key_cli.dir).unwrap();
    let with_key = |args: &[&str]| {
        key_cli
            .cmd(args)
            .env("VOLTRUS_SERVER", url)
            .env("VOLTRUS_TOKEN", &key)
            .output()
            .unwrap()
    };
    let out = with_key(&["whoami", "-o", "json"]);
    let me: Value = serde_json::from_str(&check(&out, &["whoami (key)"], 0)).unwrap();
    assert_eq!(me["role"], "api");
    check(
        &with_key(&["tags", "read", "food/ac903_pt"]),
        &["read (key)"],
        0,
    );
    check(
        &with_key(&["tags", "write", "internal/cli_level", "1", "--yes"]),
        &["write (read-only key)"],
        5,
    );
    check(&with_key(&["users", "list"]), &["users (key)"], 5);
    let out = key_cli
        .cmd(&["tags", "list"])
        .env("VOLTRUS_SERVER", url)
        .env("VOLTRUS_TOKEN", "not-a-key")
        .output()
        .unwrap();
    check(&out, &["bogus key"], 4);
    // A key saved by `login --token-stdin`.
    let out = key_cli.run_stdin(
        &["login", "--server", url, "--token-stdin"],
        &format!("{key}\n"),
    );
    check(&out, &["login --token-stdin"], 0);
    assert_eq!(
        key_cli.json(&["remote", "list"])[0]["credential"],
        "api key"
    );

    // ── VOLTRUS_USER / VOLTRUS_PASSWORD: a session for one command ──
    let env_cli = Cli::new(&work.path().join("e"));
    std::fs::create_dir_all(&env_cli.dir).unwrap();
    let out = env_cli
        .cmd(&["users", "list", "-o", "json"])
        .env("VOLTRUS_SERVER", url)
        .env("VOLTRUS_USER", "admin")
        .env("VOLTRUS_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    check(&out, &["users (env password)"], 0);
    assert!(!env_cli.config.exists(), "nothing is saved");

    // ── A refreshed session is saved back ──
    let text = std::fs::read_to_string(&cli.config).unwrap();
    let broken: String = text
        .lines()
        .map(|l| {
            if l.starts_with("access_token") {
                "access_token = \"expired\"".to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&cli.config, broken).unwrap();
    cli.ok(&["tags", "read", "food/ac903_pt"]);
    assert!(
        !std::fs::read_to_string(&cli.config)
            .unwrap()
            .contains("\"expired\"")
    );

    // ── Global options before the command; errors and their exit codes ──
    cli.ok(&["--server", url, "-o", "json", "status"]);
    let out = cli.run(&["--server", "http://127.0.0.1:1", "status"]);
    check(&out, &["unreachable"], 7);
    cli.expect(&["tags", "frobnicate"], 2);

    // ── Profiles ──
    cli.ok(&["remote", "add", "other", "http://127.0.0.1:9"]);
    cli.ok(&["remote", "use", "other"]);
    let shown = cli.json(&["remote", "show"]);
    assert_eq!(shown["name"], "other");
    assert_eq!(shown["credential"], "none");
    cli.ok(&["remote", "remove", "other"]);
    cli.expect(&["remote", "use", "other"], 6);
    cli.ok(&["logout"]);
    assert!(
        !std::fs::read_to_string(&cli.config)
            .unwrap()
            .contains("refresh_token")
    );
    cli.expect(&["--server", url, "users", "list"], 4);
}

#[test]
fn completions_for_every_shell() {
    let work = tempfile::tempdir().unwrap();
    let cli = Cli::new(work.path());
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let out = cli.ok(&["completions", shell]);
        assert!(out.contains("tags") && out.contains("backup"), "{shell}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discover_finds_modbus_s7_and_opcua_simulators() {
    let work = tempfile::tempdir().unwrap();
    let cli = Cli::new(work.path());
    let (mb, s7, ua) = (free_port(), free_port(), free_port());
    let mut sims: Vec<Child> = vec![
        Command::new(env!("CARGO_BIN_EXE_modbus-sim"))
            .args(["--port", &mb.to_string()])
            .current_dir(work.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        Command::new(env!("CARGO_BIN_EXE_s7-sim"))
            .args(["--port", &s7.to_string()])
            .current_dir(work.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        Command::new(env!("CARGO_BIN_EXE_opcua-sim"))
            .args(["--port", &ua.to_string()])
            .current_dir(work.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    ];
    for port in [mb, s7, ua] {
        wait_until("a simulator", || {
            std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
    }
    // The older form: Modbus only, pretty JSON on stdout.
    let legacy = cli.ok(&[
        "discover",
        "--range",
        "127.0.0.1/32",
        "--port",
        &mb.to_string(),
    ]);
    let v: Value = serde_json::from_str(&legacy).unwrap();
    assert_eq!(v[0]["ip"], "127.0.0.1");
    assert_eq!(v[0]["port"], mb);
    for (proto, port) in [("modbus", mb), ("s7", s7), ("opcua", ua)] {
        let found = cli.json(&[
            "discover",
            "--range",
            "127.0.0.1",
            "--protocol",
            proto,
            "--port",
            &port.to_string(),
            "--timeout-ms",
            "2000",
            "-q",
        ]);
        let a = found.as_array().unwrap();
        assert_eq!(a.len(), 1, "{proto}: {found}");
        assert_eq!(a[0]["protocol"], proto);
        assert_eq!(a[0]["port"], port);
    }
    for s in &mut sims {
        let _ = s.kill();
        let _ = s.wait();
    }
    cli.expect(
        &["discover", "--protocol", "telnet", "--range", "127.0.0.1"],
        2,
    );
}
