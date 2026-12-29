//! `IdentityRepository` implementation for `SqliteRepository`.

use super::{
    api_token_from_row, params, user_from_row, ApiToken, Arc, AuthError, Error, OptionalExtension,
    PasswordReset, Role, Session, SqliteRepository, TotpRecord, TransactionBehavior, User,
};
use crate::{auth::LIMITED_TOKEN_PREFIX, StorageResult};
use async_trait::async_trait;

#[async_trait]
impl crate::IdentityRepository for SqliteRepository {
    async fn count_users(&self) -> StorageResult<i64> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
            Ok::<_, Box<dyn Error + Send + Sync>>(count)
        })
        .await?
        .map_err(Into::into)
    }

    async fn list_users(&self) -> StorageResult<Vec<User>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users ORDER BY username",
            )?;
            let rows = stmt.query_map([], user_from_row)?;
            let mut users = Vec::new();
            for row in rows {
                users.push(row?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(users)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_user_by_id(&self, id: &str) -> StorageResult<Option<User>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_user_by_username(&self, username: &str) -> StorageResult<Option<User>> {
        let conn = Arc::clone(&self.conn);
        let username = username.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE username = ?1",
                    [&username],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_user_by_email(&self, email: &str) -> StorageResult<Option<User>> {
        let conn = Arc::clone(&self.conn);
        let email = email.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE email = ?1",
                    [&email],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await?
        .map_err(Into::into)
    }

    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let email = email.map(str::to_string);
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let result = conn.execute(
                "UPDATE users SET email = ?1, updated_at = ?2 WHERE id = ?3",
                params![email, updated_at, id],
            );
            match result {
                Ok(0) => Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>),
                Ok(_) => Ok(()),
                Err(rusqlite::Error::SqliteFailure(error, Some(message)))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation
                        && message.contains("users.email") =>
                {
                    Err(Box::new(AuthError::EmailTaken(email.unwrap_or_default()))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(error) => Err(Box::new(error) as Box<dyn Error + Send + Sync>),
            }
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> StorageResult<Option<User>> {
        let conn = Arc::clone(&self.conn);
        let issuer = issuer.to_string();
        let subject = subject.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                     FROM user_identities i JOIN users u ON u.id = i.user_id
                     WHERE i.issuer = ?1 AND i.subject = ?2",
                    [&issuer, &subject],
                    user_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let issuer = issuer.to_string();
        let subject = subject.to_string();
        let user_id = user_id.to_string();
        let linked_at = linked_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO user_identities (issuer, subject, user_id, linked_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(issuer, subject) DO NOTHING",
                params![issuer, subject, user_id, linked_at],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn bootstrap_admin(&self, user: &User) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let user = user.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
            if count > 0 {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            }
            tx.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    user.id,
                    user.username,
                    user.password_hash,
                    user.role.as_str(),
                    i64::from(user.active),
                    user.created_at,
                    user.updated_at,
                    user.email,
                ],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn create_user(&self, user: &User) -> StorageResult<User> {
        let conn = Arc::clone(&self.conn);
        let user = user.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            match conn.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    user.id,
                    user.username,
                    user.password_hash,
                    user.role.as_str(),
                    i64::from(user.active),
                    user.created_at,
                    user.updated_at,
                    user.email,
                ],
            ) {
                Ok(_) => Ok::<_, Box<dyn Error + Send + Sync>>(user),
                Err(rusqlite::Error::SqliteFailure(error, Some(message)))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation
                        && message.contains("users.email") =>
                {
                    Err(Box::new(AuthError::EmailTaken(user.email.unwrap_or_default()))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    Err(Box::new(AuthError::UsernameTaken(user.username))
                        as Box<dyn Error + Send + Sync>)
                }
                Err(error) => Err(Box::new(error) as Box<dyn Error + Send + Sync>),
            }
        })
        .await
        ?.map_err(Into::into)
    }

    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> StorageResult<User> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(existing) = tx
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )
                .optional()?
            else {
                return Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>);
            };
            let losing_admin =
                existing.role == Role::Admin && existing.active && (role != Role::Admin || !active);
            if losing_admin {
                let active_admins: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = 1",
                    [],
                    |row| row.get(0),
                )?;
                if active_admins <= 1 {
                    return Err(Box::new(AuthError::LastActiveAdmin));
                }
            }
            tx.execute(
                "UPDATE users SET role = ?1, active = ?2, updated_at = ?3 WHERE id = ?4",
                params![role.as_str(), i64::from(active), updated_at, id],
            )?;
            if !active {
                tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&id])?;
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&id])?;
                // Deactivation ends API tokens too, so reactivating the account does not
                // bring them back.
                tx.execute(
                    "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                    params![updated_at, id],
                )?;
            }
            let updated = tx.query_row(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = ?1",
                [&id],
                user_from_row,
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(updated)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let password_hash = password_hash.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![password_hash, updated_at, id],
            )?;
            if changed == 0 {
                return Err(Box::new(AuthError::NotFound(id)) as Box<dyn Error + Send + Sync>);
            }
            tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&id])?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&id],
            )?;
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&id])?;
            // API tokens are credentials too: a reset ends them, not only the sessions.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                params![updated_at, id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> StorageResult<User> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let username = username.to_string();
        let password_hash = password_hash.to_string();
        let now = now.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing = tx
                .query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE username = ?1",
                    [&username],
                    user_from_row,
                )
                .optional()?;
            let user = if let Some(existing) = existing {
                tx.execute(
                    "UPDATE users SET password_hash = ?1, role = 'admin', active = 1, updated_at = ?2 WHERE id = ?3",
                    params![password_hash, now, existing.id],
                )?;
                tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&existing.id])?;
                tx.execute("DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL", [&existing.id])?;
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&existing.id])?;
                // Recovery replaces the credential, so tokens issued under the old one end too.
                tx.execute(
                    "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                    params![now, existing.id],
                )?;
                tx.query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&existing.id],
                    user_from_row,
                )?
            } else {
                tx.execute(
                    "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'admin', 1, ?4, ?5)",
                    params![id, username, password_hash, now, now],
                )?;
                tx.query_row(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = ?1",
                    [&id],
                    user_from_row,
                )?
            };
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn get_totp(&self, user_id: &str) -> StorageResult<Option<TotpRecord>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let row = conn
                .query_row(
                    "SELECT secret, confirmed, last_step FROM user_totp WHERE user_id = ?1",
                    [&user_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(row.map(|(secret, confirmed, last_step)| {
                TotpRecord {
                    user_id,
                    secret,
                    confirmed: confirmed != 0,
                    last_step,
                }
            }))
        })
        .await?
        .map_err(Into::into)
    }

    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let secret = secret.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "INSERT INTO user_totp (user_id, secret, confirmed, last_step, created_at)
                 VALUES (?1, ?2, 0, -1, ?3)
                 ON CONFLICT(user_id) DO UPDATE SET secret = excluded.secret, last_step = -1,
                     created_at = excluded.created_at
                 WHERE user_totp.confirmed = 0",
                params![user_id, secret, now],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await?
        .map_err(Into::into)
    }

    async fn confirm_totp(
        &self,
        user_id: &str,
        expected_secret: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let expected_secret = expected_secret.to_string();
        let recovery_hashes = recovery_hashes.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE user_totp SET confirmed = 1, last_step = ?2
                 WHERE user_id = ?1 AND confirmed = 0 AND secret = ?3",
                params![user_id, step, expected_secret],
            )?;
            if changed == 0 {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            }
            tx.execute(
                "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
                [&user_id],
            )?;
            for hash in &recovery_hashes {
                tx.execute(
                    "INSERT INTO totp_recovery_codes (user_id, code_hash, used_at)
                     VALUES (?1, ?2, NULL)",
                    params![user_id, hash],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await?
        .map_err(Into::into)
    }

    async fn advance_totp_step(&self, user_id: &str, step: i64) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE user_totp SET last_step = ?2
                 WHERE user_id = ?1 AND confirmed = 1 AND last_step < ?2",
                params![user_id, step],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await?
        .map_err(Into::into)
    }

    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        let code_hash = code_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE totp_recovery_codes SET used_at = ?3
                 WHERE user_id = ?1 AND code_hash = ?2 AND used_at IS NULL",
                params![user_id, code_hash, now],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed == 1)
        })
        .await?
        .map_err(Into::into)
    }

    async fn delete_totp(&self, user_id: &str) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
                [&user_id],
            )?;
            tx.execute("DELETE FROM user_totp WHERE user_id = ?1", [&user_id])?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO login_challenges (token_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
                params![token_hash, user_id, expires_at],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        ?.map_err(Into::into)
    }

    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<String>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user_id = conn
                .query_row(
                    "SELECT user_id FROM login_challenges WHERE token_hash = ?1 AND expires_at > ?2",
                    params![token_hash, now],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user_id)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn delete_login_challenge(&self, token_hash: &str) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM login_challenges WHERE token_hash = ?1",
                [&token_hash],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn create_password_reset(&self, reset: &PasswordReset) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let reset = reset.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&reset.user_id],
            )?;
            tx.execute(
                "INSERT INTO password_resets (token_hash, user_id, expires_at, used_at, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4)",
                params![
                    reset.token_hash,
                    reset.user_id,
                    reset.expires_at,
                    reset.created_at
                ],
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<Option<String>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        let password_hash = password_hash.to_string();
        let updated_at = updated_at.to_string();
        tokio::task::spawn_blocking(move || -> StorageResult<Option<String>> {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, i64, Option<i64>)> = tx
                .query_row(
                    "SELECT user_id, expires_at, used_at FROM password_resets WHERE token_hash = ?1",
                    [&token_hash],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((user_id, expires_at, used_at)) = row else {
                return Ok(None);
            };
            if used_at.is_some() || expires_at <= now {
                return Ok(None);
            }
            tx.execute(
                "UPDATE password_resets SET used_at = ?1 WHERE token_hash = ?2",
                params![now, token_hash],
            )?;
            tx.execute(
                "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![password_hash, updated_at, user_id],
            )?;
            tx.execute("DELETE FROM login_challenges WHERE user_id = ?1", [&user_id])?;
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", [&user_id])?;
            // API tokens are credentials too: a reset ends them, not only the sessions.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                params![updated_at, user_id],
            )?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL",
                [&user_id],
            )?;
            tx.commit()?;
            Ok(Some(user_id))
        })
        .await?
    }

    async fn create_session(&self, session: &Session) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let session = session.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    session.token_hash,
                    session.user_id,
                    session.csrf_token,
                    session.expires_at,
                    session.created_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<(Session, User)>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let found = conn
                .query_row(
                    "SELECT s.token_hash, s.user_id, s.csrf_token, s.expires_at, s.created_at,
                            u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                     FROM sessions s JOIN users u ON u.id = s.user_id
                     WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND u.active = 1",
                    params![token_hash, now],
                    |row| {
                        let role_str: String = row.get(8)?;
                        let role = Role::parse(&role_str).ok_or_else(|| {
                            rusqlite::Error::FromSqlConversionFailure(
                                8,
                                rusqlite::types::Type::Text,
                                format!("unknown role '{role_str}'").into(),
                            )
                        })?;
                        Ok((
                            Session {
                                token_hash: row.get(0)?,
                                user_id: row.get(1)?,
                                csrf_token: row.get(2)?,
                                expires_at: row.get(3)?,
                                created_at: row.get(4)?,
                            },
                            User {
                                email: row.get(12)?,
                                id: row.get(5)?,
                                username: row.get(6)?,
                                password_hash: row.get(7)?,
                                role,
                                active: row.get::<_, i64>(9)? != 0,
                                created_at: row.get(10)?,
                                updated_at: row.get(11)?,
                            },
                        ))
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(found)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn delete_session(&self, token_hash: &str) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [&token_hash])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn delete_user_sessions(&self, user_id: &str) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM sessions WHERE user_id = ?1", [&user_id])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn create_api_token(&self, token: &ApiToken) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let token = token.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(role) = &token.role {
                let known: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM roles WHERE slug = ?1",
                    [role.as_str()],
                    |row| row.get(0),
                )?;
                if known == 0 {
                    let unknown = AuthError::UnknownRole(role.as_str().to_string());
                    return Err::<(), Box<dyn Error + Send + Sync>>(Box::new(unknown));
                }
            }
            tx.execute(
                "INSERT INTO api_tokens (id, user_id, name, token_hash, created_at, revoked_at, role, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    token.id,
                    token.user_id,
                    token.name,
                    token.stored_digest(),
                    token.created_at,
                    token.revoked_at,
                    token.role.as_ref().map(Role::as_str),
                    token.expires_at,
                ],
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn list_api_tokens(&self, user_id: Option<&str>) -> StorageResult<Vec<ApiToken>> {
        let conn = Arc::clone(&self.conn);
        let user_id = user_id.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare(
                "SELECT id, user_id, name, token_hash, created_at, revoked_at, role, expires_at
                 FROM api_tokens WHERE ?1 IS NULL OR user_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([&user_id], |row| api_token_from_row(row, 0))?;
            let mut tokens = Vec::new();
            for row in rows {
                tokens.push(row?);
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(tokens)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> StorageResult<Option<(User, ApiToken)>> {
        let conn = Arc::clone(&self.conn);
        let token_hash = token_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let user = conn
                .query_row(
                    "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email,
                            t.id, t.user_id, t.name, t.token_hash, t.created_at, t.revoked_at, t.role, t.expires_at
                     FROM api_tokens t JOIN users u ON u.id = t.user_id
                     WHERE t.token_hash IN (?1, ?2) AND t.revoked_at IS NULL AND u.active = 1",
                    [&token_hash, &format!("{LIMITED_TOKEN_PREFIX}{token_hash}")],
                    |row| Ok((user_from_row(row)?, api_token_from_row(row, 8)?)),
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(user)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn revoke_api_token(&self, id: &str, revoked_at: &str) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_string();
        let revoked_at = revoked_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let changed = conn.execute(
                "UPDATE api_tokens SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
                params![revoked_at, id],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(changed > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn purge_expired_sessions(&self, expires_before: i64) -> StorageResult<usize> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let deleted = conn.execute(
                "DELETE FROM sessions WHERE expires_at <= ?1",
                params![expires_before],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted)
        })
        .await?
        .map_err(Into::into)
    }

    async fn purge_ended_api_tokens(&self, ended_before: i64) -> StorageResult<usize> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| e.to_string())?;
            let deleted = conn.execute(
                "DELETE FROM api_tokens
                 WHERE (revoked_at IS NOT NULL
                        AND revoked_at != ''
                        AND revoked_at NOT GLOB '*[^0-9]*'
                        AND CAST(revoked_at AS INTEGER) < ?1)
                    OR expires_at < ?1",
                params![ended_before],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted)
        })
        .await?
        .map_err(Into::into)
    }
}
