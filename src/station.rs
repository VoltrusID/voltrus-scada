//! Local station: one PC runs the server as an OS background service bound to
//! 127.0.0.1, and the native console on the same PC signs in to it with a
//! credential the server wrote next to its data.
//!
//! The station directory ([`station_dir`]) holds:
//! - `config.yaml`: the server config (loopback host, port, absolute `db_path`,
//!   a persisted `auth_secret` so sessions survive restarts),
//! - `data.db`: the database,
//! - `logs/voltrus.log`: the service log,
//! - `station.toml`: the console credential (`url`, `username`, `password`).
//!
//! `voltrus station init` creates or repairs all of it; the native console
//! resolves the same directory to find `station.toml`.

use crate::config;
use crate::storage::Storage;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Overrides the station directory (tests, CI, portable installs).
pub const DIR_ENV: &str = "VOLTRUS_STATION_DIR";
pub const CONFIG_FILE: &str = "config.yaml";
pub const DB_FILE: &str = "data.db";
pub const CREDENTIAL_FILE: &str = "station.toml";
pub const LOG_DIR: &str = "logs";
pub const LOG_FILE: &str = "voltrus.log";
/// The account the console signs in with.
pub const STATION_USER: &str = "station";
/// The role a new `station` account gets: operate the plant, not administer
/// the server (users, settings). An admin can change it under Users.
pub const STATION_ROLE: &str = "operator";
pub const DEFAULT_PORT: u16 = 3000;
/// How far above the requested port `station init` looks for a free one.
const PORT_SEARCH_RANGE: u16 = 100;
const AUTH_SECRET_LEN: usize = 48;
const PASSWORD_LEN: usize = 32;

/// The station directory: `VOLTRUS_STATION_DIR` if set, else the per-OS
/// application data directory.
pub fn station_dir() -> PathBuf {
    resolve_station_dir(|key| std::env::var_os(key))
}

/// The per-OS station directory the installers and the documentation name,
/// whatever `VOLTRUS_STATION_DIR` says.
pub fn default_station_dir() -> PathBuf {
    resolve_station_dir(|key| (key != DIR_ENV).then(|| std::env::var_os(key)).flatten())
}

fn resolve_station_dir(env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let var = |key: &str| env(key).filter(|value| !value.is_empty());
    if let Some(dir) = var(DIR_ENV) {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    {
        PathBuf::from(var("PROGRAMDATA").unwrap_or_else(|| OsString::from(r"C:\ProgramData")))
            .join("Voltrus SCADA")
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(var("HOME").unwrap_or_default())
            .join("Library")
            .join("Application Support")
            .join("Voltrus SCADA")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        match var("XDG_DATA_HOME") {
            Some(data_home) => PathBuf::from(data_home),
            None => PathBuf::from(var("HOME").unwrap_or_default())
                .join(".local")
                .join("share"),
        }
        .join("voltrus-scada")
    }
}

/// `station.toml`: what the console signs in with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    pub url: String,
    pub username: String,
    pub password: String,
}

/// The part of `config.yaml` that `station init` writes. Read back through
/// [`config::load_config`], so it stays a valid [`crate::models::AppConfig`].
#[derive(Serialize)]
struct StationConfig<'a> {
    server_host: &'a str,
    server_port: u16,
    db_path: &'a str,
    auth_secret: &'a str,
    cookie_secure: bool,
    trusted_proxy: StationProxy,
}

/// `trusted_proxy` of a station: no reverse proxy runs in front of it, so the
/// client is the TCP peer and no local program can claim another address
/// with `X-Forwarded-For` (the default trusts that header from loopback).
#[derive(Serialize)]
struct StationProxy {
    header: &'static str,
}

/// Outcome of [`init`].
#[derive(Debug)]
pub struct Initialized {
    pub dir: PathBuf,
    pub url: String,
    pub username: String,
    /// `config.yaml` was written by this run (it did not exist).
    pub config_created: bool,
    /// The `station` user got a new password (and `station.toml` with it).
    pub password_changed: bool,
    /// The seed created the `admin` user with a random password (not shown).
    pub admin_created: bool,
    /// Where a newly created `admin`'s generated password is saved.
    pub admin_password_file: PathBuf,
    pub config_path: PathBuf,
}

/// `voltrus station init`: create the station directory, its config and
/// database, the `station` user and `station.toml`. Idempotent: an existing
/// config (and its `auth_secret`) is kept, and the stored password is kept as
/// long as it still signs in.
///
/// The directory is locked down before anything is written into it: private
/// to the owner on unix; on Windows owned by Administrators, full control for
/// SYSTEM and Administrators only, with Users allowed to list the folder and
/// read `station.toml`. On Windows that needs an elevated prompt.
pub async fn init(dir: &Path, port: Option<u16>) -> Result<Initialized> {
    init_with(dir, port, false).await
}

/// [`init`]; with `new_password` the `station` account gets a new password
/// even when the saved one still verifies (`--new-password`: one an add-on
/// edition's policy let expire).
pub async fn init_with(dir: &Path, port: Option<u16>, new_password: bool) -> Result<Initialized> {
    init_as(dir, port, new_password, false).await
}

/// [`init_with`]; with `engineering` the `station` account is an admin (a new
/// one is created as admin, an existing one is made admin). For an
/// engineering runtime only (`--engineering`, Studio's per-project runtime in
/// `<project>/.voltrus`, docs/studio.md): the folder is private to the
/// engineer's OS account and the runtime serves 127.0.0.1 only, so whoever can
/// read `station.toml` already owns the project. Never for a plant station,
/// where other local accounts read `station.toml`.
pub async fn init_as(
    dir: &Path,
    port: Option<u16>,
    new_password: bool,
    engineering: bool,
) -> Result<Initialized> {
    let dir = std::path::absolute(dir)
        .with_context(|| format!("Cannot resolve station directory {}", dir.display()))?;
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Cannot create station directory {}", dir.display()))?;
    // An engineering runtime lives in the engineer's own project folder and
    // runs as them: on Windows it keeps the ACL it inherits from their
    // profile instead of being handed to Administrators (which needs an
    // elevated prompt and would lock the engineer out of their project).
    let harden = !(cfg!(windows) && engineering);
    if harden {
        secure_dir(&dir)?;
    }
    std::fs::create_dir_all(dir.join(LOG_DIR))
        .with_context(|| format!("Cannot create {}", dir.join(LOG_DIR).display()))?;

    let config_path = dir.join(CONFIG_FILE);
    let config_created = !config_path.exists();
    if config_created {
        let port = free_port(port.unwrap_or(DEFAULT_PORT))?;
        write_atomic(&config_path, render_config(&dir, port)?.as_bytes())?;
    }
    let app_config = config::load_config(path_str(&config_path)?)?;
    if !config_created && port.is_some_and(|p| p != app_config.server_port) {
        println!(
            "Keeping the existing {} (port {})",
            config_path.display(),
            app_config.server_port
        );
    }

    // `service run` starts the server in the station directory, so a relative
    // `db_path` in a hand-edited config is relative to it.
    let db_path = dir.join(&app_config.db_path);
    let storage =
        Storage::new_with_key(path_str(&db_path)?, app_config.db_encryption_key.as_deref())?;
    // Setup output ends up in installer logs: the station signs in as
    // `station`, so the generated `admin` password is not shown.
    let admin_created = storage.seed_database_quietly(&app_config.devices).await?;

    let credential_path = dir.join(CREDENTIAL_FILE);
    let saved = read_credential(&credential_path);
    let keep = saved.as_ref().filter(|_| !new_password);
    let role = if engineering { "admin" } else { STATION_ROLE };
    let (password, password_changed) = ensure_station_user(&storage, keep, role).await?;

    let credential = Credential {
        url: format!("http://127.0.0.1:{}", app_config.server_port),
        username: STATION_USER.to_string(),
        password,
    };
    if saved.as_ref() != Some(&credential) {
        write_credential(&credential_path, &credential)?;
    }
    if harden {
        allow_users_to_read(&credential_path)?;
        own_all(&dir)?;
    }

    let admin_password_file = crate::storage::initial_admin_password_path(path_str(&db_path)?)
        .unwrap_or_else(|| dir.join(crate::storage::INITIAL_ADMIN_PASSWORD_FILE));
    Ok(Initialized {
        dir,
        url: credential.url,
        username: credential.username,
        config_created,
        password_changed,
        admin_created,
        admin_password_file,
        config_path,
    })
}

/// Unix: the station directory is private to the user the service runs as.
#[cfg(unix)]
fn secure_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("Cannot restrict {}", dir.display()))
}

/// Windows: make BUILTIN\Administrators the owner of the directory and all in
/// it, give it a protected ACL (SYSTEM and Administrators full control,
/// inherited; Users may only list the folder itself) and let the contents
/// inherit that. Fails before anything is written when not elevated, so a
/// standard user cannot claim the folder first.
///
/// The directory may already hold files and folders: the installer creates
/// `logs\` and writes `logs\setup.log` before it runs `station init`, and an
/// earlier install leaves its data. So ownership is taken recursively and,
/// after the folder ACL is set, every existing entry is reset (recursively) to
/// inherit it, not only what init writes afterwards.
///
/// `%ProgramData%` lets standard users create folders, so one could make the
/// station folder before an administrator installs and leave a `config.yaml`
/// (its own `auth_secret`), a `data.db` (its own `admin`) or a junction in
/// it. So before taking anything over, every entry must already belong to
/// Administrators, SYSTEM or the account running init; otherwise init stops
/// and asks for the folder to be removed.
#[cfg(windows)]
fn secure_dir(dir: &Path) -> Result<()> {
    const ADMINISTRATORS: &str = "*S-1-5-32-544";
    const SYSTEM: &str = "*S-1-5-18";
    const USERS: &str = "*S-1-5-32-545";
    let dir_arg = dir.as_os_str();

    if let Some(foreign) = owner::first_foreign(dir)? {
        anyhow::bail!(
            "{} is owned by another account, so the station folder may have been prepared by \
             someone else. Check it, move the folder {} aside (or delete it) and run \
             `voltrus station init` again as administrator.",
            foreign.display(),
            dir.display()
        );
    }

    if let Err(e) = icacls(&[dir_arg, "/setowner".as_ref(), ADMINISTRATORS.as_ref()]) {
        return Err(e.context(format!(
            "Cannot take ownership of {}. Run `voltrus station init` as administrator \
             (from an elevated prompt).",
            dir.display()
        )));
    }
    icacls(&[
        dir_arg,
        "/setowner".as_ref(),
        ADMINISTRATORS.as_ref(),
        "/T".as_ref(),
        "/C".as_ref(),
    ])?;
    // Drop every explicit entry, then replace the inherited ones with ours.
    icacls(&[dir_arg, "/reset".as_ref()])?;
    icacls(&[
        dir_arg,
        "/inheritance:r".as_ref(),
        "/grant:r".as_ref(),
        format!("{SYSTEM}:(OI)(CI)F").as_ref(),
        format!("{ADMINISTRATORS}:(OI)(CI)F").as_ref(),
        format!("{USERS}:(RX)").as_ref(),
    ])?;
    for entry in std::fs::read_dir(dir).with_context(|| format!("Cannot list {}", dir.display()))? {
        let path = entry?.path();
        icacls(&[
            path.as_os_str(),
            "/reset".as_ref(),
            "/T".as_ref(),
            "/C".as_ref(),
        ])?;
    }
    Ok(())
}

/// Windows: file owners, read with the Win32 security API.
#[cfg(windows)]
mod owner {
    use anyhow::{Context, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID,
        TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// The first of `dir` and everything under it (junctions and links are
    /// checked, not followed) whose owner is not Administrators, SYSTEM or
    /// this process's account. `None` when `dir` does not exist.
    pub fn first_foreign(dir: &Path) -> Result<Option<PathBuf>> {
        if std::fs::symlink_metadata(dir).is_err() {
            return Ok(None);
        }
        let me = TokenUserSid::current()?;
        let mut pending = vec![dir.to_path_buf()];
        while let Some(path) = pending.pop() {
            if !trusted_owner(&path, &me)? {
                return Ok(Some(path));
            }
            let meta = std::fs::symlink_metadata(&path)
                .with_context(|| format!("Cannot read {}", path.display()))?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                for entry in std::fs::read_dir(&path)
                    .with_context(|| format!("Cannot list {}", path.display()))?
                {
                    pending.push(entry?.path());
                }
            }
        }
        Ok(None)
    }

    fn trusted_owner(path: &Path, me: &TokenUserSid) -> Result<bool> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut owner: PSID = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; the descriptor GetNamedSecurityInfoW
        // allocates holds `owner` and is freed with LocalFree after the checks.
        unsafe {
            let status = GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor,
            );
            anyhow::ensure!(
                status == ERROR_SUCCESS,
                "Cannot read the owner of {} (error {status})",
                path.display()
            );
            let trusted = IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0
                || IsWellKnownSid(owner, WinLocalSystemSid) != 0
                || EqualSid(owner, me.sid()) != 0;
            LocalFree(descriptor);
            Ok(trusted)
        }
    }

    /// This process's user SID (a `TOKEN_USER` and the SID it points into).
    struct TokenUserSid(Vec<u64>);

    impl TokenUserSid {
        fn current() -> Result<Self> {
            // SAFETY: the token handle is closed below; the buffer is sized by
            // the first call and 8-byte aligned for TOKEN_USER.
            unsafe {
                let mut token: HANDLE = std::ptr::null_mut();
                anyhow::ensure!(
                    OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0,
                    "Cannot open this process's token: {}",
                    std::io::Error::last_os_error()
                );
                let mut len = 0u32;
                GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
                let mut buffer = vec![0u64; (len as usize).div_ceil(8).max(1)];
                let ok = GetTokenInformation(
                    token,
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * 8) as u32,
                    &mut len,
                );
                let error = std::io::Error::last_os_error();
                CloseHandle(token);
                anyhow::ensure!(ok != 0, "Cannot read this process's user: {error}");
                Ok(Self(buffer))
            }
        }

        fn sid(&self) -> PSID {
            // SAFETY: the buffer holds a TOKEN_USER (filled in `current`).
            unsafe { (*(self.0.as_ptr() as *const TOKEN_USER)).User.Sid }
        }
    }
}

/// Windows: what init wrote belongs to Administrators too (not to the
/// administrator who ran it), so a later init by another administrator finds
/// only owners it trusts.
#[cfg(windows)]
fn own_all(dir: &Path) -> Result<()> {
    icacls(&[
        dir.as_os_str(),
        "/setowner".as_ref(),
        "*S-1-5-32-544".as_ref(),
        "/T".as_ref(),
        "/C".as_ref(),
    ])
}

#[cfg(unix)]
fn own_all(_dir: &Path) -> Result<()> {
    Ok(())
}

/// Windows: the console runs as a standard user and reads `station.toml`.
/// Rewriting the file replaces it, so the grant is applied after every write.
#[cfg(windows)]
fn allow_users_to_read(path: &Path) -> Result<()> {
    icacls(&[
        path.as_os_str(),
        "/grant".as_ref(),
        "*S-1-5-32-545:(R)".as_ref(),
    ])
}

/// Unix: the console runs as the same user as the service.
#[cfg(unix)]
fn allow_users_to_read(_path: &Path) -> Result<()> {
    Ok(())
}

/// Run `icacls` (well-known SIDs keep it independent of the Windows language).
#[cfg(windows)]
fn icacls(args: &[&std::ffi::OsStr]) -> Result<()> {
    // By full path: the current directory and the folder of voltrus.exe come
    // before the system folder in the search for a bare name.
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let icacls = Path::new(&system_root).join("System32").join("icacls.exe");
    let output = std::process::Command::new(icacls)
        .args(args)
        .output()
        .context("Cannot run icacls")?;
    anyhow::ensure!(
        output.status.success(),
        "icacls {} failed ({}): {}",
        args.iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" "),
        output.status,
        String::from_utf8_lossy(if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        })
        .trim()
    );
    Ok(())
}

/// Read `station.toml`; `None` when it is missing or unreadable.
pub fn read_credential(path: &Path) -> Option<Credential> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str(&text).ok()
}

fn write_credential(path: &Path, credential: &Credential) -> Result<()> {
    let body = toml::to_string(credential).context("Cannot encode station.toml")?;
    let text = format!(
        "# Local station sign-in for the Voltrus SCADA console.\n\
         # Written by `voltrus station init`; run it again to repair.\n{body}"
    );
    write_atomic(path, text.as_bytes())
}

/// Make sure the `station` user exists and does not have to change its
/// password, and return the password the console should use. A new account is
/// an operator ([`STATION_ROLE`]): every local account that can read
/// `station.toml` signs in as it, so it must not administer the server. An
/// existing one keeps its role and enabled state. The saved
/// password is kept while it still verifies; otherwise a new random one is set
/// (and the user's old sessions are revoked).
async fn ensure_station_user(
    storage: &Storage,
    saved: Option<&Credential>,
    role: &str,
) -> Result<(String, bool)> {
    let user = storage.get_user_by_username(STATION_USER).await?;
    let kept = match (&user, saved) {
        (Some(user), Some(saved))
            if saved.username == STATION_USER
                && crate::api::auth::verify_password(&saved.password, &user.password_hash) =>
        {
            Some(saved.password.clone())
        }
        _ => None,
    };
    let password_changed = kept.is_none();
    let password = kept.unwrap_or_else(|| random_alphanumeric(PASSWORD_LEN));

    match user {
        None => {
            let hash = crate::api::auth::hash_password(&password);
            storage.create_user(STATION_USER, &hash, "", role).await?;
        }
        // An engineering runtime's account must stay an admin.
        Some(user) if role == "admin" => {
            if password_changed {
                let hash = crate::api::auth::hash_password(&password);
                storage.update_user_password(user.id, &hash).await?;
                storage.revoke_all_user_refresh_tokens(STATION_USER).await?;
            }
            if user.role != "admin" {
                storage.update_user_role(user.id, "admin").await?;
            }
        }
        // An existing account keeps the role and the enabled state an admin
        // gave it (a production station's `station` may be an operator, or
        // switched off): init only repairs its password.
        Some(user) => {
            if password_changed {
                let hash = crate::api::auth::hash_password(&password);
                storage.update_user_password(user.id, &hash).await?;
                storage.revoke_all_user_refresh_tokens(STATION_USER).await?;
            }
        }
    }
    storage
        .set_must_change_password(STATION_USER, false)
        .await?;
    storage.clear_login_failures(STATION_USER).await?;
    Ok((password, password_changed))
}

fn render_config(dir: &Path, port: u16) -> Result<String> {
    let db_path = dir.join(DB_FILE);
    let auth_secret = random_alphanumeric(AUTH_SECRET_LEN);
    let yaml = serde_yaml_neo::to_string(&StationConfig {
        server_host: "127.0.0.1",
        server_port: port,
        db_path: path_str(&db_path)?,
        auth_secret: &auth_secret,
        cookie_secure: false,
        trusted_proxy: StationProxy { header: "none" },
    })
    .context("Cannot encode config.yaml")?;
    Ok(format!(
        "# Local station server config, written by `voltrus station init`.\n\
         # The server listens on this computer only; keep auth_secret private.\n{yaml}"
    ))
}

/// The first port from `start` up to `start + 100` that nothing on this
/// computer listens on.
fn free_port(start: u16) -> Result<u16> {
    let end = start.saturating_add(PORT_SEARCH_RANGE);
    (start..=end)
        .find(|&port| port_is_free(port))
        .with_context(|| format!("No free TCP port on 127.0.0.1 between {start} and {end}"))
}

/// Nothing accepts connections on 127.0.0.1:`port` and the port can be bound
/// there. The connect check catches a listener on all interfaces that a bind
/// with `SO_REUSEADDR` would not notice. Only loopback is touched, so no
/// firewall prompt appears.
fn port_is_free(port: u16) -> bool {
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&loopback, Duration::from_millis(200)).is_err()
        && TcpListener::bind(loopback).is_ok()
}

fn random_alphanumeric(len: usize) -> String {
    use rand::Rng;
    rand::rng()
        .sample_iter(&rand::distr::Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

/// Write through a temporary file in the same directory and rename it over
/// `path`, so a reader never sees a half-written file. The temporary file is
/// private to the owner on unix, and the rename keeps that.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("Cannot write in {}", dir.display()))?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("Cannot write {}", path.display()))?;
    Ok(())
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("Path is not valid UTF-8: {}", path.display()))
}

/// The value of `--dir D` in `args`, or the default station directory.
pub(crate) fn dir_arg(args: &[String]) -> Result<PathBuf> {
    match flag_value(args, "--dir")? {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(station_dir()),
    }
}

/// The value after `flag` in `args`, if the flag is present.
pub(crate) fn flag_value<'a>(args: &'a [String], flag: &str) -> Result<Option<&'a str>> {
    match args.iter().position(|arg| arg == flag) {
        Some(i) => args
            .get(i + 1)
            .map(|value| Some(value.as_str()))
            .with_context(|| format!("{flag} needs a value")),
        None => Ok(None),
    }
}

/// `voltrus station init [--dir D] [--port N]`.
pub(crate) async fn handle_cli(args: &[String]) -> bool {
    let usage = || {
        eprintln!(
            "Usage: voltrus station init [--dir DIR] [--port PORT] [--new-password] [--engineering]"
        );
        std::process::exit(1);
    };
    if args.get(2).map(String::as_str) != Some("init") {
        usage();
    }
    let new_password = args[3..].iter().any(|a| a == "--new-password");
    let engineering = args[3..].iter().any(|a| a == "--engineering");
    let options: Vec<String> = args[3..]
        .iter()
        .filter(|a| *a != "--new-password" && *a != "--engineering")
        .cloned()
        .collect();
    let options = &options[..];
    let parsed = dir_arg(options).and_then(|dir| {
        let port = flag_value(options, "--port")?
            .map(|p| {
                p.parse::<u16>()
                    .with_context(|| format!("Invalid port: {p}"))
            })
            .transpose()?;
        Ok((dir, port))
    });
    let result = match parsed {
        Ok((dir, port)) => init_as(&dir, port, new_password, engineering).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(done) => {
            println!("Station directory: {}", done.dir.display());
            println!("Server URL: {}", done.url);
            println!("Console user: {}", done.username);
            if done.admin_created {
                println!(
                    "Created user admin with a random password, saved in {} \
                     (administrators only). Set one with \
                     `voltrus --reset-admin-password \"{}\"` or under Users.",
                    done.admin_password_file.display(),
                    done.config_path.display()
                );
            }
            true
        }
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |key| vars.get(key).cloned()
    }

    #[test]
    fn station_dir_env_override_wins() {
        let env = env_of(&[
            (DIR_ENV, "/tmp/station"),
            ("PROGRAMDATA", "D:\\Data"),
            ("HOME", "/home/op"),
            ("XDG_DATA_HOME", "/data"),
        ]);
        assert_eq!(resolve_station_dir(env), PathBuf::from("/tmp/station"));
    }

    #[test]
    fn station_dir_empty_override_is_ignored() {
        let env = env_of(&[
            (DIR_ENV, ""),
            ("PROGRAMDATA", "D:\\Data"),
            ("HOME", "/home/op"),
        ]);
        assert_ne!(resolve_station_dir(env), PathBuf::from(""));
    }

    #[cfg(windows)]
    #[test]
    fn station_dir_windows_default() {
        assert_eq!(
            resolve_station_dir(env_of(&[("PROGRAMDATA", r"D:\Data")])),
            PathBuf::from(r"D:\Data\Voltrus SCADA")
        );
        assert_eq!(
            resolve_station_dir(env_of(&[])),
            PathBuf::from(r"C:\ProgramData\Voltrus SCADA")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn station_dir_macos_default() {
        assert_eq!(
            resolve_station_dir(env_of(&[("HOME", "/Volumes/Home/op")])),
            PathBuf::from("/Volumes/Home/op/Library/Application Support/Voltrus SCADA")
        );
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn station_dir_xdg_default() {
        assert_eq!(
            resolve_station_dir(env_of(&[("HOME", "/home/op"), ("XDG_DATA_HOME", "/data")])),
            PathBuf::from("/data/voltrus-scada")
        );
        assert_eq!(
            resolve_station_dir(env_of(&[("HOME", "/home/op")])),
            PathBuf::from("/home/op/.local/share/voltrus-scada")
        );
    }

    #[test]
    fn busy_port_falls_back_to_the_next_free_one() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        assert!(!port_is_free(port));
        let picked = free_port(port).unwrap();
        assert!(picked > port && picked <= port.saturating_add(PORT_SEARCH_RANGE));
    }

    #[test]
    fn flag_values_are_parsed() {
        let args: Vec<String> = ["--dir", "/x", "--port", "4000"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(dir_arg(&args).unwrap(), PathBuf::from("/x"));
        assert_eq!(flag_value(&args, "--port").unwrap(), Some("4000"));
        assert!(flag_value(&["--port".to_string()], "--port").is_err());
    }

    async fn station_user_can_sign_in(dir: &Path, credential: &Credential) -> bool {
        let app_config = config::load_config(dir.join(CONFIG_FILE).to_str().unwrap()).unwrap();
        let storage = Storage::new(&app_config.db_path).unwrap();
        let user = storage
            .get_user_by_username(&credential.username)
            .await
            .unwrap()
            .expect("station user exists");
        user.role == STATION_ROLE
            && !user.disabled
            && !user.must_change_password
            && crate::api::auth::verify_password(&credential.password, &user.password_hash)
    }

    #[tokio::test]
    async fn init_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("station");
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);

        let first = init(&dir, Some(port)).await.unwrap();
        assert!(first.config_created);
        assert!(first.password_changed);
        assert!(first.admin_created);
        assert_eq!(first.username, STATION_USER);

        let config_text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        let app_config = config::load_config(dir.join(CONFIG_FILE).to_str().unwrap()).unwrap();
        assert_eq!(app_config.server_host, "127.0.0.1");
        // The port was free a moment ago; another process may have taken it
        // since, in which case init moved up to the next free one.
        assert!((port..=port.saturating_add(PORT_SEARCH_RANGE)).contains(&app_config.server_port));
        assert_eq!(
            PathBuf::from(&app_config.db_path),
            std::path::absolute(dir.join(DB_FILE)).unwrap()
        );
        assert_eq!(app_config.auth_secret.as_deref().map(str::len), Some(48));
        assert_eq!(app_config.cookie_secure, crate::models::CookieSecure::Never);
        assert_eq!(
            app_config.trusted_proxy.header,
            crate::security::ProxyHeader::None
        );
        assert!(dir.join(LOG_DIR).is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join(CONFIG_FILE)), 0o600);
            assert_eq!(mode(&dir.join(CREDENTIAL_FILE)), 0o600);
        }

        let credential = read_credential(&dir.join(CREDENTIAL_FILE)).unwrap();
        assert_eq!(
            credential.url,
            format!("http://127.0.0.1:{}", app_config.server_port)
        );
        assert_eq!(credential.username, STATION_USER);
        assert_eq!(credential.password.len(), 32);
        assert!(station_user_can_sign_in(&dir, &credential).await);

        // Second run: config and password are kept.
        let second = init(&dir, Some(port)).await.unwrap();
        assert!(!second.config_created);
        assert!(!second.password_changed);
        assert!(!second.admin_created);
        assert_eq!(
            std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap(),
            config_text
        );
        assert_eq!(
            read_credential(&dir.join(CREDENTIAL_FILE)),
            Some(credential.clone())
        );

        // A stored password that no longer works is replaced.
        let stale = Credential {
            password: "not-the-password".to_string(),
            ..credential.clone()
        };
        write_credential(&dir.join(CREDENTIAL_FILE), &stale).unwrap();
        let third = init(&dir, None).await.unwrap();
        assert!(third.password_changed);
        let repaired = read_credential(&dir.join(CREDENTIAL_FILE)).unwrap();
        assert_ne!(repaired.password, credential.password);
        assert!(station_user_can_sign_in(&dir, &repaired).await);

        // A missing station.toml gets a fresh password too.
        std::fs::remove_file(dir.join(CREDENTIAL_FILE)).unwrap();
        let fourth = init(&dir, None).await.unwrap();
        assert!(fourth.password_changed);
        let rewritten = read_credential(&dir.join(CREDENTIAL_FILE)).unwrap();
        assert!(station_user_can_sign_in(&dir, &rewritten).await);
    }

    #[tokio::test]
    async fn init_skips_a_busy_port() {
        let tmp = tempfile::tempdir().unwrap();
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let done = init(tmp.path(), Some(port)).await.unwrap();
        let app_config =
            config::load_config(tmp.path().join(CONFIG_FILE).to_str().unwrap()).unwrap();
        assert_ne!(app_config.server_port, port);
        assert_eq!(
            done.url,
            format!("http://127.0.0.1:{}", app_config.server_port)
        );
    }

    #[tokio::test]
    async fn init_keeps_the_role_an_admin_gave_the_station_account() {
        let tmp = tempfile::tempdir().unwrap();
        init(tmp.path(), None).await.unwrap();
        let app_config =
            config::load_config(tmp.path().join(CONFIG_FILE).to_str().unwrap()).unwrap();
        let storage = Storage::new(&app_config.db_path).unwrap();
        let user = storage
            .get_user_by_username(STATION_USER)
            .await
            .unwrap()
            .unwrap();
        storage.update_user_role(user.id, "viewer").await.unwrap();

        // Re-run (an upgrade, a repair): the lowered role stays.
        init(tmp.path(), None).await.unwrap();
        let user = storage
            .get_user_by_username(STATION_USER)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.role, "viewer");
    }

    #[tokio::test]
    async fn engineering_init_makes_the_station_account_an_admin() {
        let tmp = tempfile::tempdir().unwrap();
        // A plant station first (operator), then the same folder for
        // engineering: the account is promoted, its password kept.
        init(tmp.path(), None).await.unwrap();
        let saved = read_credential(&tmp.path().join(CREDENTIAL_FILE)).unwrap();
        let done = init_as(tmp.path(), None, false, true).await.unwrap();
        assert!(!done.password_changed);
        let app_config =
            config::load_config(tmp.path().join(CONFIG_FILE).to_str().unwrap()).unwrap();
        let storage = Storage::new(&app_config.db_path).unwrap();
        let user = storage
            .get_user_by_username(STATION_USER)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.role, "admin");
        assert_eq!(
            read_credential(&tmp.path().join(CREDENTIAL_FILE)),
            Some(saved)
        );

        // A fresh engineering folder creates the account as admin.
        let fresh = tempfile::tempdir().unwrap();
        init_as(fresh.path(), None, false, true).await.unwrap();
        let app_config =
            config::load_config(fresh.path().join(CONFIG_FILE).to_str().unwrap()).unwrap();
        let storage = Storage::new(&app_config.db_path).unwrap();
        let user = storage
            .get_user_by_username(STATION_USER)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.role, "admin");
    }

    #[tokio::test]
    async fn init_with_new_password_renews_a_password_that_still_works() {
        let tmp = tempfile::tempdir().unwrap();
        let first = init(tmp.path(), None).await.unwrap();
        assert_eq!(first.username, STATION_USER);
        let before = read_credential(&tmp.path().join(CREDENTIAL_FILE)).unwrap();
        let again = init_with(tmp.path(), None, true).await.unwrap();
        assert!(again.password_changed);
        let after = read_credential(&tmp.path().join(CREDENTIAL_FILE)).unwrap();
        assert_ne!(before.password, after.password);
        assert!(station_user_can_sign_in(tmp.path(), &after).await);
        assert!(!station_user_can_sign_in(tmp.path(), &before).await);
    }
}
