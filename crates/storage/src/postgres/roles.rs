//! `RoleRepository` implementation for `PostgresRepository`.

use super::{
    AccessScope, AuthError, BTreeMap, FieldAccess, HashMap, IsolationLevel, PostgresRepository,
    Role, RoleDefinition, RolePermission,
};
use crate::{StorageError, StorageResult};
use async_trait::async_trait;

/// Accounts with the role, and active API tokens limited to it (ADR 0106).
const ROLE_USES_SQL: &str = "SELECT (SELECT COUNT(*) FROM users WHERE role = $1)
    + (SELECT COUNT(*) FROM api_tokens
       WHERE role = $1 AND revoked_at IS NULL
         AND (expires_at IS NULL OR expires_at > EXTRACT(EPOCH FROM now())::BIGINT))";

fn parse_pg_scope(row: &tokio_postgres::Row, col: usize, name: &str) -> StorageResult<AccessScope> {
    let raw: String = row.get(col);
    AccessScope::parse(&raw).ok_or_else(|| {
        StorageError::corrupt(format!("corrupt access scope '{raw}' in column '{name}'"))
    })
}

fn role_permission_from_pg_row(row: &tokio_postgres::Row) -> StorageResult<RolePermission> {
    let rules_json: String = row.get(9);
    // A stored rule set that does not parse must refuse the role, not drop its field rules.
    let field_rules: BTreeMap<String, FieldAccess> = serde_json::from_str(&rules_json)?;
    Ok(RolePermission {
        role_slug: row.get(0),
        record_type: row.get(1),
        create_scope: parse_pg_scope(row, 2, "create_scope")?,
        read_scope: parse_pg_scope(row, 3, "read_scope")?,
        update_scope: parse_pg_scope(row, 4, "update_scope")?,
        delete_scope: parse_pg_scope(row, 5, "delete_scope")?,
        publish_scope: parse_pg_scope(row, 6, "publish_scope")?,
        approve_scope: parse_pg_scope(row, 7, "approve_scope")?,
        request_review_scope: parse_pg_scope(row, 8, "request_review_scope")?,
        field_rules,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "transactional PostgreSQL role bundle import validates and applies all role/permission changes together"
)]
#[async_trait]
impl crate::RoleRepository for PostgresRepository {
    async fn list_roles(&self) -> StorageResult<Vec<RoleDefinition>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY is_admin DESC, is_system DESC, name ASC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| RoleDefinition {
                slug: row.get(0),
                name: row.get(1),
                description: row.get(2),
                is_system: row.get(3),
                is_admin: row.get(4),
                created_at: row.get(5),
                updated_at: row.get(6),
            })
            .collect())
    }

    async fn get_role(&self, slug: &str) -> StorageResult<Option<RoleDefinition>> {
        let client = self.pool.get().await?;
        let slug = slug.trim().to_ascii_lowercase();
        let row = client
            .query_opt(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles WHERE slug = $1",
                &[&slug],
            )
            .await?;
        Ok(row.map(|row| RoleDefinition {
            slug: row.get(0),
            name: row.get(1),
            description: row.get(2),
            is_system: row.get(3),
            is_admin: row.get(4),
            created_at: row.get(5),
            updated_at: row.get(6),
        }))
    }

    async fn upsert_role(&self, role: RoleDefinition) -> StorageResult<RoleDefinition> {
        if !Role::is_valid_slug(&role.slug) {
            return Err(StorageError::from(AuthError::RoleSlugInvalid(role.slug)));
        }
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (slug) DO UPDATE SET
                   name = EXCLUDED.name,
                   description = EXCLUDED.description,
                   updated_at = EXCLUDED.updated_at",
                &[
                    &role.slug,
                    &role.name,
                    &role.description,
                    &role.is_system,
                    &role.is_admin,
                    &role.created_at,
                    &role.updated_at,
                ],
            )
            .await?;
        Ok(role)
    }

    async fn delete_role(&self, slug: &str) -> StorageResult<bool> {
        let mut client = self.pool.get().await?;
        let slug = slug.trim().to_ascii_lowercase();
        let tx = client.transaction().await?;
        // Locks the role row against assignments, which take it shared. The count below then
        // sees every assignment that committed before this delete got the lock.
        let Some(row) = tx
            .query_opt(
                "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                &[&slug],
            )
            .await?
        else {
            return Ok(false);
        };
        let is_system: bool = row.get(0);
        if is_system {
            return Err(StorageError::from(AuthError::SystemRoleImmutable(slug)));
        }
        let assigned: i64 = tx.query_one(ROLE_USES_SQL, &[&slug]).await?.get(0);
        if assigned > 0 {
            return Err(StorageError::from(AuthError::RoleInUse(slug)));
        }
        tx.execute(
            "DELETE FROM role_permissions WHERE role_slug = $1",
            &[&slug],
        )
        .await?;
        let deleted = tx
            .execute("DELETE FROM roles WHERE slug = $1", &[&slug])
            .await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }

    async fn list_role_permissions(&self, role_slug: &str) -> StorageResult<Vec<RolePermission>> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let rows = client
            .query(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = $1
                 ORDER BY record_type ASC",
                &[&role_slug],
            )
            .await?;
        let mut permissions = Vec::with_capacity(rows.len());
        for row in rows {
            permissions.push(role_permission_from_pg_row(&row)?);
        }
        Ok(permissions)
    }

    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<Option<RolePermission>> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let row = client
            .query_opt(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, &record_type],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(role_permission_from_pg_row(&row)?))
    }

    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> StorageResult<RolePermission> {
        let client = self.pool.get().await?;
        let rules_json = serde_json::to_string(&permission.field_rules)?;
        let create_s = permission.create_scope.as_str();
        let read_s = permission.read_scope.as_str();
        let update_s = permission.update_scope.as_str();
        let delete_s = permission.delete_scope.as_str();
        let publish_s = permission.publish_scope.as_str();
        let approve_s = permission.approve_scope.as_str();
        let request_review_s = permission.request_review_scope.as_str();
        client
            .execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (role_slug, record_type) DO UPDATE SET
                    create_scope = EXCLUDED.create_scope,
                    read_scope = EXCLUDED.read_scope,
                    update_scope = EXCLUDED.update_scope,
                    delete_scope = EXCLUDED.delete_scope,
                    publish_scope = EXCLUDED.publish_scope,
                    approve_scope = EXCLUDED.approve_scope,
                    request_review_scope = EXCLUDED.request_review_scope,
                    field_rules = EXCLUDED.field_rules",
                &[
                    &permission.role_slug,
                    &permission.record_type,
                    &create_s,
                    &read_s,
                    &update_s,
                    &delete_s,
                    &publish_s,
                    &approve_s,
                    &request_review_s,
                    &rules_json,
                ],
            )
            .await?;
        Ok(permission)
    }

    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<bool> {
        let client = self.pool.get().await?;
        let role_slug = role_slug.trim().to_ascii_lowercase();
        let deleted = client
            .execute(
                "DELETE FROM role_permissions WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, &record_type],
            )
            .await?;
        Ok(deleted > 0)
    }

    async fn export_roles_snapshot(
        &self,
    ) -> StorageResult<Vec<(RoleDefinition, Vec<RolePermission>)>> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let role_rows = tx
            .query(
                "SELECT slug, name, description, is_system, is_admin, created_at, updated_at
                 FROM roles
                 ORDER BY slug ASC",
                &[],
            )
            .await?;
        let roles: Vec<RoleDefinition> = role_rows
            .into_iter()
            .map(|row| RoleDefinition {
                slug: row.get(0),
                name: row.get(1),
                description: row.get(2),
                is_system: row.get(3),
                is_admin: row.get(4),
                created_at: row.get(5),
                updated_at: row.get(6),
            })
            .collect();
        let perm_rows = tx
            .query(
                "SELECT role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules
                 FROM role_permissions
                 ORDER BY role_slug ASC, record_type ASC",
                &[],
            )
            .await?;
        let mut by_role: HashMap<String, Vec<RolePermission>> = HashMap::new();
        for row in perm_rows {
            let perm = role_permission_from_pg_row(&row)?;
            by_role
                .entry(perm.role_slug.clone())
                .or_default()
                .push(perm);
        }
        tx.commit().await?;
        Ok(roles
            .into_iter()
            .map(|role| {
                let perms = by_role.remove(&role.slug).unwrap_or_default();
                (role, perms)
            })
            .collect())
    }

    async fn count_role_uses(&self, role_slug: &str) -> StorageResult<i64> {
        let client = self.pool.get().await?;
        let slug = role_slug.trim().to_ascii_lowercase();
        let count: i64 = client.query_one(ROLE_USES_SQL, &[&slug]).await?.get(0);
        Ok(count)
    }

    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> StorageResult<()> {
        let mut client = self.pool.get().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?;
        for role in roles {
            let slug = role.slug.trim().to_ascii_lowercase();
            let existing = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&slug],
                )
                .await?;
            if existing.is_some_and(|row| row.get::<_, bool>(0)) || role.is_system || role.is_admin
            {
                return Err(StorageError::from(AuthError::SystemRoleImmutable(slug)));
            }
            tx.execute(
                "INSERT INTO roles (slug, name, description, is_system, is_admin, created_at, updated_at)
                 VALUES ($1, $2, $3, FALSE, FALSE, $4, $5)
                 ON CONFLICT (slug) DO UPDATE SET
                    name = EXCLUDED.name,
                    description = EXCLUDED.description,
                    updated_at = EXCLUDED.updated_at",
                &[&slug, &role.name, &role.description, &role.created_at, &role.updated_at],
            )
            .await?;
        }
        for perm in permissions {
            let role_slug = perm.role_slug.trim().to_ascii_lowercase();
            let Some(row) = tx
                .query_opt(
                    "SELECT is_admin FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&role_slug],
                )
                .await?
            else {
                return Err(
                    format!("cannot grant permission on missing role '{role_slug}'").into(),
                );
            };
            if row.get::<_, bool>(0) {
                return Err(StorageError::from(AuthError::SystemRoleImmutable(
                    role_slug,
                )));
            }
            let rules_json = serde_json::to_string(&perm.field_rules)?;
            let create_s = perm.create_scope.as_str();
            let read_s = perm.read_scope.as_str();
            let update_s = perm.update_scope.as_str();
            let delete_s = perm.delete_scope.as_str();
            let publish_s = perm.publish_scope.as_str();
            let approve_s = perm.approve_scope.as_str();
            let request_review_s = perm.request_review_scope.as_str();
            tx.execute(
                "INSERT INTO role_permissions
                    (role_slug, record_type, create_scope, read_scope, update_scope, delete_scope, publish_scope, approve_scope, request_review_scope, field_rules)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (role_slug, record_type) DO UPDATE SET
                    create_scope = EXCLUDED.create_scope,
                    read_scope = EXCLUDED.read_scope,
                    update_scope = EXCLUDED.update_scope,
                    delete_scope = EXCLUDED.delete_scope,
                    publish_scope = EXCLUDED.publish_scope,
                    approve_scope = EXCLUDED.approve_scope,
                    request_review_scope = EXCLUDED.request_review_scope,
                    field_rules = EXCLUDED.field_rules",
                &[
                    &role_slug,
                    &perm.record_type,
                    &create_s,
                    &read_s,
                    &update_s,
                    &delete_s,
                    &publish_s,
                    &approve_s,
                    &request_review_s,
                    &rules_json,
                ],
            )
            .await?;
        }
        for (role_slug, record_type) in prune_permissions {
            let role_slug = role_slug.trim().to_ascii_lowercase();
            let existing = tx
                .query_opt(
                    "SELECT is_admin FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&role_slug],
                )
                .await?;
            if existing.is_some_and(|row| row.get::<_, bool>(0)) {
                return Err(StorageError::from(AuthError::SystemRoleImmutable(
                    role_slug,
                )));
            }
            tx.execute(
                "DELETE FROM role_permissions WHERE role_slug = $1 AND record_type = $2",
                &[&role_slug, record_type],
            )
            .await?;
        }
        for slug in prune_roles {
            let slug = slug.trim().to_ascii_lowercase();
            let Some(row) = tx
                .query_opt(
                    "SELECT is_system FROM roles WHERE slug = $1 FOR UPDATE",
                    &[&slug],
                )
                .await?
            else {
                continue;
            };
            if row.get::<_, bool>(0) {
                return Err(StorageError::from(AuthError::SystemRoleImmutable(slug)));
            }
            let assigned: i64 = tx.query_one(ROLE_USES_SQL, &[&slug]).await?.get(0);
            if assigned > 0 {
                return Err(StorageError::from(AuthError::RoleInUse(slug)));
            }
            tx.execute(
                "DELETE FROM role_permissions WHERE role_slug = $1",
                &[&slug],
            )
            .await?;
            tx.execute("DELETE FROM roles WHERE slug = $1", &[&slug])
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
