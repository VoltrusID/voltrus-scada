//! Studio end to end with the real server (docs/studio.md). Opt-in: runs
//! when `VOLTRUS_STUDIO_SERVER` names a `voltrus` binary.
//!
//! A project folder written by hand (as a teammate's commit would be) is
//! opened: its runtime starts with *Simulate devices*, signs in with its
//! own admin account, serves simulated values that cross the tag's alarm
//! limit, and saves back to the files in their canonical form (a second
//! save changes nothing, so git stays clean). A second runtime stands in
//! for the plant server: the project is deployed to it with a dry-run plan
//! first, then applied after the target's project is kept as a snapshot,
//! and the target then runs the project (the plan of the same document is
//! empty).
//!
//! A project generated from a manual (Spec → SCADA, a recorded
//! `POST /v1/scada/generate` answer) goes through a new project's dry run
//! and imports into it, as the From manuals page does it.
//!
//!   VOLTRUS_STUDIO_SERVER=target/release/voltrus \
//!   cargo test -p voltrus-scada-native --test studio_live -- --nocapture

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use voltrus_scada_native::api::VoltrusApi;
use voltrus_scada_native::api::studio::{Action, Mode};
use voltrus_scada_native::kb;
use voltrus_scada_native::station;
use voltrus_scada_native::studio::{self, Project, Runtime};

/// One test at a time: a new project's runtime takes the first free port
/// from 3100 when it is prepared, but binds it only when it starts, so two
/// tests preparing at once can pick the same port and one runtime never
/// answers.
static RUNTIMES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("voltrus-studio-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A small tank project, written by hand.
fn write_project(root: &Path) {
    let project = Project::create(root).expect("a new project");
    let devices = project.root.join("devices").join("modbus");
    std::fs::create_dir_all(&devices).unwrap();
    std::fs::write(
        devices.join("tank.yaml"),
        "id: tank\nname: Tank 1\nip: 10.0.0.50\nport: 502\nunit_id: 1\ninterval_ms: 500\n\
         registers:\n\
         - {name: level, address: 0, register_type: float32, register_area: holding}\n\
         - {name: pump_run, address: 0, register_type: uint16, register_area: coil}\n",
    )
    .unwrap();
    let tags = project.root.join("tags");
    std::fs::create_dir_all(&tags).unwrap();
    std::fs::write(
        tags.join("tank.yaml"),
        "- {key: level, device: tank, name: Tank level, unit: '%', min: 0.0, max: 100.0, \
           source_type: modbus, alarm: {warn: 80.0, crit: 90.0, action: 'Start the standby pump'}}\n\
         - {key: pump_run, device: tank, name: Pump running, min: 0.0, max: 1.0, source_type: modbus}\n",
    )
    .unwrap();
}

/// Wait for the runtime in `project` to answer, then sign in with its
/// account.
async fn sign_in(project: &Project) -> VoltrusApi {
    let since = Instant::now();
    loop {
        if let Ok(credential) = station::load(&project.runtime_dir()) {
            let mut api = VoltrusApi::new(&credential.url);
            if let Ok(login) = api.login(&credential.username, &credential.password).await {
                assert_eq!(login.role, "admin", "the runtime's account administers it");
                return api;
            }
        }
        assert!(
            since.elapsed() < Duration::from_secs(60),
            "the runtime in {} did not answer",
            project.runtime_dir().display()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_runs_simulated_saves_to_files_and_deploys_with_a_plan() {
    let Some(server) = std::env::var_os(studio::SERVER_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {} to a voltrus binary", studio::SERVER_ENV);
        return;
    };
    let _one_at_a_time = RUNTIMES.lock().await;
    let root = scratch("plant");
    write_project(&root);
    let project = Project::open(&root).unwrap();

    // Open: the runtime is made, the files loaded, simulation on.
    let prepared = studio::prepare(&server, &project, true).expect("prepare");
    assert!(prepared.loaded && prepared.backup.is_none());
    let mut runtime = Runtime::spawn(&server, &project).expect("the runtime starts");
    let local = sign_in(&project).await;

    // Simulated values move and reach the warning limit.
    let since = Instant::now();
    let (mut levels, mut pump) = (Vec::new(), Vec::new());
    while since.elapsed() < Duration::from_secs(40) {
        let data: serde_json::Value = local.get_json("/api/v1/data").await.unwrap();
        for tag in data.as_array().unwrap() {
            let value = tag["value"].as_f64();
            match (tag["key"].as_str(), value) {
                (Some("level"), Some(v)) => levels.push((v, tag["status"].clone())),
                (Some("pump_run"), Some(v)) => pump.push(v),
                _ => {}
            }
        }
        if levels.iter().any(|(v, _)| *v >= 80.0) && levels.len() > 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(levels.len() > 3, "the level was simulated: {levels:?}");
    assert!(
        levels.iter().all(|(v, _)| (0.0..=100.0).contains(v)),
        "{levels:?}"
    );
    assert!(
        levels
            .iter()
            .any(|(v, status)| *v >= 80.0 && status != "normal"),
        "the level crossed its warning limit: {levels:?}"
    );
    assert!(pump.iter().all(|v| *v == 0.0 || *v == 1.0), "{pump:?}");

    // Save: the files take the canonical form once; a second save is a
    // no-op, the manifest's time stamp included.
    let first = studio::save(&server, &project).expect("save");
    assert!(
        first.changed,
        "hand-written files are rewritten canonically"
    );
    let manifest = std::fs::read_to_string(root.join(studio::MANIFEST)).unwrap();
    let again = studio::save(&server, &project).expect("save again");
    assert!(!again.changed);
    assert_eq!(
        std::fs::read_to_string(root.join(studio::MANIFEST)).unwrap(),
        manifest,
        "a save without edits leaves the manifest alone"
    );
    assert!(!project.files_changed());
    let config = std::fs::read_to_string(project.config_path()).unwrap();
    assert!(studio::simulation_on(&config));
    assert!(config.contains("project_dir:"), "{config}");
    // The operator action survives the database and the export.
    let tags = std::fs::read_to_string(root.join("tags/tank.yaml")).unwrap();
    assert!(tags.contains("action: Start the standby pump"), "{tags}");
    // The runtime serves the playbook's naming rule (the rename wizard's target).
    let naming: serde_json::Value = local
        .get_json("/api/v1/settings/naming-convention")
        .await
        .unwrap();
    assert_eq!(naming["playbook"]["applies_to"], "key", "{naming}");
    assert!(
        naming["playbook"]["pattern"]
            .as_str()
            .is_some_and(|p| !p.is_empty())
    );
    let files = std::fs::read_to_string(root.join("devices/modbus/tank.yaml")).unwrap();
    assert!(
        !files.contains("simulat"),
        "simulation never reaches the files: {files}"
    );

    // Inspections: the starter playbook is read; the deadband fix goes
    // through the runtime and the files; a suppression needs its reason.
    let inspection = studio::inspect(&server, &project).expect("inspect");
    let rules: Vec<(&str, &str)> = inspection
        .findings
        .iter()
        .map(|f| (f.rule.as_str(), f.at.as_str()))
        .collect();
    assert!(
        rules.contains(&("alarm-deadband-zero", "tags[tank/level]")),
        "{rules:?}"
    );
    assert!(rules.contains(&("modbus-word-order", "modbus_devices[tank]")));
    assert!(
        !rules.iter().any(|(rule, _)| rule.starts_with("playbook")),
        "the starter playbook reads: {rules:?}"
    );
    assert!(
        !rules.contains(&("alarm-no-action-text", "tags[tank/level]")),
        "level has its action: {rules:?}"
    );
    let fix = inspection
        .findings
        .iter()
        .find(|f| f.rule == "alarm-deadband-zero")
        .and_then(|f| f.fix.clone())
        .expect("a deadband fix");
    let fixed = local
        .import_project(fix.document(), Mode::Merge, false, false)
        .await
        .expect("the fix imports");
    assert_eq!(fixed.totals.update, 1, "{}", fixed.summary());
    assert!(studio::save(&server, &project).unwrap().changed);
    let tags = std::fs::read_to_string(root.join("tags/tank.yaml")).unwrap();
    assert!(tags.contains("deadband: 1.0"), "{tags}");
    studio::suppress(
        &project,
        "modbus-word-order",
        "modbus_devices[tank]",
        "Confirmed on the bench",
    )
    .unwrap();
    let after = studio::inspect(&server, &project).unwrap();
    assert!(
        !after
            .findings
            .iter()
            .any(|f| f.rule == "alarm-deadband-zero" && f.at == "tags[tank/level]")
    );
    assert!(!after.findings.iter().any(|f| f.rule == "modbus-word-order"));
    assert_eq!(after.suppressed, 1);
    assert!(!project.files_changed(), "the playbook is not project data");

    // The plant server: another runtime, empty.
    let target_root = scratch("target");
    let target_project = Project::create(&target_root).unwrap();
    studio::prepare(&server, &target_project, false).expect("prepare the target");
    let mut target_runtime = Runtime::spawn(&server, &target_project).expect("target starts");
    let target_api = sign_in(&target_project).await;
    let target_url = target_api.base.clone();
    let target_credential = station::load(&target_project.runtime_dir()).unwrap();

    // Deploy: the plan first, as the Project page asks for it.
    let yaml = local.project_yaml().await.unwrap();
    let mut remote = VoltrusApi::for_deploy(&target_url);
    remote
        .login(&target_credential.username, &target_credential.password)
        .await
        .unwrap();
    let plan = remote
        .import_project(yaml.clone(), Mode::Merge, true, false)
        .await
        .expect("the dry run");
    assert!(plan.dry_run);
    assert_eq!(plan.totals.create, 3, "{}", plan.summary());
    assert!(plan.changes.iter().all(|c| c.action == Action::Create));
    assert!(
        plan.changes
            .iter()
            .any(|c| c.section == "tags" && c.key == "tank/level")
    );

    // Apply: the target's project is kept first.
    let snapshot = studio::snapshot_path(&project, &target_url);
    std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    std::fs::write(&snapshot, remote.project_yaml().await.unwrap()).unwrap();
    let applied = remote
        .import_project(yaml.clone(), Mode::Merge, false, false)
        .await
        .expect("the import");
    assert!(!applied.dry_run);
    assert_eq!(applied.totals.create, 3);
    assert_eq!(studio::last_snapshot(&project, &target_url), Some(snapshot));

    // The target runs the project now: the same document plans nothing.
    let after = remote
        .import_project(yaml, Mode::Merge, true, false)
        .await
        .unwrap();
    assert!(!after.has_changes(), "{:?}", after.changes);

    // An invalid project is refused with its errors, nothing written.
    let refused = remote
        .import_project(
            "format: voltrus-project/1\ntags:\n- {key: x, device: tank, bogus: 1}\n".into(),
            Mode::Merge,
            true,
            false,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("bogus"), "{refused}");

    target_runtime.stop();
    runtime.stop();
    assert!(runtime.exited().is_none(), "stopped means gone");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&target_root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_generated_from_a_manual_passes_the_dry_run_and_imports() {
    let Some(server) = std::env::var_os(studio::SERVER_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {} to a voltrus binary", studio::SERVER_ENV);
        return;
    };
    let _one_at_a_time = RUNTIMES.lock().await;
    let generated =
        kb::parse_generated(include_str!("fixtures/manuals/generate-pm3200.json")).unwrap();
    let proposal = kb::proposal(&generated.site_yaml).unwrap();
    let root = scratch("manuals");
    let project = Project::create(&root).unwrap();
    studio::prepare(&server, &project, true).expect("prepare");
    let mut runtime = Runtime::spawn(&server, &project).expect("the runtime starts");
    let local = sign_in(&project).await;

    // The dry run: what the review showed is what the runtime would create.
    let plan = local
        .import_project(generated.site_yaml.clone(), Mode::Merge, true, false)
        .await
        .expect("the generated project passes the dry run");
    assert!(plan.dry_run);
    assert_eq!(
        plan.totals.update + plan.totals.delete,
        0,
        "{}",
        plan.summary()
    );
    let created = |section: &str| {
        plan.changes
            .iter()
            .filter(|c| c.section == section && c.action == Action::Create)
            .count()
    };
    assert_eq!(
        created("modbus_devices"),
        proposal.devices.len(),
        "{:?}",
        plan.changes
    );
    assert_eq!(created("tags"), proposal.tags.len());
    assert_eq!(created("screens"), proposal.screens.len());
    assert!(
        plan.changes
            .iter()
            .any(|c| c.section == "tags" && c.key == "mdp_1/voltage_l1n")
    );

    // The import, then the files and the citations kept with them.
    let applied = local
        .import_project(generated.site_yaml.clone(), Mode::Merge, false, false)
        .await
        .expect("the import");
    assert_eq!(
        applied.totals.create,
        plan.totals.create,
        "{}",
        applied.summary()
    );
    let kept = kb::save_generation(&project.root, &generated.generation_json).unwrap();
    assert!(studio::save(&server, &project).unwrap().changed);
    let device = std::fs::read_to_string(root.join("devices/modbus/mdp_1.yaml")).unwrap();
    assert!(device.contains("10.0.3.11"), "{device}");
    let tags = std::fs::read_to_string(root.join("tags/mdp_1.yaml")).unwrap();
    assert!(tags.contains("voltage_l1n"), "{tags}");
    let citations: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap();
    assert_eq!(citations["registers"][0]["page"], 61);
    // The citations file is not project data: reopening loads nothing.
    assert!(!project.files_changed());

    // Imported means the runtime runs it: the same document creates nothing.
    let again = local
        .import_project(generated.site_yaml, Mode::Merge, true, false)
        .await
        .unwrap();
    assert_eq!(again.totals.create, 0, "{}", again.summary());

    runtime.stop();
    let _ = std::fs::remove_dir_all(&root);
}
