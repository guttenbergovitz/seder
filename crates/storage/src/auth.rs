//! Persisted admin identities, custom role definitions, permission rules,
//! sessions and API tokens (ADRs 0017, 0066, and 0078).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeMap, error::Error, fmt};

/// Editorial role slug: built-in system roles (`admin`, `editor`, `viewer`)
/// plus arbitrary persisted custom roles (ADRs 0017 and 0078).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Role {
    Admin,
    Editor,
    Viewer,
    Custom(String),
}

impl Role {
    /// Returns whether `slug` is a valid role identifier (`[a-z][a-z0-9_-]{1,39}`).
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

    pub fn as_str(&self) -> &str {
        match self {
            Self::Admin => "admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
            Self::Custom(slug) => slug.as_str(),
        }
    }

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

    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }

    pub fn is_system(&self) -> bool {
        matches!(self, Self::Admin | Self::Editor | Self::Viewer)
    }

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

    pub fn can_manage_users(&self) -> bool {
        matches!(self, Self::Admin)
    }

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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessScope {
    #[default]
    None,
    Own,
    All,
}

impl AccessScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Own => "own",
            Self::All => "all",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "own" => Some(Self::Own),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No access",
            Self::Own => "Own records",
            Self::All => "All records",
        }
    }

    pub fn allows_any(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Field-level access rule for a role on a content type (ADR 0078).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldAccess {
    #[default]
    Editable,
    ReadOnly,
    Hidden,
}

impl FieldAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::ReadOnly => "readonly",
            Self::Hidden => "hidden",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "editable" => Some(Self::Editable),
            "readonly" | "read_only" => Some(Self::ReadOnly),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }

    pub fn is_readable(self) -> bool {
        !matches!(self, Self::Hidden)
    }

    pub fn is_writable(self) -> bool {
        matches!(self, Self::Editable)
    }
}

/// Persisted role definition (system or custom) (ADR 0078).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDefinition {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub is_system: bool,
    pub is_admin: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Persisted permission rule for a role on a single content type (ADR 0078).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePermission {
    pub role_slug: String,
    pub record_type: String,
    pub create_scope: AccessScope,
    pub read_scope: AccessScope,
    pub update_scope: AccessScope,
    pub delete_scope: AccessScope,
    pub publish_scope: AccessScope,
    /// Approving a revision of an approval-enabled type (ADR 0085).
    #[serde(default)]
    pub approve_scope: AccessScope,
    /// Requesting review of a draft of an approval-enabled type (ADR 0085).
    #[serde(default)]
    pub request_review_scope: AccessScope,
    #[serde(default)]
    pub field_rules: BTreeMap<String, FieldAccess>,
}

impl RolePermission {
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
    Create,
    Read,
    Update,
    Delete,
    Publish,
    Approve,
    RequestReview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub username: String,
    /// Optional contact address; used to link verified OIDC identities (ADR 0084).
    pub email: Option<String>,
    pub password_hash: String,
    pub role: Role,
    pub active: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A TOTP record. `secret` is stored encrypted by the API layer and omitted from `Debug`
/// output (`seder-k9s.11`).
#[derive(Clone, PartialEq, Eq)]
pub struct TotpRecord {
    pub user_id: String,
    pub secret: String,
    pub confirmed: bool,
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
    pub token_hash: String,
    pub user_id: String,
    pub expires_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub token_hash: String,
    pub user_id: String,
    pub csrf_token: String,
    pub expires_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub token_hash: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    UsernameTaken(String),
    EmailTaken(String),
    LastActiveAdmin,
    NotFound(String),
    RoleSlugInvalid(String),
    SystemRoleImmutable(String),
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
                "role '{slug}' is still assigned to one or more users"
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
