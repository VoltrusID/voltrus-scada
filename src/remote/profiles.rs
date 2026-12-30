//! Saved servers ("profiles") of the command-line client: `cli.toml` in the
//! user's configuration folder, readable by the user only.
//!
//! A profile holds the server URL and one credential: an API key, or the
//! session of a password sign-in (the access and refresh tokens the server
//! sets as cookies; the client refreshes them as a browser would). Passwords
//! are never stored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Profiles {
    /// The profile used when neither `--profile` nor `VOLTRUS_PROFILE` names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub server: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Accept a certificate no trusted authority signed (a self-signed server).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub insecure: bool,
    /// A PEM file with the certificate authority that signed the server's certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_cert: Option<String>,
}

impl Profile {
    /// How the profile signs in, for `remote list` (never the secret itself).
    pub fn credential_kind(&self) -> &'static str {
        if self.api_key.is_some() {
            "api key"
        } else if self.refresh_token.is_some() || self.access_token.is_some() {
            "session"
        } else {
            "none"
        }
    }
}

/// `VOLTRUS_CLI_CONFIG` (a file) if set; else `cli.toml` in
/// `%APPDATA%\Voltrus SCADA` (Windows) or `$XDG_CONFIG_HOME/voltrus`
/// (`~/.config/voltrus`) elsewhere.
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("VOLTRUS_CLI_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join("Voltrus SCADA")
                .join("cli.toml");
        }
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("voltrus").join("cli.toml")
}

impl Profiles {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .with_context(|| format!("{} is not a valid profile file", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    /// Write the file readable and writable by the user only (0600; the
    /// folder 0700). The new content goes to a temporary file in the same
    /// folder first, so a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let text = toml::to_string_pretty(self).context("cannot encode the profiles")?;
        let tmp = dir.join(format!(
            ".{}.tmp{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("cli.toml"),
            std::process::id()
        ));
        {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts
                .open(&tmp)
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            f.write_all(b"# Voltrus SCADA command-line profiles (voltrus login). Holds credentials: keep it private.\n")?;
            f.write_all(text.as_bytes())?;
            f.sync_all().ok();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(())
    }

    /// The name of the profile a command uses: the one asked for, else the
    /// default, else the only one there is.
    pub fn pick(&self, asked: Option<&str>) -> Option<String> {
        if let Some(name) = asked {
            return Some(name.to_string());
        }
        if let Some(d) = &self.default {
            return Some(d.clone());
        }
        if self.profiles.len() == 1 {
            return self.profiles.keys().next().cloned();
        }
        None
    }
}

/// A profile name from a server URL: its host (`plant.example.com`,
/// `127.0.0.1-3000`).
pub fn name_from_url(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    let name: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if name.is_empty() {
        "default".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_private_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("cli.toml");
        let mut p = Profiles::default();
        p.profiles.insert(
            "plant".into(),
            Profile {
                server: "https://plant:3000".into(),
                api_key: Some("vk_secret".into()),
                ..Default::default()
            },
        );
        p.default = Some("plant".into());
        p.save(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dmode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dmode, 0o700);
        }
        let back = Profiles::load(&path).unwrap();
        assert_eq!(back.profiles["plant"], p.profiles["plant"]);
        assert_eq!(back.pick(None).as_deref(), Some("plant"));
    }

    #[test]
    fn profile_names_from_urls() {
        assert_eq!(name_from_url("https://demo.voltrus.id"), "demo.voltrus.id");
        assert_eq!(name_from_url("http://127.0.0.1:3000/"), "127.0.0.1-3000");
    }
}
