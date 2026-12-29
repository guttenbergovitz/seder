//! `IdentityRepository` implementation for `PostgresRepository`.

use super::{
    api_token_from_pg_row, require_assignable_role, user_from_pg_row, ApiToken, AuthError,
    IsolationLevel, PasswordReset, PostgresRepository, Role, Session, TotpRecord, User,
};
use crate::{auth::LIMITED_TOKEN_PREFIX, StorageError, StorageResult};
use async_trait::async_trait;

#[async_trait]
impl crate::IdentityRepository for PostgresRepository {
    async fn count_users(&self) -> StorageResult<i64> {
        let client = self.pool.get().await?;
        let row = client.query_one("SELECT COUNT(*) FROM users", &[]).await?;
        Ok(row.get(0))
    }

    async fn list_users(&self) -> StorageResult<Vec<User>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users ORDER BY username",
                &[],
            )
            .await?;
        rows.into_iter().map(user_from_pg_row).collect()
    }

    async fn get_user_by_id(&self, id: &str) -> StorageResult<Option<User>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn get_user_by_username(&self, username: &str) -> StorageResult<Option<User>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE username = $1",
                &[&username],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn get_user_by_email(&self, email: &str) -> StorageResult<Option<User>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE email = $1",
                &[&email],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        let result = client
            .execute(
                "UPDATE users SET email = $1, updated_at = $2 WHERE id = $3",
                &[&email, &updated_at, &id],
            )
            .await;
        match result {
            Ok(0) => Err(StorageError::from(AuthError::NotFound(id.to_string()))),
            Ok(_) => Ok(()),
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.constraint() == Some("idx_users_email")) =>
            {
                Err(StorageError::from(AuthError::EmailTaken(
                    email.unwrap_or_default().to_string(),
                )))
            }
            Err(error) => Err(StorageError::from(error)),
        }
    }

    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> StorageResult<Option<User>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                 FROM user_identities i JOIN users u ON u.id = i.user_id
                 WHERE i.issuer = $1 AND i.subject = $2",
                &[&issuer, &subject],
            )
            .await?;
        row.map(user_from_pg_row).transpose()
    }

    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO user_identities (issuer, subject, user_id, linked_at)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (issuer, subject) DO NOTHING",
                &[&issuer, &subject, &user_id, &linked_at],
            )
            .await?;
        Ok(())
    }

    async fn bootstrap_admin(&self, user: &User) -> StorageResult<bool> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::Serializable)
            .start()
            .await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let count: i64 = tx
            .query_one("SELECT COUNT(*) FROM users", &[])
            .await?
            .get(0);
        if count > 0 {
            tx.commit().await?;
            return Ok(false);
        }
        let role = user.role.as_str();
        tx.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &user.id,
                &user.username,
                &user.password_hash,
                &role,
                &user.active,
                &user.created_at,
                &user.updated_at,
            &user.email,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn create_user(&self, user: &User) -> StorageResult<User> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let role = user.role.as_str();
        require_assignable_role(&tx, role).await?;
        match tx
            .execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at, email)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &user.id,
                    &user.username,
                    &user.password_hash,
                    &role,
                    &user.active,
                    &user.created_at,
                    &user.updated_at,
                &user.email,
                ],
            )
            .await
        {
            Ok(_) => {
                tx.commit().await?;
                Ok(user.clone())
            }
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.constraint() == Some("idx_users_email")) =>
            {
                Err(StorageError::from(AuthError::EmailTaken(
                    user.email.clone().unwrap_or_default(),
                )))
            }
            Err(error)
                if error
                    .as_db_error()
                    .is_some_and(|db| db.code().code() == "23505") =>
            {
                Err(StorageError::from(AuthError::UsernameTaken(
                    user.username.clone(),
                )))
            }
            Err(error) => Err(StorageError::from(error)),
        }
    }

    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> StorageResult<User> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::Serializable)
            .start()
            .await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let Some(existing_row) = tx
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?
        else {
            return Err(StorageError::from(AuthError::NotFound(id.to_string())));
        };
        let existing = user_from_pg_row(existing_row)?;
        let losing_admin =
            existing.role == Role::Admin && existing.active && (role != Role::Admin || !active);
        if losing_admin {
            let active_admins: i64 = tx
                .query_one(
                    "SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = TRUE",
                    &[],
                )
                .await?
                .get(0);
            if active_admins <= 1 {
                return Err(StorageError::from(AuthError::LastActiveAdmin));
            }
        }
        let role_str = role.as_str();
        require_assignable_role(&tx, role_str).await?;
        tx.execute(
            "UPDATE users SET role = $1, active = $2, updated_at = $3 WHERE id = $4",
            &[&role_str, &active, &updated_at, &id],
        )
        .await?;
        if !active {
            tx.execute("DELETE FROM login_challenges WHERE user_id = $1", &[&id])
                .await?;
            tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&id])
                .await?;
            // Deactivation ends API tokens too, so reactivating the account does not
            // bring them back.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
                &[&updated_at, &id],
            )
            .await?;
        }
        let updated = user_from_pg_row(
            tx.query_one(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE id = $1",
                &[&id],
            )
            .await?,
        )?;
        tx.commit().await?;
        Ok(updated)
    }

    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let changed = tx
            .execute(
                "UPDATE users SET password_hash = $1, updated_at = $2 WHERE id = $3",
                &[&password_hash, &updated_at, &id],
            )
            .await?;
        if changed == 0 {
            return Err(StorageError::from(AuthError::NotFound(id.to_string())));
        }
        tx.execute("DELETE FROM login_challenges WHERE user_id = $1", &[&id])
            .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&id],
        )
        .await?;
        tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&id])
            .await?;
        // API tokens are credentials too: a reset ends them, not only the sessions.
        tx.execute(
            "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
            &[&updated_at, &id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> StorageResult<User> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        tx.execute("LOCK TABLE users IN EXCLUSIVE MODE", &[])
            .await?;
        let existing = tx
            .query_opt(
                "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                 FROM users WHERE username = $1",
                &[&username],
            )
            .await?;
        let user = if let Some(existing_row) = existing {
            let existing = user_from_pg_row(existing_row)?;
            tx.execute(
                "UPDATE users SET password_hash = $1, role = 'admin', active = TRUE, updated_at = $2 WHERE id = $3",
                &[&password_hash, &now, &existing.id],
            )
            .await?;
            tx.execute(
                "DELETE FROM login_challenges WHERE user_id = $1",
                &[&existing.id],
            )
            .await?;
            tx.execute(
                "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
                &[&existing.id],
            )
            .await?;
            tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&existing.id])
                .await?;
            // Recovery replaces the credential, so tokens issued under the old one end too.
            tx.execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
                &[&now, &existing.id],
            )
            .await?;
            user_from_pg_row(
                tx.query_one(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = $1",
                    &[&existing.id],
                )
                .await?,
            )?
        } else {
            tx.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
                 VALUES ($1, $2, $3, 'admin', TRUE, $4, $5)",
                &[&id, &username, &password_hash, &now, &now],
            )
            .await?;
            user_from_pg_row(
                tx.query_one(
                    "SELECT id, username, password_hash, role, active, created_at, updated_at, email
                     FROM users WHERE id = $1",
                    &[&id],
                )
                .await?,
            )?
        };
        tx.commit().await?;
        Ok(user)
    }

    async fn get_totp(&self, user_id: &str) -> StorageResult<Option<TotpRecord>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT secret, confirmed, last_step FROM user_totp WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        Ok(row.map(|row| TotpRecord {
            user_id: user_id.to_string(),
            secret: row.get(0),
            confirmed: row.get(1),
            last_step: row.get(2),
        }))
    }

    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "INSERT INTO user_totp (user_id, secret, confirmed, last_step, created_at)
                 VALUES ($1, $2, FALSE, -1, $3)
                 ON CONFLICT (user_id) DO UPDATE SET secret = EXCLUDED.secret, last_step = -1,
                     created_at = EXCLUDED.created_at
                 WHERE user_totp.confirmed = FALSE",
                &[&user_id, &secret, &now],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn confirm_totp(
        &self,
        user_id: &str,
        expected_secret: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> StorageResult<bool> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let changed = tx
            .execute(
                "UPDATE user_totp SET confirmed = TRUE, last_step = $2
                 WHERE user_id = $1 AND confirmed = FALSE AND secret = $3",
                &[&user_id, &step, &expected_secret],
            )
            .await?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM totp_recovery_codes WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        for hash in recovery_hashes {
            tx.execute(
                "INSERT INTO totp_recovery_codes (user_id, code_hash, used_at)
                 VALUES ($1, $2, NULL)",
                &[&user_id, hash],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn advance_totp_step(&self, user_id: &str, step: i64) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE user_totp SET last_step = $2
                 WHERE user_id = $1 AND confirmed = TRUE AND last_step < $2",
                &[&user_id, &step],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE totp_recovery_codes SET used_at = $3
                 WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
                &[&user_id, &code_hash, &now],
            )
            .await?;
        Ok(changed == 1)
    }

    async fn delete_totp(&self, user_id: &str) -> StorageResult<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "DELETE FROM totp_recovery_codes WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        tx.execute("DELETE FROM user_totp WHERE user_id = $1", &[&user_id])
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO login_challenges (token_hash, user_id, expires_at) VALUES ($1, $2, $3)",
                &[&token_hash, &user_id, &expires_at],
            )
            .await?;
        Ok(())
    }

    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<String>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT user_id FROM login_challenges WHERE token_hash = $1 AND expires_at > $2",
                &[&token_hash, &now],
            )
            .await?;
        Ok(row.map(|row| row.get(0)))
    }

    async fn delete_login_challenge(&self, token_hash: &str) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "DELETE FROM login_challenges WHERE token_hash = $1",
                &[&token_hash],
            )
            .await?;
        Ok(())
    }

    async fn create_password_reset(&self, reset: &PasswordReset) -> StorageResult<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        // Read Committed: two creates would each see no earlier token and both insert. The
        // user row lock makes the replace-then-insert step run one at a time per user.
        tx.query_opt(
            "SELECT id FROM users WHERE id = $1 FOR UPDATE",
            &[&reset.user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&reset.user_id],
        )
        .await?;
        tx.execute(
            "INSERT INTO password_resets (token_hash, user_id, expires_at, used_at, created_at)
             VALUES ($1, $2, $3, NULL, $4)",
            &[
                &reset.token_hash,
                &reset.user_id,
                &reset.expires_at,
                &reset.created_at,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<Option<String>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        // Lock `users` before `password_resets` — the exact same lock order as
        // `create_password_reset` — so concurrent create + consume never deadlocks.
        let Some(owner_row) = tx
            .query_opt(
                "SELECT user_id FROM password_resets WHERE token_hash = $1",
                &[&token_hash],
            )
            .await?
        else {
            return Ok(None);
        };
        let owner_user_id: String = owner_row.get(0);
        tx.query_opt(
            "SELECT id FROM users WHERE id = $1 FOR UPDATE",
            &[&owner_user_id],
        )
        .await?;
        let Some(row) = tx
            .query_opt(
                "SELECT user_id, expires_at, used_at FROM password_resets
                 WHERE token_hash = $1 FOR UPDATE",
                &[&token_hash],
            )
            .await?
        else {
            return Ok(None);
        };
        let user_id: String = row.get(0);
        let expires_at: i64 = row.get(1);
        let used_at: Option<i64> = row.get(2);
        if used_at.is_some() || expires_at <= now {
            return Ok(None);
        }
        tx.execute(
            "UPDATE password_resets SET used_at = $1 WHERE token_hash = $2",
            &[&now, &token_hash],
        )
        .await?;
        tx.execute(
            "UPDATE users SET password_hash = $1, updated_at = $2 WHERE id = $3",
            &[&password_hash, &updated_at, &user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM login_challenges WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        tx.execute("DELETE FROM sessions WHERE user_id = $1", &[&user_id])
            .await?;
        // API tokens are credentials too: a reset ends them, not only the sessions.
        tx.execute(
            "UPDATE api_tokens SET revoked_at = $1 WHERE user_id = $2 AND revoked_at IS NULL",
            &[&updated_at, &user_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM password_resets WHERE user_id = $1 AND used_at IS NULL",
            &[&user_id],
        )
        .await?;
        tx.commit().await?;
        Ok(Some(user_id))
    }

    async fn create_session(&self, session: &Session) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &session.token_hash,
                    &session.user_id,
                    &session.csrf_token,
                    &session.expires_at,
                    &session.created_at,
                ],
            )
            .await?;
        Ok(())
    }

    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<(Session, User)>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT s.token_hash, s.user_id, s.csrf_token, s.expires_at, s.created_at,
                        u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email
                 FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = $1 AND s.expires_at > $2 AND u.active = TRUE",
                &[&token_hash, &now],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let role_str: String = row.get(8);
        let role = Role::parse(&role_str).ok_or_else(|| format!("unknown role '{role_str}'"))?;
        Ok(Some((
            Session {
                token_hash: row.get(0),
                user_id: row.get(1),
                csrf_token: row.get(2),
                expires_at: row.get(3),
                created_at: row.get(4),
            },
            User {
                email: row.get(12),
                id: row.get(5),
                username: row.get(6),
                password_hash: row.get(7),
                role,
                active: row.get(9),
                created_at: row.get(10),
                updated_at: row.get(11),
            },
        )))
    }

    async fn delete_session(&self, token_hash: &str) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute("DELETE FROM sessions WHERE token_hash = $1", &[&token_hash])
            .await?;
        Ok(())
    }

    async fn delete_user_sessions(&self, user_id: &str) -> StorageResult<()> {
        let client = self.pool.get().await?;
        client
            .execute("DELETE FROM sessions WHERE user_id = $1", &[&user_id])
            .await?;
        Ok(())
    }

    async fn create_api_token(&self, token: &ApiToken) -> StorageResult<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        if let Some(role) = &token.role {
            require_assignable_role(&tx, role.as_str()).await?;
        }
        tx.execute(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, created_at, revoked_at, role, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &token.id,
                &token.user_id,
                &token.name,
                &token.stored_digest(),
                &token.created_at,
                &token.revoked_at,
                &token.role.as_ref().map(Role::as_str),
                &token.expires_at,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_api_tokens(&self, user_id: Option<&str>) -> StorageResult<Vec<ApiToken>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT id, user_id, name, token_hash, created_at, revoked_at, role, expires_at
                 FROM api_tokens WHERE $1::TEXT IS NULL OR user_id = $1 ORDER BY created_at DESC",
                &[&user_id],
            )
            .await?;
        rows.iter()
            .map(|row| api_token_from_pg_row(row, 0))
            .collect()
    }

    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> StorageResult<Option<(User, ApiToken)>> {
        let client = self.pool.get().await?;
        let row = client
            .query_opt(
                "SELECT u.id, u.username, u.password_hash, u.role, u.active, u.created_at, u.updated_at, u.email,
                        t.id, t.user_id, t.name, t.token_hash, t.created_at, t.revoked_at, t.role, t.expires_at
                 FROM api_tokens t JOIN users u ON u.id = t.user_id
                 WHERE t.token_hash IN ($1, $2) AND t.revoked_at IS NULL AND u.active = TRUE",
                &[&token_hash, &format!("{LIMITED_TOKEN_PREFIX}{token_hash}")],
            )
            .await?;
        row.map(|row| {
            let token = api_token_from_pg_row(&row, 8)?;
            Ok((user_from_pg_row(row)?, token))
        })
        .transpose()
    }

    async fn revoke_api_token(&self, id: &str, revoked_at: &str) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let changed = client
            .execute(
                "UPDATE api_tokens SET revoked_at = $1 WHERE id = $2 AND revoked_at IS NULL",
                &[&revoked_at, &id],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn purge_expired_sessions(&self, expires_before: i64) -> StorageResult<usize> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM sessions WHERE expires_at <= $1",
                &[&expires_before],
            )
            .await?;
        Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
    }

    async fn purge_ended_api_tokens(&self, ended_before: i64) -> StorageResult<usize> {
        let client = self.pool.get().await?;
        let deleted = client
            .execute(
                "DELETE FROM api_tokens
                 WHERE CASE WHEN revoked_at ~ '^[0-9]+$' THEN revoked_at::BIGINT < $1 ELSE FALSE END
                    OR expires_at < $1",
                &[&ended_before],
            )
            .await?;
        Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
    }
}
