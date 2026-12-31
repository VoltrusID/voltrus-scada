//! Codes of an authenticator app (RFC 6238: SHA-1, six digits, 30 seconds,
//! what every app supports) and the recovery codes for when the phone is gone.

use anyhow::{Result, anyhow};
use ring::rand::{SecureRandom, SystemRandom};

const STEP_SECS: i64 = 30;
const DIGITS: u32 = 6;
/// Codes this many steps early or late are taken: clocks differ.
const DRIFT: i64 = 1;
/// 160 bits, as RFC 4226 recommends.
const SECRET_BYTES: usize = 20;
pub const RECOVERY_CODES: usize = 8;
/// Letters and digits nobody mixes up; 32 of them, so a byte maps evenly.
const RECOVERY_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const RECOVERY_CHARS: usize = 12;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("no randomness"))?;
    Ok(bytes)
}

/// A new secret as an authenticator app takes it (Base32).
pub fn new_secret() -> Result<String> {
    Ok(encode(&random::<SECRET_BYTES>()?))
}

fn encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut held, mut bits) = (0u32, 0u32);
    for byte in bytes {
        held = (held << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[(held >> bits) as usize & 31] as char);
        }
        held &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(BASE32[(held << (5 - bits)) as usize & 31] as char);
    }
    out
}

fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut held, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let value = BASE32.iter().position(|b| *b == c.to_ascii_uppercase())?;
        held = (held << 5) | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
        held &= (1 << bits) - 1;
    }
    Some(out)
}

fn code_at(secret: &[u8], step: i64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let at = usize::from(tag[tag.len() - 1] & 15);
    let word = u32::from_be_bytes([tag[at] & 0x7f, tag[at + 1], tag[at + 2], tag[at + 3]]);
    format!(
        "{:0width$}",
        word % 10u32.pow(DIGITS),
        width = DIGITS as usize
    )
}

/// The step whose code `code` is, `now` give or take [`DRIFT`]. Steps up to
/// `used` are refused: a code opens one session, whoever saw it typed.
pub fn matching_step(secret: &str, code: &str, now: i64, used: i64) -> Option<i64> {
    let secret = decode(secret)?;
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let current = now.div_euclid(STEP_SECS);
    let mut found = None;
    for step in (current - DRIFT)..=(current + DRIFT) {
        // Every step is compared, so the time taken says nothing.
        if crate::api::auth::constant_time_equal(&code_at(&secret, step), &code) && step > used {
            found = Some(step);
        }
    }
    found
}

/// The address an authenticator app reads from the QR code.
pub fn enrolment_url(issuer: &str, username: &str, secret: &str) -> String {
    let encode = |text: &str| -> String {
        text.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    let issuer = encode(issuer);
    format!(
        "otpauth://totp/{issuer}:{}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits={DIGITS}&period={STEP_SECS}",
        encode(username)
    )
}

/// New recovery codes, `ABCD-EFGH-JKLM`: 60 random bits each.
pub fn new_recovery_codes() -> Result<Vec<String>> {
    (0..RECOVERY_CODES)
        .map(|_| {
            let text: Vec<u8> = random::<RECOVERY_CHARS>()?
                .iter()
                .map(|b| RECOVERY_ALPHABET[usize::from(b & 31)])
                .collect();
            Ok(text
                .chunks(4)
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect::<Vec<_>>()
                .join("-"))
        })
        .collect()
}

/// How a recovery code is stored. Random codes this long need no slow hash.
/// `None` for text that cannot be one.
pub fn recovery_hash(code: &str) -> Option<String> {
    use sha2::Digest as _;
    let plain: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (plain.len() == RECOVERY_CHARS).then(|| hex::encode(sha2::Sha256::digest(plain.as_bytes())))
}

#[cfg(test)]
pub(crate) fn code_for_tests(secret: &str, now: i64) -> String {
    code_at(&decode(secret).unwrap(), now.div_euclid(STEP_SECS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_rfc() {
        // RFC 6238, appendix B (SHA-1), the last six of its eight digits.
        let secret = b"12345678901234567890";
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code_at(secret, time / 30), code, "at {time}");
        }
    }

    #[test]
    fn base32_round_trips_and_matches_the_rfc() {
        assert_eq!(encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(decode("mzxw6ytboi").unwrap(), b"foobar");
        assert_eq!(decode("MZXW1"), None);
        let secret = new_secret().unwrap();
        assert_eq!(secret.len(), 32);
        assert_eq!(encode(&decode(&secret).unwrap()), secret);
    }

    #[test]
    fn a_code_works_once_and_only_around_its_time() {
        let secret = new_secret().unwrap();
        let now = 1_800_000_015;
        let code = code_for_tests(&secret, now);
        let step = matching_step(&secret, &code, now, 0).unwrap();
        assert_eq!(
            matching_step(&secret, &format!(" {} {} ", &code[..3], &code[3..]), now, 0),
            Some(step)
        );
        assert_eq!(
            matching_step(&secret, &code, now + 30, 0),
            Some(step),
            "a slow clock"
        );
        assert_eq!(matching_step(&secret, &code, now, step), None, "used");
        assert_eq!(matching_step(&secret, &code, now + 90, 0), None, "old");
        for bad in ["", "12345", "1234567", "abcdef"] {
            assert_eq!(matching_step(&secret, bad, now, 0), None, "{bad:?}");
        }
    }

    #[test]
    fn recovery_codes_differ_and_are_read_however_they_are_typed() {
        let codes = new_recovery_codes().unwrap();
        let hashes: std::collections::HashSet<_> = codes
            .iter()
            .map(|code| recovery_hash(code).unwrap())
            .collect();
        assert_eq!(hashes.len(), RECOVERY_CODES);
        let typed = codes[0].to_lowercase().replace('-', " ");
        assert_eq!(recovery_hash(&typed), recovery_hash(&codes[0]));
        assert_eq!(recovery_hash("123456"), None);
    }

    #[test]
    fn the_enrolment_address_is_escaped() {
        let url = enrolment_url("Plant & Co", "ops:1", "ABC");
        assert!(
            url.starts_with("otpauth://totp/Plant%20%26%20Co:ops%3A1?secret=ABC&"),
            "{url}"
        );
    }
}
