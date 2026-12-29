//! Stateless HMAC-SHA256 signed draft-preview tokens for decoupled frontends
//! (ADR 0079).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};
use storage::Role;

const DEFAULT_TTL_SECONDS: u64 = 900;
const MIN_TTL_SECONDS: u64 = 60;
const MAX_TTL_SECONDS: u64 = 86_400;

/// Runtime configuration for signed consumer draft previews.
#[derive(Clone)]
pub struct PreviewConfig {
    secret: Vec<u8>,
    ttl_seconds: u64,
    url_template: Option<String>,
}

impl PreviewConfig {
    /// Builds preview configuration from environment variables (`PREVIEW_SECRET`,
    /// `PREVIEW_TTL_SECONDS`, `PREVIEW_URL_TEMPLATE`), falling back to a
    /// random 32-byte per-process key when `PREVIEW_SECRET` is unset.
    pub fn from_env() -> Self {
        let secret = env::var("PREVIEW_SECRET")
            .ok()
            .filter(|value| !value.is_empty())
            .map_or_else(random_secret_bytes, String::into_bytes);
        let ttl_seconds = env::var("PREVIEW_TTL_SECONDS")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .map_or(DEFAULT_TTL_SECONDS, |secs| {
                secs.clamp(MIN_TTL_SECONDS, MAX_TTL_SECONDS)
            });
        let url_template = env::var("PREVIEW_URL_TEMPLATE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Self {
            secret,
            ttl_seconds,
            url_template,
        }
    }

    #[cfg(test)]
    pub fn with_template(mut self, template: Option<String>) -> Self {
        self.url_template = template;
        self
    }

    pub fn has_consumer_url(&self, type_override: Option<&str>) -> bool {
        type_override
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(self.url_template.as_deref())
            .is_some()
    }

    pub fn sign_now(
        &self,
        record_id: &str,
        record_type: &str,
        locale: Option<&str>,
        issuer_id: &str,
        (role, limit): (&Role, Option<&Role>),
    ) -> (String, u64) {
        self.sign_at(
            record_id,
            record_type,
            locale,
            issuer_id,
            (role, limit),
            unix_now(),
        )
    }

    pub fn sign_at(
        &self,
        record_id: &str,
        record_type: &str,
        locale: Option<&str>,
        issuer_id: &str,
        (role, limit): (&Role, Option<&Role>),
        now: u64,
    ) -> (String, u64) {
        let exp = now.saturating_add(self.ttl_seconds);
        let claims = PreviewClaims {
            sub: record_id.to_string(),
            typ: record_type.to_string(),
            loc: locale.map(str::to_string),
            uid: Some(issuer_id.to_string()),
            role: Some(role.clone()),
            limit: limit.cloned(),
            exp,
        };
        let payload = serde_json::to_vec(&claims).unwrap_or_default();
        let payload_enc = base64url_encode(&payload);
        let mac = hmac_sha256(&self.secret, payload_enc.as_bytes());
        let sig_enc = base64url_encode(&mac);
        (format!("{payload_enc}.{sig_enc}"), exp)
    }

    pub fn verify_now(&self, token: &str) -> Option<PreviewClaims> {
        self.verify_at(token, unix_now())
    }

    pub fn verify_at(&self, token: &str, now: u64) -> Option<PreviewClaims> {
        let (payload_enc, sig_enc) = token.split_once('.')?;
        let provided_sig = base64url_decode(sig_enc)?;
        let expected_sig = hmac_sha256(&self.secret, payload_enc.as_bytes());
        if !constant_time_eq(&provided_sig, &expected_sig) {
            return None;
        }
        let payload_bytes = base64url_decode(payload_enc)?;
        let claims: PreviewClaims = serde_json::from_slice(&payload_bytes).ok()?;
        if claims.exp < now {
            return None;
        }
        Some(claims)
    }

    /// Expands either a content-type `preview_url` override or the global
    /// `PREVIEW_URL_TEMPLATE`, percent-encoding all placeholder values.
    pub fn render_consumer_url(
        &self,
        type_override: Option<&str>,
        token: &str,
        record_type: &str,
        record_id: &str,
        slug: Option<&str>,
        locale: Option<&str>,
    ) -> Option<String> {
        let template = type_override
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(self.url_template.as_deref())?;
        let url = template
            .replace("{token}", &percent_encode(token))
            .replace("{type}", &percent_encode(record_type))
            .replace("{id}", &percent_encode(record_id))
            .replace("{slug}", &percent_encode(slug.unwrap_or_default()))
            .replace("{locale}", &percent_encode(locale.unwrap_or_default()));
        Some(url)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewClaims {
    pub sub: String,
    pub typ: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc: Option<String>,
    /// The user and role that issued the token. Redemption applies this role's read
    /// policy, so a preview never shows more than the issuer could read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// The limit of the API token that requested the link (ADR 0106).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Role>,
    pub exp: u64,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn random_secret_bytes() -> Vec<u8> {
    let mut bytes = vec![0u8; 32];
    let _ = getrandom::fill(&mut bytes);
    bytes
}

/// Standard RFC 2104 HMAC-SHA256.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..digest.len()].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();

    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_hash);
    out
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(n & 0x3f) as usize] as char);
        }
    }
    out
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let bytes = input.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        let remaining = bytes.len() - idx;
        if remaining == 1 {
            return None;
        }
        let v0 = b64_val(bytes[idx])?;
        let v1 = b64_val(bytes[idx + 1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if remaining > 2 {
            let v2 = b64_val(bytes[idx + 2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if remaining > 3 {
                let v3 = b64_val(bytes[idx + 3])?;
                out.push((v2 << 6) | v3);
            }
        }
        idx += 4;
    }
    Some(out)
}

fn b64_val(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_verifies_rejects_tampering_and_expiry_and_renders_url() {
        let cfg = PreviewConfig {
            secret: b"super-secret-preview-key".to_vec(),
            ttl_seconds: 600,
            url_template: Some(
                "https://frontend.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}"
                    .to_string(),
            ),
        };
        let (token, exp) = cfg.sign_at(
            "rec-1",
            "articles",
            Some("pl"),
            "u-1",
            (&Role::Editor, None),
            1_000,
        );
        assert_eq!(exp, 1_600);

        let claims = cfg.verify_at(&token, 1_500).expect("valid token");
        assert_eq!(claims.sub, "rec-1");
        assert_eq!(claims.typ, "articles");
        assert_eq!(claims.loc.as_deref(), Some("pl"));

        // Expired token is rejected.
        assert!(cfg.verify_at(&token, 1_601).is_none());

        // Tampered token is rejected.
        let mut tampered = token.clone();
        tampered.push('A');
        assert!(cfg.verify_at(&tampered, 1_500).is_none());

        // Consumer URL expands and encodes safely.
        let url = cfg
            .render_consumer_url(
                None,
                &token,
                "articles",
                "rec-1",
                Some("my slug"),
                Some("pl"),
            )
            .unwrap();
        assert!(url.starts_with("https://frontend.example.com/api/preview?token="));
        assert!(url.contains("&type=articles&id=rec-1&slug=my%20slug&locale=pl"));
    }
}
