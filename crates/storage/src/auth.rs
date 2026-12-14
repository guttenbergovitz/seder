//! Persisted admin identities, role definitions, sessions and API tokens
//! (ADRs 0017 and 0066).

use serde::{Deserialize, Serialize};
use std::{error::Error, fmt};

/// Coarse editorial role defined by ADR 0017.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Editor,
    Viewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "admin" => Some(Self::Admin),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Admin => "Administrator",
            Self::Editor => "Editor",
            Self::Viewer => "Viewer",
        }
    }

    /// Evaluates ADR 0017's coarse type/action permission rules.
    pub fn can(self, action: Action) -> bool {
        match self {
            Self::Admin => true,
            Self::Editor => matches!(
                action,
                Action::Create | Action::Read | Action::Update | Action::Publish
            ),
            Self::Viewer => matches!(action, Action::Read),
        }
    }

    pub fn can_manage_users(self) -> bool {
        matches!(self, Self::Admin)
    }

    pub fn can_manage_settings(self) -> bool {
        matches!(self, Self::Admin)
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    pub active: bool,
    pub created_at: String,
    pub updated_at: String,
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
    LastActiveAdmin,
    NotFound(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UsernameTaken(username) => {
                write!(formatter, "username '{username}' is already taken")
            }
            Self::LastActiveAdmin => write!(
                formatter,
                "cannot disable or demote the last active administrator"
            ),
            Self::NotFound(id) => write!(formatter, "user '{id}' was not found"),
        }
    }
}

impl Error for AuthError {}
