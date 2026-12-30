//! The command-line client of a running server (docs/cli.md): sign in,
//! read and write tags, alarms, history, devices, users, screens, and manage
//! the project from files (`project diff` / `project apply`).
//!
//! These commands parse their arguments with clap. The older local commands
//! (backup, station, service, …) keep their own parsing in `src/cli.rs`; the
//! clap tree lists them too so `voltrus completions` knows every command,
//! but they are never dispatched from here.

pub mod client;
mod cmds;
mod discover;
pub mod output;
pub mod profiles;
mod project;
pub mod prompt;

use clap::{Args, CommandFactory, Parser, Subcommand};

use client::{CliError, CliResult, Target};
use output::Format;

/// Exit codes of the client commands (docs/cli.md#exit-codes).
pub mod exit {
    /// Done.
    pub const OK: i32 = 0;
    /// The command failed (the server refused it, a write failed, …).
    pub const ERROR: i32 = 1;
    /// Wrong arguments, or a confirmation was needed and not given.
    pub const USAGE: i32 = 2;
    /// `project diff`: the server differs from the files. `--check`: the
    /// check found a problem (a device offline, an alarm standing).
    pub const CHANGES: i32 = 3;
    /// Not signed in, or the credential was refused.
    pub const AUTH: i32 = 4;
    /// Signed in, but the role may not do this.
    pub const FORBIDDEN: i32 = 5;
    /// The tag, alarm, user, screen or device does not exist.
    pub const NOT_FOUND: i32 = 6;
    /// The server cannot be reached (network, TLS, timeout).
    pub const UNREACHABLE: i32 = 7;
}

/// First arguments handled here rather than by `src/cli.rs`.
const COMMANDS: &[&str] = &[
    "login",
    "logout",
    "remote",
    "whoami",
    "status",
    "tags",
    "alarms",
    "events",
    "audit",
    "history",
    "devices",
    "users",
    "screens",
    "api",
    "completions",
    "discover",
];

/// `project` subcommands handled here.
const PROJECT_COMMANDS: &[&str] = &["pull", "diff", "apply"];

/// Global options that may come before the command (`voltrus --server URL status`).
const GLOBAL_WITH_VALUE: &[&str] = &[
    "--server",
    "--token",
    "--profile",
    "-o",
    "--output",
    "--ca-cert",
    "--timeout",
];
const GLOBAL_FLAGS: &[&str] = &["-q", "--quiet", "--insecure"];

/// The command word and what follows it, after any leading global options.
fn command_words(args: &[String]) -> &[String] {
    let mut i = 1;
    while let Some(a) = args.get(i) {
        if GLOBAL_WITH_VALUE.contains(&a.as_str()) {
            i += 2;
        } else if GLOBAL_FLAGS.contains(&a.as_str())
            || GLOBAL_WITH_VALUE
                .iter()
                .any(|g| a.starts_with(&format!("{g}=")))
        {
            i += 1;
        } else {
            break;
        }
    }
    args.get(i..).unwrap_or(&[])
}

/// Whether `args` (the process arguments) is a client command.
pub fn handles(args: &[String]) -> bool {
    let words = command_words(args);
    let Some(first) = words.first() else {
        return false;
    };
    if COMMANDS.contains(&first.as_str()) {
        return true;
    }
    first == "project"
        && words
            .get(1)
            .is_some_and(|s| PROJECT_COMMANDS.contains(&s.as_str()))
}

#[derive(Parser, Debug)]
#[command(
    name = "voltrus",
    version,
    about = "Voltrus SCADA: the server, and a command-line client for running servers",
    long_about = "Voltrus SCADA: the server, and a command-line client for running servers.\n\n\
        `voltrus [CONFIG]` starts the server. The commands below that talk to a running server \
        take --server URL (or a profile saved by `voltrus login`). Run `voltrus --help` for the \
        full list, including the local commands (backup, station, service, ...).",
    disable_help_subcommand = true,
    propagate_version = true,
    after_help = "Exit codes: 0 done, 1 failed, 2 usage, 3 differences or check failed, 4 not signed in, \
        5 permission denied, 6 not found, 7 server unreachable. See docs/cli.md."
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Args, Debug, Clone)]
pub struct Global {
    /// Server URL, e.g. https://scada.plant.local:3000 (default: the saved profile)
    #[arg(long, global = true, env = "VOLTRUS_SERVER", value_name = "URL")]
    pub server: Option<String>,
    /// API key to send (better: set VOLTRUS_TOKEN, so it is not in the process list)
    #[arg(
        long,
        global = true,
        env = "VOLTRUS_TOKEN",
        hide_env_values = true,
        value_name = "API_KEY"
    )]
    pub token: Option<String>,
    /// Saved profile to use (voltrus remote list)
    #[arg(long, global = true, env = "VOLTRUS_PROFILE", value_name = "NAME")]
    pub profile: Option<String>,
    /// Output format
    #[arg(
        short = 'o',
        long,
        global = true,
        value_enum,
        default_value_t = Format::Table,
        env = "VOLTRUS_OUTPUT"
    )]
    pub output: Format,
    /// Print only the data: no notes or progress on stderr
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,
    /// Accept a server certificate no trusted authority signed
    #[arg(long, global = true)]
    pub insecure: bool,
    /// PEM file of the authority that signed the server's certificate
    #[arg(long, global = true, value_name = "PEM")]
    pub ca_cert: Option<String>,
    /// Seconds to wait for each request (default 30)
    #[arg(long, global = true, value_name = "SECS")]
    pub timeout: Option<u64>,
}

impl Global {
    pub fn target(&self) -> Target {
        Target {
            server: self.server.clone(),
            token: self.token.clone(),
            profile: self.profile.clone(),
            insecure: self.insecure,
            ca_cert: self.ca_cert.clone(),
            timeout_secs: self.timeout,
        }
    }

    /// A note for people on stderr, unless --quiet.
    pub fn note(&self, msg: impl AsRef<str>) {
        if !self.quiet {
            eprintln!("{}", msg.as_ref());
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Sign in to a server and save it as a profile
    Login(cmds::LoginArgs),
    /// Sign out and forget the profile's credential
    Logout,
    /// Saved servers (profiles)
    #[command(subcommand)]
    Remote(cmds::RemoteCmd),
    /// Who the client is signed in as
    Whoami,
    /// Server health, version, devices and alarms at a glance
    Status(cmds::StatusArgs),
    /// Tags: list, read, watch, write
    #[command(subcommand)]
    Tags(cmds::TagsCmd),
    /// Alarms: list, acknowledge, shelve, watch
    #[command(subcommand)]
    Alarms(cmds::AlarmsCmd),
    /// Recorded protocol events (sequence of events, DNP3/IEC 104 events)
    Events(cmds::EventsArgs),
    /// The audit log (admin)
    Audit(cmds::AuditArgs),
    /// Tag history over a time range, raw or aggregated; CSV or JSON export
    History(cmds::HistoryArgs),
    /// Devices and their communication status
    #[command(subcommand)]
    Devices(cmds::DevicesCmd),
    /// User accounts (admin)
    #[command(subcommand)]
    Users(cmds::UsersCmd),
    /// Screens: list, export
    #[command(subcommand)]
    Screens(cmds::ScreensCmd),
    /// Project: pull, diff and apply against a running server (and the local commands)
    #[command(subcommand)]
    Project(project::ProjectCmd),
    /// Find devices on the network (Modbus TCP, S7, EtherNet/IP, OPC UA, DNP3, BACnet)
    Discover(discover::DiscoverArgs),
    /// Send any REST API request (GET by default) and print the answer
    Api(cmds::ApiArgs),
    /// Print a shell completion script
    Completions(cmds::CompletionsArgs),

    // ── Local commands, parsed in src/cli.rs (listed for help and completions) ──
    /// Create a backup archive (local)
    Backup(Legacy),
    /// Restore a backup archive (local)
    Restore(Legacy),
    /// Delete all data and reset to defaults (local)
    FactoryReset(Legacy),
    /// Database statistics, vacuum, migrations (local)
    Db(Legacy),
    /// EDR compatibility report and exclusions (local)
    Edr(Legacy),
    /// Hardware certification report and benchmarks (local)
    Hw(Legacy),
    /// Scheduled data egress jobs (local)
    Egress(Legacy),
    /// Export the project to a .voltrus-scada archive (local)
    Export(Legacy),
    /// Import a .voltrus-scada archive or an InTouch tag database (local)
    Import(Legacy),
    /// Write the built-in device templates or a catalog index (local)
    Template(Legacy),
    /// Set up this computer as a local station (local)
    Station(Legacy),
    /// Manage the local station server as a background service (local)
    Service(Legacy),
    /// Older spelling of the project commands (local)
    Config(Legacy),
}

/// The arguments of a local command, passed on untouched.
#[derive(Args, Debug)]
pub struct Legacy {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
    pub args: Vec<String>,
}

pub fn command() -> clap::Command {
    Cli::command()
}

/// Run a client command; returns the exit code.
pub async fn run(args: &[String]) -> i32 {
    // `voltrus tags list | head`: end quietly when the reader goes away,
    // as other command-line tools do, instead of failing on the write.
    #[cfg(unix)]
    // SAFETY: restores the default action of one signal before any thread
    // of ours writes to stdout.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return match e.kind() {
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion => {
                    exit::OK
                }
                _ => exit::USAGE,
            };
        }
    };
    match dispatch(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {}", e.message);
            e.code
        }
    }
}

async fn dispatch(cli: Cli) -> CliResult<i32> {
    let g = cli.global;
    match cli.cmd {
        Cmd::Login(a) => cmds::login(&g, a).await,
        Cmd::Logout => cmds::logout(&g).await,
        Cmd::Remote(c) => cmds::remote(&g, c),
        Cmd::Whoami => cmds::whoami(&g).await,
        Cmd::Status(a) => cmds::status(&g, a).await,
        Cmd::Tags(c) => cmds::tags(&g, c).await,
        Cmd::Alarms(c) => cmds::alarms(&g, c).await,
        Cmd::Events(a) => cmds::events(&g, a).await,
        Cmd::Audit(a) => cmds::audit(&g, a).await,
        Cmd::History(a) => cmds::history(&g, a).await,
        Cmd::Devices(c) => cmds::devices(&g, c).await,
        Cmd::Users(c) => cmds::users(&g, c).await,
        Cmd::Screens(c) => cmds::screens(&g, c).await,
        Cmd::Project(c) => project::run(&g, c).await,
        Cmd::Discover(a) => discover::run(&g, a).await,
        Cmd::Api(a) => cmds::api(&g, a).await,
        Cmd::Completions(a) => cmds::completions(a),
        _ => Err(CliError::usage(
            "this local command is handled by src/cli.rs; run it without client options",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_tree_is_valid() {
        command().debug_assert();
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn routes_only_client_commands() {
        assert!(handles(&args(&["voltrus", "tags", "list"])));
        assert!(handles(&args(&["voltrus", "project", "diff", "x"])));
        assert!(!handles(&args(&["voltrus", "project", "export", "x"])));
        assert!(!handles(&args(&["voltrus", "config.yaml"])));
        assert!(!handles(&args(&["voltrus", "backup"])));
        assert!(!handles(&args(&["voltrus"])));
        assert!(handles(&args(&["voltrus", "--server", "x", "status"])));
        assert!(handles(&args(&[
            "voltrus", "-o", "json", "-q", "project", "apply", "d"
        ])));
        assert!(handles(&args(&[
            "voltrus",
            "--output=json",
            "tags",
            "list"
        ])));
        assert!(!handles(&args(&["voltrus", "--reset-admin-password"])));
        assert!(!handles(&args(&["voltrus", "--server", "x"])));
    }
}
