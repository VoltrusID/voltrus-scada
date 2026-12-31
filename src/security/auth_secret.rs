//! The server's secret when the config names none: made once and kept in
//! `auth-secret` beside the database, so sign-ins survive a restart and what
//! is encrypted under it (an AI key, authenticator secrets) stays readable.
//! It is not in the database, which it protects a part of.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub const FILE: &str = "auth-secret";
const CHARS: usize = 43;

fn path(db_path: &str) -> Option<PathBuf> {
    if db_path.is_empty() || db_path.starts_with(":memory:") || db_path.starts_with("file:") {
        return None;
    }
    Some(
        Path::new(db_path)
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join(FILE),
    )
}

fn new() -> String {
    use rand::Rng;
    rand::rng()
        .sample_iter(&rand::distr::Alphanumeric)
        .take(CHARS)
        .map(char::from)
        .collect()
}

/// The kept secret, made now when there is none. A folder that cannot be
/// written gets one for this run only, with a warning, as before.
pub fn kept_or_new(db_path: &str) -> Result<String> {
    let Some(path) = path(db_path) else {
        return Ok(new());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let kept = text.trim();
            // Never replaced by itself: that would sign everyone out and lose
            // what it encrypts.
            anyhow::ensure!(
                kept.len() >= 16,
                "{} is damaged: restore it from a backup, or delete it to make a new one \
                 (stored secrets then have to be entered again)",
                path.display()
            );
            return Ok(kept.to_owned());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(e).with_context(|| format!("cannot read {}", path.display()));
        }
    }
    let secret = new();
    match write_new(&path, &secret) {
        Ok(()) => tracing::info!(
            "auth_secret is not in the config: made one and keep it in {}",
            path.display()
        ),
        Err(e) => tracing::warn!(
            "auth_secret is not in the config and {} cannot be written ({e}): \
             this one lasts until the server stops, then everyone signs in again",
            path.display()
        ),
    }
    Ok(secret)
}

fn write_new(path: &Path, secret: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(secret.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("data.db");
        let db = db.to_str().unwrap();
        let first = kept_or_new(db).unwrap();
        assert_eq!(first.len(), CHARS);
        assert_eq!(kept_or_new(db).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_damaged_one_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "").unwrap();
        let db = dir.path().join("data.db");
        assert!(kept_or_new(db.to_str().unwrap()).is_err());
    }

    #[test]
    fn a_database_in_memory_leaves_no_file() {
        assert_ne!(
            kept_or_new(":memory:").unwrap(),
            kept_or_new(":memory:").unwrap()
        );
    }
}
