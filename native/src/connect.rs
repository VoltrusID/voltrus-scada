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
    #[serde(default)]
    pub entitled: bool,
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
