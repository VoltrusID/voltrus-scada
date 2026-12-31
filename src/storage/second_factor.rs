//! Two-step sign-in: each account's authenticator secret (encrypted), its
//! recovery codes (hashed) and the wrong codes typed for it.
//!
//! Wrong codes are counted here, apart from wrong passwords: whoever gets this
//! far knows the password, and a right password must not clear the count.

use super::Storage;
use crate::security::{secrets, totp};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

/// Wrong codes within [`WINDOW_SECS`] before no code is taken for a while.
pub const MAX_WRONG_CODES: i64 = 5;
const WINDOW_SECS: i64 = 900;
const LOCK_SECS: i64 = 900;
/// Binds the stored secret to its use (see `security::secrets`).
const PURPOSE: &str = "two-step sign-in";

/// What a typed code turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeCheck {
    Right,
    /// A recovery code, now spent; how many are left.
    Recovery {
        left: usize,
    },
    Wrong,
    /// Too many wrong codes: not looked at.
    Locked,
}

/// Whether an account has two-step sign-in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct TwoStepStatus {
    pub enabled: bool,
    pub recovery_codes_left: usize,
}

struct Row {
    secret: String,
    confirmed: bool,
    last_step: i64,
    recovery: Vec<String>,
    wrong: i64,
    window_start: i64,
    locked_until: i64,
}

fn row(conn: &Connection, username: &str) -> Result<Option<Row>> {
    conn.query_row(
        "SELECT secret, confirmed, last_step, recovery, wrong, window_start, locked_until
         FROM user_second_factor WHERE username = ?1",
        params![username],
        |r| {
            Ok(Row {
                secret: r.get(0)?,
                confirmed: r.get(1)?,
                last_step: r.get(2)?,
                recovery: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                wrong: r.get(4)?,
                window_start: r.get(5)?,
                locked_until: r.get(6)?,
            })
        },
    )
    .optional()
    .context("Read second factor failed")
}

pub(super) fn remove_sync(conn: &Connection, username: &str) -> Result<bool> {
    let n = conn
        .execute(
            "DELETE FROM user_second_factor WHERE username = ?1",
            params![username],
        )
        .context("Remove second factor failed")?;
    Ok(n > 0)
}

impl Storage {
    async fn second_factor_tx<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().unwrap();
            let tx = conn.transaction()?;
            let out = work(&tx)?;
            tx.commit()?;
            Ok(out)
        })
        .await
        .context("Task join failed")?
    }

    pub async fn two_step_status(&self, username: &str) -> Result<TwoStepStatus> {
        let username = username.to_owned();
        self.second_factor_tx(move |conn| {
            let row = row(conn, &username)?.filter(|row| row.confirmed);
            Ok(TwoStepStatus {
                enabled: row.is_some(),
                recovery_codes_left: row.map_or(0, |row| row.recovery.len()),
            })
        })
        .await
    }

    /// Accounts with two-step sign-in on, for the user list.
    pub async fn two_step_users(&self) -> Result<Vec<String>> {
        self.second_factor_tx(|conn| {
            let mut stmt =
                conn.prepare("SELECT username FROM user_second_factor WHERE confirmed = 1")?;
            let names = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            Ok(names)
        })
        .await
    }

    /// Keep a new secret until a code proves the app has it. `false` when
    /// two-step sign-in is already on: that one stays.
    pub async fn begin_two_step(
        &self,
        username: &str,
        auth_secret: &str,
        secret: &str,
    ) -> Result<bool> {
        let stored = secrets::encrypt_secret(auth_secret, PURPOSE, secret)?;
        let username = username.to_owned();
        self.second_factor_tx(move |conn| {
            if row(conn, &username)?.is_some_and(|row| row.confirmed) {
                return Ok(false);
            }
            // The count of wrong codes stays: starting over is no way around it.
            conn.execute(
                "INSERT INTO user_second_factor (username, secret) VALUES (?1, ?2)
                 ON CONFLICT(username) DO UPDATE SET secret = ?2, last_step = 0",
                params![username, stored],
            )?;
            Ok(true)
        })
        .await
    }

    /// Turn it on with the first code; stores the hashes of `recovery`.
    /// `None` when nothing was begun or it is already on.
    pub async fn confirm_two_step(
        &self,
        username: &str,
        auth_secret: &str,
        code: &str,
        recovery: &[String],
        now: i64,
    ) -> Result<Option<CodeCheck>> {
        let (username, auth_secret, code) =
            (username.to_owned(), auth_secret.to_owned(), code.to_owned());
        let hashes: Vec<String> = recovery
            .iter()
            .filter_map(|code| totp::recovery_hash(code))
            .collect();
        self.second_factor_tx(move |conn| {
            let Some(found) = row(conn, &username)?.filter(|row| !row.confirmed) else {
                return Ok(None);
            };
            let outcome = check(conn, &username, &found, &auth_secret, &code, now)?;
            if outcome == CodeCheck::Right {
                conn.execute(
                    "UPDATE user_second_factor SET confirmed = 1, recovery = ?2 WHERE username = ?1",
                    params![username, serde_json::to_string(&hashes)?],
                )?;
            }
            Ok(Some(outcome))
        })
        .await
    }

    /// Check a code of an account that has two-step sign-in on, and spend it.
    /// `None` when it has not.
    pub async fn check_two_step(
        &self,
        username: &str,
        auth_secret: &str,
        code: &str,
        now: i64,
    ) -> Result<Option<CodeCheck>> {
        let (username, auth_secret, code) =
            (username.to_owned(), auth_secret.to_owned(), code.to_owned());
        self.second_factor_tx(
            move |conn| match row(conn, &username)?.filter(|row| row.confirmed) {
                Some(found) => check(conn, &username, &found, &auth_secret, &code, now).map(Some),
                None => Ok(None),
            },
        )
        .await
    }

    /// Turn it off. Whether it was on or begun.
    pub async fn remove_two_step(&self, username: &str) -> Result<bool> {
        let username = username.to_owned();
        self.second_factor_tx(move |conn| remove_sync(conn, &username))
            .await
    }
}

fn check(
    conn: &Connection,
    username: &str,
    found: &Row,
    auth_secret: &str,
    code: &str,
    now: i64,
) -> Result<CodeCheck> {
    if found.locked_until > now {
        return Ok(CodeCheck::Locked);
    }
    // A secret that no longer decrypts (another `auth_secret`) matches no
    // code; recovery codes still work.
    let secret = secrets::decrypt_secret(auth_secret, PURPOSE, &found.secret)
        .inspect_err(|e| {
            tracing::warn!("The authenticator secret of {username} cannot be read ({e}): was auth_secret changed?");
        })
        .ok();
    let clear = "wrong = 0, window_start = 0, locked_until = 0";
    if let Some(step) =
        secret.and_then(|secret| totp::matching_step(&secret, code, now, found.last_step))
    {
        conn.execute(
            &format!("UPDATE user_second_factor SET last_step = ?2, {clear} WHERE username = ?1"),
            params![username, step],
        )?;
        return Ok(CodeCheck::Right);
    }
    if found.confirmed
        && let Some(hash) = totp::recovery_hash(code)
        && found.recovery.contains(&hash)
    {
        let left: Vec<&String> = found.recovery.iter().filter(|h| **h != hash).collect();
        conn.execute(
            &format!("UPDATE user_second_factor SET recovery = ?2, {clear} WHERE username = ?1"),
            params![username, serde_json::to_string(&left)?],
        )?;
        return Ok(CodeCheck::Recovery { left: left.len() });
    }
    let fresh = now - found.window_start >= WINDOW_SECS || found.locked_until > 0;
    let (wrong, start) = if fresh {
        (1, now)
    } else {
        (found.wrong + 1, found.window_start)
    };
    let locked_until = if wrong >= MAX_WRONG_CODES {
        now + LOCK_SECS
    } else {
        0
    };
    conn.execute(
        "UPDATE user_second_factor SET wrong = ?2, window_start = ?3, locked_until = ?4
         WHERE username = ?1",
        params![username, wrong, start, locked_until],
    )?;
    Ok(CodeCheck::Wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn neither_the_secret_nor_the_recovery_codes_are_stored_in_the_clear() {
        let storage = Storage::new_in_memory().unwrap();
        let (secret, codes) = (
            totp::new_secret().unwrap(),
            totp::new_recovery_codes().unwrap(),
        );
        let server = "a-server-secret-1";
        assert!(
            storage
                .begin_two_step("ops", server, &secret)
                .await
                .unwrap()
        );
        let now = 1_800_000_000;
        let code = totp::code_for_tests(&secret, now);
        let done = storage
            .confirm_two_step("ops", server, &code, &codes, now)
            .await
            .unwrap();
        assert_eq!(done, Some(CodeCheck::Right));
        let row: String = storage
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT secret || recovery FROM user_second_factor",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!row.contains(&secret));
        for code in &codes {
            assert!(!row.contains(code) && !row.contains(&code.replace('-', "")));
        }
    }

    #[tokio::test]
    async fn a_lock_runs_out_and_the_count_starts_over() {
        let storage = Storage::new_in_memory().unwrap();
        let (secret, codes) = (
            totp::new_secret().unwrap(),
            totp::new_recovery_codes().unwrap(),
        );
        let server = "a-server-secret-1";
        storage
            .begin_two_step("ops", server, &secret)
            .await
            .unwrap();
        let now = 1_800_000_000;
        let code = |at| totp::code_for_tests(&secret, at);
        storage
            .confirm_two_step("ops", server, &code(now), &codes, now)
            .await
            .unwrap();
        let check = |code: String, at| {
            let storage = &storage;
            async move {
                storage
                    .check_two_step("ops", server, &code, at)
                    .await
                    .unwrap()
                    .unwrap()
            }
        };
        for _ in 0..MAX_WRONG_CODES {
            assert_eq!(check("0".into(), now).await, CodeCheck::Wrong);
        }
        assert_eq!(check(codes[0].clone(), now + 60).await, CodeCheck::Locked);
        let later = now + LOCK_SECS;
        assert_eq!(check("0".into(), later).await, CodeCheck::Wrong);
        assert_eq!(check(code(later), later).await, CodeCheck::Right);
    }
}
