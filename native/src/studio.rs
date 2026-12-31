//! Studio (docs/studio.md): a project folder on the engineer's computer and
//! the runtime that serves it while it is open. No UI, so it can be tested
//! on its own.
//!
//! - [`Project`]: the folder. Its `voltrus-project/1` files are the source of
//!   truth; `.voltrus/` beside them is the runtime's cache (config,
//!   database, logs, `station.toml`), never committed.
//! - [`prepare`]: before the runtime starts: `voltrus station init
//!   --engineering` in `.voltrus/`, the *Simulate devices* switch in its
//!   config, and the files loaded into the database when they changed since
//!   the runtime last loaded or wrote them (after a backup of what it held).
//! - [`Runtime`]: `voltrus service run --dir .voltrus` as a child process;
//!   stopped when dropped.
//! - [`save`]: the runtime written back to the files (`voltrus project
//!   export`), without touching `project.yaml` when only its time stamp
//!   would change.
//! - [`snapshot_path`]: where a deploy keeps the target's project before it
//!   changes it.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The runtime's directory inside a project.
pub const RUNTIME_DIR: &str = ".voltrus";
/// The project's manifest.
pub const MANIFEST: &str = "project.yaml";
/// The fingerprint of the files the runtime last loaded or wrote.
pub const FINGERPRINT: &str = "files.fingerprint";
/// The runtime's server config, written by `station init`.
pub const CONFIG: &str = "config.yaml";
/// Overrides the server binary Studio runs (development, CI); by default the
/// one beside the console ([`crate::station::bundled_server`]).
pub const SERVER_ENV: &str = "VOLTRUS_STUDIO_SERVER";
/// The running runtime's process id, while the console runs it.
pub const PID_FILE: &str = "runtime.pid";
/// The config key of *Simulate devices*.
const SIMULATE_KEY: &str = "simulate_devices";
const NEW_MANIFEST: &str = "# A Voltrus SCADA project (docs/project-format.md).\n\
                            # Open this folder in Voltrus SCADA Studio, or import it with\n\
                            # `voltrus project import <folder>`.\n\
                            format: voltrus-project/1\n";
const GITIGNORE_LINE: &str = ".voltrus/";
/// The project's playbook folder: the alarm philosophy, the naming rule and
/// the suppressed inspections (the server's `project_yaml::inspect`).
pub const PLAYBOOK_DIR: &str = "playbook";
pub const SUPPRESSIONS_FILE: &str = "inspections.yaml";
/// What a new project's playbook starts with: the same text as the server's
/// `inspect::STARTER_*` (the Studio end-to-end test has the server read it).
const STARTER_PLAYBOOK: [(&str, &str); 3] = [
    (
        "alarm-philosophy.yaml",
        "# Alarm philosophy (ISA-18.2), read by the project inspections.\n\
         # See https://forum.voltrus.id for the playbook behind each number.\n\
         default_deadband_pct: 1.0     # deadband a fix gives an analog alarm, % of span\n\
         chatter_on_delay_secs: 10     # on-delay a fix gives a chattering alarm\n\
         max_critical_pct: 20.0        # most alarm limits that may be critical\n\
         min_limits_for_share: 5\n\
         standing_hours: 24            # active longer than this: a standing alarm\n",
    ),
    (
        "tag-naming.yaml",
        "# Tag naming rule, read by the project inspections (and the rename wizard).\n\
         # A regular expression each tag key (applies_to: key) or display name\n\
         # (applies_to: name; the rename wizard's target) matches in full.\n\
         applies_to: key\n\
         pattern: '[a-z][a-z0-9]*(_[a-z0-9]+)*'\n\
         description: lower case words joined by underscores, e.g. t101_level\n",
    ),
    (
        SUPPRESSIONS_FILE,
        "# Inspections switched off on purpose, each with its reason.\n\
         # - {rule: modbus-word-order, at: 'modbus_devices[plc1]', reason: 'Word order confirmed on site, 2026-12-06'}\n\
         suppress: []\n",
    ),
];

/// The server Studio runs: [`SERVER_ENV`], else the one beside the console.
pub fn server() -> Option<PathBuf> {
    std::env::var_os(SERVER_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(crate::station::bundled_server)
}

/// A project folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub root: PathBuf,
}

impl Project {
    /// The project in `root`, which must hold a `project.yaml`.
    pub fn open(root: &Path) -> Result<Self, String> {
        let root = std::path::absolute(root)
            .map_err(|error| format!("Cannot resolve {}: {error}", root.display()))?;
        if !root.join(MANIFEST).is_file() {
            return Err(format!(
                "{} is not a Voltrus project: it has no {MANIFEST}. Use New project to start one there.",
                root.display()
            ));
        }
        Ok(Self { root })
    }

    /// Start a project in `root` (created if missing): a `project.yaml` and
    /// a `.gitignore` that leaves the runtime out. Refused where a project
    /// already is.
    pub fn create(root: &Path) -> Result<Self, String> {
        let root = std::path::absolute(root)
            .map_err(|error| format!("Cannot resolve {}: {error}", root.display()))?;
        let manifest = root.join(MANIFEST);
        if manifest.exists() {
            return Err(format!(
                "{} already holds a project; open it instead.",
                root.display()
            ));
        }
        std::fs::create_dir_all(&root)
            .map_err(|error| format!("Cannot create {}: {error}", root.display()))?;
        std::fs::write(&manifest, NEW_MANIFEST)
            .map_err(|error| format!("Cannot write {}: {error}", manifest.display()))?;
        // The project template: an ISA-18.2 starter philosophy and naming rule.
        let playbook = root.join(PLAYBOOK_DIR);
        std::fs::create_dir_all(&playbook)
            .map_err(|error| format!("Cannot create {}: {error}", playbook.display()))?;
        for (name, text) in STARTER_PLAYBOOK {
            let file = playbook.join(name);
            if !file.exists() {
                std::fs::write(&file, text)
                    .map_err(|error| format!("Cannot write {}: {error}", file.display()))?;
            }
        }
        let gitignore = root.join(".gitignore");
        let existing = std::fs::read_to_string(&gitignore).unwrap_or_default();
        if !existing.lines().any(|line| {
            let line = line.trim();
            line == GITIGNORE_LINE || line == RUNTIME_DIR || line == "/.voltrus/"
        }) {
            let mut text = existing;
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("# Voltrus SCADA Studio's runtime (database, logs, credential)\n");
            text.push_str(GITIGNORE_LINE);
            text.push('\n');
            std::fs::write(&gitignore, text)
                .map_err(|error| format!("Cannot write {}: {error}", gitignore.display()))?;
        }
        Ok(Self { root })
    }

    /// The folder's name, for titles.
    pub fn name(&self) -> String {
        self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join(RUNTIME_DIR)
    }

    pub fn config_path(&self) -> PathBuf {
        self.runtime_dir().join(CONFIG)
    }

    /// A fingerprint of the project's YAML files (paths and contents, the
    /// manifest's `generated_at` line left out); hidden folders (`.voltrus`,
    /// `.git`) are not read.
    pub fn fingerprint(&self) -> std::io::Result<u64> {
        let mut files = Vec::new();
        yaml_files(&self.root, &self.root, &mut files)?;
        files.sort();
        let mut hash = Fnv::new();
        for relative in files {
            let text = std::fs::read_to_string(self.root.join(&relative))?;
            hash.write(relative.to_string_lossy().replace('\\', "/").as_bytes());
            hash.write(&[0]);
            for line in text.lines() {
                if !line.starts_with("generated_at:") {
                    hash.write(line.as_bytes());
                    hash.write(b"\n");
                }
            }
            hash.write(&[0]);
        }
        Ok(hash.finish())
    }

    /// The fingerprint the runtime last loaded or wrote, if any.
    pub fn stored_fingerprint(&self) -> Option<u64> {
        let text = std::fs::read_to_string(self.runtime_dir().join(FINGERPRINT)).ok()?;
        u64::from_str_radix(text.trim(), 16).ok()
    }

    fn store_fingerprint(&self, value: u64) -> Result<(), String> {
        let path = self.runtime_dir().join(FINGERPRINT);
        std::fs::write(&path, format!("{value:016x}\n"))
            .map_err(|error| format!("Cannot write {}: {error}", path.display()))
    }

    /// Whether the files differ from what the runtime last loaded or wrote
    /// (a `git pull`, a hand edit), or the runtime never loaded them.
    pub fn files_changed(&self) -> bool {
        match (self.fingerprint(), self.stored_fingerprint()) {
            (Ok(now), Some(stored)) => now != stored,
            _ => true,
        }
    }
}

/// The YAML files below `dir`, relative to `root`, skipping hidden entries.
fn yaml_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.')
            || (dir == root && name.to_string_lossy() == PLAYBOOK_DIR)
        {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            yaml_files(root, &path, out)?;
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext == "yaml" || ext == "yml")
            && let Ok(relative) = path.strip_prefix(root)
        {
            out.push(relative.to_owned());
        }
    }
    Ok(())
}

/// FNV-1a, 64 bits: stable across builds and platforms, unlike std's hasher.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// `config.yaml`'s text with the top-level `key` set to `value` (an
/// existing line replaced, else one added) or removed (`None`).
pub fn with_line(config: &str, key: &str, value: Option<&str>) -> String {
    let prefix = format!("{key}:");
    let mut out = String::new();
    let mut set = false;
    for line in config.lines() {
        if line.starts_with(&prefix) {
            if let (Some(value), false) = (value, set) {
                out.push_str(&format!("{key}: {value}\n"));
                set = true;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if let (Some(value), false) = (value, set) {
        out.push_str(&format!("{key}: {value}\n"));
    }
    out
}

/// The value of the top-level `key` in `config.yaml`'s text, unquoted.
pub fn config_value<'a>(config: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}:");
    config
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(|value| value.trim().trim_matches(|c| c == '"' || c == '\''))
}

/// `config.yaml`'s text with *Simulate devices* set to `on`.
pub fn with_simulation(config: &str, on: bool) -> String {
    with_line(config, SIMULATE_KEY, on.then_some("true"))
}

/// The first port a new project's runtime tries (servers default to 3000).
pub const FIRST_PORT: u16 = 3100;

/// Nothing listens on 127.0.0.1:`port` and it can be bound.
fn port_free(port: u16) -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err()
        && std::net::TcpListener::bind(address).is_ok()
}

fn free_port(from: u16) -> Option<u16> {
    (from..from.saturating_add(200)).find(|&port| port_free(port))
}

/// An existing runtime config made fit to start here: the database is the
/// one beside it (the folder may have moved since `station init` wrote an
/// absolute path), and its port is free (another project's runtime may
/// hold it; `station init` then writes the new address to `station.toml`).
fn repair_config(config: &str, database: &Path) -> String {
    let mut text = config.to_owned();
    let database = database.to_string_lossy();
    if config_value(&text, "db_path") != Some(database.as_ref()) {
        let quoted = serde_json::to_string(database.as_ref()).unwrap_or_default();
        text = with_line(&text, "db_path", Some(&quoted));
    }
    let port = config_value(&text, "server_port").and_then(|port| port.parse::<u16>().ok());
    if port.is_none_or(|port| !port_free(port))
        && let Some(free) = free_port(FIRST_PORT)
    {
        text = with_line(&text, "server_port", Some(&free.to_string()));
    }
    text
}

/// Whether `config.yaml`'s text has *Simulate devices* on.
pub fn simulation_on(config: &str) -> bool {
    config.lines().any(|line| {
        line.trim_start()
            .strip_prefix(&format!("{SIMULATE_KEY}:"))
            .is_some_and(|value| value.trim() == "true")
    })
}

/// Whether process `pid` is the runtime of the project in `dir`.
#[cfg(unix)]
fn is_runtime(pid: i32, dir: &Path) -> bool {
    if crate::sandbox::active() {
        // Neither `ps` nor a signal to it is allowed there; the runtime stops
        // by itself once the console that started it is gone.
        return false;
    }
    let command = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    command.contains("service run") && command.contains(&*dir.to_string_lossy())
}

/// Stop a runtime of this project that outlived the console that started it
/// (the console was killed or crashed): its `runtime.pid` names a process
/// that is still this project's `voltrus service run`. Unix only; elsewhere
/// the port check of [`repair_config`] keeps the new runtime apart.
fn stop_stale(dir: &Path) {
    let pid_file = dir.join(PID_FILE);
    let Some(pid) = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
    else {
        return;
    };
    #[cfg(unix)]
    {
        if is_runtime(pid, dir) {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            let since = Instant::now();
            while since.elapsed() < STOP_GRACE && unsafe { libc::kill(pid, 0) } == 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = std::fs::remove_file(pid_file);
}

/// What [`prepare`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The files were loaded into the runtime.
    pub loaded: bool,
    /// Where the runtime's previous state was saved before loading them.
    pub backup: Option<PathBuf>,
}

/// The most of a failed command's output shown.
const OUTPUT_LIMIT: usize = 1200;

/// The longest a `voltrus` command Studio waits for may run before it is
/// stopped (loading a large project, an inspection): nothing waits forever.
pub const COMMAND_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The longest saving the project to its files may take; closing the
/// project waits for it.
pub const SAVE_LIMIT: Duration = Duration::from_secs(90);
/// How long a finished command's output may take to arrive once it exited
/// (a process it started may hold its pipes open).
const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// Stops what Studio waits for (a command, the runtime's grace period):
/// the console's *Force close*. Clones share the flag.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a command printed and how it ended.
struct Finished {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// A pipe read to its end on a thread of its own, so a command that writes
/// a lot never blocks on a full pipe.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut out);
        }
        let _ = sender.send(out);
    });
    receiver
}

/// Run `server` with `args`, at most `limit` long and until `cancel`: past
/// either the command is killed and the answer says why.
fn execute(
    server: &Path,
    args: &[OsString],
    limit: Duration,
    cancel: Option<&Cancel>,
) -> Result<Finished, String> {
    let shown: Vec<String> = args
        .iter()
        .take(2)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let shown = format!("voltrus {}", shown.join(" "));
    let mut command = Command::new(server);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut command);
    hears_signals(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not run {}: {error}", server.display()))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let since = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{shown} could not be waited for: {error}"));
            }
        }
        let stopped = if cancel.is_some_and(Cancel::is_cancelled) {
            Some(format!("{shown} was stopped"))
        } else if since.elapsed() >= limit {
            Some(format!(
                "{shown} did not finish in {} s and was stopped",
                limit.as_secs()
            ))
        } else {
            None
        };
        if let Some(stopped) = stopped {
            let _ = child.kill();
            let _ = child.wait();
            return Err(stopped);
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    Ok(Finished {
        status,
        stdout: stdout.recv_timeout(OUTPUT_GRACE).unwrap_or_default(),
        stderr: stderr.recv_timeout(OUTPUT_GRACE).unwrap_or_default(),
    })
}

#[cfg(windows)]
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: no console window flashes up.
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

/// Let the command hear signals. The console starts it on a background
/// thread, which macOS (GCD) runs with every signal blocked; a child
/// inherits that, so the runtime never saw SIGTERM: closing a project
/// waited out the grace period and killed it instead of letting it save.
#[cfg(unix)]
fn hears_signals(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Between fork and exec: only async-signal-safe calls.
    unsafe {
        command.pre_exec(|| {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn hears_signals(_: &mut Command) {}

/// Run `voltrus <args>`, at most [`COMMAND_LIMIT`] long; why it failed is
/// its last output.
fn run(server: &Path, args: Vec<OsString>) -> Result<String, String> {
    run_within(server, args, COMMAND_LIMIT, None)
}

/// Run `voltrus <args>`, at most `limit` long and until `cancel`.
fn run_within(
    server: &Path,
    args: Vec<OsString>,
    limit: Duration,
    cancel: Option<&Cancel>,
) -> Result<String, String> {
    let shown: Vec<String> = args
        .iter()
        .take(3)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let output = execute(server, &args, limit, cancel)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    let mut start = said.len().saturating_sub(OUTPUT_LIMIT);
    while !said.is_char_boundary(start) {
        start += 1;
    }
    Err(format!(
        "voltrus {} failed ({}): {}",
        shown.join(" "),
        output.status,
        &said[start..]
    ))
}

fn os(parts: &[&dyn AsRef<std::ffi::OsStr>]) -> Vec<OsString> {
    parts.iter().map(|part| part.as_ref().to_owned()).collect()
}

/// A UTC time stamp for file names: `20261206-143005`.
pub fn stamp() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Make the project's runtime ready to start, blocking (run it off the UI
/// thread): `station init --engineering` in `.voltrus/` (idempotent; the
/// runtime's account is an admin of that runtime), *Simulate devices* set
/// to `simulate`, and the files loaded with `--mode replace` when they
/// changed since the runtime last loaded or wrote them. A database that
/// held anything is first exported to `.voltrus/backups/<time>.yaml`.
/// The runtime must not be running.
pub fn prepare(server: &Path, project: &Project, simulate: bool) -> Result<Prepared, String> {
    let dir = project.runtime_dir();
    let database = dir.join("data.db");
    let had_database = database.is_file();
    stop_stale(&dir);
    let config_path = project.config_path();
    if let Ok(config) = std::fs::read_to_string(&config_path) {
        let repaired = repair_config(&config, &database);
        if repaired != config {
            std::fs::write(&config_path, repaired)
                .map_err(|error| format!("Cannot write {}: {error}", config_path.display()))?;
        }
    }
    let first_port = FIRST_PORT.to_string();
    run(
        server,
        os(&[
            &"station",
            &"init",
            &"--dir",
            &dir,
            &"--port",
            &first_port,
            &"--engineering",
        ]),
    )?;
    let config = std::fs::read_to_string(&config_path)
        .map_err(|error| format!("Cannot read {}: {error}", config_path.display()))?;
    // The runtime reads the project's playbook (the rename wizard's target).
    let root = serde_json::to_string(&project.root.to_string_lossy()).unwrap_or_default();
    let wanted = with_line(
        &with_simulation(&config, simulate),
        "project_dir",
        Some(&root),
    );
    if wanted != config {
        std::fs::write(&config_path, wanted)
            .map_err(|error| format!("Cannot write {}: {error}", config_path.display()))?;
    }
    if !project.files_changed() {
        return Ok(Prepared {
            loaded: false,
            backup: None,
        });
    }
    let backup = if had_database {
        let backups = dir.join("backups");
        std::fs::create_dir_all(&backups)
            .map_err(|error| format!("Cannot create {}: {error}", backups.display()))?;
        let file = backups.join(format!("{}.yaml", stamp()));
        run(
            server,
            os(&[&"project", &"export", &file, &"--config", &config_path]),
        )?;
        Some(file)
    } else {
        None
    };
    let fingerprint = project
        .fingerprint()
        .map_err(|error| format!("Cannot read the project files: {error}"))?;
    run(
        server,
        os(&[
            &"project",
            &"import",
            &project.root,
            &"--config",
            &config_path,
            &"--mode",
            &"replace",
        ]),
    )?;
    project.store_fingerprint(fingerprint)?;
    Ok(Prepared {
        loaded: true,
        backup,
    })
}

/// One finding of `voltrus project inspect` (the server's
/// `project_yaml::inspect::Finding`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Finding {
    pub rule: String,
    pub severity: String,
    pub at: String,
    pub message: String,
    #[serde(default)]
    pub fix: Option<Fix>,
}

/// A finding's quick fix: `entity` replaces the entity of `section`, and
/// each of `more` the entity of its own section.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Fix {
    pub label: String,
    pub section: String,
    pub entity: serde_json::Value,
    #[serde(default)]
    pub more: Vec<FixPart>,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct FixPart {
    pub section: String,
    pub entity: serde_json::Value,
}

impl Fix {
    /// The fix as one project document for an import in merge mode (JSON is
    /// YAML).
    pub fn document(&self) -> String {
        let mut doc = serde_json::Map::new();
        doc.insert("format".into(), "voltrus-project/1".into());
        let parts = std::iter::once((&self.section, &self.entity))
            .chain(self.more.iter().map(|part| (&part.section, &part.entity)));
        for (section, entity) in parts {
            let list = doc
                .entry(section.clone())
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if let Some(list) = list.as_array_mut() {
                list.push(entity.clone());
            }
        }
        serde_json::Value::Object(doc).to_string()
    }
}

/// What `voltrus project inspect --json` answered.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct Inspection {
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub suppressed: usize,
}

impl Inspection {
    pub fn count(&self, severity: &str) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    }
}

/// Inspect the project's files with its playbook and its runtime's facts
/// (`voltrus project inspect <root> --config .voltrus/config.yaml --json`),
/// blocking.
pub fn inspect(server: &Path, project: &Project) -> Result<Inspection, String> {
    let mut args = os(&[&"project", &"inspect", &project.root, &"--json"]);
    if project.config_path().is_file() {
        args.extend(os(&[&"--config", &project.config_path()]));
    }
    let out = run(server, args)?;
    let json = out
        .lines()
        .rev()
        .find(|line| line.starts_with('{'))
        .unwrap_or("{}");
    serde_json::from_str(json)
        .map_err(|error| format!("The inspection's answer is unreadable: {error}"))
}

/// Suppress `rule` at `at` with `reason` in `playbook/inspections.yaml`
/// (created when missing). A reason is required.
pub fn suppress(project: &Project, rule: &str, at: &str, reason: &str) -> Result<(), String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("A suppression needs a reason.".into());
    }
    let dir = project.root.join(PLAYBOOK_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Cannot create {}: {error}", dir.display()))?;
    let path = dir.join(SUPPRESSIONS_FILE);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut text: String = existing
        .lines()
        .map(|line| {
            if line.trim() == "suppress: []" {
                "suppress:"
            } else {
                line
            }
        })
        .flat_map(|line| [line, "\n"])
        .collect();
    if !text.lines().any(|line| line.trim() == "suppress:") {
        text.push_str("suppress:\n");
    }
    // A JSON flow mapping is YAML, with every string quoted.
    let entry = serde_json::json!({"rule": rule, "at": at, "reason": reason});
    text.push_str(&format!("- {entry}\n"));
    std::fs::write(&path, text).map_err(|error| format!("Cannot write {}: {error}", path.display()))
}

/// What [`save`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The files changed (the runtime held edits they did not have).
    pub changed: bool,
}

/// Write the runtime's project to the files, blocking: `voltrus project
/// export <root>` (one entity per file; files of entities that are gone
/// are replaced too). When nothing but the manifest's `generated_at` would
/// change, the manifest is left as it was, so a save without edits leaves
/// git clean. Runs while the runtime runs (SQLite reads alongside it).
/// At most [`SAVE_LIMIT`] long.
pub fn save(server: &Path, project: &Project) -> Result<Saved, String> {
    save_within(server, project, SAVE_LIMIT, None)
}

/// [`save`], at most `limit` long and until `cancel`.
pub fn save_within(
    server: &Path,
    project: &Project,
    limit: Duration,
    cancel: Option<&Cancel>,
) -> Result<Saved, String> {
    let before = project.fingerprint().ok();
    let manifest = project.root.join(MANIFEST);
    let old_manifest = std::fs::read_to_string(&manifest).ok();
    run_within(
        server,
        os(&[
            &"project",
            &"export",
            &project.root,
            &"--config",
            &project.config_path(),
        ]),
        limit,
        cancel,
    )?;
    let after = project
        .fingerprint()
        .map_err(|error| format!("Cannot read the project files: {error}"))?;
    if before == Some(after)
        && let Some(old) = old_manifest
    {
        let _ = std::fs::write(&manifest, old);
    }
    project.store_fingerprint(after)?;
    Ok(Saved {
        changed: before != Some(after),
    })
}

/// Where a deploy to `target` keeps the target's project before changing
/// it: `.voltrus/deploys/<host>/<time>.yaml`.
pub fn snapshot_path(project: &Project, target: &str) -> PathBuf {
    let host: String = target
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    project
        .runtime_dir()
        .join("deploys")
        .join(if host.is_empty() {
            "server".into()
        } else {
            host
        })
        .join(format!("{}.yaml", stamp()))
}

/// The newest snapshot kept for `target`, if any.
pub fn last_snapshot(project: &Project, target: &str) -> Option<PathBuf> {
    let dir = snapshot_path(project, target).parent()?.to_owned();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "yaml"))
        .collect();
    files.sort();
    files.pop()
}

/// The project's runtime: `voltrus service run --dir .voltrus` as a child
/// of the console, logging to `.voltrus/logs/voltrus.log`. Stopped (asked
/// to stop, then killed after a grace period) when dropped.
pub struct Runtime {
    child: Option<Child>,
    pid_file: Option<PathBuf>,
}

/// How long a stopping runtime gets to save and close before it is killed.
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(5);

impl Runtime {
    pub fn spawn(server: &Path, project: &Project) -> Result<Self, String> {
        let mut command = Command::new(server);
        command
            .args(os(&[&"service", &"run", &"--dir", &project.runtime_dir()]))
            // It stops by itself when this console is gone (src/service/mod.rs).
            .env("VOLTRUS_PARENT_PID", std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut command);
        hears_signals(&mut command);
        let child = command
            .spawn()
            .map_err(|error| format!("Could not start {}: {error}", server.display()))?;
        let pid_file = project.runtime_dir().join(PID_FILE);
        let _ = std::fs::write(&pid_file, child.id().to_string());
        Ok(Self {
            child: Some(child),
            pid_file: Some(pid_file),
        })
    }

    /// The runtime ended by itself: how.
    pub fn exited(&mut self) -> Option<String> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }

    /// Stop the runtime, blocking up to the grace period.
    pub fn stop(&mut self) {
        self.stop_within(None);
    }

    /// Stop the runtime, blocking up to the grace period or until `cancel`
    /// (then it is killed at once).
    pub fn stop_within(&mut self, cancel: Option<&Cancel>) {
        if let Some(pid_file) = self.pid_file.take() {
            let _ = std::fs::remove_file(pid_file);
        }
        let Some(mut child) = self.child.take() else {
            return;
        };
        #[cfg(unix)]
        {
            if let Ok(pid) = i32::try_from(child.id()) {
                // SIGTERM: the server stops accepting, saves and exits.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            let since = Instant::now();
            while since.elapsed() < STOP_GRACE && !cancel.is_some_and(Cancel::is_cancelled) {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(not(unix))]
        let _ = cancel;
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Runtime {
    /// The console quits: tell the runtime to stop (SIGTERM: it stops
    /// accepting, saves and exits by itself) and wait for it only until
    /// `deadline`. A runtime still saving then is left to finish on its
    /// own; its `runtime.pid` stays, so the next open of the project stops
    /// it if it has not ended ([`stop_stale`]). Not on Unix it is killed.
    /// Whether it ended in time.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        let Some(mut child) = self.child.take() else {
            return true;
        };
        #[cfg(unix)]
        {
            if let Ok(pid) = i32::try_from(child.id()) {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            loop {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    if let Some(pid_file) = self.pid_file.take() {
                        let _ = std::fs::remove_file(pid_file);
                    }
                    return true;
                }
                if Instant::now() >= deadline {
                    // Dropping a `Child` neither waits for nor kills it.
                    self.pid_file = None;
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = deadline;
            if let Some(pid_file) = self.pid_file.take() {
                let _ = std::fs::remove_file(pid_file);
            }
            let _ = child.kill();
            let _ = child.wait();
            true
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn sh() -> PathBuf {
        PathBuf::from("/bin/sh")
    }

    /// A runtime stand-in: `script` under /bin/sh, with its pid file.
    #[cfg(unix)]
    fn fake_runtime(script: &str) -> (Runtime, PathBuf, u32) {
        let dir = std::env::temp_dir().join(format!(
            "vt-stop-until-{}-{}",
            std::process::id(),
            script.len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let child = Command::new(sh()).args(["-c", script]).spawn().unwrap();
        let pid = child.id();
        let pid_file = dir.join(PID_FILE);
        std::fs::write(&pid_file, pid.to_string()).unwrap();
        // Let the shell set its trap before it is signalled.
        std::thread::sleep(Duration::from_millis(200));
        (
            Runtime {
                child: Some(child),
                pid_file: Some(pid_file.clone()),
            },
            pid_file,
            pid,
        )
    }

    #[cfg(unix)]
    #[test]
    fn quitting_stops_a_runtime_that_ends_on_sigterm_and_drops_its_pid_file() {
        let (mut runtime, pid_file, _) = fake_runtime("sleep 30");
        let since = Instant::now();
        assert!(runtime.stop_until(Instant::now() + Duration::from_secs(5)));
        assert!(
            since.elapsed() < Duration::from_secs(2),
            "{:?}",
            since.elapsed()
        );
        assert!(!pid_file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_runtime_started_from_a_thread_with_blocked_signals_still_hears_sigterm() {
        let status = std::thread::spawn(|| {
            unsafe {
                let mut all: libc::sigset_t = std::mem::zeroed();
                libc::sigfillset(&mut all);
                libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
            }
            let mut command = Command::new("/bin/sleep");
            command.arg("5");
            hears_signals(&mut command);
            let mut child = command.spawn().unwrap();
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            child.wait().unwrap()
        })
        .join()
        .unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[cfg(unix)]
    #[test]
    fn quitting_leaves_a_slow_runtime_at_the_deadline_with_its_pid_file() {
        let (mut runtime, pid_file, pid) = fake_runtime("trap '' TERM; sleep 30");
        let since = Instant::now();
        assert!(!runtime.stop_until(Instant::now() + Duration::from_millis(300)));
        let waited = since.elapsed();
        assert!(
            waited >= Duration::from_millis(250) && waited < Duration::from_millis(800),
            "{waited:?}"
        );
        // Left running for the next open's `stop_stale`; dropping the
        // handle does not wait for it.
        assert!(pid_file.exists());
        drop(runtime);
        assert!(since.elapsed() < Duration::from_secs(1));
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
        let _ = std::fs::remove_file(pid_file);
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_hangs_is_stopped_at_its_limit() {
        let since = Instant::now();
        let error = run_within(
            &sh(),
            os(&[&"-c", &"sleep 30"]),
            Duration::from_millis(300),
            None,
        )
        .unwrap_err();
        assert!(
            since.elapsed() < Duration::from_secs(5),
            "{:?}",
            since.elapsed()
        );
        assert!(error.contains("did not finish in 0 s"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_command_stops_at_once() {
        let cancel = Cancel::new();
        let stopper = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stopper.cancel();
        });
        let since = Instant::now();
        let error = run_within(
            &sh(),
            os(&[&"-c", &"sleep 30"]),
            Duration::from_secs(60),
            Some(&cancel),
        )
        .unwrap_err();
        assert!(
            since.elapsed() < Duration::from_secs(5),
            "{:?}",
            since.elapsed()
        );
        assert!(error.contains("was stopped"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_command_whose_child_keeps_its_output_open_still_finishes() {
        // The command exits; what it started holds stdout for 30 s more.
        let since = Instant::now();
        let out = run_within(
            &sh(),
            os(&[&"-c", &"sleep 30 & echo done"]),
            Duration::from_secs(60),
            None,
        )
        .unwrap();
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "{:?}",
            since.elapsed()
        );
        // Its output arrives if it can, else the command still finishes.
        assert!(out.is_empty() || out.trim() == "done", "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_command_says_why() {
        let error = run_within(
            &sh(),
            os(&[&"-c", &"echo broken >&2; exit 3"]),
            Duration::from_secs(10),
            None,
        )
        .unwrap_err();
        assert!(error.contains("broken"), "{error}");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "voltrus-native-studio-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_new_project_has_a_manifest_and_ignores_its_runtime() {
        let dir = scratch("create");
        let project = Project::create(&dir).unwrap();
        let manifest = std::fs::read_to_string(dir.join(MANIFEST)).unwrap();
        assert!(manifest.contains("format: voltrus-project/1"));
        let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(ignore.lines().any(|line| line == ".voltrus/"));
        assert_eq!(Project::open(&dir).unwrap(), project);
        assert!(Project::create(&dir).is_err(), "never over a project");

        // An existing .gitignore keeps its lines and gets ours once.
        let other = scratch("gitignore");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(".gitignore"), "target").unwrap();
        Project::create(&other).unwrap();
        let ignore = std::fs::read_to_string(other.join(".gitignore")).unwrap();
        assert!(ignore.starts_with("target\n"));
        assert_eq!(ignore.matches(".voltrus/").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_folder_without_a_manifest_is_not_a_project() {
        let dir = scratch("open");
        std::fs::create_dir_all(&dir).unwrap();
        let error = Project::open(&dir).unwrap_err();
        assert!(error.contains("no project.yaml"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fingerprint_follows_the_files_but_not_the_time_stamp() {
        let dir = scratch("fingerprint");
        let project = Project::create(&dir).unwrap();
        let first = project.fingerprint().unwrap();
        assert!(project.files_changed(), "never loaded");
        std::fs::create_dir_all(project.runtime_dir()).unwrap();
        project.store_fingerprint(first).unwrap();
        assert!(!project.files_changed());

        // The export's time stamp and anything hidden do not count.
        let manifest = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(
            &manifest,
            format!("{text}generated_at: 2026-12-06T00:00:00Z\n"),
        )
        .unwrap();
        std::fs::write(project.runtime_dir().join("x.yaml"), "a: 1").unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".git").join("y.yaml"), "b: 2").unwrap();
        assert!(!project.files_changed());

        // A changed or added entity file does.
        std::fs::create_dir_all(dir.join("tags")).unwrap();
        std::fs::write(dir.join("tags").join("plc.yaml"), "- ref: plc/level\n").unwrap();
        assert!(project.files_changed());
        let second = project.fingerprint().unwrap();
        std::fs::write(dir.join("tags").join("plc.yaml"), "- ref: plc/flow\n").unwrap();
        assert_ne!(project.fingerprint().unwrap(), second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulation_is_a_line_of_the_runtime_config() {
        let config = "server_host: 127.0.0.1\nserver_port: 3001\n";
        let on = with_simulation(config, true);
        assert!(simulation_on(&on));
        assert_eq!(on, format!("{config}simulate_devices: true\n"));
        assert_eq!(with_simulation(&on, true), on, "set once");
        let off = with_simulation(&on, false);
        assert!(!simulation_on(&off));
        assert_eq!(off, config);
        assert!(!simulation_on("simulate_devices: false\n"));
    }

    #[test]
    fn a_moved_runtime_uses_its_own_database_and_a_free_port() {
        let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = busy.local_addr().unwrap().port();
        let config = format!(
            "server_host: 127.0.0.1\nserver_port: {port}\ndb_path: /old/place/.voltrus/data.db\n"
        );
        let repaired = repair_config(&config, Path::new("/new place/.voltrus/data.db"));
        assert_eq!(
            config_value(&repaired, "db_path"),
            Some("/new place/.voltrus/data.db")
        );
        let moved: u16 = config_value(&repaired, "server_port")
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(moved, port, "the busy port is left");
        assert!(moved >= FIRST_PORT);
        assert!(repaired.starts_with("server_host: 127.0.0.1\n"));
        // A fit config is left as it is.
        assert_eq!(
            repair_config(&repaired, Path::new("/new place/.voltrus/data.db")),
            repaired
        );
    }

    #[test]
    fn a_new_project_carries_the_starter_playbook_and_suppressions_keep_a_reason() {
        let dir = scratch("playbook");
        let project = Project::create(&dir).unwrap();
        for (name, _) in STARTER_PLAYBOOK {
            assert!(dir.join(PLAYBOOK_DIR).join(name).is_file(), "{name}");
        }
        // The playbook is not the project's data: editing it reloads nothing.
        std::fs::create_dir_all(project.runtime_dir()).unwrap();
        project
            .store_fingerprint(project.fingerprint().unwrap())
            .unwrap();
        assert!(suppress(&project, "modbus-word-order", "modbus_devices[plc]", "  ").is_err());
        suppress(
            &project,
            "modbus-word-order",
            "modbus_devices[plc]",
            "Confirmed: it's CD AB",
        )
        .unwrap();
        suppress(&project, "tag-naming", "tags[plc/X]", "Vendor name").unwrap();
        assert!(!project.files_changed());
        let text = std::fs::read_to_string(dir.join(PLAYBOOK_DIR).join(SUPPRESSIONS_FILE)).unwrap();
        assert!(!text.contains("suppress: []"));
        assert_eq!(text.matches("\n- {").count(), 2, "{text}");
        assert!(
            text.contains(r#""reason":"Confirmed: it's CD AB""#),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fix_is_a_merge_document_and_an_inspection_reads_the_servers_answer() {
        let inspection: Inspection = serde_json::from_str(
            r#"{"findings":[{"rule":"alarm-deadband-zero","severity":"warning","at":"tags[plc/level]",
                "message":"m","fix":{"label":"Set","section":"tags","entity":{"key":"level","alarm":{"deadband":2.0}}}},
               {"rule":"alarm-critical-share","severity":"warning","at":"tags","message":"m"}],"suppressed":1}"#,
        )
        .unwrap();
        assert_eq!(inspection.count("warning"), 2);
        assert_eq!(inspection.suppressed, 1);
        let fix = inspection.findings[0].fix.as_ref().unwrap();
        let doc: serde_json::Value = serde_json::from_str(&fix.document()).unwrap();
        assert_eq!(doc["format"], "voltrus-project/1");
        assert_eq!(doc["tags"][0]["alarm"]["deadband"], 2.0);

        let two: Fix = serde_json::from_str(
            r#"{"label":"Scale","section":"modbus_devices","entity":{"id":"m"},
                "more":[{"section":"tags","entity":{"key":"current","unit":"A"}}]}"#,
        )
        .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&two.document()).unwrap();
        assert_eq!(doc["modbus_devices"][0]["id"], "m");
        assert_eq!(doc["tags"][0]["unit"], "A");
    }

    #[test]
    fn snapshots_are_kept_per_target_host() {
        let project = Project {
            root: PathBuf::from("/work/plant"),
        };
        let path = snapshot_path(&project, "https://scada.site-a.example:8443/");
        let parent = path.parent().unwrap();
        assert_eq!(
            parent,
            Path::new("/work/plant/.voltrus/deploys/scada.site-a.example_8443")
        );
        assert!(path.extension().is_some_and(|ext| ext == "yaml"));
    }
}
