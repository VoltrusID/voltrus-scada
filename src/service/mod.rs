//! `voltrus service install|uninstall|start|stop|status|run`: run the local
//! station server ([`crate::station`]) as an OS background service, so closing
//! the console never stops polling, alarms, history or writes.
//!
//! - Windows: the Service Control Manager service `VoltrusSCADA` (LocalSystem,
//!   started with Windows, restart on failure).
//! - macOS: the per-user LaunchAgent `id.voltrus.scada.server`.
//! - Other systems: install the systemd unit in `deploy/voltrus.service`.
//!
//! `service run` is what the service manager executes: it starts the server
//! from the station directory, logging to `logs/voltrus.log`.

use crate::edition::Extension;
use crate::station;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(any(target_os = "macos", all(test, unix)))]
mod macos;
#[cfg(windows)]
mod windows;

/// Whether the service is installed and running, or on its way up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    Stopped,
    /// Starting now, or about to be: the computer has just started and has
    /// not come to the service yet (Windows only).
    Starting,
    Running,
}

impl Status {
    /// Exit code of `voltrus service status`.
    pub fn exit_code(self) -> i32 {
        match self {
            Status::Running => 0,
            Status::Stopped => 3,
            Status::NotInstalled => 4,
            Status::Starting => 5,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Status::Running => "installed, running",
            Status::Stopped => "installed, stopped",
            Status::NotInstalled => "not installed",
            Status::Starting => "installed, starting",
        }
    }
}

/// How long after the computer started a service Windows starts by itself
/// may still be waiting for its turn (a delayed one took 2 min 15 s).
#[cfg(any(windows, test))]
const BOOT: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// A stopped service as [`Status`]: about to start when Windows starts it by
/// itself, the computer has just started and the service has not run since.
/// One that ran and ended (it failed, or someone stopped it) is stopped.
#[cfg(any(windows, test))]
fn stopped_status(auto_start: bool, never_started: bool, uptime: std::time::Duration) -> Status {
    if auto_start && never_started && uptime < BOOT {
        Status::Starting
    } else {
        Status::Stopped
    }
}

/// The paths a service run needs, all under the station directory.
pub(crate) struct Station {
    pub dir: PathBuf,
    pub config: PathBuf,
    pub log_file: PathBuf,
}

impl Station {
    fn new(dir: &Path) -> Result<Self> {
        let dir = std::path::absolute(dir)
            .with_context(|| format!("Cannot resolve station directory {}", dir.display()))?;
        Ok(Self {
            config: dir.join(station::CONFIG_FILE),
            log_file: dir.join(station::LOG_DIR).join(station::LOG_FILE),
            dir,
        })
    }

    /// Fail unless `voltrus station init` has set this directory up.
    fn ensure_initialized(&self) -> Result<()> {
        anyhow::ensure!(
            self.config.is_file(),
            "{} not found. Run `voltrus station init --dir \"{}\"` first.",
            self.config.display(),
            self.dir.display()
        );
        std::fs::create_dir_all(self.dir.join(station::LOG_DIR)).with_context(|| {
            format!(
                "Cannot create {}",
                self.dir.join(station::LOG_DIR).display()
            )
        })
    }
}

/// `voltrus service run [--dir D]`: start the server from the station
/// directory with its log file. On Windows it hands control to the service
/// dispatcher when the SCM started it; elsewhere (and when started from a
/// console) it runs in the foreground until SIGTERM, Ctrl-C or a console close.
pub(crate) async fn run(ext: Arc<dyn Extension>, dir: &Path) -> Result<()> {
    #[cfg(not(windows))]
    let shutdown = crate::app::shutdown_signal();
    let station = Station::new(dir)?;
    station.ensure_initialized()?;
    std::env::set_current_dir(&station.dir)
        .with_context(|| format!("Cannot enter {}", station.dir.display()))?;
    crate::app::init_tracing(Some(&station.log_file))?;
    tracing::info!(dir = %station.dir.display(), "Voltrus station service starting");

    #[cfg(windows)]
    {
        windows::run(ext, station).await
    }
    #[cfg(not(windows))]
    {
        let config = station
            .config
            .to_str()
            .context("Config path is not valid UTF-8")?;
        let shutdown = async move {
            tokio::select! {
                () = shutdown => {}
                () = parent_gone() => tracing::info!("The console that started this runtime is gone"),
            }
        };
        crate::app::serve(ext, config, shutdown, None).await
    }
}

/// The process id of the console that runs this server for one Studio project
/// (native/src/studio.rs sets it).
#[cfg(unix)]
const PARENT_ENV: &str = "VOLTRUS_PARENT_PID";

/// Resolves once the process named by `VOLTRUS_PARENT_PID` is no longer this
/// one's parent: a console that was killed or crashed leaves no server behind
/// on the project's database. Never without the variable (a station's service).
#[cfg(unix)]
async fn parent_gone() {
    let parent = std::env::var(PARENT_ENV)
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok());
    let Some(parent) = parent else {
        return std::future::pending().await;
    };
    while std::os::unix::process::parent_id() == parent {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// `voltrus service install|uninstall|start|stop|status [--dir D]`.
pub(crate) fn handle_cli(args: &[String]) -> bool {
    let usage = || -> ! {
        eprintln!("Usage: voltrus service install|uninstall|start|stop|status|run [--dir DIR]");
        std::process::exit(1);
    };
    let Some(action) = args.get(2) else { usage() };
    let result = station::dir_arg(&args[3..])
        .and_then(|dir| Station::new(&dir))
        .and_then(|station| match action.as_str() {
            "install" => {
                station.ensure_initialized()?;
                install(&station)?;
                println!(
                    "Installed the Voltrus SCADA service for {}",
                    station.dir.display()
                );
                Ok(0)
            }
            "uninstall" => {
                uninstall()?;
                println!("Removed the Voltrus SCADA service");
                Ok(0)
            }
            "start" => {
                start(&station)?;
                println!("Voltrus SCADA service is running");
                Ok(0)
            }
            "stop" => {
                stop()?;
                println!("Voltrus SCADA service is stopped");
                Ok(0)
            }
            "status" => {
                let status = status()?;
                println!("Voltrus SCADA service: {}", status.describe());
                Ok(status.exit_code())
            }
            _ => usage(),
        });
    match result {
        Ok(0) => true,
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
use windows::{install, start, status, stop, uninstall};

#[cfg(target_os = "macos")]
use macos::{install, start, status, stop, uninstall};

#[cfg(not(any(windows, target_os = "macos")))]
use unsupported::{install, start, status, stop, uninstall};

#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported {
    use super::{Station, Status};
    use anyhow::Result;

    fn unsupported<T>() -> Result<T> {
        anyhow::bail!(
            "`voltrus service` manages Windows services and macOS launch agents. \
             On this system install the systemd unit in deploy/voltrus.service and \
             point it at `voltrus service run --dir <station dir>`."
        )
    }

    pub(super) fn install(_station: &Station) -> Result<()> {
        unsupported()
    }

    pub(super) fn uninstall() -> Result<()> {
        unsupported()
    }

    pub(super) fn start(_station: &Station) -> Result<()> {
        unsupported()
    }

    pub(super) fn stop() -> Result<()> {
        unsupported()
    }

    pub(super) fn status() -> Result<Status> {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_stopped_service_is_starting_only_right_after_boot() {
        let minute = Duration::from_secs(60);
        assert_eq!(stopped_status(true, true, minute), Status::Starting);
        assert_eq!(stopped_status(true, true, 6 * minute), Status::Stopped);
        assert_eq!(
            stopped_status(true, false, minute),
            Status::Stopped,
            "it ran and failed"
        );
        assert_eq!(
            stopped_status(false, true, minute),
            Status::Stopped,
            "disabled or manual"
        );
    }

    /// The console and the installer read these.
    #[test]
    fn exit_codes_are_stable() {
        let codes = [
            Status::Running,
            Status::Stopped,
            Status::NotInstalled,
            Status::Starting,
        ]
        .map(Status::exit_code);
        assert_eq!(codes, [0, 3, 4, 5]);
    }
}
