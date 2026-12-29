//! Policy resolution, role management and record-level access checks.

use crate::{
    Action, ApplicationError, ContentService, Record, Role, RoleDefinition, RolePermission,
    TypePolicy,
};

/// The account behind an API request, with the limit of the token it used (ADR 0106).
///
/// The owner's role is private on purpose: rights must be read through [`Self::policy`], which
/// applies the limit.
#[derive(Debug, Clone)]
pub struct ApiActor {
    /// Identifier of the account that owns the token.
    pub id: String,
    /// Its username, for the audit log.
    pub username: String,
    owner_role: Role,
    limit: Option<Role>,
}

impl ApiActor {
    /// An account with `owner_role`, using a token that is limited to `limit` if given.
    #[must_use]
    pub fn new(id: String, username: String, owner_role: Role, limit: Option<Role>) -> Self {
        Self {
            id,
            username,
            owner_role,
            limit,
        }
    }

    /// The rights of this request on `record_type`.
    pub async fn policy(&self, service: &ContentService, record_type: &str) -> TypePolicy {
        service
            .resolve_token_policy(record_type, &self.owner_role, self.limit.as_ref())
            .await
    }

    /// Whether `action` is allowed on at least one content type.
    pub async fn can_anywhere(&self, service: &ContentService, action: Action) -> bool {
        for (record_type, _) in service.registry.all_types() {
            let policy = self.policy(service, record_type).await;
            if policy.scope_for(action).allows_any() {
                return true;
            }
        }
        false
    }

    /// Rights outside content need an administrator's token without a limit.
    #[must_use]
    pub fn is_unlimited_admin(&self) -> bool {
        self.limit.is_none() && self.owner_role.is_admin()
    }

    /// The owner's role and the limit, for a credential that is derived from this one.
    #[must_use]
    pub fn issuer_role(&self) -> (&Role, Option<&Role>) {
        (&self.owner_role, self.limit.as_ref())
    }

    /// Key for data that must not be shared between tokens with different rights.
    #[must_use]
    pub fn rights_key(&self) -> String {
        match &self.limit {
            Some(limit) => format!("{}/{}", self.id, limit.as_str()),
            None => self.id.clone(),
        }
    }

    /// Names the role that decides, for messages: `Role 'editor'` or `Token role 'viewer'`.
    #[must_use]
    pub fn role_label(&self) -> String {
        match &self.limit {
            Some(limit) => format!("Token role '{}'", limit.as_str()),
            None => format!("Role '{}'", self.owner_role.as_str()),
        }
    }

    /// Like [`Self::role_label`], for messages that address the owner.
    #[must_use]
    pub fn your_role(&self) -> String {
        match &self.limit {
            Some(_) => self.role_label(),
            None => "Your role".to_string(),
        }
    }
}

impl ContentService {
    /// Resolves the effective permission policy for `(role, record_type)`, checking persisted
    /// `role_permissions` first before falling back to `contenttypes.yaml` and ADR 0017 defaults
    /// (ADR 0078). Administrators always receive full access.
    pub async fn resolve_policy(&self, record_type: &str, role: &Role) -> TypePolicy {
        let policy = self.role_policy(record_type, role).await;
        self.restrict_to_source(record_type, policy)
    }

    /// Resolves the policy of an API token: the rights of its owner, narrowed by the role the
    /// token is limited to (ADR 0106).
    pub async fn resolve_token_policy(
        &self,
        record_type: &str,
        owner: &Role,
        limit: Option<&Role>,
    ) -> TypePolicy {
        let policy = self.resolve_policy(record_type, owner).await;
        match limit {
            Some(limit) => policy.narrowed_by(self.resolve_policy(record_type, limit).await),
            None => policy,
        }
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
