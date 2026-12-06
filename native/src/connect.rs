//! Voltrus Connect for Studio's Pro features (docs/studio.md#licence-fit):
//! sign-in with OAuth 2.0 authorization code + PKCE, as Voltrus Tools does,
//! the Tools Pro AI status (`GET /api/connect/ai/status`: the console decides
//! with its own rules, the paid Tools Pro / Team entitlement and
//! `AI_ALLOWLIST`), and the assistant (`POST /api/connect/ai/ask`). No UI, so
//! it can be tested on its own.
//!
//! The console must list Studio as a Connect app (client id
//! [`CLIENT_ID`], redirect [`REDIRECT_URI`]) before a sign-in completes; until
//! then the authorize page answers "unknown client_id" and Studio stays
//! Community.

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

/// Studio's Connect client id.
pub const CLIENT_ID: &str = "voltrus-scada";
/// The URL scheme of the sign-in redirect (`voltrus-<client id>`, the
/// console's rule for native apps).
pub const CALLBACK_SCHEME: &str = "voltrus-voltrus-scada";
pub const REDIRECT_URI: &str = "voltrus-voltrus-scada://connect";
/// Overrides the console's address (staging, tests).
pub const BASE_ENV: &str = "VOLTRUS_CONNECT_BASE";
const DEFAULT_BASE: &str = "https://console.voltrus.id";
const FILE: &str = "connect.toml";

pub fn base() -> String {
    std::env::var(BASE_ENV)
        .ok()
        .filter(|base| !base.is_empty())
        .unwrap_or_else(|| DEFAULT_BASE.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random(len: usize) -> String {
    use rand::RngCore as _;
    let mut bytes = vec![0u8; len];
    rand::rng().fill_bytes(&mut bytes);
    b64(&bytes)
}

/// A sign-in in progress: what the callback must match and prove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub state: String,
    pub verifier: String,
}

impl Pending {
    pub fn new() -> Self {
        Self {
            state: random(24),
            verifier: random(48),
        }
    }

    /// The S256 code challenge of the verifier.
    pub fn challenge(&self) -> String {
        b64(&sha2::Sha256::digest(self.verifier.as_bytes()))
    }

    /// The console page that signs in and asks for consent.
    pub fn authorize_url(&self, base: &str) -> String {
        let query = [
            ("client_id", CLIENT_ID),
            ("redirect_uri", REDIRECT_URI),
            ("response_type", "code"),
            ("state", &self.state),
            ("code_challenge", &self.challenge()),
            ("code_challenge_method", "S256"),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", percent(v)))
        .collect::<Vec<_>>()
        .join("&");
        format!("{base}/connect/authorize?{query}")
    }

    /// The code of a redirect to [`REDIRECT_URI`] that answers this sign-in.
    pub fn code_of(&self, callback: &str) -> Result<String> {
        let rest = callback
            .strip_prefix(REDIRECT_URI)
            .ok_or_else(|| anyhow!("not Studio's sign-in redirect"))?;
        let query = rest.strip_prefix('?').unwrap_or_default();
        let mut code = None;
        let mut state = None;
        let mut error = None;
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = unpercent(v);
            match k {
                "code" => code = Some(v),
                "state" => state = Some(v),
                "error" => error = Some(v),
                _ => {}
            }
        }
        if let Some(error) = error {
            bail!("the sign-in was refused: {error}");
        }
        if state.as_deref() != Some(self.state.as_str()) {
            bail!("the sign-in answer does not belong to this sign-in");
        }
        code.filter(|c| !c.is_empty())
            .ok_or_else(|| anyhow!("the sign-in answer has no code"))
    }
}

impl Default for Pending {
    fn default() -> Self {
        Self::new()
    }
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn unpercent(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ── The redirect on Linux and Windows ──────────────────────────────────
//
// macOS hands `voltrus-voltrus-scada://connect?…` to the running app
// (`on_open_urls`). Linux and Windows start a new `voltrus-native <url>`
// instead: that process hands the URL to the waiting app over loopback and
// exits. The waiting app listens on 127.0.0.1 while a sign-in is pending and
// writes its port and a one-time key to `<config>/voltrus-native/connect.callback`
// (private to the account); the URL itself is still checked against the
// sign-in's random state.

const HANDOFF_FILE: &str = "connect.callback";

fn handoff_file() -> Option<PathBuf> {
    Some(
        dirs::config_dir()?
            .join("voltrus-native")
            .join(HANDOFF_FILE),
    )
}

/// Whether `arg` (a command-line argument) is Studio's sign-in redirect.
pub fn is_callback(arg: &str) -> bool {
    arg.starts_with(&format!("{CALLBACK_SCHEME}:"))
}

/// Listen for the redirect from another process; `deliver` gets each URL
/// that came with the right key. Stops when dropped.
pub struct Handoff {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Handoff {
    pub fn listen(deliver: impl Fn(String) + Send + 'static) -> Result<Self> {
        use std::io::{BufRead as _, BufReader};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let key = random(24);
        let path = handoff_file().ok_or_else(|| anyhow!("no configuration folder"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, format!("{port} {key}\n"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                        let mut line = String::new();
                        if BufReader::new(stream).read_line(&mut line).is_ok()
                            && let Some((given, url)) = line.trim_end().split_once(' ')
                            && given == key
                            && is_callback(url)
                        {
                            deliver(url.to_owned());
                        }
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
                }
            }
        });
        Ok(Self { stop })
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(path) = handoff_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// In the process the OS started for the redirect: hand `url` to the app
/// waiting for it. `Err` when no sign-in is waiting.
pub fn forward(url: &str) -> Result<()> {
    use std::io::Write as _;
    let path = handoff_file().ok_or_else(|| anyhow!("no configuration folder"))?;
    let text = std::fs::read_to_string(&path)
        .map_err(|_| anyhow!("no Voltrus SCADA sign-in is waiting for this answer"))?;
    let (port, key) = text
        .trim()
        .split_once(' ')
        .ok_or_else(|| anyhow!("{} is damaged", path.display()))?;
    let port: u16 = port.parse()?;
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
    writeln!(stream, "{key} {url}")?;
    Ok(())
}

/// Make this executable the handler of the redirect's scheme for the
/// account, where the OS asks the app to say so (Linux: a .desktop entry
/// and `xdg-mime`; Windows: `HKCU\Software\Classes`). The packages register
/// it too; this covers a binary run from a build or a zip. macOS reads the
/// bundle's Info.plist and needs nothing.
pub fn register_handler() -> Result<()> {
    let exe = std::env::current_exe()?;
    register_for(&exe)
}

#[cfg(target_os = "linux")]
fn register_for(exe: &std::path::Path) -> Result<()> {
    let dir = dirs::data_dir()
        .ok_or_else(|| anyhow!("no data folder"))?
        .join("applications");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(DESKTOP_FILE), desktop_entry(exe))?;
    let _ = std::process::Command::new("update-desktop-database")
        .arg(&dir)
        .output();
    let out = std::process::Command::new("xdg-mime")
        .args([
            "default",
            DESKTOP_FILE,
            &format!("x-scheme-handler/{CALLBACK_SCHEME}"),
        ])
        .output()?;
    if !out.status.success() {
        bail!("xdg-mime: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(windows)]
fn register_for(exe: &std::path::Path) -> Result<()> {
    let key = format!(r"HKCU\Software\Classes\{CALLBACK_SCHEME}");
    let command = format!("\"{}\" \"%1\"", exe.display());
    for args in [
        vec![
            "add".to_owned(),
            key.clone(),
            "/ve".into(),
            "/d".into(),
            "URL:Voltrus SCADA Studio".into(),
            "/f".into(),
        ],
        vec![
            "add".to_owned(),
            key.clone(),
            "/v".into(),
            "URL Protocol".into(),
            "/d".into(),
            String::new(),
            "/f".into(),
        ],
        vec![
            "add".to_owned(),
            format!(r"{key}\shell\open\command"),
            "/ve".into(),
            "/d".into(),
            command,
            "/f".into(),
        ],
    ] {
        use std::os::windows::process::CommandExt as _;
        let out = std::process::Command::new("reg")
            .args(&args)
            .creation_flags(0x0800_0000)
            .output()?;
        if !out.status.success() {
            bail!("reg: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn register_for(_: &std::path::Path) -> Result<()> {
    Ok(())
}

/// The desktop entry's file name (also in `native/packaging/linux`).
pub const DESKTOP_FILE: &str = "id.voltrus.scada.desktop";

/// The desktop entry that makes `exe` the handler of the redirect's scheme.
/// The path is written bare when it has no white space: `xdg-open`'s own
/// parser takes the Exec line's first word literally, quotes included.
pub fn desktop_entry(exe: &std::path::Path) -> String {
    let path = exe.display().to_string();
    let program = if path.chars().any(char::is_whitespace) {
        format!("\"{path}\"")
    } else {
        path
    };
    format!(
        "[Desktop Entry]\nType=Application\nName=Voltrus SCADA\nComment=Voltrus SCADA console and Studio\nExec={program} %u\nIcon=voltrus-scada\nTerminal=false\nNoDisplay=true\nCategories=Development;Engineering;\nMimeType=x-scheme-handler/{CALLBACK_SCHEME};\n"
    )
}

/// The saved account: the refresh token (rotated on every use).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub refresh_token: String,
}

fn file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("voltrus-native").join(FILE))
}

pub fn load() -> Option<Saved> {
    let text = std::fs::read_to_string(file()?).ok()?;
    toml::from_str::<Saved>(&text)
        .ok()
        .filter(|s| !s.refresh_token.is_empty())
}

/// Keep the refresh token, readable by this account only.
pub fn save(saved: &Saved) -> Result<()> {
    let path = file().ok_or_else(|| anyhow!("no configuration folder"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, toml::to_string(saved)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn forget() {
    if let Some(path) = file() {
        let _ = std::fs::remove_file(path);
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

fn client() -> reqwest::Client {
    crate::tls::http_client(std::time::Duration::from_secs(60))
}

async fn token(base: &str, form: &[(&str, &str)]) -> Result<Tokens> {
    let resp = client()
        .post(format!("{base}/api/connect/token"))
        .form(form)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        let error = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("error_description").or(v.get("error")).cloned())
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("HTTP {status}"));
        bail!("Voltrus Connect refused the sign-in: {error}");
    }
    Ok(serde_json::from_str(&body)?)
}

/// Exchange a sign-in's code for tokens.
pub async fn exchange(base: &str, pending: &Pending, code: &str) -> Result<Tokens> {
    token(
        base,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("redirect_uri", REDIRECT_URI),
            ("code", code),
            ("code_verifier", &pending.verifier),
        ],
    )
    .await
}

/// New tokens from the saved refresh token (which rotates).
pub async fn refresh(base: &str, refresh_token: &str) -> Result<Tokens> {
    token(
        base,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", refresh_token),
        ],
    )
    .await
}

/// `GET /api/connect/ai/status`: whether the account may use the AI (the
/// console's rules: the feature on for it, a paid Tools Pro or team seat).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct AiStatus {
    #[serde(default)]
    pub enabled: bool,
    /// May use the AI without spending a free import (AI Plus, a Tools Pro
    /// subscriber grandfathered at the AI Plus switch, or "pro" plan mode).
    #[serde(default)]
    pub entitled: bool,
    /// The account holds a Voltrus AI Plus seat.
    #[serde(default)]
    pub ai_plus: bool,
    /// A Tools Pro subscriber from before the AI Plus switch.
    #[serde(default)]
    pub grandfathered: bool,
    /// The account's free AI imports (3, ever, in addon mode).
    #[serde(default)]
    pub free_imports: Option<FreeImports>,
}

/// `free_imports` of the AI status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct FreeImports {
    #[serde(default)]
    pub used: u32,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub left: u32,
}

impl AiStatus {
    /// Pro: the AI is on for the account and it holds the entitlement.
    pub fn pro(&self) -> bool {
        self.enabled && self.entitled
    }
}

pub async fn ai_status(base: &str, access_token: &str) -> Result<AiStatus> {
    let resp = client()
        .get(format!("{base}/api/connect/ai/status"))
        .bearer_auth(access_token)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("Voltrus Connect answered {status}");
    }
    Ok(serde_json::from_str(&body)?)
}

/// The assistant's answer (`/api/connect/ai/ask`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Answer {
    pub answer: String,
    #[serde(default)]
    pub follow_ups: Vec<String>,
}

#[derive(Deserialize)]
struct AskReply {
    result: Answer,
}

/// Ask the assistant about a finding: `question` with the entity as its
/// `config` (the console redacts addresses and secrets). Read-only advice.
pub async fn ask(
    base: &str,
    access_token: &str,
    question: &str,
    config: &serde_json::Value,
) -> Result<Answer> {
    let resp = client()
        .post(format!("{base}/api/connect/ai/ask"))
        .bearer_auth(access_token)
        .json(&serde_json::json!({
            "protocol": "modbus",
            "question": question,
            "config": config,
        }))
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        let message = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned))
            .unwrap_or_else(|| format!("HTTP {status}"));
        bail!("the assistant could not answer: {message}");
    }
    Ok(serde_json::from_str::<AskReply>(&body)?.result)
}

/// The question Studio asks for a finding: what is wrong, where, and the
/// playbook context; the answer is advice the engineer applies (or not).
pub fn question_for(rule: &str, at: &str, message: &str) -> String {
    let mut q = format!(
        "SCADA project inspection finding {rule} at {at}: {message} Suggest concrete values for this entity (in the configuration given) that follow ISA-18.2 and good Modbus practice, and say why in two or three sentences."
    );
    q.truncate(1000);
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_authorize_url_carries_studios_client_and_a_pkce_challenge() {
        let pending = Pending::new();
        let url = pending.authorize_url("https://console.example");
        assert!(url.starts_with("https://console.example/connect/authorize?"));
        assert!(url.contains("client_id=voltrus-scada"));
        assert!(url.contains("redirect_uri=voltrus-voltrus-scada%3A%2F%2Fconnect"));
        assert!(url.contains("code_challenge_method=S256"));
        assert_eq!(pending.challenge().len(), 43, "base64url SHA-256");
        assert!(pending.state.len() >= 8 && pending.verifier.len() >= 43);
        assert_eq!(CALLBACK_SCHEME, format!("voltrus-{CLIENT_ID}"));
        // The RFC 7636 example verifier and challenge.
        let known = Pending {
            state: "s".into(),
            verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        };
        assert_eq!(
            known.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn only_this_sign_ins_redirect_gives_a_code() {
        let pending = Pending {
            state: "abc123xyz".into(),
            verifier: "v".into(),
        };
        assert_eq!(
            pending
                .code_of("voltrus-voltrus-scada://connect?code=c%2B1&state=abc123xyz")
                .unwrap(),
            "c+1"
        );
        assert!(
            pending
                .code_of("voltrus-voltrus-scada://connect?code=c&state=other")
                .is_err()
        );
        assert!(
            pending
                .code_of("voltrus-voltrus-tools://connect?code=c&state=abc123xyz")
                .is_err()
        );
        let refused = pending
            .code_of("voltrus-voltrus-scada://connect?error=access_denied&state=abc123xyz")
            .unwrap_err()
            .to_string();
        assert!(refused.contains("access_denied"), "{refused}");
    }

    #[test]
    fn the_redirect_is_handed_to_the_waiting_app_with_its_key() {
        let dir =
            std::env::temp_dir().join(format!("voltrus-connect-handoff-{}", std::process::id()));
        // SAFETY: tests in this module that read the config folder run here only.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &dir);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handoff = Handoff::listen(move |url| {
            let _ = tx.send(url);
        })
        .unwrap();
        let url = "voltrus-voltrus-scada://connect?code=c1&state=s1";
        forward(url).unwrap();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            url
        );
        // A wrong key or another scheme is dropped.
        let text = std::fs::read_to_string(handoff_file().unwrap()).unwrap();
        let port: u16 = text.split(' ').next().unwrap().parse().unwrap();
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        std::io::Write::write_all(&mut stream, format!("bad {url}\n").as_bytes()).unwrap();
        drop(stream);
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(500))
                .is_err()
        );
        drop(handoff);
        assert!(
            forward(url).is_err(),
            "nothing waits once the sign-in ended"
        );
        assert!(is_callback(url) && !is_callback("https://example.com"));
        let entry = desktop_entry(std::path::Path::new("/opt/voltrus/voltrus-native"));
        assert!(entry.contains("MimeType=x-scheme-handler/voltrus-voltrus-scada;"));
        assert!(entry.contains("Exec=/opt/voltrus/voltrus-native %u"));
        let spaced = desktop_entry(std::path::Path::new("/opt/Voltrus SCADA/voltrus-native"));
        assert!(spaced.contains("Exec=\"/opt/Voltrus SCADA/voltrus-native\" %u"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pro_needs_the_feature_and_the_entitlement() {
        let status: AiStatus =
            serde_json::from_str(r#"{"enabled": true, "entitled": false}"#).unwrap();
        assert!(!status.pro());
        let status: AiStatus = serde_json::from_str(r#"{"enabled": false}"#).unwrap();
        assert!(!status.pro());
        let status: AiStatus =
            serde_json::from_str(r#"{"enabled": true, "entitled": true, "quota": {}}"#).unwrap();
        assert!(status.pro());
        assert!(question_for("alarm-no-action-text", "tags[a/b]", "m").len() <= 1000);
    }
}
