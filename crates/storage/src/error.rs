//! Typed persistence error model for Seder's storage layer (`seder-4os.13`).

use crate::{
    AuthError, HierarchyCycle, InboundReference, InvalidReference, RevisionConflict,
    SingletonExists, SlugConflict,
};
use std::error::Error;
use std::fmt;

/// Typed result alias returned by every repository trait method.
pub type StorageResult<T> = Result<T, StorageError>;

/// Typed error returned by [`crate::Repository`] implementations.
///
/// Domain invariants (slug clashes, revision conflicts, referential integrity, auth rules,
/// and corrupt stored rows) are represented as explicit variants so callers can match
/// exhaustively instead of downcasting `Box<dyn Error>`.
#[derive(Debug)]
pub enum StorageError {
    /// Attempted to create or restore a second active record for a singleton type.
    SingletonExists(SingletonExists),
    /// A relation target is missing, has the wrong type, or failed its target filter.
    InvalidReference(Box<InvalidReference>),
    /// Cannot delete or trash a record still referenced by another active record.
    InboundReference(Box<InboundReference>),
    /// Optimistic concurrency precondition did not match the stored revision.
    RevisionConflict(RevisionConflict),
    /// A slug value is already claimed by another record in the same scope and locale.
    SlugConflict(Box<SlugConflict>),
    /// A taxonomy parent assignment would introduce a hierarchy cycle.
    HierarchyCycle(HierarchyCycle),
    /// Account, email, or role constraint failure.
    Auth(AuthError),
    /// An in-flight idempotency claim expired or was superseded by another request before commit.
    IdempotencyFenced,
    /// An exclusive migration lock was lost or superseded before the migration transaction committed.
    MigrationLockLost(String),
    /// Stored database row contains corrupt or unrecognised data that cannot be trusted.
    CorruptData(String),
    /// Underlying database driver, I/O, or serialisation error.
    Backend(Box<dyn Error + Send + Sync>),
}

impl StorageError {
    /// Creates a [`StorageError::CorruptData`] error describing malformed persisted state.
    pub fn corrupt(message: impl Into<String>) -> Self {
        Self::CorruptData(message.into())
    }

    /// Wraps an arbitrary backend error into [`StorageError::Backend`].
    pub fn backend(error: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::from(error.into())
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SingletonExists(err) => err.fmt(f),
            Self::InvalidReference(err) => err.fmt(f),
            Self::InboundReference(err) => err.fmt(f),
            Self::RevisionConflict(err) => err.fmt(f),
            Self::SlugConflict(err) => err.fmt(f),
            Self::HierarchyCycle(err) => err.fmt(f),
            Self::Auth(err) => err.fmt(f),
            Self::IdempotencyFenced => {
                f.write_str("idempotency claim expired or was superseded by another request")
            }
            Self::MigrationLockLost(owner) => write!(
                f,
                "migration lock held by '{owner}' was lost or superseded before commit"
            ),
            Self::CorruptData(msg) => f.write_str(msg),
            Self::Backend(err) => err.fmt(f),
        }
    }
}

impl Error for StorageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::SingletonExists(err) => Some(err),
            Self::InvalidReference(err) => Some(err.as_ref()),
            Self::InboundReference(err) => Some(err.as_ref()),
            Self::RevisionConflict(err) => Some(err),
            Self::SlugConflict(err) => Some(err.as_ref()),
            Self::HierarchyCycle(err) => Some(err),
            Self::Auth(err) => Some(err),
            Self::IdempotencyFenced | Self::MigrationLockLost(_) | Self::CorruptData(_) => None,
            Self::Backend(err) => Some(err.as_ref()),
        }
    }
}

impl From<SingletonExists> for StorageError {
    fn from(err: SingletonExists) -> Self {
        Self::SingletonExists(err)
    }
}

impl From<InvalidReference> for StorageError {
    fn from(err: InvalidReference) -> Self {
        Self::InvalidReference(Box::new(err))
    }
}

impl From<InboundReference> for StorageError {
    fn from(err: InboundReference) -> Self {
        Self::InboundReference(Box::new(err))
    }
}

impl From<RevisionConflict> for StorageError {
    fn from(err: RevisionConflict) -> Self {
        Self::RevisionConflict(err)
    }
}

impl From<SlugConflict> for StorageError {
    fn from(err: SlugConflict) -> Self {
        Self::SlugConflict(Box::new(err))
    }
}

impl From<HierarchyCycle> for StorageError {
    fn from(err: HierarchyCycle) -> Self {
        Self::HierarchyCycle(err)
    }
}

impl From<AuthError> for StorageError {
    fn from(err: AuthError) -> Self {
        Self::Auth(err)
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<tokio_postgres::Error> for StorageError {
    fn from(err: tokio_postgres::Error) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<serde_json::Error> for StorageError {
    fn from(err: serde_json::Error) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<std::io::Error> for StorageError {
    fn from(err: std::io::Error) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<getrandom::Error> for StorageError {
    fn from(err: getrandom::Error) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<std::time::SystemTimeError> for StorageError {
    fn from(err: std::time::SystemTimeError) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<tokio::task::JoinError> for StorageError {
    fn from(err: tokio::task::JoinError) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<std::num::TryFromIntError> for StorageError {
    fn from(err: std::num::TryFromIntError) -> Self {
        Self::Backend(Box::new(err))
    }
}

impl From<String> for StorageError {
    fn from(msg: String) -> Self {
        Self::Backend(msg.into())
    }
}

impl From<&str> for StorageError {
    fn from(msg: &str) -> Self {
        Self::Backend(msg.into())
    }
}

impl From<Box<dyn Error + Send + Sync>> for StorageError {
    fn from(err: Box<dyn Error + Send + Sync>) -> Self {
        let err = match err.downcast::<StorageError>() {
            Ok(storage) => return *storage,
            Err(err) => err,
        };
        let err = match err.downcast::<SingletonExists>() {
            Ok(v) => return Self::SingletonExists(*v),
            Err(err) => err,
        };
        let err = match err.downcast::<InvalidReference>() {
            Ok(v) => return Self::InvalidReference(v),
            Err(err) => err,
        };
        let err = match err.downcast::<InboundReference>() {
            Ok(v) => return Self::InboundReference(v),
            Err(err) => err,
        };
        let err = match err.downcast::<RevisionConflict>() {
            Ok(v) => return Self::RevisionConflict(*v),
            Err(err) => err,
        };
        let err = match err.downcast::<SlugConflict>() {
            Ok(v) => return Self::SlugConflict(v),
            Err(err) => err,
        };
        let err = match err.downcast::<HierarchyCycle>() {
            Ok(v) => return Self::HierarchyCycle(*v),
            Err(err) => err,
        };
        let err = match err.downcast::<AuthError>() {
            Ok(v) => return Self::Auth(*v),
            Err(err) => err,
        };
        Self::Backend(err)
    }
}
