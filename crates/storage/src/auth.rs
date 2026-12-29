//! Persisted admin identities, custom role definitions, permission rules,
//! sessions and API tokens (ADRs 0017, 0066, and 0078).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeMap, error::Error, fmt};

/// Editorial role slug: built-in system roles (`admin`, `editor`, `viewer`)
/// plus arbitrary persisted custom roles (ADRs 0017 and 0078).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Role {
    /// Built-in administrator role with full system and content access.
    Admin,
    /// Built-in editor role with content authoring and publishing permissions.
    Editor,
    /// Built-in read-only viewer role.
    Viewer,
    /// Persisted custom role identified by its slug.
    Custom(String),
}

impl Role {
    /// Returns whether `slug` is a valid role identifier (`[a-z][a-z0-9_-]{1,39}`).
    #[must_use]
    pub fn is_valid_slug(slug: &str) -> bool {
        let bytes = slug.as_bytes();
        if bytes.len() < 2 || bytes.len() > 40 {
            return false;
        }
        if !bytes[0].is_ascii_lowercase() {
            return false;
        }
        bytes[1..].iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    }

    /// Returns the canonical lowercase role slug.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Admin => "admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
            Self::Custom(slug) => slug.as_str(),
        }
    }

    /// Parses a role slug (case-insensitively) into a built-in or custom [`Role`].
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let normalised = value.trim().to_ascii_lowercase();
        match normalised.as_str() {
            "admin" => Some(Self::Admin),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            other if Self::is_valid_slug(other) => Some(Self::Custom(other.to_string())),
            _ => None,
        }
    }

    /// Returns whether this role is the built-in administrator role.
    #[must_use]
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }

    /// Returns whether this role is one of the built-in system roles (`admin`, `editor`, `viewer`).
    #[must_use]
    pub fn is_system(&self) -> bool {
        matches!(self, Self::Admin | Self::Editor | Self::Viewer)
    }

    /// Returns a human-readable display label for this role.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Admin => "Administrator",
            Self::Editor => "Editor",
            Self::Viewer => "Viewer",
            Self::Custom(slug) => slug.as_str(),
        }
    }

    /// Evaluates ADR 0017's coarse fallback permission rules when no explicit
    /// `role_permissions` row overrides them. Custom roles default to deny.
    #[must_use]
    pub fn can(&self, action: Action) -> bool {
        match self {
            Self::Admin => true,
            Self::Editor => matches!(
                action,
                Action::Create
                    | Action::Read
                    | Action::Update
                    | Action::Publish
                    | Action::RequestReview
            ),
            Self::Viewer => matches!(action, Action::Read),
            Self::Custom(_) => false,
        }
    }

    /// Returns whether this role may manage user accounts and roles.
    #[must_use]
    pub fn can_manage_users(&self) -> bool {
        matches!(self, Self::Admin)
    }

    /// Returns whether this role may manage instance-level settings.
    #[must_use]
    pub fn can_manage_settings(&self) -> bool {
        matches!(self, Self::Admin)
    }
}

impl Serialize for Role {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid role slug '{raw}'")))
    }
}

/// Record-level access scope for a role and action (ADR 0078).
///
/// Ordered from the narrowest to the widest, so the narrower of two is their minimum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessScope {
    /// Action is denied.
    #[default]
    None,
    /// Action is allowed only on records created by the acting user.
    Own,
    /// Action is allowed on all records of the content type.
    All,
}

impl AccessScope {
    /// Returns the stored lowercase scope name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Own => "own",
            Self::All => "all",
        }
    }

    /// Parses a scope string (`"none"`, `"own"` or `"all"`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "own" => Some(Self::Own),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Returns a human-readable label for admin forms.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No access",
            Self::Own => "Own records",
            Self::All => "All records",
        }
    }

    /// Returns whether this scope permits the action on at least some records.
    #[must_use]
    pub fn allows_any(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Field-level access rule for a role on a content type (ADR 0078).
///
/// Ordered from the loosest to the strictest, so the stricter of two is their maximum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldAccess {
    /// Field is visible and editable.
    #[default]
    Editable,
    /// Field is visible but preserved unchanged on write.
    ReadOnly,
    /// Field is omitted from reads and preserved unchanged on write.
    Hidden,
}

impl FieldAccess {
    /// Returns the stored lowercase field access rule name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::ReadOnly => "readonly",
            Self::Hidden => "hidden",
        }
    }

    /// Parses a stored field access rule string (`"editable"`, `"readonly"` or `"hidden"`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "editable" => Some(Self::Editable),
            "readonly" | "read_only" => Some(Self::ReadOnly),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }

    /// Returns whether the role may read this field's value.
    #[must_use]
    pub fn is_readable(self) -> bool {
        !matches!(self, Self::Hidden)
    }

    /// Returns whether the role may write this field's value.
    #[must_use]
    pub fn is_writable(self) -> bool {
        matches!(self, Self::Editable)
    }
}

/// Persisted role definition (system or custom) (ADR 0078).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDefinition {
    /// Unique lowercase role slug.
    pub slug: String,
    /// Human-readable display name.
    pub name: String,
    /// Optional role description shown in admin settings.
    pub description: String,
    /// Whether this role is a built-in system role (`admin`, `editor`, `viewer`).
    pub is_system: bool,
    /// Whether this role grants full administrative privileges.
    pub is_admin: bool,
    /// Creation timestamp in Unix seconds.
    pub created_at: String,
    /// Last modification timestamp in Unix seconds.
    pub updated_at: String,
}

/// Persisted permission rule for a role on a single content type (ADR 0078).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePermission {
    /// Target role slug.
    pub role_slug: String,
    /// Target content type key.
    pub record_type: String,
    /// Access scope for creating records.
    pub create_scope: AccessScope,
    /// Access scope for reading drafts.
    pub read_scope: AccessScope,
    /// Access scope for updating drafts.
    pub update_scope: AccessScope,
    /// Access scope for trashing or deleting records.
    pub delete_scope: AccessScope,
    /// Access scope for publishing or unpublishing records.
    pub publish_scope: AccessScope,
    /// Approving a revision of an approval-enabled type (ADR 0085).
    #[serde(default)]
    pub approve_scope: AccessScope,
    /// Requesting review of a draft of an approval-enabled type (ADR 0085).
    #[serde(default)]
    pub request_review_scope: AccessScope,
    /// Per-field access overrides keyed by field name.
    #[serde(default)]
    pub field_rules: BTreeMap<String, FieldAccess>,
}

impl RolePermission {
    /// Returns the configured [`AccessScope`] for `action`.
    #[must_use]
    pub fn scope_for(&self, action: Action) -> AccessScope {
        match action {
            Action::Create => self.create_scope,
            Action::Read => self.read_scope,
            Action::Update => self.update_scope,
            Action::Delete => self.delete_scope,
            Action::Publish => self.publish_scope,
            Action::Approve => self.approve_scope,
            Action::RequestReview => self.request_review_scope,
        }
    }

    /// Returns the effective [`FieldAccess`] rule for `field`, defaulting to [`FieldAccess::Editable`].
    #[must_use]
    pub fn field_access(&self, field: &str) -> FieldAccess {
        self.field_rules
            .get(field)
            .copied()
            .unwrap_or(FieldAccess::Editable)
    }
}

/// Action verbs defined by ADR 0017.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Create a new draft record.
    Create,
    /// Read draft records.
    Read,
    /// Modify existing draft records.
    Update,
    /// Trash or permanently delete records.
    Delete,
    /// Publish or unpublish records.
    Publish,
    /// Approve or reject a revision pending review.
    Approve,
    /// Submit a draft revision for editorial review.
    RequestReview,
}

/// A persisted admin or API user account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Stable unique user identifier.
    pub id: String,
    /// Unique login username.
    pub username: String,
    /// Optional contact address; used to link verified OIDC identities (ADR 0084).
    pub email: Option<String>,
    /// Argon2id password hash (or unusable sentinel for OIDC-only accounts).
    pub password_hash: String,
    /// Assigned role determining permissions.
    pub role: Role,
    /// Whether the account is permitted to authenticate.
    pub active: bool,
    /// Creation timestamp in Unix seconds.
    pub created_at: String,
    /// Last modification timestamp in Unix seconds.
    pub updated_at: String,
}

/// A TOTP record. `secret` is stored encrypted by the API layer and omitted from `Debug`
/// output (`seder-k9s.11`).
#[derive(Clone, PartialEq, Eq)]
pub struct TotpRecord {
    /// Owning user identifier.
    pub user_id: String,
    /// Encrypted TOTP secret material.
    pub secret: String,
    /// Whether the user has confirmed enrolment with a valid code.
    pub confirmed: bool,
    /// Most recently accepted 30-second TOTP time step (prevents replay).
    pub last_step: i64,
}

impl std::fmt::Debug for TotpRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpRecord")
            .field("user_id", &self.user_id)
            .field("secret", &"[REDACTED]")
            .field("confirmed", &self.confirmed)
            .field("last_step", &self.last_step)
            .finish()
    }
}

/// A password reset token. Only the SHA-256 digest is stored (ADR 0087).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordReset {
    /// Hex-encoded SHA-256 hash of the raw reset token.
    pub token_hash: String,
    /// Target user identifier.
    pub user_id: String,
    /// Expiration timestamp in Unix seconds.
    pub expires_at: i64,
    /// Creation timestamp in Unix seconds.
    pub created_at: i64,
}

/// An authenticated browser admin session stored by token hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Hex-encoded SHA-256 hash of the session cookie token.
    pub token_hash: String,
    /// Owning user identifier.
    pub user_id: String,
    /// Per-session CSRF synchroniser token.
    pub csrf_token: String,
    /// Expiration timestamp in Unix seconds.
    pub expires_at: i64,
    /// Creation timestamp in Unix seconds.
    pub created_at: i64,
}

/// A personal API bearer token stored by SHA-256 hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    /// Unique token record identifier.
    pub id: String,
    /// Owning user identifier.
    pub user_id: String,
    /// Human-readable label chosen by the user.
    pub name: String,
    /// Hex-encoded SHA-256 hash of the bearer token secret.
    pub token_hash: String,
    /// Creation timestamp in Unix seconds.
    pub created_at: String,
    /// Revocation timestamp in Unix seconds, or `None` while active.
    pub revoked_at: Option<String>,
    /// Role that narrows the owner's rights, or `None` for all of them (ADR 0106).
    pub role: Option<Role>,
    /// First Unix second at which the token is refused, or `None` without an expiry.
    pub expires_at: Option<i64>,
}

/// Marks the stored digest of a token with a limit or an expiry. Releases before ADR 0106
/// look up the bare digest, so after a downgrade they refuse such a token instead of
/// granting it all rights of its owner.
pub(crate) const LIMITED_TOKEN_PREFIX: &str = "limited:";

impl ApiToken {
    /// Returns whether the token is refused at `now` because of its expiry date.
    #[must_use]
    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|expires_at| expires_at <= now)
    }

    /// The digest as stored in the database.
    pub(crate) fn stored_digest(&self) -> String {
        if self.role.is_some() || self.expires_at.is_some() {
            format!("{LIMITED_TOKEN_PREFIX}{}", self.token_hash)
        } else {
            self.token_hash.clone()
        }
    }
}

/// Domain error returned by user, authentication and role management storage operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// Another account already uses this username.
    UsernameTaken(String),
    /// Another account already uses this email address.
    EmailTaken(String),
    /// Disabling or demoting the user would leave zero active administrators.
    LastActiveAdmin,
    /// Referenced user identifier was not found.
    NotFound(String),
    /// Supplied role slug fails [`Role::is_valid_slug`].
    RoleSlugInvalid(String),
    /// Attempted to delete or mutate a protected built-in system role.
    SystemRoleImmutable(String),
    /// Attempted to delete a role still used by at least one user or active API token.
    RoleInUse(String),
    /// The role does not exist, or was deleted while the assignment waited.
    UnknownRole(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UsernameTaken(username) => {
                write!(formatter, "username '{username}' is already taken")
            }
            Self::EmailTaken(email) => {
                write!(
                    formatter,
                    "email '{email}' is already used by another account"
                )
            }
            Self::LastActiveAdmin => write!(
                formatter,
                "cannot disable or demote the last active administrator"
            ),
            Self::NotFound(id) => write!(formatter, "user '{id}' was not found"),
            Self::UnknownRole(slug) => write!(formatter, "role '{slug}' does not exist"),
            Self::RoleSlugInvalid(slug) => write!(
                formatter,
                "role slug '{slug}' must be 2–40 lowercase letters, digits, hyphens, or underscores"
            ),
            Self::SystemRoleImmutable(slug) => {
                write!(formatter, "built-in role '{slug}' cannot be deleted")
            }
            Self::RoleInUse(slug) => write!(
                formatter,
                "role '{slug}' is still used by one or more users or API tokens"
            ),
        }
    }
}

impl Error for AuthError {}

#[cfg(test)]
mod tests {
    use super::TotpRecord;

    #[test]
    fn totp_record_debug_redacts_secret() {
        let rec = TotpRecord {
            user_id: "u1".into(),
            secret: "sealed-totp-secret-value".into(),
            confirmed: true,
            last_step: 42,
        };
        let dbg = format!("{rec:?}");
        assert!(!dbg.contains("sealed-totp-secret-value"), "{dbg}");
        assert!(dbg.contains("[REDACTED]"), "{dbg}");
    }
}
