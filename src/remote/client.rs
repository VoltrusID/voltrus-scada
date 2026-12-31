//! HTTP client of a running server: credentials, session refresh, errors
//! mapped to exit codes, and the live stream (Server-Sent Events).

use std::path::PathBuf;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::Value;

use super::exit;
use super::profiles::{Profile, Profiles};

/// An error with the exit code the process ends with.
#[derive(Debug)]
pub struct CliError {
    pub code: i32,
    pub message: String,
}

impl CliError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(exit::USAGE, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(exit::NOT_FOUND, message)
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<anyhow::Error> for CliError {
    fn from(e: anyhow::Error) -> Self {
        Self::new(exit::ERROR, format!("{e:#}"))
    }
}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        Self::new(exit::ERROR, e.to_string())
    }
}

pub type CliResult<T> = Result<T, CliError>;

/// How requests sign in.
#[derive(Debug, Clone, PartialEq)]
pub enum Credential {
    None,
    ApiKey(String),
    Session {
        access: Option<String>,
        refresh: Option<String>,
    },
    /// `VOLTRUS_USER` and `VOLTRUS_PASSWORD`: sign in at the first request,
    /// keep the session in memory only (CI jobs that need an admin).
    Password {
        username: String,
        password: String,
    },
}

/// Where the connection settings came from: the command line or a profile.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub server: Option<String>,
    pub token: Option<String>,
    pub profile: Option<String>,
    pub insecure: bool,
    pub ca_cert: Option<String>,
    pub timeout_secs: Option<u64>,
}

pub struct Client {
    http: reqwest::Client,
    /// Without the overall request timeout, for the live stream.
    stream_http: reqwest::Client,
    pub base: String,
    cred: Credential,
    /// The profile the credential came from; a refreshed session is saved
    /// back into it.
    profile: Option<(PathBuf, String)>,
}

/// Normalise a server URL: add `http://` to a bare host (`localhost:3000`),
/// drop the trailing slash.
pub fn normalize_url(url: &str) -> CliResult<String> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err(CliError::usage("the server URL is empty"));
    }
    let full = if url.contains("://") {
        url.to_string()
    } else {
        format!("http://{url}")
    };
    let parsed = reqwest::Url::parse(&full)
        .map_err(|e| CliError::usage(format!("{url} is not a server URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(CliError::usage(format!(
            "{url}: use an http:// or https:// URL"
        )));
    }
    Ok(full)
}

pub fn build_http(
    insecure: bool,
    ca_cert: Option<&str>,
    timeout: Option<Duration>,
) -> CliResult<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .user_agent(concat!("voltrus-cli/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        // Follow redirects on the same host only (http -> https): the API key
        // header must never go to another host.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same = attempt
                .previous()
                .first()
                .is_some_and(|first| first.host_str() == attempt.url().host_str());
            if same && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }));
    if let Some(t) = timeout {
        b = b.timeout(t);
    }
    if insecure {
        b = b.danger_accept_invalid_certs(true);
    }
    if let Some(path) = ca_cert {
        let pem = std::fs::read(path)
            .map_err(|e| CliError::usage(format!("cannot read --ca-cert {path}: {e}")))?;
        let cert = reqwest::Certificate::from_pem(&pem)
            .map_err(|e| CliError::usage(format!("{path} is not a PEM certificate: {e}")))?;
        b = b.add_root_certificate(cert);
    }
    b.build()
        .map_err(|e| CliError::new(exit::ERROR, format!("cannot set up HTTPS: {e}")))
}

impl Client {
    /// The client for a command: `--server`/`--token` (or `VOLTRUS_SERVER`/
    /// `VOLTRUS_TOKEN`) first, then the profile.
    pub fn connect(t: &Target) -> CliResult<Self> {
        let path = super::profiles::config_path();
        let profiles = Profiles::load(&path)?;
        let (base, profile, from_profile): (String, Option<Profile>, Option<String>) = match &t
            .server
        {
            Some(url) => {
                let base = normalize_url(url)?;
                // A saved profile for this server lends its credential
                // (and TLS settings) unless a token is given.
                let found = match &t.profile {
                    Some(name) => profiles
                        .profiles
                        .get(name)
                        .map(|p| (name.clone(), p.clone())),
                    None => profiles
                        .profiles
                        .iter()
                        .find(|(_, p)| normalize_url(&p.server).ok().as_deref() == Some(&base))
                        .map(|(n, p)| (n.clone(), p.clone())),
                };
                match found {
                    Some((n, p)) => (base, Some(p), Some(n)),
                    None => (base, None, None),
                }
            }
            None => {
                let Some(name) = profiles.pick(t.profile.as_deref()) else {
                    return Err(CliError::usage(
                        "no server: pass --server URL (or set VOLTRUS_SERVER), or sign in once with `voltrus login --server URL`",
                    ));
                };
                let Some(p) = profiles.profiles.get(&name).cloned() else {
                    return Err(CliError::usage(format!(
                        "no profile named {name:?} (voltrus remote list shows them)"
                    )));
                };
                (normalize_url(&p.server)?, Some(p), Some(name))
            }
        };
        let cred = match (&t.token, &profile) {
            (Some(tok), _) if !tok.is_empty() => Credential::ApiKey(tok.clone()),
            (_, Some(p)) => {
                if let Some(k) = &p.api_key {
                    Credential::ApiKey(k.clone())
                } else if p.access_token.is_some() || p.refresh_token.is_some() {
                    Credential::Session {
                        access: p.access_token.clone(),
                        refresh: p.refresh_token.clone(),
                    }
                } else {
                    Credential::None
                }
            }
            _ => match (
                std::env::var("VOLTRUS_USER").ok().filter(|u| !u.is_empty()),
                std::env::var("VOLTRUS_PASSWORD")
                    .ok()
                    .filter(|p| !p.is_empty()),
            ) {
                (Some(username), Some(password)) => Credential::Password { username, password },
                _ => Credential::None,
            },
        };
        let insecure = t.insecure || profile.as_ref().is_some_and(|p| p.insecure);
        let ca = t
            .ca_cert
            .clone()
            .or_else(|| profile.as_ref().and_then(|p| p.ca_cert.clone()));
        let http = build_http(
            insecure,
            ca.as_deref(),
            Some(Duration::from_secs(t.timeout_secs.unwrap_or(30))),
        )?;
        let stream_http = build_http(insecure, ca.as_deref(), None)?;
        let profile = match (&cred, from_profile) {
            (Credential::Session { .. }, Some(name)) => Some((path, name)),
            _ => None,
        };
        Ok(Self {
            http,
            stream_http,
            base,
            cred,
            profile,
        })
    }

    /// A client with an explicit credential (login, tests).
    pub fn with(http: reqwest::Client, base: String, cred: Credential) -> Self {
        Self {
            stream_http: http.clone(),
            http,
            base,
            cred,
            profile: None,
        }
    }

    pub fn credential(&self) -> &Credential {
        &self.cred
    }

    pub fn has_credential(&self) -> bool {
        !matches!(self.cred, Credential::None)
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else if path.starts_with('/') {
            format!("{}{path}", self.base)
        } else {
            format!("{}/{path}", self.base)
        }
    }

    fn authorize(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.cred {
            Credential::None => req,
            Credential::ApiKey(k) => req.header("X-API-Key", k),
            Credential::Session { access, .. } => match access {
                Some(a) => req.header(reqwest::header::COOKIE, format!("voltrus_token={a}")),
                None => req,
            },
            Credential::Password { .. } => req,
        }
    }

    /// Sign in with a user name and password; returns the server's answer
    /// and switches to the session it opened (not saved anywhere).
    ///
    /// An account with two-step sign-in answers `two_step_required: true`
    /// when `code` is missing: ask for it and call again.
    pub async fn sign_in(
        &mut self,
        username: &str,
        password: &str,
        code: Option<&str>,
    ) -> CliResult<Value> {
        let mut login = serde_json::json!({"username": username, "password": password});
        if let Some(code) = code {
            login["code"] = code.into();
        }
        let resp = self
            .http
            .post(self.url("/api/v1/auth/login"))
            .json(&login)
            .send()
            .await
            .map_err(|e| self.net_error(e))?;
        let (access, refresh) = session_cookies(&resp);
        if resp.status() == StatusCode::UNAUTHORIZED {
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            if code.is_none() && asks_for_code(&body) {
                return Ok(body);
            }
            let why = body["error"].as_str().unwrap_or("sign-in refused");
            return Err(CliError::new(exit::AUTH, why));
        }
        let resp = check(resp).await?;
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        self.cred = Credential::Session { access, refresh };
        Ok(body)
    }

    /// Send a request; on a 401 with a session, refresh it once and retry.
    pub async fn send(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Body,
    ) -> CliResult<reqwest::Response> {
        self.ensure_signed_in().await?;
        let mut refreshed = false;
        loop {
            let mut req = self
                .http
                .request(method.clone(), self.url(path))
                .query(query);
            req = match &body {
                Body::None => req,
                Body::Json(v) => req.json(v),
                Body::Text(t, ctype) => req
                    .header(reqwest::header::CONTENT_TYPE, *ctype)
                    .body(t.clone()),
            };
            let resp = self
                .authorize(req)
                .send()
                .await
                .map_err(|e| self.net_error(e))?;
            if resp.status() == StatusCode::UNAUTHORIZED
                && !refreshed
                && matches!(
                    self.cred,
                    Credential::Session {
                        refresh: Some(_),
                        ..
                    }
                )
            {
                refreshed = true;
                if self.refresh().await? {
                    continue;
                }
            }
            return Ok(resp);
        }
    }

    /// Sign in now when the credential is a user name and password.
    async fn ensure_signed_in(&mut self) -> CliResult<()> {
        if let Credential::Password { username, password } = self.cred.clone() {
            let answer = self.sign_in(&username, &password, None).await?;
            if asks_for_code(&answer) {
                return Err(CliError::new(
                    exit::AUTH,
                    "this account signs in with a code from a phone too: use an API key for scripts, or `voltrus login`",
                ));
            }
            if answer.get("must_change_password").and_then(Value::as_bool) == Some(true) {
                return Err(CliError::new(
                    exit::AUTH,
                    format!("{username} must change the password first: run `voltrus login` once"),
                ));
            }
        }
        Ok(())
    }

    fn net_error(&self, e: reqwest::Error) -> CliError {
        // The innermost cause says it best ("Connection refused", a
        // certificate problem); the outer layers repeat the URL.
        let mut cause = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(s) = src {
            cause = s.to_string();
            src = s.source();
        }
        let mut msg = format!("cannot reach {}: {cause}", self.base);
        if msg.contains("certificate") {
            msg.push_str(
                "\n(a self-signed server: pass --ca-cert FILE with its certificate, or --insecure to skip the check)",
            );
        }
        if e.is_timeout() {
            return CliError::new(exit::UNREACHABLE, format!("{} timed out", self.base));
        }
        CliError::new(exit::UNREACHABLE, msg)
    }

    /// Trade the refresh token for a new session; saves it to the profile.
    pub async fn refresh(&mut self) -> CliResult<bool> {
        let Credential::Session {
            refresh: Some(refresh),
            ..
        } = &self.cred
        else {
            return Ok(false);
        };
        let resp = self
            .http
            .post(self.url("/api/v1/auth/refresh"))
            .header(
                reqwest::header::COOKIE,
                format!("voltrus_refresh={refresh}"),
            )
            .send()
            .await
            .map_err(|e| self.net_error(e))?;
        if !resp.status().is_success() {
            return Ok(false);
        }
        let (access, new_refresh) = session_cookies(&resp);
        if access.is_none() {
            return Ok(false);
        }
        self.cred = Credential::Session {
            access,
            refresh: new_refresh.or(Some(refresh.clone())),
        };
        self.save_session();
        Ok(true)
    }

    fn save_session(&self) {
        let (Some((path, name)), Credential::Session { access, refresh }) =
            (&self.profile, &self.cred)
        else {
            return;
        };
        if let Ok(mut all) = Profiles::load(path)
            && let Some(p) = all.profiles.get_mut(name)
        {
            p.access_token = access.clone();
            p.refresh_token = refresh.clone();
            if let Err(e) = all.save(path) {
                eprintln!("warning: cannot save the refreshed session: {e:#}");
            }
        }
    }

    /// JSON of a successful answer, or the server's error as a [`CliError`].
    pub async fn json(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Body,
    ) -> CliResult<Value> {
        let resp = self.send(method, path, query, body).await?;
        let resp = check(resp).await?;
        let text = resp.text().await.map_err(|e| self.net_error(e))?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| {
            CliError::new(
                exit::ERROR,
                format!(
                    "the server's answer is not JSON ({e}): {}",
                    truncate(&text, 200)
                ),
            )
        })
    }

    pub async fn get(&mut self, path: &str, query: &[(&str, String)]) -> CliResult<Value> {
        self.json(Method::GET, path, query, Body::None).await
    }

    pub async fn post(&mut self, path: &str, body: Value) -> CliResult<Value> {
        self.json(Method::POST, path, &[], Body::Json(body)).await
    }

    pub async fn put(&mut self, path: &str, body: Value) -> CliResult<Value> {
        self.json(Method::PUT, path, &[], Body::Json(body)).await
    }

    /// The text of a successful answer (YAML, CSV).
    pub async fn text(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Body,
    ) -> CliResult<String> {
        let resp = self.send(method, path, query, body).await?;
        let resp = check(resp).await?;
        resp.text().await.map_err(|e| self.net_error(e))
    }

    /// Open the live stream (`GET /api/v1/stream`) and hand each event to
    /// `on_event` until it returns false, the stream ends or `until` passes.
    pub async fn stream(
        &mut self,
        until: Option<tokio::time::Instant>,
        mut on_event: impl FnMut(&str, &Value) -> bool,
    ) -> CliResult<()> {
        self.ensure_signed_in().await?;
        // The stream stays open: no overall request timeout.
        let http = self.stream_http.clone();
        let req = self
            .authorize(http.get(self.url("/api/v1/stream")))
            .header(reqwest::header::ACCEPT, "text/event-stream");
        let resp = req.send().await.map_err(|e| self.net_error(e))?;
        let resp = if resp.status() == StatusCode::UNAUTHORIZED
            && matches!(
                self.cred,
                Credential::Session {
                    refresh: Some(_),
                    ..
                }
            )
            && self.refresh().await?
        {
            self.authorize(http.get(self.url("/api/v1/stream")))
                .header(reqwest::header::ACCEPT, "text/event-stream")
                .send()
                .await
                .map_err(|e| self.net_error(e))?
        } else {
            resp
        };
        let resp = check(resp).await?;
        let mut bytes = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut event = String::new();
        let mut data = String::new();
        loop {
            let next = match until {
                Some(deadline) => match tokio::time::timeout_at(deadline, bytes.next()).await {
                    Ok(n) => n,
                    Err(_) => return Ok(()),
                },
                None => bytes.next().await,
            };
            let Some(chunk) = next else {
                return Err(CliError::new(
                    exit::UNREACHABLE,
                    "the server closed the live stream",
                ));
            };
            let chunk = chunk.map_err(|e| self.net_error(e))?;
            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\n', '\r']);
                if line.is_empty() {
                    if !data.is_empty() {
                        let v: Value =
                            serde_json::from_str(&data).unwrap_or(Value::String(data.clone()));
                        let name = if event.is_empty() {
                            v.get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("message")
                                .to_string()
                        } else {
                            event.clone()
                        };
                        if !on_event(&name, &v) {
                            return Ok(());
                        }
                    }
                    event.clear();
                    data.clear();
                } else if let Some(rest) = line.strip_prefix("event:") {
                    event = rest.trim().to_string();
                } else if let Some(rest) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
        }
    }
}

pub enum Body {
    None,
    Json(Value),
    Text(String, &'static str),
}

/// Whether a sign-in answer asks for the authenticator app's code.
pub(super) fn asks_for_code(body: &Value) -> bool {
    body["two_step_required"].as_bool() == Some(true)
}

/// The access and refresh tokens a sign-in or refresh answer sets as cookies.
pub fn session_cookies(resp: &reqwest::Response) -> (Option<String>, Option<String>) {
    let mut access = None;
    let mut refresh = None;
    for h in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        let Ok(text) = h.to_str() else { continue };
        let first = text.split(';').next().unwrap_or("");
        let Some((name, value)) = first.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match name.trim() {
            "voltrus_token" => access = Some(value.to_string()),
            "voltrus_refresh" => refresh = Some(value.to_string()),
            _ => {}
        }
    }
    (access, refresh)
}

/// Turn an unsuccessful answer into a [`CliError`] with the server's message.
pub async fn check(resp: reqwest::Response) -> CliResult<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let text = resp.text().await.unwrap_or_default();
    let parsed: Option<Value> = serde_json::from_str(&text).ok();
    let server_msg = parsed
        .as_ref()
        .and_then(|v| v.get("error").or_else(|| v.get("message")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| truncate(text.trim(), 300));
    let code_field = parsed
        .as_ref()
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    Err(error_for(status, &server_msg, code_field))
}

pub fn error_for(status: StatusCode, server_msg: &str, code: &str) -> CliError {
    let detail = if server_msg.is_empty() {
        status.canonical_reason().unwrap_or("").to_string()
    } else {
        server_msg.to_string()
    };
    match status {
        StatusCode::UNAUTHORIZED => CliError::new(
            exit::AUTH,
            format!(
                "not signed in or the credential was refused ({detail}): run `voltrus login`, or pass an API key in VOLTRUS_TOKEN"
            ),
        ),
        StatusCode::FORBIDDEN if code == "password_change_required" => CliError::new(
            exit::AUTH,
            "the server wants this account's password changed first: run `voltrus login` again to change it",
        ),
        StatusCode::FORBIDDEN => {
            CliError::new(exit::FORBIDDEN, format!("permission denied: {detail}"))
        }
        StatusCode::NOT_FOUND => CliError::new(exit::NOT_FOUND, format!("not found: {detail}")),
        StatusCode::PRECONDITION_REQUIRED => CliError::new(
            exit::ERROR,
            format!(
                "the server wants this action signed electronically ({detail}); do it in the web UI"
            ),
        ),
        StatusCode::TOO_MANY_REQUESTS => {
            CliError::new(exit::ERROR, format!("rate limited: {detail}"))
        }
        _ => CliError::new(
            exit::ERROR,
            format!("server answered {}: {detail}", status.as_u16()),
        ),
    }
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_normalised() {
        assert_eq!(
            normalize_url("localhost:3000/").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            normalize_url("https://demo.voltrus.id").unwrap(),
            "https://demo.voltrus.id"
        );
        assert!(normalize_url("ftp://x").is_err());
        assert!(normalize_url("").is_err());
    }

    #[test]
    fn statuses_map_to_exit_codes() {
        assert_eq!(error_for(StatusCode::UNAUTHORIZED, "", "").code, exit::AUTH);
        assert_eq!(
            error_for(StatusCode::FORBIDDEN, "x", "").code,
            exit::FORBIDDEN
        );
        assert_eq!(
            error_for(StatusCode::FORBIDDEN, "x", "password_change_required").code,
            exit::AUTH
        );
        assert_eq!(
            error_for(StatusCode::NOT_FOUND, "", "").code,
            exit::NOT_FOUND
        );
        assert_eq!(
            error_for(StatusCode::BAD_REQUEST, "bad", "").code,
            exit::ERROR
        );
    }
}
