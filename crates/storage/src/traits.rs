//! Domain-scoped storage repository traits composed into [`Repository`] (`seder-4os.12`).

use crate::{
    ApiToken, AppliedMigration, AuditEvent, ClaimScope, ClaimSource, CollectionDashboardStats,
    CreateRecord, CreateRecordCommand, DuePublication, FormSubmission, HierarchyParent,
    IdempotencyClaim, IdempotencyComplete, IdempotencyRecord, ImportBundleOutcome,
    ImportBundleRecord, MigrationRewrite, PasswordReset, Publication, PublishRecordCommand,
    PublishedManifestSnapshot, PublishedSelect, Record, RecordRevision, RecordTranslation,
    ReferenceInspector, RelationReference, ReviewState, RevisionRow, Role, RoleDefinition,
    RolePermission, ScheduleChange, SearchHit, SearchScope, Session, SlugClaim, StorageResult,
    StoreVerificationSnapshot, StoredSearchEntry, StoredSlugClaim, TotpRecord, TrashedRecord,
    UpdateRecord, UpdateRecordCommand, User, WebhookDelivery,
};
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;

/// Record CRUD, revisions, publication lifecycle, schedules, editorial reviews, trash,
/// slug claims, translations, and point-in-time manifest snapshots.
#[async_trait]
pub trait ContentRepository: Send + Sync {
    async fn create(&self, record: &CreateRecord) -> StorageResult<Record> {
        self.create_with_references(record, Vec::new()).await
    }

    async fn create_with_references(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
    ) -> StorageResult<Record> {
        self.create_checked(record, references, false, None, None)
            .await
    }

    /// `claims` of `None` writes the record without claiming slugs; `Some` claims the
    /// draft values in the same transaction and fails with [`crate::StorageError::SlugConflict`]
    /// on a clash.
    async fn create_checked(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
        fixed_id: Option<String>,
    ) -> StorageResult<Record> {
        self.create_record(CreateRecordCommand {
            record,
            references,
            singleton,
            claims,
            fixed_id,
            audit: None,
            idempotency: None,
        })
        .await
    }

    /// Creates a record with relation/singleton checks, slug claims, optional transactional
    /// audit event (empty `audit.resource_id` is populated with the created record's ID), and
    /// optional transactional idempotency completion.
    async fn create_record(&self, command: CreateRecordCommand<'_>) -> StorageResult<Record>;

    async fn read(&self, id: &str) -> StorageResult<Option<Record>>;

    /// Fetches draft (live) records for every existing ID in `ids` in constant query count.
    async fn read_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>>;

    async fn update(&self, id: &str, record: &UpdateRecord) -> StorageResult<Record> {
        self.update_with_references(id, record, Vec::new()).await
    }

    async fn update_with_references(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
    ) -> StorageResult<Record> {
        self.update_checked(id, record, references, None).await
    }

    async fn update_checked(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
    ) -> StorageResult<Record> {
        self.update_checked_revision(id, record, references, parent, None, None)
            .await
    }

    async fn update_checked_revision(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
        expected_revision: Option<i64>,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<Record> {
        self.update_record(UpdateRecordCommand {
            id,
            record,
            references,
            parent,
            expected_revision,
            claims,
            audit: None,
        })
        .await
    }

    /// Updates a draft record with relation/hierarchy checks, optional optimistic-concurrency
    /// revision guard, slug claims, and optional transactional audit event (`"revision": null`
    /// in `audit.details` is populated with the new revision number before committing).
    async fn update_record(&self, command: UpdateRecordCommand<'_>) -> StorageResult<Record>;

    async fn check_vocabulary_hierarchy(&self, vocabulary: &str, field: &str) -> StorageResult<()>;

    async fn delete(&self, id: &str) -> StorageResult<bool> {
        self.delete_with_reference_check(id, None).await
    }

    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> StorageResult<bool>;

    /// Moves a record to the Trash (ADR 0083): unpublishes it, cancels its
    /// schedule and hides it from active reads. Records still referenced by an
    /// active (non-trashed) record are refused through `inspector`.
    async fn trash_checked(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.trash_checked_audited(id, deleted_by, inspector, outbox, None)
            .await
    }

    /// Same as [`ContentRepository::trash_checked`], also writing `audit` inside the same
    /// transaction when the record is moved to the Trash.
    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> StorageResult<bool>;

    /// Returns a trashed record to the active set as an unpublished draft after
    /// confirming its relation targets still exist. A singleton type refuses the
    /// restore with [`crate::StorageError::SingletonExists`] when an active record exists.
    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<bool>;

    async fn read_trashed(&self, id: &str) -> StorageResult<Option<TrashedRecord>>;

    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<TrashedRecord>>;

    /// Review state of the record's draft, if one was recorded (ADR 0085).
    async fn review_state(&self, id: &str) -> StorageResult<Option<ReviewState>>;

    /// Records or replaces the review state of a record.
    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()>;

    /// Writes a new request only while the stored review still equals `expected` (`None`: no
    /// review stored). Returns `false` when the stored review changed since it was read.
    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool>;

    /// Writes a decision only while the stored review is still waiting at the same
    /// revision. Returns `false` when another decision or a new request got there first.
    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool>;

    /// Permanently removes a trashed record with its revisions and translations.
    /// Active records are never purged.
    async fn purge_trashed(&self, id: &str) -> StorageResult<bool>;

    async fn publish(&self, id: &str) -> StorageResult<bool> {
        self.publish_revision(id, None).await
    }

    async fn publish_revision(&self, id: &str, expected: Option<i64>) -> StorageResult<bool> {
        self.publish_checked(id, expected, Vec::new(), None, Vec::new(), false)
            .await
    }

    /// Publishes the revision `expected` names, and stores `outbox` in the same
    /// transaction. Nothing is stored when the publish is refused. With `require_approval`,
    /// the publish applies only while the review of `expected` is approved, checked in the
    /// same transaction; without an `expected` revision that check always refuses.
    async fn publish_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> StorageResult<bool> {
        self.publish_record(PublishRecordCommand {
            id,
            expected_revision: expected,
            references,
            claims,
            outbox,
            require_approval,
            audit: None,
            idempotency: None,
        })
        .await
    }

    /// Publishes a draft revision with relation checks, slug claims, webhook outbox,
    /// approval guard, optional transactional audit event, and optional transactional
    /// idempotency completion.
    async fn publish_record(&self, command: PublishRecordCommand<'_>) -> StorageResult<bool>;

    /// Replaces one unit of claims: a record's (`locale` of `None`) or a translation's
    /// for `locale`, in one source. Used by the startup backfill.
    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> StorageResult<()>;

    /// Replaces the draft with a new revision holding the published data.
    /// Returns `false` when the record is missing or not published.
    async fn discard_draft(&self, id: &str) -> StorageResult<bool> {
        self.discard_checked(id, None, Vec::new()).await
    }

    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool>;

    /// Publication state for each existing record among `ids`.
    async fn publication(&self, ids: &[String]) -> StorageResult<HashMap<String, Publication>>;

    async fn unpublish(&self, id: &str) -> StorageResult<bool> {
        self.unpublish_with_outbox(id, Vec::new()).await
    }

    /// Unpublishes a record and stores `outbox` in the same transaction.
    async fn unpublish_with_outbox(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.unpublish_with_outbox_audited(id, outbox, None, None)
            .await
    }

    /// Same as [`ContentRepository::unpublish_with_outbox`], also writing `audit` and optionally
    /// completing `idempotency` inside the same transaction when the record is unpublished.
    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> StorageResult<bool>;

    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool>;

    async fn due_publications(&self, now: i64, limit: i64) -> StorageResult<Vec<DuePublication>>;

    /// Applies one due publish or expiry, and stores `outbox` in the same transaction
    /// when the change applies. With `require_approval`, a publish applies only while the
    /// review of the scheduled revision is approved, checked in that same transaction.
    /// Returns `false` when nothing applied.
    async fn apply_due_publication(
        &self,
        due: &DuePublication,
        now: i64,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> StorageResult<bool>;

    async fn fail_due_publication(&self, due: &DuePublication, error: &str) -> StorageResult<()>;

    async fn read_published(&self, id: &str) -> StorageResult<Option<Record>>;

    /// Fetches published snapshots for every published ID in `ids` in constant query count.
    async fn read_published_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>>;

    /// Distinct live record IDs holding a slug claim for `(record_type, field, value, source)`.
    /// Callers still verify the resolved record's actual field value against `value`.
    async fn find_record_ids_by_slug_claim(
        &self,
        record_type: &str,
        field: &str,
        value: &str,
        source: ClaimSource,
    ) -> StorageResult<Vec<String>>;

    /// Aggregate editorial counts per content type for live (non-trashed) records, optionally
    /// scoped to records created by `created_by`.
    async fn collection_dashboard_stats(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
    ) -> StorageResult<HashMap<String, CollectionDashboardStats>>;

    /// Most recently updated live records across `record_types`, optionally scoped to
    /// `created_by` and/or restricted to pending records (draft or changed).
    async fn recent_dashboard_records(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
        pending_only: bool,
        limit: usize,
    ) -> StorageResult<Vec<Record>>;

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>>;

    /// The published records of a type that match `select`, in its order, one page of them.
    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<Vec<Record>>;

    /// IDs of the live records of a type whose draft, published revision or any
    /// translation text contains `needle` as a plain substring. A superset filter for
    /// slug lookups: callers still check the resolved value.
    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> StorageResult<Vec<String>>;

    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>>;

    /// Replaces the relation references stored for one revision of a record, in one transaction.
    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> StorageResult<()>;

    /// Up to `limit` stored revisions of every record, trashed ones included, after `after`
    /// (record id, revision), in that order.
    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> StorageResult<Vec<RevisionRow>>;

    async fn list_translations(&self, record_id: &str) -> StorageResult<Vec<RecordTranslation>>;

    /// Fetches all translations for every record ID in `record_ids` in constant query count.
    async fn list_translations_batch(
        &self,
        record_ids: &[String],
    ) -> StorageResult<HashMap<String, Vec<RecordTranslation>>>;

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> StorageResult<Option<RecordTranslation>>;

    /// Replaces the translation's draft. `claims` of `Some` replaces its draft slug
    /// claims in the same transaction; `None` leaves them as they are.
    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<RecordTranslation>;

    /// Publishes the translation draft and queues `outbox` in the same transaction, only when
    /// the publish happened. With `expected_revision`, publication is refused (`false`) unless
    /// the draft still has that revision. Trashed records are never published.
    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool>;

    /// Withdraws the live translation and queues `outbox` in the same transaction, only when
    /// something was withdrawn.
    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool>;

    async fn delete_translation(&self, record_id: &str, locale: &str) -> StorageResult<bool>;

    async fn list_revisions(&self, record_id: &str) -> StorageResult<Vec<RecordRevision>>;

    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> StorageResult<Option<RecordRevision>>;

    /// Reads all published records (plus unpublished bases with published translations), their
    /// publication metadata, and their translations for `record_types` in a single consistent
    /// database transaction.
    async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
    ) -> StorageResult<PublishedManifestSnapshot>;
}

/// User accounts, sessions, OIDC links, TOTP two-factor authentication, password resets,
/// and personal API bearer tokens.
#[async_trait]
pub trait IdentityRepository: Send + Sync {
    async fn count_users(&self) -> StorageResult<i64>;
    async fn list_users(&self) -> StorageResult<Vec<User>>;
    async fn get_user_by_id(&self, id: &str) -> StorageResult<Option<User>>;
    async fn get_user_by_username(&self, username: &str) -> StorageResult<Option<User>>;
    /// Finds the account whose stored (lower-cased) email matches exactly.
    async fn get_user_by_email(&self, email: &str) -> StorageResult<Option<User>>;
    /// Sets or clears an account's email. Fails with `AuthError::EmailTaken` when another account holds it.
    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> StorageResult<()>;
    /// Returns the local user linked to an external OIDC identity (ADR 0084).
    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> StorageResult<Option<User>>;
    /// Links an external OIDC identity to a local user. An existing link is kept.
    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> StorageResult<()>;
    /// Inserts the initial administrator only when the user store is empty.
    async fn bootstrap_admin(&self, user: &User) -> StorageResult<bool>;
    async fn create_user(&self, user: &User) -> StorageResult<User>;
    /// Updates role and active state, rejecting demotion or deactivation of the
    /// last active administrator and revoking sessions on deactivation.
    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> StorageResult<User>;
    /// Resets a user's Argon2id hash and revokes their active sessions.
    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<()>;
    /// Operator recovery: promotes/activates `username` and resets its password,
    /// or creates a new active administrator if `username` does not exist.
    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> StorageResult<User>;
    async fn create_session(&self, session: &Session) -> StorageResult<()>;
    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<(Session, User)>>;
    async fn delete_session(&self, token_hash: &str) -> StorageResult<()>;
    async fn delete_user_sessions(&self, user_id: &str) -> StorageResult<()>;
    /// Returns the account's TOTP record, pending or confirmed (ADR 0087).
    async fn get_totp(&self, user_id: &str) -> StorageResult<Option<TotpRecord>>;
    /// Stores a new pending secret. Returns false if the account already has a confirmed one.
    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> StorageResult<bool>;
    /// Confirms the pending secret at `step` only if the stored pending secret still matches
    /// `expected_secret`, and stores recovery code digests (`seder-l58.20`).
    async fn confirm_totp(
        &self,
        user_id: &str,
        expected_secret: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> StorageResult<bool>;
    /// Records a used time step. Returns false if `step` was already used or not confirmed.
    async fn advance_totp_step(&self, user_id: &str, step: i64) -> StorageResult<bool>;
    /// Consumes an unused recovery code digest. Returns false if unknown or already used.
    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> StorageResult<bool>;
    /// Removes the account's TOTP secret and recovery codes.
    async fn delete_totp(&self, user_id: &str) -> StorageResult<()>;
    /// Stores the digest of a sign-in challenge that awaits a second factor.
    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> StorageResult<()>;
    /// Returns the account for a live challenge.
    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<String>>;
    async fn delete_login_challenge(&self, token_hash: &str) -> StorageResult<()>;
    /// Stores a reset token for a user and revokes that user's earlier unused tokens.
    async fn create_password_reset(&self, reset: &PasswordReset) -> StorageResult<()>;
    /// Uses a live token (not used, not expired): sets the password, revokes the
    /// account's sessions and returns the account id. `None` if the token cannot be used.
    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<Option<String>>;
    async fn create_api_token(&self, token: &ApiToken) -> StorageResult<()>;
    async fn list_api_tokens(&self, user_id: &str) -> StorageResult<Vec<ApiToken>>;
    async fn get_user_by_api_token(&self, token_hash: &str) -> StorageResult<Option<User>>;
    async fn revoke_api_token(&self, id: &str, revoked_at: &str) -> StorageResult<bool>;
    /// Deletes browser sessions expired at or before `expires_before`. Active sessions are
    /// never removed (`seder-l58.18`).
    async fn purge_expired_sessions(&self, expires_before: i64) -> StorageResult<usize>;
    /// Deletes revoked API tokens whose `revoked_at` timestamp precedes `revoked_before`.
    /// Active (unrevoked) tokens are never removed (`seder-l58.18`).
    async fn purge_revoked_api_tokens(&self, revoked_before: i64) -> StorageResult<usize>;
}

/// Custom role definitions, per-type permissions, and atomic role bundle export/import.
#[async_trait]
pub trait RoleRepository: Send + Sync {
    async fn list_roles(&self) -> StorageResult<Vec<RoleDefinition>>;
    async fn get_role(&self, slug: &str) -> StorageResult<Option<RoleDefinition>>;
    async fn upsert_role(&self, role: RoleDefinition) -> StorageResult<RoleDefinition>;
    async fn delete_role(&self, slug: &str) -> StorageResult<bool>;
    async fn list_role_permissions(&self, role_slug: &str) -> StorageResult<Vec<RolePermission>>;
    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<Option<RolePermission>>;
    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> StorageResult<RolePermission>;
    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<bool>;
    /// Reads all roles and their permissions in a single consistent snapshot transaction.
    async fn export_roles_snapshot(
        &self,
    ) -> StorageResult<Vec<(RoleDefinition, Vec<RolePermission>)>>;
    /// Counts how many users are currently assigned `role_slug` (used to validate `--prune`
    /// identically in dry-run and apply).
    async fn count_users_with_role(&self, role_slug: &str) -> StorageResult<i64>;
    /// Applies a roles bundle (upserts + optional permission/role prunes) in one transaction.
    /// Refuses modifying or pruning system role definitions, touching admin permissions, or
    /// pruning roles still assigned to users; permits upserting/pruning permissions on
    /// non-admin system roles (`editor`, `viewer`). Any failure rolls back the entire bundle.
    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> StorageResult<()>;
}

/// Full-text search index operations (SQLite FTS5 / PostgreSQL `tsvector`).
#[async_trait]
pub trait SearchRepository: Send + Sync {
    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> StorageResult<()>;
    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<SearchScope>,
        locale: Option<&str>,
    ) -> StorageResult<()>;
    async fn search_documents(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> StorageResult<Vec<SearchHit>>;
    /// Every persisted row in the full-text search index, sorted deterministically for verification.
    async fn list_search_index_entries(&self) -> StorageResult<Vec<StoredSearchEntry>>;
}

/// Outbound webhook outbox, public form submissions, audit log, and REST idempotency keys.
#[async_trait]
pub trait WebhookAndFormRepository: Send + Sync {
    async fn append_audit_event(&self, event: &AuditEvent) -> StorageResult<()>;
    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<AuditEvent>>;
    /// Deletes audit events older than `before_unix` (Unix epoch seconds, `seder-l58.18`).
    async fn purge_audit_events(&self, before_unix: i64) -> StorageResult<usize>;
    /// Stores a delivery before its first attempt and returns its id.
    async fn enqueue_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<i64>;
    /// Pending deliveries whose next attempt time has passed, oldest first.
    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> StorageResult<Vec<WebhookDelivery>>;
    /// Claims a due delivery for one worker: increments `attempts` and moves its
    /// `next_attempt_at` to `lease_until` if it still holds `expected_next_attempt_at`.
    /// Returns `false` when another worker already took it, so two instances never send it
    /// twice and crashes mid-send still count toward retry exhaustion.
    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> StorageResult<bool>;
    /// Writes back the outcome of an attempt unconditionally (legacy helper).
    async fn save_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<()>;
    /// Writes back the outcome of an attempt only while the delivery still holds
    /// `expected_lease` and `status = 'pending'` (CAS fencing against slow workers).
    async fn complete_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
        expected_lease: i64,
    ) -> StorageResult<bool>;
    /// Most recent deliveries first, for the delivery history.
    async fn recent_webhook_deliveries(&self, limit: i64) -> StorageResult<Vec<WebhookDelivery>>;
    /// Deletes delivered and failed deliveries last updated before `updated_before`. Pending
    /// deliveries are never purged. Returns how many rows were removed.
    async fn purge_webhook_deliveries(&self, updated_before: i64) -> StorageResult<usize>;
    async fn create_form_submission(
        &self,
        submission: &FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()>;
    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<FormSubmission>>;
    async fn count_form_submissions(&self, form_key: &str) -> StorageResult<(usize, usize)>;
    /// Sets a submission's status, only when it belongs to `form_key`.
    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> StorageResult<bool>;
    /// Deletes a submission, only when it belongs to `form_key`, together with every
    /// delivery that carries it, pending ones included.
    async fn delete_form_submission(&self, form_key: &str, id: &str) -> StorageResult<bool>;
    /// Looks up a previously stored idempotent mutation outcome by scoped key (ADR 0094).
    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> StorageResult<Option<IdempotencyRecord>>;
    /// Persists an idempotent mutation outcome; first writer wins on duplicate `scope_key`.
    async fn store_idempotency_key(&self, record: &IdempotencyRecord) -> StorageResult<()>;
    /// Atomically claims an `Idempotency-Key` slot before running a mutation.
    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> StorageResult<IdempotencyClaim>;
    /// Releases an in-progress (`status_code = 0`) idempotency claim after a failed mutation,
    /// fenced to `claim_token` so a stale request cannot delete a reclaimed slot.
    /// Never removes a completed (`status_code > 0`) entry.
    async fn release_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
    ) -> StorageResult<()>;
    /// Updates the cached response payload for an idempotency key owned by `claim_token`.
    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
        status_code: u16,
        response_body: &str,
    ) -> StorageResult<()>;

    /// Deletes persisted `idempotency_keys` rows whose `created_at` Unix timestamp is
    /// strictly older than `created_before_unix`, bounding table growth over time.
    async fn purge_expired_idempotency_keys(
        &self,
        created_before_unix: i64,
    ) -> StorageResult<usize>;
}

/// Schema checkpoints, data migrations, migrator lock, content bundles, and store inspection.
#[async_trait]
pub trait MigrationAndMetaRepository: Send + Sync {
    async fn get_metadata(&self, key: &str) -> StorageResult<Option<String>>;
    /// Writes the schema checkpoint (hash, definition and form settings) only if the stored
    /// hash is still `expected` (`None` means no hash is stored). Returns `false`, and writes
    /// nothing, when another instance has recorded a different schema since it was read.
    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> StorageResult<bool>;
    async fn set_metadata(&self, key: &str, value: &str) -> StorageResult<()>;
    async fn list_applied_migrations(&self) -> StorageResult<Vec<AppliedMigration>>;
    async fn record_migration(&self, migration: &AppliedMigration) -> StorageResult<()>;
    /// Writes every rewrite in order and records the migration, in one transaction. Returns
    /// `Ok(false)` and writes nothing when any rewrite finds its record or translation at a
    /// different revision, so a migration is either applied whole or not at all.
    ///
    /// When `lock_owner` is `Some(owner)`, the transaction verifies that `owner` still holds
    /// `schema_metadata['migration_lock']` (under write/row lock) before committing; if the
    /// lease was lost or superseded, returns [`crate::StorageError::MigrationLockLost`] and
    /// rolls back every rewrite.
    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
        lock_owner: Option<&str>,
    ) -> StorageResult<bool>;
    /// Acquires an exclusive migration lease for `owner` until `expires_at` (Unix seconds).
    /// Returns `Ok(true)` if the lease was free or expired at `now`; `Ok(false)` if another
    /// live runner currently holds it.
    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool>;
    /// Extends an active migration lease held by `owner` to `expires_at` (Unix seconds).
    /// Returns `Ok(true)` if `owner` still holds an unexpired lease at `now`, or `Ok(false)`
    /// if the lease is missing, expired, or held by another runner.
    async fn renew_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool>;
    /// Releases the migration lease only if `owner` still holds it.
    async fn release_migration_lock(&self, owner: &str) -> StorageResult<()>;
    /// Rewrites a record's draft data and (when present) its published revision snapshot
    /// in place during an explicit schema data migration (ADR 0016). Returns `false`
    /// without writing when the record is no longer at `expected_revision`.
    async fn rewrite_record_snapshots(
        &self,
        id: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
        draft_references: &[RelationReference],
        published_references: &[RelationReference],
    ) -> StorageResult<bool>;
    /// Rewrites a translation row's draft and published overlay snapshots in place
    /// during an explicit schema data migration (ADR 0016).
    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> StorageResult<bool>;
    /// Applies a content import bundle (record creates/updates, publication snapshots,
    /// translations, relation checks, optional prunes, and slug claims) in one transaction.
    /// Any error on any item rolls back the entire bundle.
    async fn apply_content_bundle(
        &self,
        records: &[ImportBundleRecord],
        prune_ids: &[String],
    ) -> StorageResult<ImportBundleOutcome>;
    /// Distinct `record_type` keys present among non-trashed records, sorted ascending.
    async fn list_record_types(&self) -> StorageResult<Vec<String>>;
    /// Every persisted row in `slug_claims`, sorted deterministically for offline verification.
    async fn list_slug_claims(&self) -> StorageResult<Vec<StoredSlugClaim>>;
    /// Reads the entire store state needed for `seder verify` inside one consistent read-only
    /// database snapshot transaction (SQLite `DEFERRED`, PostgreSQL `REPEATABLE READ READ ONLY`),
    /// including `slug_claim_owners` consistency and SQLite `quick_check`/`foreign_key_check`.
    async fn verify_store_snapshot(&self) -> StorageResult<StoreVerificationSnapshot>;
}

/// Composite storage repository combining every domain contract.
///
/// Backends implement the six focused domain traits ([`ContentRepository`],
/// [`IdentityRepository`], [`RoleRepository`], [`SearchRepository`],
/// [`WebhookAndFormRepository`], [`MigrationAndMetaRepository`]); any type implementing
/// all six automatically implements `Repository`.
pub trait Repository:
    ContentRepository
    + IdentityRepository
    + RoleRepository
    + SearchRepository
    + WebhookAndFormRepository
    + MigrationAndMetaRepository
    + Send
    + Sync
{
}

impl<T> Repository for T where
    T: ContentRepository
        + IdentityRepository
        + RoleRepository
        + SearchRepository
        + WebhookAndFormRepository
        + MigrationAndMetaRepository
        + Send
        + Sync
{
}
