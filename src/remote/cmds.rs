//! The client commands (except `project` and `discover`).

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{Value, json};

use super::Global;
use super::client::{Body, CliError, CliResult, Client, Credential, normalize_url};
use super::exit;
use super::output::{self, Format, field, local_time, parse_duration, parse_time};
use super::profiles::{self, Profile, Profiles};
use super::prompt;

fn now() -> i64 {
    crate::timeutil::now_secs()
}

fn arg_time(s: &str) -> CliResult<i64> {
    parse_time(s, now()).map_err(CliError::usage)
}

fn arg_duration(s: &str) -> CliResult<i64> {
    parse_duration(s).map_err(CliError::usage)
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ── login / logout / remote / whoami ──

#[derive(Args, Debug)]
pub struct LoginArgs {
    /// User name (asked when not given)
    #[arg(short, long, env = "VOLTRUS_USER")]
    pub user: Option<String>,
    /// Read the password from the first line of stdin
    #[arg(long, conflicts_with = "token_stdin")]
    pub password_stdin: bool,
    /// Save an API key instead of signing in with a password; reads it from stdin
    #[arg(long)]
    pub token_stdin: bool,
    /// Name for the saved profile (default: the server's host name)
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Do not make this profile the default
    #[arg(long)]
    pub no_default: bool,
}

pub async fn login(g: &Global, a: LoginArgs) -> CliResult<i32> {
    let path = profiles::config_path();
    let mut all = Profiles::load(&path)?;
    // The server: --server, else the profile named by --profile, else ask.
    let existing = g
        .profile
        .as_ref()
        .and_then(|n| all.profiles.get(n).cloned());
    let server = match (&g.server, &existing) {
        (Some(s), _) => normalize_url(s)?,
        (None, Some(p)) => normalize_url(&p.server)?,
        (None, None) => normalize_url(&prompt::ask("Server URL: ")?)?,
    };
    let name = a
        .name
        .clone()
        .or_else(|| g.profile.clone())
        .or_else(|| {
            all.profiles
                .iter()
                .find(|(_, p)| normalize_url(&p.server).ok().as_deref() == Some(server.as_str()))
                .map(|(n, _)| n.clone())
        })
        .unwrap_or_else(|| profiles::name_from_url(&server));
    let base = all.profiles.get(&name).cloned().unwrap_or_default();
    let insecure = g.insecure || base.insecure;
    let ca_cert = g.ca_cert.clone().or(base.ca_cert.clone());
    let http = super::client::build_http(
        insecure,
        ca_cert.as_deref(),
        Some(Duration::from_secs(g.timeout.unwrap_or(30))),
    )?;

    let mut profile = Profile {
        server: server.clone(),
        insecure,
        ca_cert,
        ..Default::default()
    };

    if a.token_stdin {
        let key = prompt::read_stdin_line()?.trim().to_string();
        if key.is_empty() {
            return Err(CliError::usage("no API key on stdin"));
        }
        let mut c = Client::with(http, server.clone(), Credential::ApiKey(key.clone()));
        let me = c.get("/api/v1/auth/me", &[]).await?;
        let valid = if me.get("authenticated").is_some() && me.get("api_key").is_some() {
            me["authenticated"].as_bool() == Some(true)
        } else {
            // Servers before 0.77 answer /auth/me for sessions only: a key
            // that reads the health devices list is valid.
            c.get("/api/v1/health", &[]).await?.get("devices").is_some()
        };
        if !valid {
            return Err(CliError::new(exit::AUTH, "the server refused this API key"));
        }
        profile.api_key = Some(key);
        profile.role = me.get("role").and_then(Value::as_str).map(str::to_string);
        profile.username = me
            .get("username")
            .and_then(Value::as_str)
            .map(str::to_string);
    } else {
        let user = match &a.user {
            Some(u) => u.clone(),
            None => prompt::ask("User name: ")?,
        };
        let password = if a.password_stdin {
            prompt::read_stdin_line()?
        } else if let Ok(p) = std::env::var("VOLTRUS_PASSWORD")
            && !p.is_empty()
        {
            p
        } else {
            prompt::ask_secret(&format!("Password for {user}: "))?
        };
        let mut c = Client::with(http, server.clone(), Credential::None);
        let mut answer = c.sign_in(&user, &password, None).await?;
        if super::client::asks_for_code(&answer) {
            if !prompt::stdin_is_terminal() {
                return Err(CliError::new(
                    exit::AUTH,
                    "this account signs in with a code from a phone too: use an API key for scripts",
                ));
            }
            let code = prompt::ask("Code from your authenticator app: ")?;
            answer = c.sign_in(&user, &password, Some(code.trim())).await?;
        }
        if answer.get("must_change_password").and_then(Value::as_bool) == Some(true) {
            if a.password_stdin || !prompt::stdin_is_terminal() {
                return Err(CliError::new(
                    exit::AUTH,
                    format!(
                        "{user} must change the password before anything else: run `voltrus login` on a terminal, or sign in to the web UI once"
                    ),
                ));
            }
            g.note(format!("The server wants a new password for {user}."));
            let new1 = prompt::ask_secret("New password: ")?;
            let new2 = prompt::ask_secret("New password again: ")?;
            if new1 != new2 {
                return Err(CliError::usage("the two new passwords differ"));
            }
            let resp = c
                .send(
                    Method::POST,
                    "/api/v1/auth/change-password",
                    &[],
                    Body::Json(json!({"old_password": password, "new_password": new1})),
                )
                .await?;
            let (acc, rf) = super::client::session_cookies(&resp);
            super::client::check(resp).await?;
            // Sign in again with the new password for a clean session. With
            // two-step sign-in that would take a second code: this session
            // outlives the change, so it is kept.
            let _ = (acc, rf);
            c.sign_in(&user, &new1, None).await?;
        }
        let Credential::Session { access, refresh } = c.credential().clone() else {
            return Err(CliError::new(exit::ERROR, "the server opened no session"));
        };
        if access.is_none() {
            return Err(CliError::new(
                exit::ERROR,
                "the server's answer had no session cookie",
            ));
        }
        profile.access_token = access;
        profile.refresh_token = refresh;
        profile.username = Some(user);
        profile.role = answer
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    let who = format!(
        "{}{}",
        profile.username.clone().unwrap_or_default(),
        profile
            .role
            .as_ref()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default()
    );
    all.profiles.insert(name.clone(), profile);
    if all.default.is_none() || !a.no_default {
        all.default = Some(name.clone());
    }
    all.save(&path)?;
    match g.output {
        Format::Json => output::println_json(&json!({
            "profile": name, "server": server, "user": who, "file": path.display().to_string()
        })),
        _ => g.note(format!(
            "Signed in to {server} as {who}. Saved as profile {name:?} in {}",
            path.display()
        )),
    }
    Ok(exit::OK)
}

pub async fn logout(g: &Global) -> CliResult<i32> {
    let path = profiles::config_path();
    let mut all = Profiles::load(&path)?;
    let Some(name) = all.pick(g.profile.as_deref()) else {
        return Err(CliError::usage("no saved profile to sign out of"));
    };
    let Some(p) = all.profiles.get(&name).cloned() else {
        return Err(CliError::usage(format!("no profile named {name:?}")));
    };
    if let Some(refresh) = &p.refresh_token {
        // Revoke the session on the server; offline is fine.
        if let Ok(http) = super::client::build_http(
            p.insecure,
            p.ca_cert.as_deref(),
            Some(Duration::from_secs(10)),
        ) {
            let mut cookie = format!("voltrus_refresh={refresh}");
            if let Some(a) = &p.access_token {
                cookie.push_str(&format!("; voltrus_token={a}"));
            }
            let _ = http
                .post(format!("{}/api/v1/auth/logout", normalize_url(&p.server)?))
                .header(reqwest::header::COOKIE, cookie)
                .send()
                .await;
        }
    }
    if let Some(e) = all.profiles.get_mut(&name) {
        e.access_token = None;
        e.refresh_token = None;
        e.api_key = None;
    }
    all.save(&path)?;
    g.note(format!("Signed out of {} (profile {name:?})", p.server));
    Ok(exit::OK)
}

#[derive(Subcommand, Debug)]
pub enum RemoteCmd {
    /// List the saved profiles
    List,
    /// Save a server without signing in (voltrus login signs in)
    Add { name: String, url: String },
    /// Forget a profile and its credential
    Remove { name: String },
    /// Make a profile the default
    Use { name: String },
    /// Show a profile (never its credential)
    Show { name: Option<String> },
}

pub fn remote(g: &Global, c: RemoteCmd) -> CliResult<i32> {
    let path = profiles::config_path();
    let mut all = Profiles::load(&path)?;
    let row = |n: &str, p: &Profile, default: bool| {
        json!({
            "name": n,
            "server": p.server,
            "user": p.username,
            "role": p.role,
            "credential": p.credential_kind(),
            "default": default,
            "insecure": p.insecure,
        })
    };
    match c {
        RemoteCmd::List => {
            let rows: Vec<Value> = all
                .profiles
                .iter()
                .map(|(n, p)| row(n, p, all.default.as_deref() == Some(n)))
                .collect();
            output::records(
                g.output,
                &rows,
                &[
                    ("name", "NAME"),
                    ("server", "SERVER"),
                    ("user", "USER"),
                    ("role", "ROLE"),
                    ("credential", "CREDENTIAL"),
                    ("default", "DEFAULT"),
                ],
            )?;
        }
        RemoteCmd::Add { name, url } => {
            let server = normalize_url(&url)?;
            let entry = all.profiles.entry(name.clone()).or_default();
            entry.server = server;
            entry.insecure = g.insecure || entry.insecure;
            if g.ca_cert.is_some() {
                entry.ca_cert = g.ca_cert.clone();
            }
            if all.default.is_none() {
                all.default = Some(name.clone());
            }
            all.save(&path)?;
            g.note(format!(
                "Saved {name:?}; sign in with: voltrus login --profile {name}"
            ));
        }
        RemoteCmd::Remove { name } => {
            if all.profiles.remove(&name).is_none() {
                return Err(CliError::not_found(format!("no profile named {name:?}")));
            }
            if all.default.as_deref() == Some(name.as_str()) {
                all.default = None;
            }
            all.save(&path)?;
            g.note(format!("Removed {name:?}"));
        }
        RemoteCmd::Use { name } => {
            if !all.profiles.contains_key(&name) {
                return Err(CliError::not_found(format!("no profile named {name:?}")));
            }
            all.default = Some(name.clone());
            all.save(&path)?;
            g.note(format!("{name:?} is the default now"));
        }
        RemoteCmd::Show { name } => {
            let Some(n) = all.pick(name.as_deref().or(g.profile.as_deref())) else {
                return Err(CliError::usage("no profile given and no default"));
            };
            let Some(p) = all.profiles.get(&n) else {
                return Err(CliError::not_found(format!("no profile named {n:?}")));
            };
            let mut v = row(&n, p, all.default.as_deref() == Some(n.as_str()));
            v["file"] = json!(path.display().to_string());
            output::object(
                g.output,
                &v,
                &[
                    ("name", "Name"),
                    ("server", "Server"),
                    ("user", "User"),
                    ("role", "Role"),
                    ("credential", "Credential"),
                    ("default", "Default"),
                    ("insecure", "Insecure TLS"),
                    ("file", "File"),
                ],
            )?;
        }
    }
    Ok(exit::OK)
}

pub async fn whoami(g: &Global) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let mut me = c.get("/api/v1/auth/me", &[]).await?;
    // /auth/me answers 200 "not signed in" rather than 401: refresh here.
    if me.get("authenticated").and_then(Value::as_bool) != Some(true)
        && matches!(
            c.credential(),
            Credential::Session {
                refresh: Some(_),
                ..
            }
        )
        && c.refresh().await?
    {
        me = c.get("/api/v1/auth/me", &[]).await?;
    }
    if me.get("authenticated").and_then(Value::as_bool) != Some(true) {
        if matches!(c.credential(), Credential::ApiKey(_)) {
            // Older servers: no answer for keys on /auth/me.
            let h = c.get("/api/v1/health", &[]).await?;
            if h.get("devices").is_some() {
                me = json!({"authenticated": true, "username": "api key", "role": null, "api_key": true});
            }
        }
        if me.get("authenticated").and_then(Value::as_bool) != Some(true) {
            return Err(CliError::new(
                exit::AUTH,
                format!("not signed in to {}: run `voltrus login`", c.base),
            ));
        }
    }
    me["server"] = json!(c.base);
    output::object(
        g.output,
        &me,
        &[("server", "Server"), ("username", "User"), ("role", "Role")],
    )?;
    Ok(exit::OK)
}

// ── status ──

#[derive(Args, Debug)]
pub struct StatusArgs {
    /// Exit with 3 when the server is not healthy or a device is offline
    #[arg(long)]
    pub check: bool,
}

pub async fn status(g: &Global, a: StatusArgs) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let health = c.get("/api/v1/health", &[]).await?;
    let signed_in = health.get("devices").is_some();
    let version = if signed_in {
        c.get("/api/v1/version", &[]).await.ok()
    } else {
        None
    };
    let system = if signed_in {
        c.get("/api/v1/system", &[]).await.ok()
    } else {
        None
    };
    let summary = if signed_in {
        c.get("/api/v1/alarms/summary", &[]).await.ok()
    } else {
        None
    };
    let devices: BTreeMap<String, String> = health
        .get("devices")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let offline: Vec<&String> = devices
        .iter()
        .filter(|(_, s)| s.as_str() != "online")
        .map(|(k, _)| k)
        .collect();
    let healthy = health.get("status").and_then(Value::as_str) == Some("ok");
    let v = json!({
        "server": c.base,
        "status": health.get("status"),
        "version": version.as_ref().and_then(|v| v.get("version")),
        "signed_in": signed_in,
        "devices_total": devices.len(),
        "devices_online": devices.len() - offline.len(),
        "devices_offline": offline,
        "alarms": summary,
        "uptime_secs": system.as_ref().and_then(|s| field(s, "process.uptime_secs")),
        "host": system.as_ref().and_then(|s| s.get("hostname")),
        "cpu_percent": system.as_ref().and_then(|s| s.get("cpu_usage")),
        "memory_percent": system.as_ref().and_then(|s| s.get("memory_percent")),
        "disk_percent": system.as_ref().and_then(|s| s.get("disk_percent")),
        "db_size_mb": system.as_ref().and_then(|s| s.get("db_size_mb")),
    });
    match g.output {
        Format::Table => {
            let s = |k: &str| output::cell(field(&v, k), false);
            println!("Server     {}", s("server"));
            println!("Status     {}", s("status"));
            if !signed_in {
                println!(
                    "           (not signed in: run `voltrus login` for devices, alarms and version)"
                );
            } else {
                println!("Version    {}", s("version"));
                println!(
                    "Devices    {} of {} online{}",
                    devices.len() - offline.len(),
                    devices.len(),
                    if offline.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; offline: {}",
                            offline
                                .iter()
                                .map(|s| s.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                );
                if let Some(sm) = &summary {
                    println!(
                        "Alarms     {} critical, {} warning, {} info active; {} shelved; {} in the last 24 h",
                        output::cell(sm.get("active_critical"), false),
                        output::cell(sm.get("active_warning"), false),
                        output::cell(sm.get("active_info"), false),
                        output::cell(sm.get("shelved"), false),
                        output::cell(sm.get("recent_24h"), false),
                    );
                }
                if system.is_some() {
                    let up = field(&v, "uptime_secs")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    println!("Uptime     {}", human_duration(up));
                    println!(
                        "Host       {}: CPU {}%, memory {}%, disk {}%, database {} MB",
                        s("host"),
                        s("cpu_percent"),
                        s("memory_percent"),
                        s("disk_percent"),
                        s("db_size_mb")
                    );
                }
            }
        }
        _ => output::object(
            g.output,
            &v,
            &[
                ("server", "server"),
                ("status", "status"),
                ("version", "version"),
                ("devices_total", "devices_total"),
                ("devices_online", "devices_online"),
                ("alarms.active_critical", "alarms_critical"),
                ("alarms.active_warning", "alarms_warning"),
            ],
        )?,
    }
    if a.check && (!healthy || !offline.is_empty()) {
        return Ok(exit::CHANGES);
    }
    Ok(exit::OK)
}

pub fn human_duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, (secs % 86400) / 3600, (secs % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 && secs % 60 == 0 {
        format!("{m}m")
    } else if m > 0 {
        format!("{m}m {}s", secs % 60)
    } else {
        format!("{secs}s")
    }
}

// ── tags ──

#[derive(Subcommand, Debug)]
pub enum TagsCmd {
    /// List tags
    List(TagFilter),
    /// One tag: configuration and current value
    Get { tag: String },
    /// Current values (all tags, or the ones named)
    Read {
        /// Tags: id, device/key, path, key or name
        tags: Vec<String>,
        #[command(flatten)]
        filter: TagFilter,
    },
    /// Stream value changes as they arrive
    Watch {
        /// Tags to watch (default: all)
        tags: Vec<String>,
        #[command(flatten)]
        filter: TagFilter,
        /// Stop after this long (e.g. 30s, 5m)
        #[arg(long, value_name = "DURATION")]
        duration: Option<String>,
        /// Stop after this many updates
        #[arg(long, value_name = "N")]
        count: Option<u64>,
    },
    /// Write a value to a tag (operator roles); asks first unless --yes
    Write {
        tag: String,
        value: String,
        /// Why (kept in the command log)
        #[arg(long)]
        reason: Option<String>,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
        /// Wait until the device confirmed the write (or it failed)
        #[arg(long)]
        wait: bool,
        /// Send the write at this time instead of now (scheduled write)
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
    },
}

#[derive(Args, Debug, Default, Clone)]
pub struct TagFilter {
    /// Only this device
    #[arg(long, short = 'd')]
    pub device: Option<String>,
    /// Text in the key, name or path
    #[arg(long, short = 's')]
    pub search: Option<String>,
    /// Path prefix, e.g. food/utilities
    #[arg(long)]
    pub path: Option<String>,
}

/// The tag list, for resolving the names people type.
pub struct Tags {
    pub all: Vec<Value>,
}

pub fn tag_ref(t: &Value) -> String {
    let key = t.get("key").and_then(Value::as_str).unwrap_or("");
    match t.get("device_id").and_then(Value::as_str) {
        Some(d) if !d.is_empty() => format!("{d}/{key}"),
        _ => key.to_string(),
    }
}

impl Tags {
    pub async fn load(c: &mut Client) -> CliResult<Self> {
        let v = c.get("/api/v1/data-sources", &[]).await?;
        let mut all = match v {
            Value::Array(a) => a,
            other => other
                .get("data_sources")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        };
        for t in &mut all {
            let r = tag_ref(t);
            t["ref"] = json!(r);
        }
        Ok(Self { all })
    }

    pub fn resolve(&self, q: &str) -> CliResult<&Value> {
        if let Ok(id) = q.parse::<i64>()
            && let Some(t) = self.all.iter().find(|t| t["id"].as_i64() == Some(id))
        {
            return Ok(t);
        }
        let s = |t: &Value, k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let tries: [&dyn Fn(&Value) -> bool; 4] = [
            &|t| s(t, "ref") == q,
            &|t| s(t, "path") == q,
            &|t| s(t, "key") == q,
            &|t| s(t, "name").eq_ignore_ascii_case(q),
        ];
        for f in tries {
            let found: Vec<&Value> = self.all.iter().filter(|t| f(t)).collect();
            match found.len() {
                0 => continue,
                1 => return Ok(found[0]),
                _ => {
                    return Err(CliError::usage(format!(
                        "{q:?} names {} tags: {}; use device/key or the id",
                        found.len(),
                        found
                            .iter()
                            .take(8)
                            .map(|t| format!("{} (id {})", s(t, "ref"), t["id"]))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
        }
        Err(CliError::not_found(format!(
            "no tag {q:?} (voltrus tags list --search {q} looks for it)"
        )))
    }

    pub fn filtered(&self, f: &TagFilter) -> Vec<&Value> {
        let s = |t: &Value, k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let needle = f.search.as_ref().map(|x| x.to_lowercase());
        self.all
            .iter()
            .filter(|t| f.device.as_ref().is_none_or(|d| &s(t, "device_id") == d))
            .filter(|t| {
                f.path
                    .as_ref()
                    .is_none_or(|p| s(t, "path").starts_with(p.as_str()))
            })
            .filter(|t| {
                needle.as_ref().is_none_or(|n| {
                    ["ref", "name", "path"]
                        .iter()
                        .any(|k| s(t, k).to_lowercase().contains(n.as_str()))
                })
            })
            .collect()
    }

    /// The tags named, or the filtered list when none are named.
    pub fn select(&self, names: &[String], f: &TagFilter) -> CliResult<Vec<&Value>> {
        if names.is_empty() {
            return Ok(self.filtered(f));
        }
        names.iter().map(|n| self.resolve(n)).collect()
    }
}

const TAG_COLS: &[output::Col] = &[
    ("id", "ID"),
    ("ref", "TAG"),
    ("name", "NAME"),
    ("unit", "UNIT"),
    ("source_type", "SOURCE"),
    ("path", "PATH"),
];

/// Current values by tag id (`GET /api/v1/data`).
async fn live_values(c: &mut Client) -> CliResult<HashMap<i64, Value>> {
    let v = c.get("/api/v1/data", &[]).await?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    x.get("id")
                        .and_then(Value::as_i64)
                        .map(|id| (id, x.clone()))
                })
                .collect()
        })
        .unwrap_or_default())
}

fn value_row(t: &Value, live: Option<&Value>) -> Value {
    let ts = live.and_then(|l| l.get("ts_ms")).and_then(Value::as_i64);
    json!({
        "id": t["id"],
        "tag": t["ref"],
        "name": t.get("name"),
        "value": live.and_then(|l| l.get("value")),
        "unit": t.get("unit"),
        "quality": live.and_then(|l| l.get("quality")),
        "status": live.and_then(|l| l.get("status")),
        "ts_ms": ts,
        "time": ts.map(local_time),
    })
}

pub async fn tags(g: &Global, cmd: TagsCmd) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    match cmd {
        TagsCmd::List(f) => {
            let tags = Tags::load(&mut c).await?;
            let rows: Vec<Value> = tags.filtered(&f).into_iter().cloned().collect();
            output::records(g.output, &rows, TAG_COLS)?;
        }
        TagsCmd::Get { tag } => {
            let tags = Tags::load(&mut c).await?;
            let t = tags.resolve(&tag)?.clone();
            let live = live_values(&mut c).await?;
            let mut v = t.clone();
            if let Some(l) = live.get(&t["id"].as_i64().unwrap_or(-1)) {
                v["value"] = l["value"].clone();
                v["quality"] = l["quality"].clone();
                v["status"] = l["status"].clone();
                v["ts_ms"] = l["ts_ms"].clone();
                if let Some(ts) = l["ts_ms"].as_i64() {
                    v["time"] = json!(local_time(ts));
                }
            }
            output::object(
                g.output,
                &v,
                &[
                    ("id", "Id"),
                    ("ref", "Tag"),
                    ("name", "Name"),
                    ("path", "Path"),
                    ("value", "Value"),
                    ("unit", "Unit"),
                    ("quality", "Quality"),
                    ("status", "Status"),
                    ("time", "Updated"),
                    ("source_type", "Source"),
                    ("min_val", "Min"),
                    ("max_val", "Max"),
                    ("warn_val", "Warning at"),
                    ("crit_val", "Critical at"),
                    ("decimals", "Decimals"),
                ],
            )?;
        }
        TagsCmd::Read {
            tags: names,
            filter,
        } => {
            let tags = Tags::load(&mut c).await?;
            let chosen = tags.select(&names, &filter)?;
            let live = live_values(&mut c).await?;
            let rows: Vec<Value> = chosen
                .iter()
                .map(|t| value_row(t, live.get(&t["id"].as_i64().unwrap_or(-1))))
                .collect();
            output::records(
                g.output,
                &rows,
                &[
                    ("tag", "TAG"),
                    ("value", "VALUE"),
                    ("unit", "UNIT"),
                    ("quality", "QUALITY"),
                    ("status", "STATUS"),
                    ("time", "UPDATED"),
                ],
            )?;
        }
        TagsCmd::Watch {
            tags: names,
            filter,
            duration,
            count,
        } => {
            let tags = Tags::load(&mut c).await?;
            let chosen = tags.select(&names, &filter)?;
            let all = names.is_empty()
                && filter.device.is_none()
                && filter.search.is_none()
                && filter.path.is_none();
            // Updates name tags by key; the device is not in the frame.
            let wanted: HashMap<String, (String, Value)> = chosen
                .iter()
                .map(|t| {
                    (
                        t["key"].as_str().unwrap_or("").to_string(),
                        (
                            t["ref"].as_str().unwrap_or("").to_string(),
                            t["unit"].clone(),
                        ),
                    )
                })
                .collect();
            let until = match &duration {
                Some(d) => Some(
                    tokio::time::Instant::now()
                        + Duration::from_secs(arg_duration(d)?.max(0) as u64),
                ),
                None => None,
            };
            let fmt = g.output;
            if fmt == Format::Csv {
                println!("ts_ms,tag,value,quality");
            } else if fmt == Format::Table {
                println!("{:<19}  {:<32}  {:>14}  QUALITY", "TIME", "TAG", "VALUE");
            }
            let mut seen: u64 = 0;
            let limit = count;
            c.stream(until, |event, data| {
                let updates: Vec<&Value> = match event {
                    "TagUpdateBatch" => data
                        .get("updates")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().collect())
                        .unwrap_or_default(),
                    "TagUpdate" => vec![data],
                    _ => return true,
                };
                for u in updates {
                    let key = u.get("tag_id").and_then(Value::as_str).unwrap_or("");
                    let (tag, unit) = match wanted.get(key) {
                        Some((r, unit)) => (r.clone(), unit.clone()),
                        None if all => (key.to_string(), Value::Null),
                        None => continue,
                    };
                    let ts = u
                        .get("ts_ms")
                        .and_then(Value::as_i64)
                        .or_else(|| u.get("ts").and_then(Value::as_i64).map(|s| s * 1000))
                        .unwrap_or(0);
                    let quality = u
                        .get("data_quality")
                        .or_else(|| u.get("quality"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let value = u.get("value").cloned().unwrap_or(Value::Null);
                    match fmt {
                        Format::Json => output::println_json_line(&json!({
                            "ts_ms": ts, "tag": tag, "value": value, "quality": quality, "unit": unit
                        })),
                        Format::Csv => println!(
                            "{ts},{tag},{},{}",
                            output::cell(Some(&value), true),
                            output::cell(Some(&quality), true)
                        ),
                        Format::Table => println!(
                            "{:<19}  {:<32}  {:>14}  {}",
                            local_time(ts),
                            tag,
                            format!(
                                "{}{}",
                                output::cell(Some(&value), false),
                                unit.as_str().map(|u| format!(" {u}")).unwrap_or_default()
                            ),
                            output::cell(Some(&quality), false)
                        ),
                    }
                    seen += 1;
                    if limit.is_some_and(|n| seen >= n) {
                        return false;
                    }
                }
                true
            })
            .await?;
        }
        TagsCmd::Write {
            tag,
            value,
            reason,
            yes,
            wait,
            at,
        } => {
            let num = parse_write_value(&value)?;
            let tags = Tags::load(&mut c).await?;
            let t = tags.resolve(&tag)?.clone();
            let id = t["id"].as_i64().unwrap_or(-1);
            let live = live_values(&mut c).await?;
            let current = live
                .get(&id)
                .and_then(|l| l.get("value"))
                .map(|v| output::cell(Some(v), false))
                .unwrap_or_else(|| "-".into());
            let unit = t["unit"].as_str().unwrap_or("");
            let scheduled = match &at {
                Some(s) => Some(arg_time(s)?),
                None => None,
            };
            let question = format!(
                "Write {} {unit} to {} ({}; now {current} {unit}){}?",
                output::format_float(num),
                t["ref"].as_str().unwrap_or(""),
                t["name"].as_str().unwrap_or(""),
                scheduled
                    .map(|s| format!(" at {}", local_time(s)))
                    .unwrap_or_default()
            );
            if !prompt::confirm(&question, yes)? {
                g.note("Not written.");
                return Ok(exit::USAGE);
            }
            let mut body = json!({"value": num, "policy": "immediate"});
            if let Some(r) = reason {
                body["reason"] = json!(r);
            }
            if let Some(s) = scheduled {
                body["scheduled_at"] = json!(s);
                body["policy"] = json!("scheduled");
            }
            let answer = c.post(&format!("/api/v1/tags/{id}/write"), body).await?;
            let command_id = answer
                .get("command_id")
                .or_else(|| answer.get("id"))
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                });
            let mut result = answer.clone();
            let mut code = exit::OK;
            if wait && let Some(cid) = &command_id {
                let deadline =
                    tokio::time::Instant::now() + Duration::from_secs(g.timeout.unwrap_or(30));
                loop {
                    let st = c
                        .get(&format!("/api/v1/commands/{}", enc(cid)), &[])
                        .await?;
                    let status = st
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if is_final_command_status(&status) {
                        result = st;
                        if status != "acked" {
                            code = exit::ERROR;
                        }
                        break;
                    }
                    if tokio::time::Instant::now() >= deadline {
                        result = st;
                        code = exit::ERROR;
                        g.note("Still not confirmed; stopped waiting.");
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
            match g.output {
                Format::Table => {
                    let status = result
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("queued");
                    println!(
                        "{} {} -> {} {unit}: {status}{}",
                        command_id
                            .as_deref()
                            .map(|c| format!("Command {c}:"))
                            .unwrap_or_default(),
                        t["ref"].as_str().unwrap_or(""),
                        output::format_float(num),
                        result
                            .get("error")
                            .or_else(|| result.get("error_message"))
                            .and_then(Value::as_str)
                            .map(|e| format!(" ({e})"))
                            .unwrap_or_default()
                    );
                }
                _ => output::object(
                    g.output,
                    &result,
                    &[("command_id", "command_id"), ("status", "status")],
                )?,
            }
            return Ok(code);
        }
    }
    Ok(exit::OK)
}

fn parse_write_value(s: &str) -> CliResult<f64> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "on" => return Ok(1.0),
        "false" | "off" => return Ok(0.0),
        _ => {}
    }
    s.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .ok_or_else(|| CliError::usage(format!("{s:?} is not a number (or true/false, on/off)")))
}

/// Commands end `acked` (the device took the value), `failed`, `expired`
/// or `cancelled`; `pending`, `queued` and `sent` are on the way.
fn is_final_command_status(s: &str) -> bool {
    matches!(s, "acked" | "failed" | "expired" | "cancelled")
}

// ── alarms ──

#[derive(Subcommand, Debug)]
pub enum AlarmsCmd {
    /// List alarms
    List {
        /// active (waiting for an operator), unresolved, acknowledged, shelved or all
        #[arg(long, default_value = "all")]
        status: String,
        /// critical, high, medium, low
        #[arg(long)]
        priority: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    /// Alarms that have not cleared (acknowledged or not)
    Active {
        /// Exit with 3 when any alarm stands (for monitoring scripts)
        #[arg(long)]
        check: bool,
        #[arg(long, default_value_t = 200)]
        limit: u32,
    },
    /// Acknowledge alarms (operator roles)
    Ack {
        /// Alarm ids
        ids: Vec<i64>,
        /// Acknowledge every active alarm
        #[arg(long, conflicts_with = "ids")]
        all: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Shelve an alarm for a while (operator roles)
    Shelve {
        id: i64,
        /// How long, e.g. 30m, 2h
        #[arg(long = "for", value_name = "DURATION")]
        duration: String,
        #[arg(long)]
        reason: String,
    },
    /// Take an alarm off the shelf
    Unshelve { id: i64 },
    /// An alarm's history: triggered, acknowledged, shelved, resolved
    Journal { id: i64 },
    /// Counts: active by severity, shelved, last 24 h
    Summary,
    /// Stream new alarms and state changes as they happen
    Watch {
        #[arg(long, value_name = "DURATION")]
        duration: Option<String>,
        #[arg(long, value_name = "N")]
        count: Option<u64>,
    },
}

const ALARM_COLS: &[output::Col] = &[
    ("id", "ID"),
    ("triggered_at_local", "TRIGGERED"),
    ("priority", "PRIORITY"),
    ("state", "STATE"),
    ("source_key", "TAG"),
    ("value", "VALUE"),
    ("message", "MESSAGE"),
];

async fn list_alarms(c: &mut Client, q: Vec<(&str, String)>) -> CliResult<Vec<Value>> {
    let v = c.get("/api/v1/alarms", &q).await?;
    let mut a = v.as_array().cloned().unwrap_or_default();
    for x in &mut a {
        output::with_local_time(x, "triggered_at");
    }
    Ok(a)
}

pub async fn alarms(g: &Global, cmd: AlarmsCmd) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    match cmd {
        AlarmsCmd::List {
            status,
            priority,
            limit,
        } => {
            let mut q = vec![("status", status), ("limit", limit.to_string())];
            if let Some(p) = priority {
                q.push(("priority", p));
            }
            let rows = list_alarms(&mut c, q).await?;
            output::records(g.output, &rows, ALARM_COLS)?;
        }
        AlarmsCmd::Active { check, limit } => {
            let rows = list_alarms(
                &mut c,
                vec![
                    ("status", "unresolved".into()),
                    ("limit", limit.to_string()),
                ],
            )
            .await?;
            output::records(g.output, &rows, ALARM_COLS)?;
            if check && !rows.is_empty() {
                return Ok(exit::CHANGES);
            }
        }
        AlarmsCmd::Ack { ids, all, yes } => {
            if all {
                let active = list_alarms(
                    &mut c,
                    vec![("status", "active".into()), ("limit", "1000".into())],
                )
                .await?;
                if active.is_empty() {
                    g.note("No alarm waits for acknowledgement.");
                    return Ok(exit::OK);
                }
                if !prompt::confirm(
                    &format!("Acknowledge all {} active alarms?", active.len()),
                    yes,
                )? {
                    return Ok(exit::USAGE);
                }
                let r = c
                    .json(Method::POST, "/api/v1/alarms", &[], Body::Json(json!({})))
                    .await?;
                print_done(g, &r, &format!("Acknowledged {} alarms", active.len()))?;
            } else {
                if ids.is_empty() {
                    return Err(CliError::usage("name the alarm ids, or pass --all"));
                }
                let mut failed = 0;
                for id in &ids {
                    // The server answers ok for an alarm that does not exist.
                    if !alarm_exists(&mut c, *id).await? {
                        failed += 1;
                        eprintln!("Alarm {id}: no such alarm");
                        if ids.len() == 1 {
                            return Ok(exit::NOT_FOUND);
                        }
                        continue;
                    }
                    match c
                        .json(
                            Method::POST,
                            &format!("/api/v1/alarms/{id}/acknowledge"),
                            &[],
                            Body::Json(json!({})),
                        )
                        .await
                    {
                        Ok(_) => g.note(format!("Acknowledged alarm {id}")),
                        Err(e) if ids.len() > 1 => {
                            failed += 1;
                            eprintln!("Alarm {id}: {}", e.message);
                        }
                        Err(e) => return Err(e),
                    }
                }
                if failed > 0 {
                    return Ok(exit::ERROR);
                }
            }
        }
        AlarmsCmd::Shelve {
            id,
            duration,
            reason,
        } => {
            let secs = arg_duration(&duration)?;
            if secs <= 0 {
                return Err(CliError::usage("--for must be longer than 0"));
            }
            let r = c
                .post(
                    &format!("/api/v1/alarms/{id}/shelf"),
                    json!({"duration_secs": secs, "reason": reason}),
                )
                .await?;
            print_done(
                g,
                &r,
                &format!("Shelved alarm {id} for {}", human_duration(secs as u64)),
            )?;
        }
        AlarmsCmd::Unshelve { id } => {
            let r = c
                .json(
                    Method::POST,
                    &format!("/api/v1/alarms/{id}/unshelf"),
                    &[],
                    Body::Json(json!({})),
                )
                .await?;
            print_done(g, &r, &format!("Unshelved alarm {id}"))?;
        }
        AlarmsCmd::Journal { id } => {
            let v = c.get(&format!("/api/v1/alarms/{id}/journal"), &[]).await?;
            let mut rows = v.as_array().cloned().unwrap_or_default();
            for r in &mut rows {
                output::with_local_time(r, "at");
            }
            output::records(
                g.output,
                &rows,
                &[("at_local", "TIME"), ("event", "EVENT"), ("actor", "BY")],
            )?;
        }
        AlarmsCmd::Summary => {
            let v = c.get("/api/v1/alarms/summary", &[]).await?;
            output::object(
                g.output,
                &v,
                &[
                    ("active_critical", "Active critical"),
                    ("active_warning", "Active warning"),
                    ("active_info", "Active info"),
                    ("shelved", "Shelved"),
                    ("recent_24h", "Last 24 h"),
                    ("avg_ack_time_secs", "Mean ack time (s)"),
                ],
            )?;
        }
        AlarmsCmd::Watch { duration, count } => {
            let until = match &duration {
                Some(d) => Some(
                    tokio::time::Instant::now()
                        + Duration::from_secs(arg_duration(d)?.max(0) as u64),
                ),
                None => None,
            };
            let fmt = g.output;
            if fmt == Format::Table {
                println!(
                    "{:<19}  {:<8}  {:<12}  {:<24}  DETAIL",
                    "TIME", "ALARM", "EVENT", "TAG"
                );
            } else if fmt == Format::Csv {
                println!("ts,alarm_id,event,tag,detail");
            }
            let mut seen = 0u64;
            c.stream(until, |event, d| {
                let (ev, detail) = match event {
                    "Alarm" => (
                        format!(
                            "raised:{}",
                            d.get("severity").and_then(Value::as_str).unwrap_or("")
                        ),
                        d.get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ),
                    "AlarmUpdate" => (
                        d.get("event")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        d.get("actor")
                            .and_then(Value::as_str)
                            .map(|a| format!("by {a}"))
                            .unwrap_or_default(),
                    ),
                    _ => return true,
                };
                let ts = d.get("ts").and_then(Value::as_i64).unwrap_or(0);
                let id = d.get("alarm_id").and_then(Value::as_i64).unwrap_or(0);
                let tag = d.get("tag_id").and_then(Value::as_str).unwrap_or("");
                match fmt {
                    Format::Json => {
                        let mut v = d.clone();
                        v["type"] = json!(event);
                        output::println_json_line(&v);
                    }
                    Format::Csv => {
                        let mut w = csv::Writer::from_writer(std::io::stdout());
                        let _ = w.write_record([
                            ts.to_string(),
                            id.to_string(),
                            ev.clone(),
                            tag.to_string(),
                            detail.clone(),
                        ]);
                        let _ = w.flush();
                    }
                    Format::Table => println!(
                        "{:<19}  {:<8}  {:<12}  {:<24}  {detail}",
                        local_time(ts),
                        id,
                        ev,
                        tag
                    ),
                }
                seen += 1;
                count.is_none_or(|n| seen < n)
            })
            .await?;
        }
    }
    Ok(exit::OK)
}

async fn alarm_exists(c: &mut Client, id: i64) -> CliResult<bool> {
    let j = c.get(&format!("/api/v1/alarms/{id}/journal"), &[]).await?;
    Ok(j.as_array().is_some_and(|a| !a.is_empty()))
}

fn print_done(g: &Global, answer: &Value, msg: &str) -> CliResult<()> {
    match g.output {
        Format::Json => output::println_json(answer),
        _ => g.note(msg),
    }
    Ok(())
}

// ── events / audit ──

#[derive(Args, Debug)]
pub struct EventsArgs {
    #[arg(long, short = 'd')]
    pub device: Option<String>,
    /// Metric (tag key)
    #[arg(long)]
    pub metric: Option<String>,
    /// From this time (e.g. 1h, 2026-12-30 08:00)
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,
    #[arg(long, default_value_t = 100)]
    pub limit: u32,
    /// Keep printing new events as they are recorded
    #[arg(long, short = 'f')]
    pub follow: bool,
    /// How often --follow asks
    #[arg(long, default_value = "2s", value_name = "DURATION")]
    pub interval: String,
}

pub async fn events(g: &Global, a: EventsArgs) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let mut q: Vec<(&str, String)> = vec![("limit", a.limit.to_string())];
    if let Some(d) = &a.device {
        q.push(("device_id", d.clone()));
    }
    if let Some(m) = &a.metric {
        q.push(("metric", m.clone()));
    }
    if let Some(s) = &a.since {
        q.push(("from_ms", (arg_time(s)? * 1000).to_string()));
    }
    if let Some(u) = &a.until {
        q.push(("to_ms", (arg_time(u)? * 1000).to_string()));
    }
    let cols: &[output::Col] = &[
        ("id", "ID"),
        ("time_local", "TIME"),
        ("device_id", "DEVICE"),
        ("metric", "METRIC"),
        ("value", "VALUE"),
        ("kind", "KIND"),
    ];
    let fetch = |v: Value| -> Vec<Value> {
        let mut rows = v.as_array().cloned().unwrap_or_default();
        rows.reverse(); // oldest first
        for r in &mut rows {
            let ts = r
                .get("source_ts_ms")
                .or_else(|| r.get("ts_ms"))
                .or_else(|| r.get("received_ts_ms"))
                .and_then(Value::as_i64);
            if let Some(ts) = ts {
                r["time_local"] = json!(local_time(ts));
            }
        }
        rows
    };
    let rows = fetch(c.get("/api/v1/events", &q).await?);
    let mut last_id = rows
        .iter()
        .filter_map(|r| r["id"].as_i64())
        .max()
        .unwrap_or(0);
    if !a.follow {
        output::records(g.output, &rows, cols)?;
        return Ok(exit::OK);
    }
    let interval = Duration::from_secs(arg_duration(&a.interval)?.max(1) as u64);
    print_stream_rows(g.output, &rows, cols, true);
    loop {
        tokio::time::sleep(interval).await;
        let rows = fetch(c.get("/api/v1/events", &q).await?);
        let new: Vec<Value> = rows
            .into_iter()
            .filter(|r| r["id"].as_i64().unwrap_or(0) > last_id)
            .collect();
        if let Some(m) = new.iter().filter_map(|r| r["id"].as_i64()).max() {
            last_id = m;
        }
        print_stream_rows(g.output, &new, cols, false);
    }
}

/// Rows of a --follow listing: JSON lines, CSV (header once) or a table.
fn print_stream_rows(fmt: Format, rows: &[Value], cols: &[output::Col], first: bool) {
    match fmt {
        Format::Json => rows.iter().for_each(output::println_json_line),
        Format::Csv => {
            let mut w = csv::Writer::from_writer(std::io::stdout());
            if first {
                let _ = w.write_record(cols.iter().map(|(k, _)| *k));
            }
            for r in rows {
                let _ = w.write_record(cols.iter().map(|(k, _)| output::cell(field(r, k), true)));
            }
            let _ = w.flush();
        }
        Format::Table => {
            if first {
                println!(
                    "{}",
                    cols.iter().map(|(_, h)| *h).collect::<Vec<_>>().join("  ")
                );
            }
            for r in rows {
                println!(
                    "{}",
                    cols.iter()
                        .map(|(k, _)| output::cell(field(r, k), false))
                        .collect::<Vec<_>>()
                        .join("  ")
                );
            }
        }
    }
}

#[derive(Args, Debug)]
pub struct AuditArgs {
    /// Only this user
    #[arg(long)]
    pub user: Option<String>,
    /// Only this action (e.g. login_success, project_import, tag_write)
    #[arg(long)]
    pub action: Option<String>,
    /// Text anywhere in the entry
    #[arg(long, short = 's')]
    pub search: Option<String>,
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,
    #[arg(long, default_value_t = 50)]
    pub limit: u32,
    /// Keep printing new entries
    #[arg(long, short = 'f')]
    pub follow: bool,
    #[arg(long, default_value = "5s", value_name = "DURATION")]
    pub interval: String,
}

pub async fn audit(g: &Global, a: AuditArgs) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let mut q: Vec<(&str, String)> = vec![("limit", a.limit.to_string()), ("page", "1".into())];
    if let Some(u) = &a.user {
        q.push(("username", u.clone()));
    }
    if let Some(x) = &a.action {
        q.push(("action", x.clone()));
    }
    if let Some(s) = &a.search {
        q.push(("search", s.clone()));
    }
    if let Some(s) = &a.since {
        q.push(("from", arg_time(s)?.to_string()));
    }
    if let Some(s) = &a.until {
        q.push(("to", arg_time(s)?.to_string()));
    }
    let cols: &[output::Col] = &[
        ("id", "ID"),
        ("created_at_local", "TIME"),
        ("username", "USER"),
        ("action", "ACTION"),
        ("resource", "RESOURCE"),
        ("details", "DETAILS"),
    ];
    let fetch = |v: Value| -> Vec<Value> {
        let mut rows = v
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        rows.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
        for r in &mut rows {
            output::with_local_time(r, "created_at");
        }
        rows
    };
    let rows = fetch(c.get("/api/v1/audit", &q).await?);
    let mut last = rows
        .iter()
        .filter_map(|r| r["id"].as_i64())
        .max()
        .unwrap_or(0);
    if !a.follow {
        output::records(g.output, &rows, cols)?;
        return Ok(exit::OK);
    }
    let interval = Duration::from_secs(arg_duration(&a.interval)?.max(1) as u64);
    print_stream_rows(g.output, &rows, cols, true);
    loop {
        tokio::time::sleep(interval).await;
        let new: Vec<Value> = fetch(c.get("/api/v1/audit", &q).await?)
            .into_iter()
            .filter(|r| r["id"].as_i64().unwrap_or(0) > last)
            .collect();
        if let Some(m) = new.iter().filter_map(|r| r["id"].as_i64()).max() {
            last = m;
        }
        print_stream_rows(g.output, &new, cols, false);
    }
}

// ── history ──

#[derive(Args, Debug)]
pub struct HistoryArgs {
    /// Tags: id, device/key, path, key or name
    #[arg(required = true)]
    pub tags: Vec<String>,
    /// Start (default: --last before --to)
    #[arg(long, value_name = "TIME")]
    pub from: Option<String>,
    /// End (default: now)
    #[arg(long, value_name = "TIME")]
    pub to: Option<String>,
    /// Length of the range when --from is not given
    #[arg(long, default_value = "1h", value_name = "DURATION")]
    pub last: String,
    /// raw (every stored value), or avg, min, max, count, sum, first, last per --interval
    #[arg(long, default_value = "raw")]
    pub agg: String,
    /// Aggregation window, e.g. 30s, 5m, 1h, 1d
    #[arg(long, default_value = "5m", value_name = "DURATION")]
    pub interval: String,
    /// Read the server's hourly or daily rollups (--interval 1h or 1d) instead
    /// of aggregating the stored values here: fast over months, and still there
    /// after the raw values passed their retention
    #[arg(long)]
    pub rollup: bool,
    /// One column per tag, one row per time (CSV and table)
    #[arg(long)]
    pub wide: bool,
    /// Write to this file instead of stdout
    #[arg(long, value_name = "PATH")]
    pub file: Option<String>,
    /// At most this many rows per tag (0: all)
    #[arg(long, default_value_t = 0)]
    pub limit: usize,
}

pub async fn history(g: &Global, a: HistoryArgs) -> CliResult<i32> {
    let agg = a.agg.to_ascii_lowercase();
    if !matches!(
        agg.as_str(),
        "raw" | "avg" | "min" | "max" | "count" | "sum" | "first" | "last"
    ) {
        return Err(CliError::usage(
            "--agg: raw, avg, min, max, count, sum, first or last",
        ));
    }
    let bucket = arg_duration(&a.interval)?;
    if agg != "raw" && bucket <= 0 {
        return Err(CliError::usage("--interval must be longer than 0"));
    }
    if a.rollup {
        if agg == "raw" || matches!(agg.as_str(), "first" | "last") {
            return Err(CliError::usage(
                "--rollup goes with --agg avg, min, max, count or sum",
            ));
        }
        if !matches!(a.interval.as_str(), "1h" | "1d") {
            return Err(CliError::usage("--rollup goes with --interval 1h or 1d"));
        }
    }
    let to = match &a.to {
        Some(t) => arg_time(t)?,
        None => now(),
    };
    let from = match &a.from {
        Some(f) => arg_time(f)?,
        None => to - arg_duration(&a.last)?,
    };
    if from >= to {
        return Err(CliError::usage(
            "the range is empty: --from must be before --to",
        ));
    }
    let mut c = Client::connect(&g.target())?;
    let tags = Tags::load(&mut c).await?;
    let chosen: Vec<Value> = a
        .tags
        .iter()
        .map(|n| tags.resolve(n).cloned())
        .collect::<CliResult<_>>()?;
    let mut rows: Vec<Value> = Vec::new();
    for t in &chosen {
        let device = t["device_id"].as_str().unwrap_or("").to_string();
        let metric = t["key"].as_str().unwrap_or("").to_string();
        let tag = t["ref"].as_str().unwrap_or("").to_string();
        let mut offset = 0usize;
        let page = 10_000usize;
        loop {
            let mut q: Vec<(&str, String)> = vec![
                ("from", from.to_string()),
                ("to", to.to_string()),
                ("metric", metric.clone()),
                ("limit", page.to_string()),
                ("offset", offset.to_string()),
            ];
            if !device.is_empty() {
                q.push(("device", device.clone()));
            }
            if a.rollup {
                q.push(("aggregation", agg.clone()));
                q.push(("interval", a.interval.clone()));
            }
            let v = c.get("/api/v1/data/export", &q).await?;
            let data = v
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let n = data.len();
            for d in data {
                let ts = d.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
                rows.push(json!({
                    "timestamp": ts,
                    "time": iso_utc(ts),
                    "tag": tag,
                    "device": d.get("device").cloned().unwrap_or(json!(device)),
                    "metric": d.get("metric").cloned().unwrap_or(json!(metric)),
                    "value": d.get("value"),
                }));
                if a.limit > 0 && rows.iter().filter(|r| r["tag"] == tag).count() >= a.limit {
                    break;
                }
            }
            let total = field(&v, "meta.total").and_then(Value::as_u64).unwrap_or(0) as usize;
            offset += n;
            let reached_limit =
                a.limit > 0 && rows.iter().filter(|r| r["tag"] == tag).count() >= a.limit;
            if n == 0 || offset >= total || reached_limit {
                break;
            }
        }
    }
    rows.sort_by(|x, y| {
        x["timestamp"]
            .as_i64()
            .cmp(&y["timestamp"].as_i64())
            .then_with(|| x["tag"].as_str().cmp(&y["tag"].as_str()))
    });
    if agg != "raw" && !a.rollup {
        rows = aggregate(&rows, &agg, bucket);
    }
    g.note(format!(
        "{} values of {} tag(s), {} to {}{}",
        rows.len(),
        chosen.len(),
        local_time(from),
        local_time(to),
        if agg == "raw" {
            String::new()
        } else {
            format!(
                ", {agg} per {}{}",
                a.interval,
                if a.rollup { " (server rollups)" } else { "" }
            )
        }
    ));

    // Redirect stdout to the file for the printers below.
    let mut text: Vec<u8> = Vec::new();
    {
        use std::io::Write;
        let out: &mut dyn Write = &mut text;
        if a.wide {
            let names: Vec<String> = chosen
                .iter()
                .map(|t| t["ref"].as_str().unwrap_or("").to_string())
                .collect();
            let mut by_ts: BTreeMap<i64, HashMap<String, Value>> = BTreeMap::new();
            for r in &rows {
                by_ts
                    .entry(r["timestamp"].as_i64().unwrap_or(0))
                    .or_default()
                    .insert(
                        r["tag"].as_str().unwrap_or("").to_string(),
                        r["value"].clone(),
                    );
            }
            match g.output {
                Format::Json => {
                    let arr: Vec<Value> = by_ts
                        .iter()
                        .map(|(ts, vals)| {
                            let mut o = serde_json::Map::new();
                            o.insert("timestamp".into(), json!(ts));
                            o.insert("time".into(), json!(iso_utc(*ts)));
                            for n in &names {
                                o.insert(n.clone(), vals.get(n).cloned().unwrap_or(Value::Null));
                            }
                            Value::Object(o)
                        })
                        .collect();
                    writeln!(
                        out,
                        "{}",
                        serde_json::to_string_pretty(&arr).unwrap_or_default()
                    )?;
                }
                fmt => {
                    let csv = fmt == Format::Csv;
                    let mut w = csv::WriterBuilder::new()
                        .delimiter(if csv { b',' } else { b'\t' })
                        .from_writer(out);
                    let mut header = vec!["time".to_string()];
                    header.extend(names.iter().cloned());
                    w.write_record(&header)
                        .map_err(|e| CliError::new(exit::ERROR, e.to_string()))?;
                    for (ts, vals) in &by_ts {
                        let mut rec = vec![if csv { iso_utc(*ts) } else { local_time(*ts) }];
                        for n in &names {
                            rec.push(output::cell(vals.get(n), csv));
                        }
                        w.write_record(&rec)
                            .map_err(|e| CliError::new(exit::ERROR, e.to_string()))?;
                    }
                    w.flush()?;
                }
            }
        } else {
            match g.output {
                Format::Json => writeln!(
                    out,
                    "{}",
                    serde_json::to_string_pretty(&rows).unwrap_or_default()
                )?,
                Format::Csv => {
                    let mut w = csv::Writer::from_writer(out);
                    w.write_record(["timestamp", "time", "tag", "device", "metric", "value"])
                        .map_err(|e| CliError::new(exit::ERROR, e.to_string()))?;
                    for r in &rows {
                        w.write_record(
                            ["timestamp", "time", "tag", "device", "metric", "value"]
                                .iter()
                                .map(|k| output::cell(r.get(*k), true)),
                        )
                        .map_err(|e| CliError::new(exit::ERROR, e.to_string()))?;
                    }
                    w.flush()?;
                }
                Format::Table => {
                    let width = rows
                        .iter()
                        .map(|r| r["tag"].as_str().unwrap_or("").len())
                        .max()
                        .unwrap_or(3)
                        .max(3);
                    writeln!(out, "{:<19}  {:<width$}  VALUE", "TIME", "TAG")?;
                    for r in &rows {
                        writeln!(
                            out,
                            "{:<19}  {:<width$}  {}",
                            local_time(r["timestamp"].as_i64().unwrap_or(0)),
                            r["tag"].as_str().unwrap_or(""),
                            output::cell(r.get("value"), false)
                        )?;
                    }
                }
            }
        }
    }
    match &a.file {
        Some(path) => {
            std::fs::write(path, &text)
                .map_err(|e| CliError::new(exit::ERROR, format!("cannot write {path}: {e}")))?;
            g.note(format!("Wrote {path}"));
        }
        None => {
            use std::io::Write;
            std::io::stdout().write_all(&text)?;
        }
    }
    Ok(exit::OK)
}

/// Aggregate time-sorted raw rows per tag into buckets of `bucket` seconds
/// (aligned to multiples of it since 1970, so in UTC). The average is the
/// mean of the stored values, as the server's rollups compute it.
pub fn aggregate(rows: &[Value], agg: &str, bucket: i64) -> Vec<Value> {
    let mut groups: BTreeMap<(i64, String), Vec<&Value>> = BTreeMap::new();
    for r in rows {
        let ts = r["timestamp"].as_i64().unwrap_or(0);
        let start = ts.div_euclid(bucket) * bucket;
        groups
            .entry((start, r["tag"].as_str().unwrap_or("").to_string()))
            .or_default()
            .push(r);
    }
    groups
        .into_iter()
        .filter_map(|((start, _), members)| {
            let vals: Vec<f64> = members.iter().filter_map(|m| m["value"].as_f64()).collect();
            if vals.is_empty() {
                return None;
            }
            let v = match agg {
                "avg" => vals.iter().sum::<f64>() / vals.len() as f64,
                "min" => vals.iter().copied().fold(f64::INFINITY, f64::min),
                "max" => vals.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                "count" => vals.len() as f64,
                "sum" => vals.iter().sum(),
                "first" => vals[0],
                "last" => vals[vals.len() - 1],
                _ => return None,
            };
            let first = members[0];
            Some(json!({
                "timestamp": start,
                "time": iso_utc(start),
                "tag": first["tag"],
                "device": first["device"],
                "metric": first["metric"],
                "value": if agg == "count" { json!(vals.len()) } else { json!(v) },
            }))
        })
        .collect()
}

fn iso_utc(ts: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| ts.to_string())
}

// ── devices ──

#[derive(Subcommand, Debug)]
pub enum DevicesCmd {
    /// Devices with status, values and their quality
    List,
    /// One device, with its values
    Get { id: String },
}

/// A device row from a `/api/v1/live` snapshot plus the tag count.
fn device_row(snap: &Value, tag_counts: &HashMap<String, usize>) -> Value {
    let id = snap["device_id"].as_str().unwrap_or("").to_string();
    let metrics = snap.get("metrics").and_then(Value::as_object);
    let values = metrics.map(|m| m.len()).unwrap_or(0);
    let mut bad = 0;
    let mut uncertain = 0;
    if let Some(q) = snap.get("quality").and_then(Value::as_object) {
        for v in q.values() {
            let s = v.as_str().unwrap_or("");
            if s.starts_with("bad") || s == "bad" {
                bad += 1;
            } else if s.starts_with("uncertain") {
                uncertain += 1;
            }
        }
    }
    let ts = snap
        .get("ts_ms")
        .and_then(Value::as_i64)
        .filter(|t| *t > 0)
        .or_else(|| {
            snap.get("timestamp")
                .and_then(Value::as_i64)
                .map(|s| s * 1000)
        });
    let age = ts.map(|t| (crate::timeutil::now_millis() - t).max(0));
    json!({
        "id": id,
        "protocol": snap.get("protocol").cloned().unwrap_or(Value::Null),
        "status": snap.get("status"),
        "simulated": snap.get("simulated"),
        "tags": tag_counts.get(&id).copied().unwrap_or(0),
        "values": values,
        "good": values.saturating_sub(bad + uncertain),
        "uncertain": uncertain,
        "bad": bad,
        "last_update_ms": ts,
        "last_update": ts.map(local_time),
        "age_secs": age.map(|a| a / 1000),
    })
}

pub async fn devices(g: &Global, cmd: DevicesCmd) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let live = c.get("/api/v1/live", &[]).await?;
    let snaps = live
        .get("devices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tags = Tags::load(&mut c).await.map(|t| t.all).unwrap_or_default();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for t in &tags {
        if let Some(d) = t["device_id"].as_str() {
            *counts.entry(d.to_string()).or_default() += 1;
        }
    }
    match cmd {
        DevicesCmd::List => {
            let mut rows: Vec<Value> = snaps.iter().map(|s| device_row(s, &counts)).collect();
            rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
            output::records(
                g.output,
                &rows,
                &[
                    ("id", "DEVICE"),
                    ("protocol", "PROTOCOL"),
                    ("status", "STATUS"),
                    ("tags", "TAGS"),
                    ("good", "GOOD"),
                    ("uncertain", "UNCERTAIN"),
                    ("bad", "BAD"),
                    ("last_update", "LAST UPDATE"),
                    ("age_secs", "AGE S"),
                ],
            )?;
        }
        DevicesCmd::Get { id } => {
            let Some(snap) = snaps
                .iter()
                .find(|s| s["device_id"].as_str() == Some(id.as_str()))
            else {
                return Err(CliError::not_found(format!(
                    "no device {id:?} (voltrus devices list)"
                )));
            };
            let mut row = device_row(snap, &counts);
            if g.output == Format::Json {
                row["metrics"] = snap.get("metrics").cloned().unwrap_or(Value::Null);
                row["quality"] = snap.get("quality").cloned().unwrap_or(json!({}));
                output::println_json(&row);
            } else {
                output::object(
                    g.output,
                    &row,
                    &[
                        ("id", "Device"),
                        ("protocol", "Protocol"),
                        ("status", "Status"),
                        ("simulated", "Simulated"),
                        ("tags", "Tags"),
                        ("good", "Good values"),
                        ("uncertain", "Uncertain"),
                        ("bad", "Bad"),
                        ("last_update", "Last update"),
                        ("age_secs", "Age (s)"),
                    ],
                )?;
            }
        }
    }
    Ok(exit::OK)
}

// ── users ──

#[derive(Subcommand, Debug)]
pub enum UsersCmd {
    /// List accounts
    List,
    /// Create an account; asks for the password unless --password-stdin
    Add {
        username: String,
        /// admin, operator, viewer, … (the server's roles)
        #[arg(long, default_value = "viewer")]
        role: String,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Disable an account (it can no longer sign in)
    Disable { username: String },
    /// Enable a disabled account
    Enable { username: String },
    /// Change an account's role
    SetRole { username: String, role: String },
    /// Set an account's password; asks unless --password-stdin
    Passwd {
        username: String,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Delete an account
    Remove {
        username: String,
        #[arg(short, long)]
        yes: bool,
    },
}

async fn user_id(c: &mut Client, name: &str) -> CliResult<i64> {
    let v = c.get("/api/v1/users", &[]).await?;
    v.as_array()
        .and_then(|a| a.iter().find(|u| u["username"].as_str() == Some(name)))
        .and_then(|u| u["id"].as_i64())
        .ok_or_else(|| CliError::not_found(format!("no user {name:?}")))
}

fn new_password(stdin: bool, who: &str) -> CliResult<String> {
    if stdin {
        return prompt::read_stdin_line();
    }
    let p1 = prompt::ask_secret(&format!("Password for {who}: "))?;
    let p2 = prompt::ask_secret("Again: ")?;
    if p1 != p2 {
        return Err(CliError::usage("the two passwords differ"));
    }
    Ok(p1)
}

pub async fn users(g: &Global, cmd: UsersCmd) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    match cmd {
        UsersCmd::List => {
            let v = c.get("/api/v1/users", &[]).await?;
            let rows = v.as_array().cloned().unwrap_or_default();
            output::records(
                g.output,
                &rows,
                &[
                    ("id", "ID"),
                    ("username", "USER"),
                    ("role", "ROLE"),
                    ("disabled", "DISABLED"),
                    ("must_change_password", "MUST CHANGE PASSWORD"),
                ],
            )?;
        }
        UsersCmd::Add {
            username,
            role,
            password_stdin,
        } => {
            let password = new_password(password_stdin, &username)?;
            let r = c
                .post(
                    "/api/v1/users",
                    json!({"username": username, "password": password, "role": role}),
                )
                .await?;
            print_done(g, &r, &format!("Created {username} ({role})"))?;
        }
        UsersCmd::Disable { username } => {
            let id = user_id(&mut c, &username).await?;
            let r = c
                .put(&format!("/api/v1/users/{id}"), json!({"disabled": true}))
                .await?;
            print_done(g, &r, &format!("Disabled {username}"))?;
        }
        UsersCmd::Enable { username } => {
            let id = user_id(&mut c, &username).await?;
            let r = c
                .put(&format!("/api/v1/users/{id}"), json!({"disabled": false}))
                .await?;
            print_done(g, &r, &format!("Enabled {username}"))?;
        }
        UsersCmd::SetRole { username, role } => {
            let id = user_id(&mut c, &username).await?;
            let r = c
                .put(&format!("/api/v1/users/{id}"), json!({"role": role}))
                .await?;
            print_done(g, &r, &format!("{username} is {role} now"))?;
        }
        UsersCmd::Passwd {
            username,
            password_stdin,
        } => {
            let id = user_id(&mut c, &username).await?;
            let password = new_password(password_stdin, &username)?;
            let r = c
                .put(
                    &format!("/api/v1/users/{id}"),
                    json!({"password": password}),
                )
                .await?;
            print_done(g, &r, &format!("Set the password of {username}"))?;
        }
        UsersCmd::Remove { username, yes } => {
            let id = user_id(&mut c, &username).await?;
            if !prompt::confirm(&format!("Delete the account {username}?"), yes)? {
                return Ok(exit::USAGE);
            }
            let r = c
                .json(
                    Method::DELETE,
                    &format!("/api/v1/users/{id}"),
                    &[],
                    Body::None,
                )
                .await?;
            print_done(g, &r, &format!("Deleted {username}"))?;
        }
    }
    Ok(exit::OK)
}

// ── screens ──

#[derive(Subcommand, Debug)]
pub enum ScreensCmd {
    /// List screens
    List,
    /// A screen as a project YAML file (apply it elsewhere with `voltrus project apply`; admin)
    Export {
        /// Screen id or name
        screen: String,
        /// Write to this file instead of stdout
        #[arg(long, value_name = "PATH")]
        file: Option<String>,
        /// The published version instead of the draft
        #[arg(long)]
        published: bool,
    },
}

pub async fn screens(g: &Global, cmd: ScreensCmd) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let list = c.get("/api/v1/screens", &[]).await?;
    let list = list.as_array().cloned().unwrap_or_default();
    match cmd {
        ScreensCmd::List => {
            output::records(
                g.output,
                &list,
                &[
                    ("id", "ID"),
                    ("name", "NAME"),
                    ("type", "TYPE"),
                    ("screen_view", "VIEW"),
                    ("sort_order", "ORDER"),
                ],
            )?;
        }
        ScreensCmd::Export {
            screen,
            file,
            published,
        } => {
            let found: Vec<&Value> = list
                .iter()
                .filter(|s| s["id"].as_str() == Some(screen.as_str()))
                .chain(list.iter().filter(|s| {
                    s["id"].as_str() != Some(screen.as_str())
                        && s["name"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&screen))
                }))
                .collect();
            let Some(s) = found.first() else {
                return Err(CliError::not_found(format!(
                    "no screen {screen:?} (voltrus screens list)"
                )));
            };
            let id = s["id"].as_str().unwrap_or("").to_string();
            let mut q = vec![];
            if published {
                q.push(("published", "true".to_string()));
            }
            let yaml = c
                .text(Method::GET, "/api/v1/project/export", &q, Body::None)
                .await?;
            let doc = crate::project_yaml::parse_project_yaml(&yaml).map_err(|e| {
                CliError::new(
                    exit::ERROR,
                    format!("the server's project is unreadable: {e:#}"),
                )
            })?;
            let text = super::project::screen_only(&doc, &id)?;
            match file {
                Some(path) => {
                    std::fs::write(&path, text)?;
                    g.note(format!("Wrote screen {id} to {path}"));
                }
                None => print!("{text}"),
            }
        }
    }
    Ok(exit::OK)
}

// ── api ──

#[derive(Args, Debug)]
pub struct ApiArgs {
    /// Path, e.g. /api/v1/alarms/summary (the /api/v1 prefix may be left out)
    pub path: String,
    /// HTTP method
    #[arg(short = 'X', long, default_value = "GET")]
    pub method: String,
    /// JSON body, or @FILE to read it from a file (@- for stdin)
    #[arg(short = 'd', long)]
    pub data: Option<String>,
    /// Query parameters as key=value (repeatable)
    #[arg(short = 'f', long = "field", value_name = "KEY=VALUE")]
    pub fields: Vec<String>,
}

pub async fn api(g: &Global, a: ApiArgs) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let method = Method::from_bytes(a.method.to_ascii_uppercase().as_bytes())
        .map_err(|_| CliError::usage(format!("{} is not an HTTP method", a.method)))?;
    let path = if a.path.starts_with("/api/")
        || a.path.starts_with("api/")
        || a.path == "/metrics"
        || a.path.starts_with("/mcp")
    {
        a.path.clone()
    } else {
        format!("/api/v1/{}", a.path.trim_start_matches('/'))
    };
    let q: Vec<(String, String)> = a
        .fields
        .iter()
        .map(|f| {
            f.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| CliError::usage(format!("--field {f:?}: use key=value")))
        })
        .collect::<CliResult<_>>()?;
    let qref: Vec<(&str, String)> = q.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let body = match &a.data {
        None => Body::None,
        Some(d) => {
            let text = if d == "@-" {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
                s
            } else if let Some(p) = d.strip_prefix('@') {
                std::fs::read_to_string(p)?
            } else {
                d.clone()
            };
            match serde_json::from_str::<Value>(&text) {
                Ok(v) => Body::Json(v),
                Err(_) => Body::Text(text, "application/yaml"),
            }
        }
    };
    let resp = c.send(method, &path, &qref, body).await?;
    let resp = super::client::check(resp).await?;
    let text = resp.text().await.unwrap_or_default();
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => output::println_json(&v),
        Err(_) => print!("{text}"),
    }
    Ok(exit::OK)
}

// ── completions ──

#[derive(Args, Debug)]
pub struct CompletionsArgs {
    /// bash, zsh, fish, powershell or elvish
    pub shell: clap_complete::Shell,
}

pub fn completions(a: CompletionsArgs) -> CliResult<i32> {
    let mut cmd = super::command();
    clap_complete::generate(a.shell, &mut cmd, "voltrus", &mut std::io::stdout());
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags() -> Tags {
        let mut all = vec![
            json!({"id": 1, "key": "pt1", "device_id": "food", "name": "Header pressure", "path": "food/air/pt1"}),
            json!({"id": 2, "key": "pt1", "device_id": "water", "name": "Inlet pressure", "path": "water/pt1"}),
            json!({"id": 3, "key": "tt1", "device_id": "food", "name": "Tank temperature", "path": "food/tank/tt1"}),
        ];
        for t in &mut all {
            let r = tag_ref(t);
            t["ref"] = json!(r);
        }
        Tags { all }
    }

    #[test]
    fn resolves_tags_by_id_ref_path_key_and_name() {
        let t = tags();
        assert_eq!(t.resolve("2").unwrap()["id"], 2);
        assert_eq!(t.resolve("food/pt1").unwrap()["id"], 1);
        assert_eq!(t.resolve("water/pt1").unwrap()["id"], 2);
        assert_eq!(t.resolve("food/tank/tt1").unwrap()["id"], 3);
        assert_eq!(t.resolve("tt1").unwrap()["id"], 3);
        assert_eq!(t.resolve("tank temperature").unwrap()["id"], 3);
        assert_eq!(t.resolve("pt1").unwrap_err().code, exit::USAGE);
        assert_eq!(t.resolve("nope").unwrap_err().code, exit::NOT_FOUND);
    }

    #[test]
    fn filters_tags() {
        let t = tags();
        let f = TagFilter {
            device: Some("food".into()),
            ..Default::default()
        };
        assert_eq!(t.filtered(&f).len(), 2);
        let f = TagFilter {
            search: Some("inlet".into()),
            ..Default::default()
        };
        assert_eq!(t.filtered(&f).len(), 1);
    }

    #[test]
    fn aggregates_per_bucket() {
        let rows: Vec<Value> = [(0, 1.0), (30, 3.0), (60, 10.0), (119, 20.0)]
            .iter()
            .map(|(ts, v)| json!({"timestamp": ts, "tag": "a/b", "device": "a", "metric": "b", "value": v}))
            .collect();
        let avg = aggregate(&rows, "avg", 60);
        assert_eq!(avg.len(), 2);
        assert_eq!(avg[0]["value"], 2.0);
        assert_eq!(avg[1]["value"], 15.0);
        assert_eq!(aggregate(&rows, "max", 60)[1]["value"], 20.0);
        assert_eq!(aggregate(&rows, "count", 60)[0]["value"], 2);
        assert_eq!(aggregate(&rows, "last", 3600)[0]["value"], 20.0);
    }

    #[test]
    fn write_values() {
        assert_eq!(parse_write_value("1.5").unwrap(), 1.5);
        assert_eq!(parse_write_value("on").unwrap(), 1.0);
        assert_eq!(parse_write_value("FALSE").unwrap(), 0.0);
        assert!(parse_write_value("abc").is_err());
        assert!(parse_write_value("NaN").is_err());
    }
}
