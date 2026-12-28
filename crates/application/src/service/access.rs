//! Policy resolution, role management and record-level access checks.

use crate::{
    Action, ApplicationError, ContentService, Record, Role, RoleDefinition, RolePermission,
    TypePolicy,
};

impl ContentService {
    /// Resolves the effective permission policy for `(role, record_type)`, checking persisted
    /// `role_permissions` first before falling back to `contenttypes.yaml` and ADR 0017 defaults
    /// (ADR 0078). Administrators always receive full access.
    pub async fn resolve_policy(&self, record_type: &str, role: &Role) -> TypePolicy {
        let policy = self.role_policy(record_type, role).await;
        self.restrict_to_source(record_type, policy)
    }

    async fn role_policy(&self, record_type: &str, role: &Role) -> TypePolicy {
        if role.is_admin() {
            return TypePolicy::full_access();
        }
        match self
            .repository
            .get_role_permission(role.as_str(), record_type)
            .await
        {
            Ok(Some(permission)) => return TypePolicy::from_permission(permission),
            Ok(None) => {}
            // A failed lookup must not widen access to the fallback defaults.
            Err(error) => {
                tracing::error!(
                    role = role.as_str(),
                    record_type = record_type,
                    error = %error,
                    "Role policy lookup failed; denying access"
                );
                return TypePolicy::deny_all();
            }
        }
        let yaml_permissions = self
            .registry
            .get_type(record_type)
            .and_then(|definition| definition.permissions.as_ref());
        TypePolicy::from_fallback(role, yaml_permissions)
    }

    /// Checks whether `role` may perform `action` on `record_type` (with either `own` or `all`
    /// scope) according to persisted custom role rules or fallback defaults (ADRs 0072 and 0078).
    pub async fn can_perform(&self, record_type: &str, role: &Role, action: Action) -> bool {
        self.resolve_policy(record_type, role)
            .await
            .scope_for(action)
            .allows_any()
    }

    /// Checks whether `actor_id` with `role` may perform `action` on a specific `record`,
    /// enforcing record-level `own` vs `all` ownership conditions (ADR 0078).
    pub async fn can_access_record(
        &self,
        record: &Record,
        role: &Role,
        actor_id: Option<&str>,
        action: Action,
    ) -> bool {
        self.resolve_policy(&record.record_type, role)
            .await
            .allows_record(action, actor_id, record.created_by.as_deref())
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_roles(&self) -> Result<Vec<RoleDefinition>, ApplicationError> {
        self.repository
            .list_roles()
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn get_role(&self, slug: &str) -> Result<Option<RoleDefinition>, ApplicationError> {
        self.repository
            .get_role(slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn upsert_role(
        &self,
        role: RoleDefinition,
    ) -> Result<RoleDefinition, ApplicationError> {
        self.repository
            .upsert_role(role)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn delete_role(&self, slug: &str) -> Result<bool, ApplicationError> {
        self.repository
            .delete_role(slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_role_permissions(
        &self,
        role_slug: &str,
    ) -> Result<Vec<RolePermission>, ApplicationError> {
        self.repository
            .list_role_permissions(role_slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> Result<RolePermission, ApplicationError> {
        self.repository
            .upsert_role_permission(permission)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .delete_role_permission(role_slug, record_type)
            .await
            .map_err(ApplicationError::Storage)
    }
}
