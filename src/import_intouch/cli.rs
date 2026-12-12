//! `voltrus import intouch`: DBDump CSV -> project YAML + migration report.

use std::path::{Path, PathBuf};

use super::{DeviceAddress, Options, convert};

const USAGE: &str = "\
Usage: voltrus import intouch <DB.CSV> [OPTIONS]

Convert an InTouch tag database (DBDump CSV) into a Voltrus project file and a
migration report. Nothing is written to a database: review the report, then run
`voltrus project import <PROJECT> --dry-run` and import it.

OPTIONS:
    --access <dde.cfg>         Access names from dde.cfg (for a DBDump without :IOAccess)
    -o, --output <PATH>        Project file to write (default: intouch-project.yaml)
    --report <PATH>            Report to write (default: <output>-report.md; .json for JSON)
    --device <NAME=ADDRESS>    Address of the device behind an access name; repeat per name.
                               S7: 10.0.0.5[:102][,rack=0][,slot=1]
                               Modbus: 10.0.0.6[:502][,unit=1]
                               OPC: opc.tcp://host:4840
                               Devices without an address are created disabled.
    --critical-max <N>         Alarm priorities 1..N are critical, higher ones warnings (default 100)
    --keep-write-access        Keep InTouch read/write tags writable (default: read-only)
    --no-memory-tags           Do not import memory tags as internal tags
    --screen-max-tags <N>      Most tags on one generated screen (default 150)
    --plan                     Also print what importing the project would change (dry run)
    --config <PATH>            Server config for --plan (default: config.yaml)
";

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("Error: {msg}");
    eprintln!();
    eprint!("{USAGE}");
    std::process::exit(1);
}

fn read_text(path: &str) -> String {
    match std::fs::read(path) {
        Ok(bytes) => super::dbdump::decode_text(&bytes),
        Err(e) => fail(format!("cannot read {path}: {e}")),
    }
}

/// `args` starts after `import intouch`.
pub async fn run(args: &[String]) -> bool {
    let mut input: Option<String> = None;
    let mut access: Option<String> = None;
    let mut output = PathBuf::from("intouch-project.yaml");
    let mut report_path: Option<PathBuf> = None;
    let mut opts = Options::default();
    let mut plan = false;
    let mut config_path = "config.yaml".to_string();
    let mut i = 0;
    let value = |i: usize, flag: &str| -> String {
        args.get(i + 1)
            .cloned()
            .unwrap_or_else(|| fail(format!("{flag} needs a value")))
    };
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--help" | "-h" => {
                print!("{USAGE}");
                return true;
            }
            "--access" => {
                access = Some(value(i, flag));
                i += 1;
            }
            "-o" | "--output" => {
                output = PathBuf::from(value(i, flag));
                i += 1;
            }
            "--report" => {
                report_path = Some(PathBuf::from(value(i, flag)));
                i += 1;
            }
            "--device" => {
                let spec = value(i, flag);
                let Some((name, address)) = spec.split_once('=') else {
                    fail(format!("--device {spec}: expected NAME=ADDRESS"));
                };
                let address = DeviceAddress::parse(address)
                    .unwrap_or_else(|e| fail(format!("--device {spec}: {e}")));
                opts.devices.insert(name.trim().to_string(), address);
                i += 1;
            }
            "--critical-max" => {
                let v = value(i, flag);
                opts.critical_max_priority = v
                    .parse()
                    .unwrap_or_else(|_| fail(format!("--critical-max {v}: not a number")));
                i += 1;
            }
            "--screen-max-tags" => {
                let v = value(i, flag);
                opts.screen_max_tags = v.parse().ok().filter(|n| *n > 0).unwrap_or_else(|| {
                    fail(format!("--screen-max-tags {v}: not a positive number"))
                });
                i += 1;
            }
            "--keep-write-access" => opts.keep_write_access = true,
            "--no-memory-tags" => opts.include_memory_tags = false,
            "--plan" => plan = true,
            "--config" => {
                config_path = value(i, flag);
                i += 1;
            }
            f if f.starts_with('-') => fail(format!("unknown option {f}")),
            f if input.is_none() => input = Some(f.to_string()),
            f => fail(format!("unexpected argument {f}")),
        }
        i += 1;
    }
    let Some(input) = input else {
        fail("the DBDump CSV is missing")
    };

    let dbdump = read_text(&input);
    let dde = access.as_deref().map(read_text);
    let conversion = match convert(&dbdump, dde.as_deref(), &opts) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {input}: {e:#}");
            std::process::exit(1);
        }
    };

    let report_path = report_path.unwrap_or_else(|| default_report_path(&output));
    if let Err(e) = std::fs::write(&output, &conversion.yaml) {
        eprintln!("Error: cannot write {}: {e}", output.display());
        std::process::exit(1);
    }
    let report_text = if report_path.extension().is_some_and(|e| e == "json") {
        serde_json::to_string_pretty(&conversion.report.to_json()).unwrap_or_default()
    } else {
        conversion.report.to_markdown()
    };
    if let Err(e) = std::fs::write(&report_path, report_text) {
        eprintln!("Error: cannot write {}: {e}", report_path.display());
        std::process::exit(1);
    }

    let r = &conversion.report;
    println!("Read {input}: {} section(s)", r.source_sections.len());
    let devices: Vec<String> = r
        .imported
        .devices
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    let tags: Vec<String> = r
        .imported
        .tags
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    println!(
        "Devices: {}",
        if devices.is_empty() {
            "none".into()
        } else {
            devices.join(", ")
        }
    );
    println!(
        "Tags: {} ({})",
        r.imported.tag_total(),
        if tags.is_empty() {
            "none".into()
        } else {
            tags.join(", ")
        }
    );
    println!(
        "Alarms: {} critical, {} warning; {} tag(s) historised; {} scaled; {} screen(s)",
        r.imported.alarms_critical,
        r.imported.alarms_warning,
        r.imported.historised,
        r.imported.scaled,
        r.imported.screens
    );
    println!("Skipped: {}", r.skipped.len());
    for (reason, n) in r.skipped_by_reason() {
        println!("  {n:>6}  {}", reason.text());
    }
    println!("To review: {}", r.notes.len());
    for (kind, n) in r.notes_by_kind() {
        println!("  {n:>6}  {}", kind.text());
    }
    println!("Wrote {} and {}", output.display(), report_path.display());

    if plan {
        let app_config = crate::config::load_config(&config_path).unwrap_or_else(|e| {
            eprintln!("Config error: {e}");
            std::process::exit(1);
        });
        let storage = crate::storage::Storage::new_with_key(
            &app_config.db_path,
            app_config.db_encryption_key.as_deref(),
        )
        .unwrap_or_else(|e| {
            eprintln!("DB error: {e}");
            std::process::exit(1);
        });
        match crate::project_yaml::plan_import(
            &storage,
            &conversion.doc,
            crate::project_yaml::Mode::Merge,
        )
        .await
        {
            Ok(p) => {
                print!("{}", p.render());
                println!("Dry run: nothing was written.");
            }
            Err(e) => {
                eprintln!("Plan failed: {e:#}");
                std::process::exit(1);
            }
        }
    }
    println!(
        "Next: voltrus project import {} --dry-run, then without --dry-run",
        output.display()
    );
    true
}

fn default_report_path(output: &Path) -> PathBuf {
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "intouch-project".into());
    output.with_file_name(format!("{stem}-report.md"))
}
