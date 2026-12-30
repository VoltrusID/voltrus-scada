//! The local commands keep their invocations: the installer, the systemd
//! units, the docs and the station/service commands run them exactly so.
//! These pin each form (arguments, exit code, the output callers read) so
//! the client commands added next to them (src/remote) cannot change them.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn voltrus(dir: &Path, args: &[&str]) -> Output {
    voltrus_stdin(dir, args, "")
}

fn voltrus_stdin(dir: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_voltrus"))
        .args(args)
        .current_dir(dir)
        .env("RUST_LOG", "warn")
        .env("VOLTRUS_CLI_CONFIG", dir.join("cli.toml"))
        .env_remove("VOLTRUS_SERVER")
        .env_remove("VOLTRUS_OUTPUT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run voltrus");
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[track_caller]
fn expect(out: &Output, code: i32) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(code),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

/// A config file with its database in `dir`.
fn config(dir: &Path) -> String {
    let cfg = dir.join("config.yaml");
    std::fs::write(
        &cfg,
        format!(
            "db_path: \"{}\"\nserver_host: \"127.0.0.1\"\nserver_port: 39996\n",
            dir.join("data.db").display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    cfg.to_str().unwrap().to_string()
}

#[test]
fn help_version_and_unknown_options() {
    let d = tempfile::tempdir().unwrap();
    for flag in ["--help", "-h"] {
        let out = expect(&voltrus(d.path(), &[flag]), 0);
        for line in [
            "voltrus [CONFIG_PATH]",
            "voltrus --reset-admin-password",
            "voltrus backup",
            "voltrus project import <PATH> [--mode merge|replace] [--dry-run]",
            "voltrus station init [--dir DIR] [--port PORT]",
            "voltrus service install|uninstall|start|stop|status [--dir DIR]",
            "voltrus discover --range <CIDR>",
            // The client commands are listed too.
            "voltrus login",
            "voltrus tags",
            "voltrus project diff",
        ] {
            assert!(out.contains(line), "--help lacks {line:?}");
        }
    }
    let v = expect(&voltrus(d.path(), &["--version"]), 0);
    assert_eq!(v.trim(), format!("voltrus {}", env!("CARGO_PKG_VERSION")));
    let out = voltrus(d.path(), &["--no-such-option"]);
    expect(&out, 1);
    assert!(stderr(&out).contains("Unknown option: --no-such-option"));
}

#[cfg(feature = "openapi")]
#[test]
fn dump_openapi() {
    let d = tempfile::tempdir().unwrap();
    let out = expect(&voltrus(d.path(), &["--dump-openapi"]), 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["openapi"].as_str().unwrap().starts_with("3."));
    assert!(v["paths"]["/api/v1/tags/{id}/write"].is_object());
}

#[test]
fn project_commands_on_files_and_the_local_database() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let cfg = config(p);
    let list = expect(&voltrus(p, &["project", "templates"]), 0);
    assert!(list.contains("liquid-food"));
    expect(
        &voltrus(p, &["project", "template", "liquid-food", "t.yaml"]),
        0,
    );
    assert!(
        std::fs::read_to_string(p.join("t.yaml"))
            .unwrap()
            .contains("format: voltrus-project/1")
    );
    // Printed when no file is given.
    let printed = expect(&voltrus(p, &["project", "template", "liquid-food"]), 0);
    assert!(printed.contains("format: voltrus-project/1"));
    expect(&voltrus(p, &["project", "validate", "t.yaml"]), 0);
    expect(&voltrus(p, &["config", "validate", "t.yaml"]), 0);
    expect(&voltrus(p, &["project", "schema", "s.json"]), 0);
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(p.join("s.json")).unwrap()).unwrap();
    assert!(schema.is_object());
    let dry = expect(
        &voltrus(
            p,
            &["project", "import", "t.yaml", "--dry-run", "--config", &cfg],
        ),
        0,
    );
    assert!(!dry.is_empty());
    expect(
        &voltrus(p, &["project", "import", "t.yaml", "--config", &cfg]),
        0,
    );
    expect(
        &voltrus(
            p,
            &[
                "project", "import", "t.yaml", "--mode", "replace", "--config", &cfg,
            ],
        ),
        0,
    );
    expect(
        &voltrus(p, &["project", "export", "site", "--config", &cfg]),
        0,
    );
    assert!(p.join("site").join("project.yaml").exists());
    expect(
        &voltrus(p, &["project", "export", "one.yaml", "--config", &cfg]),
        0,
    );
    expect(&voltrus(p, &["project", "validate", "site"]), 0);
    // `config export DIR CONFIG`: the older spelling took the config positionally.
    expect(&voltrus(p, &["config", "export", "site2", &cfg]), 0);
    assert!(p.join("site2").join("project.yaml").exists());
    let bad = voltrus(p, &["project", "import", "t.yaml", "--mode", "sideways"]);
    expect(&bad, 1);
}

#[test]
fn database_backup_and_archive_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let cfg = config(p);
    expect(
        &voltrus(p, &["project", "template", "liquid-food", "t.yaml"]),
        0,
    );
    expect(
        &voltrus(p, &["project", "import", "t.yaml", "--config", &cfg]),
        0,
    );
    let stats = expect(&voltrus(p, &["db", "stats", &cfg]), 0);
    assert!(stats.contains("Free pages"));
    expect(&voltrus(p, &["db", "migrations", &cfg]), 0);
    expect(&voltrus(p, &["db", "vacuum", &cfg]), 0);
    expect(
        &voltrus(p, &["backup", "--config", &cfg, "--output", "b.tar.gz"]),
        0,
    );
    assert!(p.join("b.tar.gz").exists());
    expect(
        &voltrus(p, &["restore", "b.tar.gz", "--config", &cfg, "--force"]),
        0,
    );
    expect(
        &voltrus(
            p,
            &["export", "--config", &cfg, "--output", "p.voltrus-scada"],
        ),
        0,
    );
    assert!(p.join("p.voltrus-scada").exists());
    expect(
        &voltrus(
            p,
            &["import", "p.voltrus-scada", "--config", &cfg, "--dry-run"],
        ),
        0,
    );
    expect(&voltrus(p, &["egress", "list", &cfg]), 0);
    // No admin before the server first started: refused, nothing printed as a password.
    let out = voltrus(p, &["--reset-admin-password", &cfg]);
    expect(&out, 1);
    assert!(stderr(&out).contains("Admin user not found"));
}

#[test]
fn templates_reports_and_discover_usage() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let out = expect(&voltrus(p, &["template", "builtins", "tpl"]), 0);
    assert!(out.contains("built-in template files"));
    expect(&voltrus(p, &["template", "catalog", "tpl"]), 0);
    assert!(p.join("tpl").join("index.json").exists());
    expect(&voltrus(p, &["template"]), 1);
    expect(&voltrus(p, &["hw", "compat-matrix"]), 0);
    expect(&voltrus(p, &["hw", "rpi-quickstart"]), 0);
    expect(&voltrus(p, &["hw", "edge-deploy"]), 0);
    expect(&voltrus(p, &["hw"]), 1);
    expect(&voltrus(p, &["edr", "gpo-guide"]), 0);
    // `discover` without a range: usage on stderr, exit 1, as before.
    let out = voltrus(p, &["discover"]);
    expect(&out, 1);
    assert!(stderr(&out).contains("discover --range"));
    expect(&voltrus(p, &["import", "intouch", "--help"]), 0);
}

#[test]
fn station_init_writes_the_station() {
    let d = tempfile::tempdir().unwrap();
    let station = d.path().join("station");
    let dir = station.to_str().unwrap();
    expect(
        &voltrus(
            d.path(),
            &["station", "init", "--dir", dir, "--port", "39995"],
        ),
        0,
    );
    assert!(station.join("config.yaml").exists());
    assert!(station.join("station.toml").exists());
    // Safe to run again.
    expect(&voltrus(d.path(), &["station", "init", "--dir", dir]), 0);
}
