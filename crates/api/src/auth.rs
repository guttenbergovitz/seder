//! Persisted identity, Argon2id password hashing, SHA-256 token digests and
//! role authorisation helpers (ADRs 0017 and 0066).

use application::{ApiActor, ApiToken, Role, Session, User};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    time::{SystemTime, UNIX_EPOCH},
};
use storage::IdentityRepository;

/// Default browser session lifetime: 7 days (ADR 0017).
pub const SESSION_LIFETIME_SECS: i64 = 7 * 24 * 60 * 60;

/// Minimum password length for newly created or reset accounts.
pub const MIN_PASSWORD_LEN: usize = 8;

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs().cast_signed())
}

pub fn now_timestamp() -> String {
    now_unix().to_string()
}

pub fn random_hex(bytes_len: usize) -> Result<String, getrandom::Error> {
    let mut bytes = vec![0_u8; bytes_len];
    getrandom::fill(&mut bytes)?;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

pub fn hash_token(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub async fn hash_password(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("password hashing task failed: {error}"))?
}

pub async fn verify_password(hash: String, password: String) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|error| error.to_string())?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|error| format!("password verification task failed: {error}"))?
}

/// Provisions the initial administrator from `ADMIN_USERNAME` and
/// `ADMIN_PASSWORD` only when the user store is empty (ADR 0066).
pub async fn bootstrap_initial_admin(
    repository: &dyn IdentityRepository,
    username: &str,
    password_hash: &str,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let username = username.trim();
    if username.is_empty() {
        return Err("ADMIN_USERNAME must not be empty".into());
    }
    let now = now_timestamp();
    let user = User {
        email: None,
        id: random_hex(16)?,
        username: username.to_string(),
        password_hash: password_hash.to_string(),
        role: Role::Admin,
        active: true,
        created_at: now.clone(),
        updated_at: now,
    };
    repository.bootstrap_admin(&user).await.map_err(Into::into)
}

/// Explicit operator recovery path when all administrator credentials are lost
/// (ADR 0066).
pub async fn recover_admin(
    repository: &dyn IdentityRepository,
    username: &str,
    password: String,
) -> Result<User, Box<dyn Error + Send + Sync>> {
    let username = username.trim();
    if username.is_empty() {
        return Err("username must not be empty".into());
    }
    if password.is_empty() {
        return Err("recovery password must not be empty".into());
    }
    let password_hash = hash_password(password)
        .await
        .map_err(|error| format!("failed to hash recovery password: {error}"))?;
    let id = random_hex(16)?;
    let now = now_timestamp();
    repository
        .recover_admin(&id, username, &password_hash, &now)
        .await
        .map_err(Into::into)
}

/// Creates a persisted browser session and returns `(raw_cookie_token, csrf_token)`.
pub async fn create_browser_session(
    repository: &dyn IdentityRepository,
    user_id: &str,
) -> Result<(String, String), Box<dyn Error + Send + Sync>> {
    let raw_token = random_hex(32)?;
    let csrf_token = random_hex(32)?;
    let now = now_unix();
    let session = Session {
        token_hash: hash_token(&raw_token),
        user_id: user_id.to_string(),
        csrf_token: csrf_token.clone(),
        expires_at: now + SESSION_LIFETIME_SECS,
        created_at: now,
    };
    repository.create_session(&session).await?;
    Ok((raw_token, csrf_token))
}

/// Creates a persisted personal API bearer token and returns `(token_record, raw_bearer_token)`.
pub async fn create_user_api_token(
    repository: &dyn IdentityRepository,
    user_id: &str,
    name: &str,
    role: Option<Role>,
    expires_at: Option<i64>,
) -> Result<(ApiToken, String), Box<dyn Error + Send + Sync>> {
    let raw_token = format!("seder_{}", random_hex(32)?);
    let token = ApiToken {
        id: random_hex(16)?,
        user_id: user_id.to_string(),
        name: name.trim().to_string(),
        token_hash: hash_token(&raw_token),
        created_at: now_timestamp(),
        revoked_at: None,
        role,
        expires_at,
    };
    repository.create_api_token(&token).await?;
    Ok((token, raw_token))
}

/// Result of checking a bearer token.
#[derive(Debug)]
pub enum TokenCheck {
    Valid(ApiActor),
    Expired,
    Unknown,
}

/// Authenticates an API bearer token against persisted user tokens.
pub async fn authenticate_bearer_token(
    repository: &dyn IdentityRepository,
    raw_token: &str,
) -> Result<TokenCheck, Box<dyn Error + Send + Sync>> {
    let found = repository
        .get_user_by_api_token(&hash_token(raw_token))
        .await?;
    Ok(match found {
        None => TokenCheck::Unknown,
        Some((_, token)) if token.is_expired(now_unix()) => TokenCheck::Expired,
        Some((user, token)) => {
            TokenCheck::Valid(ApiActor::new(user.id, user.username, user.role, token.role))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sessions, API tokens and reset links are stored as these digests.
    #[test]
    fn stored_token_digests_are_stable_across_releases() {
        assert_eq!(
            hash_token("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
