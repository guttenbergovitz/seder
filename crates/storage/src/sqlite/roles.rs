//! `RoleRepository` implementation for `SqliteRepository`.

use super::{
    params, AccessScope, Arc, AuthError, BTreeMap, Error, FieldAccess, HashMap, OptionalExtension,
    Role, RoleDefinition, RolePermission, SqliteRepository, TransactionBehavior,
};
use crate::{StorageError, StorageResult};
use async_trait::async_trait;

/// Accounts with the role, and active API tokens limited to it (ADR 0106).
const ROLE_USES_SQL: &str = "SELECT (SELECT COUNT(*) FROM users WHERE role = ?1)
    + (SELECT COUNT(*) FROM api_tokens
       WHERE role = ?1 AND revoked_at IS NULL
         AND (expires_at IS NULL OR expires_at > CAST(strftime('%s', 'now') AS INTEGER)))";

fn parse_sqlite_scope(
    row: &rusqlite::Row<'_>,
    col: usize,
    name: &str,
) -> rusqlite::Result<AccessScope> {
    let raw: String = row.get(col)?;
    AccessScope::parse(&raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            col,
            rusqlite::types::Type::Text,
            Box::new(StorageError::corrupt(format!(
                "corrupt access scope '{raw}' in column '{name}'"
            ))),
        )
    })
}

fn role_permission_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RolePermission> {
    let rules_json: String = row.get(9)?;
    // A stored rule set that does not parse must refuse the role, not drop its
    // field rules: dropped rules would expose hidden fields.
    let field_rules: BTreeMap<String, FieldAccess> =
        serde_json::from_str(&rules_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                9,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
    Ok(RolePermission {
        role_slug: row.get(0)?,
        record_type: row.get(1)?,
        create_scope: parse_sqlite_scope(row, 2, "create_scope")?,
        read_scope: parse_sqlite_scope(row, 3, "read_scope")?,
        update_scope: parse_sqlite_scope(row, 4, "update_scope")?,
        delete_scope: parse_sqlite_scope(row, 5, "delete_scope")?,
        publish_scope: parse_sqlite_scope(row, 6, "publish_scope")?,
        approve_scope: parse_sqlite_scope(row, 7, "approve_scope")?,
        request_review_scope: parse_sqlite_scope(row, 8, "request_review_scope")?,
        field_rules,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "transactional SQLite role bundle import validates and applies all role/permission changes together"
)]
#[async_trait]
impl crate::RoleRepository for SqliteRepository {
    async fn list_roles(&self) -> StorageResult<Vec<RoleDefinition>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY is_admin DESC, is_system DESC, name ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(RoleDefinition {
                    slug: row.get(0)?,
                    name: row.get(1)?,
                    description: row.get(2)?,
                    is_system: row.get::<_, i64>(3)? != 0,
                    is_admin: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
        .map_err(Into::into)
    }

    async fn get_role(&self, slug: &str) -> StorageResult<Option<RoleDefinition>> {
        let conn = Arc::clone(&self.conn);
        let slug = slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let role = conn
                .query_row(
                    "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                     FROM roles WHERE slug = ?1",
                    [&slug],
                    |row| {
                        Ok(RoleDefinition {
                            slug: row.get(0)?,
                            name: row.get(1)?,
                            description: row.get(2)?,
                            is_system: row.get::<_, i64>(3)? != 0,
                            is_admin: row.get::<_, i64>(4)? != 0,
                            created_at: row.get(5)?,
                            updated_at: row.get(6)?,
                        })
                    },
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(role)
        })
        .await?
        .map_err(Into::into)
    }

    async fn upsert_role(&self, role: RoleDefinition) -> StorageResult<RoleDefinition> {
        if !Role::is_valid_slug(&role.slug) {
            return Err(AuthError::RoleSlugInvalid(role.slug).into());
        }
        let conn = Arc::clone(&self.conn);
        let role_clone = role.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(slug) DO UPDATE SET
                   name = excluded.name,
                   description = excluded.description,
                   updated_at = excluded.updated_at",
                params![
                    role_clone.slug,
                    role_clone.name,
                    role_clone.description,
                    i64::from(role_clone.is_system),
                    i64::from(role_clone.is_admin),
                    role_clone.created_at,
                    role_clone.updated_at,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(role_clone)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn delete_role(&self, slug: &str) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let slug = slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let is_system: Option<i64> = tx
                .query_row(
                    "SELECT is_system FROM roles WHERE slug = ?1",
                    [&slug],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(is_system) = is_system else {
                return Ok::<_, Box<dyn Error + Send + Sync>>(false);
            };
            if is_system != 0 {
                return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
            }
            let assigned: i64 = tx.query_row(ROLE_USES_SQL, [&slug], |row| row.get(0))?;
            if assigned > 0 {
                return Err(Box::new(AuthError::RoleInUse(slug)));
            }
            tx.execute("DELETE FROM role_permissions WHERE role_slug = ?1", [&slug])?;
            let deleted = tx.execute("DELETE FROM roles WHERE slug = ?1", [&slug])?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn list_role_permissions(&self, role_slug: &str) -> StorageResult<Vec<RolePermission>> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = ?1
                 ORDER BY record_type ASC",
            )?;
            let rows = stmt.query_map([&role_slug], role_permission_from_row)?;
            Ok::<_, Box<dyn Error + Send + Sync>>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<Option<RolePermission>> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let record_type = record_type.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let perm = conn
                .query_row(
                    "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                     FROM role_permissions
                     WHERE role_slug = ?1 AND record_type = ?2",
                    params![role_slug, record_type],
                    role_permission_from_row,
                )
                .optional()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(perm)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> StorageResult<RolePermission> {
        let conn = Arc::clone(&self.conn);
        let perm_clone = permission.clone();
        let rules_json = serde_json::to_string(&permission.field_rules)?;
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            conn.execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(role_slug, record_type) DO UPDATE SET
                    create_scope = excluded.create_scope,
                    read_scope = excluded.read_scope,
                    update_scope = excluded.update_scope,
                    delete_scope = excluded.delete_scope,
                    publish_scope = excluded.publish_scope,
                    approve_scope = excluded.approve_scope,
                    request_review_scope = excluded.request_review_scope,
                    field_rules = excluded.field_rules",
                params![
                    perm_clone.role_slug,
                    perm_clone.record_type,
                    perm_clone.create_scope.as_str(),
                    perm_clone.read_scope.as_str(),
                    perm_clone.update_scope.as_str(),
                    perm_clone.delete_scope.as_str(),
                    perm_clone.publish_scope.as_str(),
                    perm_clone.approve_scope.as_str(),
                    perm_clone.request_review_scope.as_str(),
                    rules_json,
                ],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(perm_clone)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<bool> {
        let conn = Arc::clone(&self.conn);
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let record_type = record_type.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let deleted = conn.execute(
                "DELETE FROM role_permissions WHERE role_slug = ?1 AND record_type = ?2",
                params![role_slug, record_type],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(deleted > 0)
        })
        .await?
        .map_err(Into::into)
    }

    async fn export_roles_snapshot(
        &self,
    ) -> StorageResult<Vec<(RoleDefinition, Vec<RolePermission>)>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let roles: Vec<RoleDefinition> = {
                let mut stmt = tx.prepare(
                    "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                     FROM roles
                     ORDER BY slug ASC",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok(RoleDefinition {
                        slug: row.get(0)?,
                        name: row.get(1)?,
                        description: row.get(2)?,
                        is_system: row.get::<_, i64>(3)? != 0,
                        is_admin: row.get::<_, i64>(4)? != 0,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let all_perms: Vec<RolePermission> = {
                let mut stmt = tx.prepare(
                    "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                     FROM role_permissions
                     ORDER BY role_slug ASC, record_type ASC",
                )?;
                let rows = stmt.query_map([], role_permission_from_row)?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut by_role: HashMap<String, Vec<RolePermission>> = HashMap::new();
            for perm in all_perms {
                by_role.entry(perm.role_slug.clone()).or_default().push(perm);
            }
            let out = roles
                .into_iter()
                .map(|role| {
                    let perms = by_role.remove(&role.slug).unwrap_or_default();
                    (role, perms)
                })
                .collect();
            Ok::<_, Box<dyn Error + Send + Sync>>(out)
        })
        .await
        ?.map_err(Into::into)
    }

    async fn count_role_uses(&self, role_slug: &str) -> StorageResult<i64> {
        let conn = Arc::clone(&self.conn);
        let slug = role_slug.trim().to_ascii_lowercase();
        tokio::task::spawn_blocking(move || -> StorageResult<i64> {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let count: i64 = conn.query_row(ROLE_USES_SQL, [&slug], |row| row.get(0))?;
            Ok(count)
        })
        .await?
    }

    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> StorageResult<()> {
        let conn = Arc::clone(&self.conn);
        let roles = roles.to_vec();
        let permissions = permissions.to_vec();
        let prune_permissions = prune_permissions.to_vec();
        let prune_roles = prune_roles.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for role in &roles {
                let slug = role.slug.trim().to_ascii_lowercase();
                let existing_system: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                if existing_system.is_some_and(|v| v != 0) || role.is_system || role.is_admin {
                    return Err(Box::new(AuthError::SystemRoleImmutable(slug))
                        as Box<dyn Error + Send + Sync>);
                }
                tx.execute(
                    "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 0, 0, ?4, ?5)
                     ON CONFLICT(slug) DO UPDATE SET
                        name = excluded.name,
                        description = excluded.description,
                        updated_at = excluded.updated_at",
                    params![&slug, &role.name, &role.description, &role.created_at, &role.updated_at],
                )?;
            }
            for perm in &permissions {
                let role_slug = perm.role_slug.trim().to_ascii_lowercase();
                let role_row: Option<i64> = tx
                    .query_row(
                        "SELECT is_admin FROM roles WHERE slug = ?1",
                        [&role_slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                match role_row {
                    None => {
                        return Err(format!(
                            "cannot grant permission on missing role '{role_slug}'"
                        )
                        .into());
                    }
                    Some(v) if v != 0 => {
                        return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
                    }
                    Some(_) => {}
                }
                let rules_json = serde_json::to_string(&perm.field_rules)?;
                tx.execute(
                    "INSERT INTO role_permissions
                        (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(role_slug, record_type) DO UPDATE SET
                        create_scope = excluded.create_scope,
                        read_scope = excluded.read_scope,
                        update_scope = excluded.update_scope,
                        delete_scope = excluded.delete_scope,
                        publish_scope = excluded.publish_scope,
                        approve_scope = excluded.approve_scope,
                        request_review_scope = excluded.request_review_scope,
                        field_rules = excluded.field_rules",
                    params![
                        &role_slug,
                        &perm.record_type,
                        perm.create_scope.as_str(),
                        perm.read_scope.as_str(),
                        perm.update_scope.as_str(),
                        perm.delete_scope.as_str(),
                        perm.publish_scope.as_str(),
                        perm.approve_scope.as_str(),
                        perm.request_review_scope.as_str(),
                        &rules_json,
                    ],
                )?;
            }
            for (role_slug, record_type) in &prune_permissions {
                let role_slug = role_slug.trim().to_ascii_lowercase();
                let is_admin: Option<i64> = tx
                    .query_row(
                        "SELECT is_admin FROM roles WHERE slug = ?1",
                        [&role_slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                if is_admin.is_some_and(|v| v != 0) {
                    return Err(Box::new(AuthError::SystemRoleImmutable(role_slug)));
                }
                tx.execute(
                    "DELETE FROM role_permissions WHERE role_slug = ?1 AND record_type = ?2",
                    params![&role_slug, record_type],
                )?;
            }
            for slug in &prune_roles {
                let slug = slug.trim().to_ascii_lowercase();
                let is_system: Option<i64> = tx
                    .query_row(
                        "SELECT is_system FROM roles WHERE slug = ?1",
                        [&slug],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(is_system) = is_system else {
                    continue;
                };
                if is_system != 0 {
                    return Err(Box::new(AuthError::SystemRoleImmutable(slug)));
                }
                let assigned: i64 = tx.query_row(
                    ROLE_USES_SQL,
                    [&slug],
                    |row| row.get(0),
                )?;
                if assigned > 0 {
                    return Err(Box::new(AuthError::RoleInUse(slug)));
                }
                tx.execute("DELETE FROM role_permissions WHERE role_slug = ?1", [&slug])?;
                tx.execute("DELETE FROM roles WHERE slug = ?1", [&slug])?;
            }
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        ?.map_err(Into::into)
    }
}
