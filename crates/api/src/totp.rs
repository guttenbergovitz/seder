//! TOTP second factor (RFC 6238) and recovery codes (ADR 0087).
//!
//! Secrets must be recoverable to verify codes, so they are encrypted with AES-256-GCM under
//! `TOTP_ENCRYPTION_KEY`. Recovery codes are one-way: only their SHA-256 digests are stored.

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use std::fmt::Write as _;

use crate::auth;

const STEP_SECS: i64 = 30;
/// Accepts the previous and next step to allow for clock drift.
const WINDOW: i64 = 1;
pub const RECOVERY_CODE_COUNT: usize = 10;

/// Parses a 64-character hex key.
pub fn parse_key(value: &str) -> Result<[u8; 32], String> {
    let value = value.trim();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("TOTP_ENCRYPTION_KEY must be 64 hexadecimal characters (32 bytes)".into());
    }
    let mut key = [0_u8; 32];
    for (index, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|error| error.to_string())?;
    }
    Ok(key)
}

/// Encrypts a secret. The output is `v1:<nonce hex>:<ciphertext hex>`.
pub fn seal(key: &[u8; 32], plaintext: &[u8]) -> Result<String, String> {
    let mut nonce = [0_u8; 12];
    getrandom::fill(&mut nonce).map_err(|error| error.to_string())?;
    let cipher = Aes256Gcm::new(key.into());
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), plaintext)
        .map_err(|_| "could not encrypt the TOTP secret".to_string())?;
    Ok(format!("v1:{}:{}", hex(&nonce), hex(&ciphertext)))
}

pub fn open(key: &[u8; 32], sealed: &str) -> Result<Vec<u8>, String> {
    let mut parts = sealed.split(':');
    let (Some("v1"), Some(nonce), Some(ciphertext), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("unrecognised TOTP secret format".into());
    };
    let nonce: [u8; 12] = unhex(nonce)?
        .try_into()
        .map_err(|_| "invalid TOTP nonce".to_string())?;
    let ciphertext = unhex(ciphertext)?;
    let cipher = Aes256Gcm::new(key.into());
    cipher
        .decrypt(&Nonce::from(nonce), ciphertext.as_slice())
        .map_err(|_| "TOTP secret cannot be decrypted with this key".to_string())
}

/// A new 160-bit secret, as the RFC 4226 test value length recommends.
pub fn new_secret() -> Result<Vec<u8>, String> {
    let mut secret = vec![0_u8; 20];
    getrandom::fill(&mut secret).map_err(|error| error.to_string())?;
    Ok(secret)
}

pub fn encode_secret(secret: &[u8]) -> String {
    BASE32_NOPAD.encode(secret)
}

/// The six-digit code for a 30-second step.
#[expect(
    clippy::expect_used,
    reason = "HMAC accepts keys of any length, so construction cannot fail"
)]
pub fn code_at(secret: &[u8], step: i64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(&step.cast_unsigned().to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    format!("{:06}", binary % 1_000_000)
}

/// Returns the step that matched, if the code is valid and newer than `last_step`.
pub fn verify(secret: &[u8], code: &str, now: i64, last_step: i64) -> Option<i64> {
    let current = now.div_euclid(STEP_SECS);
    (-WINDOW..=WINDOW)
        .map(|offset| current + offset)
        .filter(|step| *step > last_step)
        .find(|step| constant_eq(code_at(secret, *step).as_bytes(), code.as_bytes()))
}

pub fn otpauth_uri(issuer: &str, account: &str, secret: &[u8]) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}",
        percent(issuer),
        percent(account),
        encode_secret(secret),
        percent(issuer)
    )
}

/// Fresh recovery codes: the codes to show once, and their digests to store.
pub fn recovery_codes() -> Result<(Vec<String>, Vec<String>), String> {
    let mut shown = Vec::new();
    let mut digests = Vec::new();
    for _ in 0..RECOVERY_CODE_COUNT {
        let mut bytes = [0_u8; 8];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        let raw = BASE32_NOPAD.encode(&bytes);
        let code = format!("{}-{}", &raw[..4], &raw[4..8]);
        digests.push(recovery_digest(&code));
        shown.push(code);
    }
    Ok((shown, digests))
}

/// Digest of a recovery code as typed: case and dashes do not matter.
pub fn recovery_digest(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    auth::hash_token(&normalized)
}

/// True when the input looks like a recovery code rather than a six-digit TOTP code.
pub fn looks_like_recovery(input: &str) -> bool {
    input.contains('-') || input.chars().filter(char::is_ascii_alphanumeric).count() > 6
}

fn constant_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn unhex(value: &str) -> Result<Vec<u8>, String> {
    if !value.len().is_multiple_of(2) {
        return Err("invalid hex in TOTP secret".into());
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .map_err(|_| "invalid hex in TOTP secret".to_string())
        })
        .collect()
}

fn percent(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238, appendix B, SHA-1 vectors (8-digit values, last six digits used here).
    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn matches_the_rfc_6238_vectors() {
        assert_eq!(code_at(RFC_SECRET, 59 / 30), "287082");
        assert_eq!(code_at(RFC_SECRET, 1_111_111_109 / 30), "081804");
        assert_eq!(code_at(RFC_SECRET, 2_000_000_000 / 30), "279037");
    }

    #[test]
    fn verifies_within_the_window_and_refuses_replays() {
        let now = 1_111_111_109;
        let step = now / 30;
        let code = code_at(RFC_SECRET, step + 1);
        assert_eq!(verify(RFC_SECRET, &code, now, -1), Some(step + 1));
        assert_eq!(verify(RFC_SECRET, &code, now, step + 1), None, "replay");
        assert_eq!(
            verify(RFC_SECRET, &code_at(RFC_SECRET, step + 5), now, -1),
            None
        );
        assert_eq!(verify(RFC_SECRET, "000000", now, -1), None);
    }

    #[test]
    fn secrets_round_trip_only_with_the_right_key() {
        let key = parse_key(&"ab".repeat(32)).unwrap();
        let other = parse_key(&"cd".repeat(32)).unwrap();
        let sealed = seal(&key, RFC_SECRET).unwrap();
        assert!(sealed.starts_with("v1:"));
        assert_eq!(open(&key, &sealed).unwrap(), RFC_SECRET);
        assert!(open(&other, &sealed).is_err());
        assert!(parse_key("short").is_err());
    }

    #[test]
    fn recovery_codes_ignore_case_and_dashes() {
        let (shown, digests) = recovery_codes().unwrap();
        assert_eq!(shown.len(), RECOVERY_CODE_COUNT);
        assert_eq!(digests.len(), RECOVERY_CODE_COUNT);
        let typed = shown[0].to_ascii_lowercase().replace('-', " ");
        assert_eq!(recovery_digest(&typed), digests[0]);
        assert!(looks_like_recovery(&shown[0]));
        assert!(!looks_like_recovery("123456"));
    }

    /// Secrets are stored sealed, so a library upgrade must still open what an earlier release wrote.
    #[test]
    fn opens_a_secret_sealed_by_an_earlier_release() {
        let sealed = "v1:a29bab9ebefab7b0e8579047:24be38a79a61ce4128534790ec551f0c4bfda9d7eed1a551a5e955499de31774e88b29ca";
        assert_eq!(open(&[7; 32], sealed).unwrap(), RFC_SECRET);
    }
}
