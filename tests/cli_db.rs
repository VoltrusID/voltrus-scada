//! `voltrus db stats` and `voltrus db vacuum` run inside the server's Tokio runtime; they used to
//! start a second runtime there and panic ("Cannot start a runtime from within a runtime").

use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voltrus"))
        .args(args)
        .env("RUST_LOG", "warn")
        .output()
        .expect("run voltrus")
}

#[test]
fn db_stats_and_vacuum_run_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.db");
    let cfg = dir.path().join("c.yaml");
    std::fs::write(&db, b"").unwrap();
    std::fs::write(
        &cfg,
        format!(
            "db_path: \"{}\"\nserver_host: \"127.0.0.1\"\nserver_port: 39997\n",
            db.display()
        ),
    )
    .unwrap();
    let cfg = cfg.to_str().unwrap();

    let stats = run(&["db", "stats", cfg]);
    let out = String::from_utf8_lossy(&stats.stdout);
    assert!(
        stats.status.success(),
        "stats failed: {}",
        String::from_utf8_lossy(&stats.stderr)
    );
    assert!(out.contains("Free pages"), "{out}");

    let vacuum = run(&["db", "vacuum", cfg]);
    let out = String::from_utf8_lossy(&vacuum.stdout);
    assert!(
        vacuum.status.success(),
        "vacuum failed: {}",
        String::from_utf8_lossy(&vacuum.stderr)
    );
    assert!(out.contains("Done:"), "{out}");
}
