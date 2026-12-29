//! Fault-injection, fencing concurrency, and recovery verification suite (`seder-hf5.4`).
//!
//! Proves that Seder's storage and domain guarantees hold under real failure modes:
//! - Stale workers racing past an idempotency TTL boundary are fenced out with rollback.
//! - Superseded migration runners lose their lease and roll back records, slugs, FTS, and history.
//! - Injected failures on derived search indexing are detected by `verify_store()` and repaired
//!   by `reindex_search()`.
//! - Injected storage faults during publish or bundle import leave zero partial state.
//! - Concurrent readers taking `published_manifest_snapshot` during parallel publishes always
//!   observe an internally consistent point-in-time snapshot.

use std::collections::HashMap;
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use application::{ApplicationError, ContentService, VerificationCategory};
use async_trait::async_trait;
use schema::Registry;
use serde_json::{json, Value};
use storage::prelude::*;
use storage::sqlite::SqliteRepository;
use storage::{
    ApiToken, AppliedMigration, AuditEvent, ClaimScope, ClaimSource, CreateRecordCommand,
    DuePublication, FormSubmission, IdempotencyClaim, IdempotencyComplete, IdempotencyRecord,
    ImportBundleOutcome, ImportBundleRecord, MigrationRewrite, PasswordReset, Publication,
    PublishRecordCommand, PublishedManifestSnapshot, PublishedSelect, Record, RecordRevision,
    RecordTranslation, ReferenceInspector, RelationReference, ReviewState, RevisionRow, Role,
    RoleDefinition, RolePermission, ScheduleChange, SearchHit, SearchScope, Session, SlugClaim,
    SourceItem, SourceRepository, SourceRun, SourceUpdateCommand, StorageError, StorageResult,
    StoredSearchEntry, StoredSlugClaim, TotpRecord, TrashedRecord, UpdateRecordCommand, User,
    WebhookDelivery, IDEMPOTENCY_IN_PROGRESS_TTL_SECS,
};

type Res<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

/// Controllable failure switches for [`FaultyRepository`].
#[derive(Default)]
struct FaultSwitches {
    fail_upsert_search: AtomicBool,
    fail_publish_record: AtomicBool,
    fail_apply_content_bundle: AtomicBool,
    fail_apply_migration: AtomicBool,
    /// Writes one search row in the middle of the next rebuild, as a concurrent save would.
    write_search_row_during_scan: AtomicBool,
    read_calls: AtomicUsize,
}

/// Decorator over any [`Repository`] that injects deterministic storage errors on selected
/// persistence paths while forwarding all other calls to the inner repository.
struct FaultyRepository {
    inner: Arc<dyn Repository>,
    switches: Arc<FaultSwitches>,
}

impl FaultyRepository {
    fn new(inner: Arc<dyn Repository>) -> (Arc<Self>, Arc<FaultSwitches>) {
        let switches = Arc::new(FaultSwitches::default());
        let repo = Arc::new(Self {
            inner,
            switches: Arc::clone(&switches),
        });
        (repo, switches)
    }
}

#[async_trait]
impl ContentRepository for FaultyRepository {
    async fn create_record(&self, command: CreateRecordCommand<'_>) -> StorageResult<Record> {
        self.inner.create_record(command).await
    }

    async fn read(&self, id: &str) -> StorageResult<Option<Record>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.read(id).await
    }

    async fn read_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.read_batch(ids).await
    }

    async fn update_record(&self, command: UpdateRecordCommand<'_>) -> StorageResult<Record> {
        self.inner.update_record(command).await
    }

    async fn check_vocabulary_hierarchy(&self, vocabulary: &str, field: &str) -> StorageResult<()> {
        self.inner
            .check_vocabulary_hierarchy(vocabulary, field)
            .await
    }

    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> StorageResult<bool> {
        self.inner.delete_with_reference_check(id, inspector).await
    }

    async fn trash_checked_audited(
        &self,
        id: &str,
        deleted_by: Option<&str>,
        inspector: Option<ReferenceInspector>,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
    ) -> StorageResult<bool> {
        self.inner
            .trash_checked_audited(id, deleted_by, inspector, outbox, audit)
            .await
    }

    async fn restore_checked(
        &self,
        id: &str,
        references: Vec<RelationReference>,
        singleton: bool,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<bool> {
        self.inner
            .restore_checked(id, references, singleton, claims)
            .await
    }

    async fn read_trashed(&self, id: &str) -> StorageResult<Option<TrashedRecord>> {
        self.inner.read_trashed(id).await
    }

    async fn list_trashed(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<TrashedRecord>> {
        self.inner.list_trashed(record_type, limit, offset).await
    }

    async fn review_state(&self, id: &str) -> StorageResult<Option<ReviewState>> {
        self.inner.review_state(id).await
    }

    async fn set_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()> {
        self.inner.set_review_state(review, outbox).await
    }

    async fn request_review_state(
        &self,
        review: &ReviewState,
        expected: Option<&ReviewState>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.inner
            .request_review_state(review, expected, outbox)
            .await
    }

    async fn decide_review_state(
        &self,
        review: &ReviewState,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.inner.decide_review_state(review, outbox).await
    }

    async fn purge_trashed(&self, id: &str) -> StorageResult<bool> {
        self.inner.purge_trashed(id).await
    }

    async fn publish_record(&self, command: PublishRecordCommand<'_>) -> StorageResult<bool> {
        if self.switches.fail_publish_record.load(Ordering::SeqCst) {
            return Err(StorageError::from("injected publish_record I/O fault"));
        }
        self.inner.publish_record(command).await
    }

    async fn replace_slug_claims(
        &self,
        record_id: &str,
        scope: ClaimScope,
        locale: Option<&str>,
        source: ClaimSource,
        claims: Vec<SlugClaim>,
    ) -> StorageResult<()> {
        self.inner
            .replace_slug_claims(record_id, scope, locale, source, claims)
            .await
    }

    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool> {
        self.inner.discard_checked(id, expected, references).await
    }

    async fn publication(&self, ids: &[String]) -> StorageResult<HashMap<String, Publication>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.publication(ids).await
    }

    async fn unpublish_with_outbox_audited(
        &self,
        id: &str,
        outbox: Vec<WebhookDelivery>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&IdempotencyComplete>,
    ) -> StorageResult<bool> {
        self.inner
            .unpublish_with_outbox_audited(id, outbox, audit, idempotency)
            .await
    }

    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> StorageResult<bool> {
        self.inner.change_schedule(id, change, references).await
    }

    async fn due_publications(&self, now: i64, limit: i64) -> StorageResult<Vec<DuePublication>> {
        self.inner.due_publications(now, limit).await
    }

    async fn apply_due_publication(
        &self,
        due: &DuePublication,
        now: i64,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
        outbox: Vec<WebhookDelivery>,
        require_approval: bool,
    ) -> StorageResult<bool> {
        self.inner
            .apply_due_publication(due, now, references, claims, outbox, require_approval)
            .await
    }

    async fn fail_due_publication(&self, due: &DuePublication, error: &str) -> StorageResult<()> {
        self.inner.fail_due_publication(due, error).await
    }

    async fn read_published(&self, id: &str) -> StorageResult<Option<Record>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.read_published(id).await
    }

    async fn read_published_batch(&self, ids: &[String]) -> StorageResult<HashMap<String, Record>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.read_published_batch(ids).await
    }

    async fn find_record_ids_by_slug_claim(
        &self,
        record_type: &str,
        field: &str,
        value: &str,
        source: ClaimSource,
    ) -> StorageResult<Vec<String>> {
        self.inner
            .find_record_ids_by_slug_claim(record_type, field, value, source)
            .await
    }

    async fn former_slugs(
        &self,
        query: storage::FormerSlugQuery<'_>,
    ) -> StorageResult<Vec<storage::FormerSlug>> {
        self.inner.former_slugs(query).await
    }

    async fn forget_former_slug(
        &self,
        former: &storage::FormerSlug,
        audit: &AuditEvent,
    ) -> StorageResult<bool> {
        self.inner.forget_former_slug(former, audit).await
    }

    async fn collection_dashboard_stats(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
    ) -> StorageResult<HashMap<String, storage::CollectionDashboardStats>> {
        self.inner
            .collection_dashboard_stats(record_types, created_by)
            .await
    }

    async fn recent_dashboard_records(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
        pending_only: bool,
        limit: usize,
    ) -> StorageResult<Vec<Record>> {
        self.inner
            .recent_dashboard_records(record_types, created_by, pending_only, limit)
            .await
    }

    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>> {
        self.inner.list_published(record_type, limit, offset).await
    }

    async fn count_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<usize> {
        self.inner
            .count_published_matching(record_type, select)
            .await
    }

    async fn list_published_matching(
        &self,
        record_type: &str,
        select: &PublishedSelect,
    ) -> StorageResult<Vec<Record>> {
        self.inner
            .list_published_matching(record_type, select)
            .await
    }

    async fn record_ids_mentioning(
        &self,
        record_type: &str,
        needle: &str,
    ) -> StorageResult<Vec<String>> {
        self.inner.record_ids_mentioning(record_type, needle).await
    }

    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<Record>> {
        self.inner.list(record_type, limit, offset).await
    }

    async fn list_after(
        &self,
        record_type: &str,
        published: bool,
        after: &str,
        limit: usize,
    ) -> StorageResult<Vec<Record>> {
        if self
            .switches
            .write_search_row_during_scan
            .swap(false, Ordering::SeqCst)
        {
            self.inner
                .upsert_search_document(
                    "written-meanwhile",
                    record_type,
                    SearchScope::Draft,
                    "en",
                    "Meanwhile",
                    "",
                )
                .await?;
        }
        self.inner
            .list_after(record_type, published, after, limit)
            .await
    }

    async fn replace_revision_references(
        &self,
        record_id: &str,
        revision: i64,
        references: &[RelationReference],
    ) -> StorageResult<()> {
        self.inner
            .replace_revision_references(record_id, revision, references)
            .await
    }

    async fn revision_rows_after(
        &self,
        after: Option<(&str, i64)>,
        limit: usize,
    ) -> StorageResult<Vec<RevisionRow>> {
        self.inner.revision_rows_after(after, limit).await
    }

    async fn list_translations(&self, record_id: &str) -> StorageResult<Vec<RecordTranslation>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.list_translations(record_id).await
    }

    async fn list_translations_batch(
        &self,
        record_ids: &[String],
    ) -> StorageResult<HashMap<String, Vec<RecordTranslation>>> {
        self.switches.read_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.list_translations_batch(record_ids).await
    }

    async fn get_translation(
        &self,
        record_id: &str,
        locale: &str,
    ) -> StorageResult<Option<RecordTranslation>> {
        self.inner.get_translation(record_id, locale).await
    }

    async fn upsert_translation(
        &self,
        record_id: &str,
        locale: &str,
        data: &Value,
        references: Vec<RelationReference>,
        claims: Option<Vec<SlugClaim>>,
    ) -> StorageResult<RecordTranslation> {
        self.inner
            .upsert_translation(record_id, locale, data, references, claims)
            .await
    }

    async fn publish_translation(
        &self,
        record_id: &str,
        locale: &str,
        references: Vec<RelationReference>,
        expected_revision: Option<i64>,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.inner
            .publish_translation(record_id, locale, references, expected_revision, outbox)
            .await
    }

    async fn unpublish_translation(
        &self,
        record_id: &str,
        locale: &str,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<bool> {
        self.inner
            .unpublish_translation(record_id, locale, outbox)
            .await
    }

    async fn delete_translation(&self, record_id: &str, locale: &str) -> StorageResult<bool> {
        self.inner.delete_translation(record_id, locale).await
    }

    async fn list_revisions(&self, record_id: &str) -> StorageResult<Vec<RecordRevision>> {
        self.inner.list_revisions(record_id).await
    }

    async fn get_revision(
        &self,
        record_id: &str,
        revision: i64,
    ) -> StorageResult<Option<RecordRevision>> {
        self.inner.get_revision(record_id, revision).await
    }

    async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
    ) -> StorageResult<PublishedManifestSnapshot> {
        self.inner.published_manifest_snapshot(record_types).await
    }
}

#[async_trait]
impl IdentityRepository for FaultyRepository {
    async fn count_users(&self) -> StorageResult<i64> {
        self.inner.count_users().await
    }

    async fn list_users(&self) -> StorageResult<Vec<User>> {
        self.inner.list_users().await
    }

    async fn get_user_by_id(&self, id: &str) -> StorageResult<Option<User>> {
        self.inner.get_user_by_id(id).await
    }

    async fn get_user_by_username(&self, username: &str) -> StorageResult<Option<User>> {
        self.inner.get_user_by_username(username).await
    }

    async fn get_user_by_email(&self, email: &str) -> StorageResult<Option<User>> {
        self.inner.get_user_by_email(email).await
    }

    async fn set_user_email(
        &self,
        id: &str,
        email: Option<&str>,
        updated_at: &str,
    ) -> StorageResult<()> {
        self.inner.set_user_email(id, email, updated_at).await
    }

    async fn get_user_by_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> StorageResult<Option<User>> {
        self.inner.get_user_by_identity(issuer, subject).await
    }

    async fn link_identity(
        &self,
        issuer: &str,
        subject: &str,
        user_id: &str,
        linked_at: &str,
    ) -> StorageResult<()> {
        self.inner
            .link_identity(issuer, subject, user_id, linked_at)
            .await
    }

    async fn bootstrap_admin(&self, user: &User) -> StorageResult<bool> {
        self.inner.bootstrap_admin(user).await
    }

    async fn create_user(&self, user: &User) -> StorageResult<User> {
        self.inner.create_user(user).await
    }

    async fn update_user(
        &self,
        id: &str,
        role: Role,
        active: bool,
        updated_at: &str,
    ) -> StorageResult<User> {
        self.inner.update_user(id, role, active, updated_at).await
    }

    async fn reset_user_password(
        &self,
        id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<()> {
        self.inner
            .reset_user_password(id, password_hash, updated_at)
            .await
    }

    async fn recover_admin(
        &self,
        id: &str,
        username: &str,
        password_hash: &str,
        now: &str,
    ) -> StorageResult<User> {
        self.inner
            .recover_admin(id, username, password_hash, now)
            .await
    }

    async fn create_session(&self, session: &Session) -> StorageResult<()> {
        self.inner.create_session(session).await
    }

    async fn get_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<(Session, User)>> {
        self.inner.get_session(token_hash, now).await
    }

    async fn delete_session(&self, token_hash: &str) -> StorageResult<()> {
        self.inner.delete_session(token_hash).await
    }

    async fn delete_user_sessions(&self, user_id: &str) -> StorageResult<()> {
        self.inner.delete_user_sessions(user_id).await
    }

    async fn get_totp(&self, user_id: &str) -> StorageResult<Option<TotpRecord>> {
        self.inner.get_totp(user_id).await
    }

    async fn store_totp_pending(
        &self,
        user_id: &str,
        secret: &str,
        now: i64,
    ) -> StorageResult<bool> {
        self.inner.store_totp_pending(user_id, secret, now).await
    }

    async fn confirm_totp(
        &self,
        user_id: &str,
        expected_secret: &str,
        step: i64,
        recovery_hashes: &[String],
    ) -> StorageResult<bool> {
        self.inner
            .confirm_totp(user_id, expected_secret, step, recovery_hashes)
            .await
    }

    async fn advance_totp_step(&self, user_id: &str, step: i64) -> StorageResult<bool> {
        self.inner.advance_totp_step(user_id, step).await
    }

    async fn use_recovery_code(
        &self,
        user_id: &str,
        code_hash: &str,
        now: i64,
    ) -> StorageResult<bool> {
        self.inner.use_recovery_code(user_id, code_hash, now).await
    }

    async fn delete_totp(&self, user_id: &str) -> StorageResult<()> {
        self.inner.delete_totp(user_id).await
    }

    async fn create_login_challenge(
        &self,
        token_hash: &str,
        user_id: &str,
        expires_at: i64,
    ) -> StorageResult<()> {
        self.inner
            .create_login_challenge(token_hash, user_id, expires_at)
            .await
    }

    async fn get_login_challenge(
        &self,
        token_hash: &str,
        now: i64,
    ) -> StorageResult<Option<String>> {
        self.inner.get_login_challenge(token_hash, now).await
    }

    async fn delete_login_challenge(&self, token_hash: &str) -> StorageResult<()> {
        self.inner.delete_login_challenge(token_hash).await
    }

    async fn create_password_reset(&self, reset: &PasswordReset) -> StorageResult<()> {
        self.inner.create_password_reset(reset).await
    }

    async fn consume_password_reset(
        &self,
        token_hash: &str,
        now: i64,
        password_hash: &str,
        updated_at: &str,
    ) -> StorageResult<Option<String>> {
        self.inner
            .consume_password_reset(token_hash, now, password_hash, updated_at)
            .await
    }

    async fn create_api_token(&self, token: &ApiToken) -> StorageResult<()> {
        self.inner.create_api_token(token).await
    }

    async fn list_api_tokens(&self, user_id: Option<&str>) -> StorageResult<Vec<ApiToken>> {
        self.inner.list_api_tokens(user_id).await
    }

    async fn get_user_by_api_token(
        &self,
        token_hash: &str,
    ) -> StorageResult<Option<(User, ApiToken)>> {
        self.inner.get_user_by_api_token(token_hash).await
    }

    async fn revoke_api_token(&self, id: &str, revoked_at: &str) -> StorageResult<bool> {
        self.inner.revoke_api_token(id, revoked_at).await
    }

    async fn purge_expired_sessions(&self, expires_before: i64) -> StorageResult<usize> {
        self.inner.purge_expired_sessions(expires_before).await
    }

    async fn purge_ended_api_tokens(&self, ended_before: i64) -> StorageResult<usize> {
        self.inner.purge_ended_api_tokens(ended_before).await
    }
}

#[async_trait]
impl RoleRepository for FaultyRepository {
    async fn list_roles(&self) -> StorageResult<Vec<RoleDefinition>> {
        self.inner.list_roles().await
    }

    async fn get_role(&self, slug: &str) -> StorageResult<Option<RoleDefinition>> {
        self.inner.get_role(slug).await
    }

    async fn upsert_role(&self, role: RoleDefinition) -> StorageResult<RoleDefinition> {
        self.inner.upsert_role(role).await
    }

    async fn delete_role(&self, slug: &str) -> StorageResult<bool> {
        self.inner.delete_role(slug).await
    }

    async fn list_role_permissions(&self, role_slug: &str) -> StorageResult<Vec<RolePermission>> {
        self.inner.list_role_permissions(role_slug).await
    }

    async fn get_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<Option<RolePermission>> {
        self.inner.get_role_permission(role_slug, record_type).await
    }

    async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> StorageResult<RolePermission> {
        self.inner.upsert_role_permission(permission).await
    }

    async fn delete_role_permission(
        &self,
        role_slug: &str,
        record_type: &str,
    ) -> StorageResult<bool> {
        self.inner
            .delete_role_permission(role_slug, record_type)
            .await
    }

    async fn export_roles_snapshot(
        &self,
    ) -> StorageResult<Vec<(RoleDefinition, Vec<RolePermission>)>> {
        self.inner.export_roles_snapshot().await
    }

    async fn count_role_uses(&self, role_slug: &str) -> StorageResult<i64> {
        self.inner.count_role_uses(role_slug).await
    }

    async fn apply_roles_bundle(
        &self,
        roles: &[RoleDefinition],
        permissions: &[RolePermission],
        prune_permissions: &[(String, String)],
        prune_roles: &[String],
    ) -> StorageResult<()> {
        self.inner
            .apply_roles_bundle(roles, permissions, prune_permissions, prune_roles)
            .await
    }
}

#[async_trait]
impl SearchRepository for FaultyRepository {
    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> StorageResult<()> {
        if self.switches.fail_upsert_search.load(Ordering::SeqCst) {
            return Err(StorageError::from("injected upsert_search_document fault"));
        }
        self.inner
            .upsert_search_document(id, record_type, scope, locale, title, body)
            .await
    }

    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<SearchScope>,
        locale: Option<&str>,
    ) -> StorageResult<()> {
        self.inner.delete_search_document(id, scope, locale).await
    }

    async fn search_documents(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> StorageResult<Vec<SearchHit>> {
        self.inner
            .search_documents(query, record_type, locale, scope, prefix, limit)
            .await
    }

    async fn list_search_index_entries(&self) -> StorageResult<Vec<StoredSearchEntry>> {
        self.inner.list_search_index_entries().await
    }
}

#[async_trait]
impl WebhookAndFormRepository for FaultyRepository {
    async fn append_audit_event(&self, event: &AuditEvent) -> StorageResult<()> {
        self.inner.append_audit_event(event).await
    }

    async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<AuditEvent>> {
        self.inner.list_audit_events(limit, offset).await
    }

    async fn purge_audit_events(&self, before_unix: i64) -> StorageResult<usize> {
        self.inner.purge_audit_events(before_unix).await
    }

    async fn enqueue_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<i64> {
        self.inner.enqueue_webhook_delivery(delivery).await
    }

    async fn due_webhook_deliveries(
        &self,
        now: i64,
        limit: i64,
    ) -> StorageResult<Vec<WebhookDelivery>> {
        self.inner.due_webhook_deliveries(now, limit).await
    }

    async fn claim_webhook_delivery(
        &self,
        id: i64,
        expected_next_attempt_at: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        self.inner
            .claim_webhook_delivery(id, expected_next_attempt_at, lease_until)
            .await
    }

    async fn save_webhook_delivery(&self, delivery: &WebhookDelivery) -> StorageResult<()> {
        self.inner.save_webhook_delivery(delivery).await
    }

    async fn complete_webhook_delivery(
        &self,
        delivery: &WebhookDelivery,
        expected_lease: i64,
    ) -> StorageResult<bool> {
        self.inner
            .complete_webhook_delivery(delivery, expected_lease)
            .await
    }

    async fn recent_webhook_deliveries(&self, limit: i64) -> StorageResult<Vec<WebhookDelivery>> {
        self.inner.recent_webhook_deliveries(limit).await
    }

    async fn purge_webhook_deliveries(&self, updated_before: i64) -> StorageResult<usize> {
        self.inner.purge_webhook_deliveries(updated_before).await
    }

    async fn create_form_submission(
        &self,
        submission: &FormSubmission,
        outbox: Vec<WebhookDelivery>,
    ) -> StorageResult<()> {
        self.inner.create_form_submission(submission, outbox).await
    }

    async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> StorageResult<Vec<FormSubmission>> {
        self.inner
            .list_form_submissions(form_key, status, limit, offset)
            .await
    }

    async fn count_form_submissions(&self, form_key: &str) -> StorageResult<(usize, usize)> {
        self.inner.count_form_submissions(form_key).await
    }

    async fn set_form_submission_status(
        &self,
        form_key: &str,
        id: &str,
        status: &str,
    ) -> StorageResult<bool> {
        self.inner
            .set_form_submission_status(form_key, id, status)
            .await
    }

    async fn delete_form_submission(&self, form_key: &str, id: &str) -> StorageResult<bool> {
        self.inner.delete_form_submission(form_key, id).await
    }

    async fn get_idempotency_key(
        &self,
        scope_key: &str,
    ) -> StorageResult<Option<IdempotencyRecord>> {
        self.inner.get_idempotency_key(scope_key).await
    }

    async fn store_idempotency_key(&self, record: &IdempotencyRecord) -> StorageResult<()> {
        self.inner.store_idempotency_key(record).await
    }

    async fn claim_idempotency_key(
        &self,
        scope_key: &str,
        request_hash: &str,
        now_unix: i64,
    ) -> StorageResult<IdempotencyClaim> {
        self.inner
            .claim_idempotency_key(scope_key, request_hash, now_unix)
            .await
    }

    async fn release_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
    ) -> StorageResult<()> {
        self.inner
            .release_idempotency_key(scope_key, claim_token)
            .await
    }

    async fn complete_idempotency_key(
        &self,
        scope_key: &str,
        claim_token: &str,
        status_code: u16,
        response_body: &str,
    ) -> StorageResult<()> {
        self.inner
            .complete_idempotency_key(scope_key, claim_token, status_code, response_body)
            .await
    }

    async fn purge_expired_idempotency_keys(
        &self,
        created_before_unix: i64,
    ) -> StorageResult<usize> {
        self.inner
            .purge_expired_idempotency_keys(created_before_unix)
            .await
    }
}

#[async_trait]
impl SourceRepository for FaultyRepository {
    async fn source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        self.inner.source_items(source).await
    }
    async fn missing_source_items(&self, source: &str) -> StorageResult<Vec<SourceItem>> {
        self.inner.missing_source_items(source).await
    }
    async fn acknowledge_source_item(&self, source: &str, record_id: &str) -> StorageResult<bool> {
        self.inner.acknowledge_source_item(source, record_id).await
    }
    async fn save_source_item(&self, source: &str, item: &SourceItem) -> StorageResult<()> {
        self.inner.save_source_item(source, item).await
    }
    async fn claim_source_run(
        &self,
        source: &str,
        owner: &str,
        now: i64,
        lease_until: i64,
    ) -> StorageResult<bool> {
        self.inner
            .claim_source_run(source, owner, now, lease_until)
            .await
    }
    async fn finish_source_run(
        &self,
        source: &str,
        owner: &str,
        finished_at: i64,
        report: &str,
    ) -> StorageResult<bool> {
        self.inner
            .finish_source_run(source, owner, finished_at, report)
            .await
    }
    async fn source_run(&self, source: &str) -> StorageResult<Option<SourceRun>> {
        self.inner.source_run(source).await
    }
    async fn apply_source_update(&self, command: SourceUpdateCommand<'_>) -> StorageResult<()> {
        self.inner.apply_source_update(command).await
    }
}

#[async_trait]
impl MigrationAndMetaRepository for FaultyRepository {
    async fn get_metadata(&self, key: &str) -> StorageResult<Option<String>> {
        self.inner.get_metadata(key).await
    }

    async fn set_schema_checkpoint_if(
        &self,
        expected: Option<&str>,
        hash: &str,
        definition: &str,
        forms: &str,
    ) -> StorageResult<bool> {
        self.inner
            .set_schema_checkpoint_if(expected, hash, definition, forms)
            .await
    }

    async fn set_metadata(&self, key: &str, value: &str) -> StorageResult<()> {
        self.inner.set_metadata(key, value).await
    }

    async fn list_applied_migrations(&self) -> StorageResult<Vec<AppliedMigration>> {
        self.inner.list_applied_migrations().await
    }

    async fn record_migration(&self, migration: &AppliedMigration) -> StorageResult<()> {
        self.inner.record_migration(migration).await
    }

    async fn apply_migration(
        &self,
        migration: &AppliedMigration,
        rewrites: &[MigrationRewrite],
        lock_owner: Option<&str>,
    ) -> StorageResult<bool> {
        if self.switches.fail_apply_migration.load(Ordering::SeqCst) {
            return Err(StorageError::from("injected apply_migration fault"));
        }
        self.inner
            .apply_migration(migration, rewrites, lock_owner)
            .await
    }

    async fn acquire_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool> {
        self.inner
            .acquire_migration_lock(owner, expires_at, now)
            .await
    }

    async fn renew_migration_lock(
        &self,
        owner: &str,
        expires_at: i64,
        now: i64,
    ) -> StorageResult<bool> {
        self.inner
            .renew_migration_lock(owner, expires_at, now)
            .await
    }

    async fn release_migration_lock(&self, owner: &str) -> StorageResult<()> {
        self.inner.release_migration_lock(owner).await
    }

    async fn rewrite_record_snapshots(
        &self,
        id: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
        draft_references: &[RelationReference],
        published_references: &[RelationReference],
    ) -> StorageResult<bool> {
        self.inner
            .rewrite_record_snapshots(
                id,
                expected_revision,
                draft,
                published,
                draft_references,
                published_references,
            )
            .await
    }

    async fn rewrite_translation_snapshots(
        &self,
        record_id: &str,
        locale: &str,
        expected_revision: i64,
        draft: &Value,
        published: Option<&Value>,
    ) -> StorageResult<bool> {
        self.inner
            .rewrite_translation_snapshots(record_id, locale, expected_revision, draft, published)
            .await
    }

    async fn apply_content_bundle(
        &self,
        records: &[ImportBundleRecord],
        prune_ids: &[String],
    ) -> StorageResult<ImportBundleOutcome> {
        if self
            .switches
            .fail_apply_content_bundle
            .load(Ordering::SeqCst)
        {
            return Err(StorageError::from("injected apply_content_bundle fault"));
        }
        self.inner.apply_content_bundle(records, prune_ids).await
    }

    async fn list_record_types(&self) -> StorageResult<Vec<String>> {
        self.inner.list_record_types().await
    }

    async fn list_slug_claims(&self) -> StorageResult<Vec<StoredSlugClaim>> {
        self.inner.list_slug_claims().await
    }

    async fn verify_store_snapshot(&self) -> StorageResult<storage::StoreVerificationSnapshot> {
        self.inner.verify_store_snapshot().await
    }
}

fn test_schema_yaml() -> &'static str {
    r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation: { mode: fields }
    fields:
      title: { type: text, required: true, localized: true, searchable: true }
      slug: { type: slug, required: true, localized: true }
      body: { type: textarea, localized: true, searchable: true }
"#
}

/// FI-01: When an in-flight `Idempotency-Key` expires past its TTL and a second worker
/// reclaims it with a new fencing token, the superseded worker's `create` and `publish`
/// transactions MUST abort with `IdempotencyFenced` and roll back records, audit rows,
/// and slug claims completely.
#[tokio::test]
async fn fi01_idempotency_fencing_under_ttl_expiry_race_rolls_back_stale_worker() -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let service = ContentService::new(Arc::clone(&registry), Arc::clone(&repo));

    let scope = "actor-race:POST:/api/v1/content/articles:key-race-1";
    let req_hash = "sha256:race-payload";
    let now = 1_700_000_000;

    let stale_token = match repo.claim_idempotency_key(scope, req_hash, now).await? {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => return Err(format!("expected Acquired for worker A, got {other:?}").into()),
    };
    let winner_token = match repo
        .claim_idempotency_key(scope, req_hash, now + IDEMPOTENCY_IN_PROGRESS_TTL_SECS + 1)
        .await?
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => return Err(format!("expected Acquired for worker B, got {other:?}").into()),
    };
    assert_ne!(stale_token, winner_token);

    // Stale worker A attempts create_draft_audited_idempotent with its expired token.
    let audit_a = service.build_audit_event(
        Some("actor-race"),
        "worker_a",
        "create",
        "articles",
        "",
        json!({ "revision": 1 }),
    )?;
    let stale_idem = IdempotencyComplete {
        scope_key: scope.into(),
        claim_token: stale_token.clone(),
        status_code: 201,
        response_body: String::new(),
        pending_publish: false,
    };
    let res_a = service
        .create_draft_audited_idempotent(
            "articles",
            json!({ "title": "Stale Create", "slug": "race-slug", "body": "stale" }),
            None,
            None,
            Some("actor-race".into()),
            &audit_a,
            Some(&stale_idem),
        )
        .await;
    assert!(
        matches!(res_a, Err(ApplicationError::IdempotencyFenced)),
        "stale worker must receive ApplicationError::IdempotencyFenced, got {res_a:?}"
    );
    assert!(repo.list("articles", 100, 0).await?.is_empty());
    assert!(repo.list_audit_events(100, 0).await?.is_empty());
    assert!(repo.list_slug_claims().await?.is_empty());

    // Stale worker releasing its expired token must NOT clear winner B's active slot.
    repo.release_idempotency_key(scope, &stale_token).await?;

    // Winning worker B succeeds cleanly, claiming the slug and writing 1 audit row.
    let audit_b = service.build_audit_event(
        Some("actor-race"),
        "worker_b",
        "create",
        "articles",
        "",
        json!({ "revision": 1 }),
    )?;
    let winner_idem = IdempotencyComplete {
        scope_key: scope.into(),
        claim_token: winner_token,
        status_code: 201,
        response_body: String::new(),
        pending_publish: false,
    };
    let created = service
        .create_draft_audited_idempotent(
            "articles",
            json!({ "title": "Winner Create", "slug": "race-slug", "body": "winner" }),
            None,
            None,
            Some("actor-race".into()),
            &audit_b,
            Some(&winner_idem),
        )
        .await?;
    assert_eq!(repo.list("articles", 100, 0).await?.len(), 1);
    assert_eq!(repo.list_audit_events(100, 0).await?.len(), 1);

    // Same fencing protection on publish_audited_idempotent.
    let pub_scope = format!(
        "actor-race:POST:/api/v1/content/articles/{}/publish:k1",
        created.id
    );
    let pub_stale = match repo
        .claim_idempotency_key(&pub_scope, "sha256:pub", now)
        .await?
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => return Err(format!("expected Acquired, got {other:?}").into()),
    };
    let pub_winner = match repo
        .claim_idempotency_key(
            &pub_scope,
            "sha256:pub",
            now + IDEMPOTENCY_IN_PROGRESS_TTL_SECS + 1,
        )
        .await?
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => return Err(format!("expected Acquired, got {other:?}").into()),
    };
    let pub_audit_a = service.build_audit_event(
        Some("actor-race"),
        "worker_a",
        "publish",
        "articles",
        &created.id,
        json!({}),
    )?;
    let pub_res_a = service
        .publish_audited_idempotent(
            &created.id,
            &pub_audit_a,
            Some(&IdempotencyComplete {
                scope_key: pub_scope.clone(),
                claim_token: pub_stale,
                status_code: 200,
                response_body: r#"{"published":true}"#.into(),
                pending_publish: false,
            }),
        )
        .await;
    assert!(matches!(
        pub_res_a,
        Err(ApplicationError::IdempotencyFenced)
    ));
    assert!(repo.read_published(&created.id).await?.is_none());

    let pub_audit_b = service.build_audit_event(
        Some("actor-race"),
        "worker_b",
        "publish",
        "articles",
        &created.id,
        json!({}),
    )?;
    assert!(
        service
            .publish_audited_idempotent(
                &created.id,
                &pub_audit_b,
                Some(&IdempotencyComplete {
                    scope_key: pub_scope,
                    claim_token: pub_winner,
                    status_code: 200,
                    response_body: r#"{"published":true}"#.into(),
                    pending_publish: false,
                }),
            )
            .await?
    );
    let report = service.verify_store().await?;
    assert!(
        report.is_ok(),
        "store must verify clean: {:?}",
        report.issues
    );
    Ok(())
}

/// FI-02: A superseded migration runner cannot renew its lease and cannot commit
/// `apply_migration(..., Some(owner))`; all rewrites, slug claims, FTS entries, and
/// `schema_migrations` roll back cleanly.
#[tokio::test]
async fn fi02_migration_lock_fencing_rolls_back_superseded_runner_and_preserves_integrity() -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let service = ContentService::new(Arc::clone(&registry), Arc::clone(&repo));

    let rec = service
        .create_draft(
            "articles",
            json!({ "title": "Before Lock Loss", "slug": "before-lock", "body": "originaltoken" }),
        )
        .await?;
    assert!(service.publish(&rec.id).await?);

    // Runner A acquires lock, renews once, then expires and Runner B takes over.
    assert!(repo.acquire_migration_lock("runner-a", 200, 100).await?);
    assert!(repo.renew_migration_lock("runner-a", 300, 150).await?);
    assert!(repo.acquire_migration_lock("runner-b", 600, 300).await?);
    assert!(
        !repo.renew_migration_lock("runner-a", 700, 310).await?,
        "superseded runner must not renew lock"
    );

    let migration = AppliedMigration {
        id: "0001_fenced_mig".into(),
        checksum: "sha256:fenced".into(),
        applied_at: "1700000310".into(),
    };
    let migrated_data =
        json!({ "title": "After Migration", "slug": "after-lock", "body": "migratedtoken" });
    let mut migrated_record = rec.clone();
    migrated_record.data = migrated_data.clone();
    let migrated_search_entries = application::expected_search_entries_for_record(
        &registry,
        &migrated_record,
        Some(&migrated_record),
        &[],
    );
    let rewrites = vec![
        MigrationRewrite::Record {
            id: rec.id.clone(),
            expected_revision: rec.revision,
            expected_published: Some(rec.revision),
            draft: migrated_data.clone(),
            published: Some(migrated_data.clone()),
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: application::extract_slug_claims(
                &registry,
                "articles",
                &migrated_data,
                ClaimScope::Record,
                ClaimSource::Draft,
                rec.locale.as_deref(),
            ),
            published_claims: application::extract_slug_claims(
                &registry,
                "articles",
                &migrated_data,
                ClaimScope::Record,
                ClaimSource::Published,
                rec.locale.as_deref(),
            ),
        },
        MigrationRewrite::ReplaceSearch {
            record_id: rec.id.clone(),
            entries: migrated_search_entries,
        },
    ];

    let err = repo
        .apply_migration(&migration, &rewrites, Some("runner-a"))
        .await;
    assert!(
        matches!(err, Err(StorageError::MigrationLockLost(ref owner)) if owner == "runner-a"),
        "expected MigrationLockLost for runner-a, got {err:?}"
    );
    assert!(repo.list_applied_migrations().await?.is_empty());
    let still_original = repo.read(&rec.id).await?.ok_or("record missing")?;
    assert_eq!(still_original.data["slug"], "before-lock");
    assert!(repo
        .search_documents(
            "migratedtoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10
        )
        .await?
        .is_empty());
    assert!(
        service.verify_store().await?.is_ok(),
        "store must remain clean after fenced migration rollback"
    );

    // Runner B commits cleanly with its active lock.
    assert!(
        repo.apply_migration(&migration, &rewrites, Some("runner-b"))
            .await?
    );
    repo.release_migration_lock("runner-b").await?;
    let report = service.verify_store().await?;
    assert!(
        report.is_ok(),
        "store must verify clean after winning runner commits: {:?}",
        report.issues
    );
    Ok(())
}

/// FI-03: An injected failure in the derived search index (`upsert_search_document`) leaves
/// primary data and audit intact, is detected by `verify_store()` as `SearchIndex` drift,
/// and is fully healed by `reindex_search()`.
#[tokio::test]
async fn fi03_injected_search_index_failure_is_detected_by_verify_store_and_recovered_by_reindex(
) -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let inner: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let (faulty, switches) = FaultyRepository::new(inner);
    let service = ContentService::new(Arc::clone(&registry), faulty as Arc<dyn Repository>);

    switches.fail_upsert_search.store(true, Ordering::SeqCst);
    let audit_create = service.build_audit_event(
        Some("u1"),
        "editor",
        "create",
        "articles",
        "",
        json!({ "revision": 1 }),
    )?;
    let rec = service
        .create_draft_audited(
            "articles",
            json!({ "title": "Resilient Search", "slug": "resilient-search", "body": "findmetoken" }),
            None,
            None,
            Some("u1".into()),
            &audit_create,
        )
        .await?;
    let audit_pub = service.build_audit_event(
        Some("u1"),
        "editor",
        "publish",
        "articles",
        &rec.id,
        json!({}),
    )?;
    assert!(service.publish_audited(&rec.id, &audit_pub).await?);

    // Verify detects the exact missing search index entries.
    let report_before = service.verify_store().await?;
    assert!(!report_before.is_ok());
    assert!(
        report_before
            .issues
            .iter()
            .all(|issue| issue.category == VerificationCategory::Search),
        "only derived Search drift should appear: {:?}",
        report_before.issues
    );

    // Recover once search writes succeed again.
    switches.fail_upsert_search.store(false, Ordering::SeqCst);
    service.reindex_search().await?;
    let report_after = service.verify_store().await?;
    assert!(
        report_after.is_ok(),
        "reindex_search must heal derived search drift: {:?}",
        report_after.issues
    );
    let hits = service
        .search(
            "findmetoken",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            10,
        )
        .await?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, rec.id);
    Ok(())
}

/// FI-04: Injected faults on `publish_record` and `apply_content_bundle` propagate cleanly
/// without leaving partial publication state, webhook outbox entries, or audit events.
#[tokio::test]
async fn fi04_injected_storage_fault_during_publish_and_bundle_import_preserves_store_consistency(
) -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let inner: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let (faulty, switches) = FaultyRepository::new(Arc::clone(&inner));
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&faulty) as Arc<dyn Repository>,
    );

    let audit_create = service.build_audit_event(
        Some("u1"),
        "editor",
        "create",
        "articles",
        "",
        json!({ "revision": 1 }),
    )?;
    let rec = service
        .create_draft_audited(
            "articles",
            json!({ "title": "Fault Target", "slug": "fault-target", "body": "clean" }),
            None,
            None,
            Some("u1".into()),
            &audit_create,
        )
        .await?;

    switches.fail_publish_record.store(true, Ordering::SeqCst);
    let audit_pub = service.build_audit_event(
        Some("u1"),
        "editor",
        "publish",
        "articles",
        &rec.id,
        json!({}),
    )?;
    let pub_err = service.publish_audited(&rec.id, &audit_pub).await;
    assert!(matches!(pub_err, Err(ApplicationError::Storage(_))));
    assert!(inner.read_published(&rec.id).await?.is_none());
    assert_eq!(
        inner.list_audit_events(100, 0).await?.len(),
        1,
        "failed publish must not persist a publish audit event"
    );

    switches
        .fail_apply_content_bundle
        .store(true, Ordering::SeqCst);
    let bundle_err = faulty
        .apply_content_bundle(
            &[ImportBundleRecord {
                id: "imp-1".into(),
                record_type: "articles".into(),
                locale: None,
                draft_data: json!({ "title": "Imported", "slug": "imported", "body": "x" }),
                draft_references: Vec::new(),
                draft_claims: Vec::new(),
                published: true,
                published_data: None,
                published_references: Vec::new(),
                published_claims: Vec::new(),
                translations: Vec::new(),
                singleton: false,
                hierarchy_field: None,
            }],
            &[],
        )
        .await;
    assert!(matches!(bundle_err, Err(StorageError::Backend(_))));
    assert!(inner.read("imp-1").await?.is_none());

    switches.fail_publish_record.store(false, Ordering::SeqCst);
    switches
        .fail_apply_content_bundle
        .store(false, Ordering::SeqCst);
    let report = service.verify_store().await?;
    assert!(
        report.is_ok(),
        "store must remain clean: {:?}",
        report.issues
    );
    Ok(())
}

/// FI-05: Concurrent readers taking `published_manifest_snapshot` while parallel writers
/// update and publish records and translations always observe an internally consistent snapshot.
#[tokio::test]
async fn fi05_concurrent_manifest_snapshots_stay_consistent_under_parallel_publishes() -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));

    let mut ids = Vec::new();
    for idx in 0..6 {
        let rec = service
            .create_draft(
                "articles",
                json!({
                    "title": format!("Seed {idx} v0"),
                    "slug": format!("seed-{idx}"),
                    "body": "v0"
                }),
            )
            .await?;
        assert!(service.publish(&rec.id).await?);
        service
            .save_translation(
                &rec.id,
                "pl",
                json!({
                    "title": format!("Ziarno {idx} v0"),
                    "slug": format!("ziarno-{idx}"),
                    "body": "v0"
                }),
            )
            .await?;
        assert!(service.publish_translation(&rec.id, "pl").await?);
        ids.push(rec.id);
    }

    let done = Arc::new(AtomicBool::new(false));
    let writer_svc = Arc::clone(&service);
    let writer_ids = ids.clone();
    let writer_done = Arc::clone(&done);
    let writer = tokio::spawn(async move {
        for round in 1..=12 {
            for (idx, id) in writer_ids.iter().enumerate() {
                writer_svc
                    .update_draft(
                        id,
                        json!({
                            "title": format!("Seed {idx} v{round}"),
                            "slug": format!("seed-{idx}"),
                            "body": format!("v{round}")
                        }),
                    )
                    .await?;
                writer_svc.publish(id).await?;
                writer_svc
                    .save_translation(
                        id,
                        "pl",
                        json!({
                            "title": format!("Ziarno {idx} v{round}"),
                            "slug": format!("ziarno-{idx}"),
                            "body": format!("v{round}")
                        }),
                    )
                    .await?;
                writer_svc.publish_translation(id, "pl").await?;
            }
        }
        writer_done.store(true, Ordering::SeqCst);
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    });

    let mut snapshots_checked = 0_usize;
    let types = vec!["articles".to_string()];
    while !done.load(Ordering::SeqCst) || snapshots_checked < 10 {
        let snap = repo.published_manifest_snapshot(&types).await?;
        assert_eq!(snap.records.len(), ids.len());
        let snap_ids: std::collections::BTreeSet<&str> =
            snap.records.iter().map(|r| r.draft.id.as_str()).collect();
        for row in &snap.records {
            let published = row
                .published
                .as_ref()
                .ok_or("every seeded record must have a published snapshot")?;
            assert_eq!(
                row.draft.revision, row.publication.draft_revision,
                "draft revision must equal publication metadata inside snapshot"
            );
            assert_ne!(
                row.publication.status,
                storage::PublicationStatus::Draft,
                "published snapshot row must carry Published or Changed status"
            );
            assert!(
                row.draft.revision >= published.revision,
                "draft revision must never lag behind published revision"
            );
            // Title version suffix and body must agree (no torn field read).
            let title = published.data["title"].as_str().ok_or("missing title")?;
            let body = published.data["body"].as_str().ok_or("missing body")?;
            assert!(
                title.ends_with(body),
                "torn snapshot detected: title='{title}' body='{body}'"
            );
        }
        for (record_id, translations) in &snap.translations {
            assert!(
                snap_ids.contains(record_id.as_str()),
                "translation belongs to record not in snapshot"
            );
            for tr in translations {
                if let Some(pub_data) = &tr.published_data {
                    let title = pub_data["title"].as_str().ok_or("missing pl title")?;
                    let body = pub_data["body"].as_str().ok_or("missing pl body")?;
                    assert!(
                        title.ends_with(body),
                        "torn translation snapshot detected: title='{title}' body='{body}'"
                    );
                }
            }
        }
        snapshots_checked += 1;
        tokio::task::yield_now().await;
    }

    writer.await??;
    assert!(snapshots_checked >= 10);
    let report = service.verify_store().await?;
    assert!(
        report.is_ok(),
        "store must verify clean after concurrency test: {:?}",
        report.issues
    );
    Ok(())
}

/// FI-06: An injected storage failure during `apply_migration` (`fail_apply_migration`)
/// leaves records, slug claims, full-text search, and `schema_migrations` completely
/// untouched, and a subsequent retry after recovery commits cleanly and passes `verify_store()`.
#[tokio::test]
async fn fi06_injected_migration_storage_fault_preserves_store_consistency_and_allows_retry() -> Res
{
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let inner: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let (faulty, switches) = FaultyRepository::new(Arc::clone(&inner));
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&faulty) as Arc<dyn Repository>,
    );

    let rec = service
        .create_draft(
            "articles",
            json!({ "title": "Before Fault", "slug": "before-fault", "body": "beforetoken" }),
        )
        .await?;
    assert!(service.publish(&rec.id).await?);

    let migration = AppliedMigration {
        id: "0001_fault_retry".into(),
        checksum: "sha256:faultretry".into(),
        applied_at: "1700000400".into(),
    };
    let migrated_data =
        json!({ "title": "After Retry", "slug": "after-retry", "body": "aftertoken" });
    let mut migrated_record = rec.clone();
    migrated_record.data = migrated_data.clone();
    let migrated_search = application::expected_search_entries_for_record(
        &registry,
        &migrated_record,
        Some(&migrated_record),
        &[],
    );
    let rewrites = vec![
        MigrationRewrite::Record {
            id: rec.id.clone(),
            expected_revision: rec.revision,
            expected_published: Some(rec.revision),
            draft: migrated_data.clone(),
            published: Some(migrated_data.clone()),
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: application::extract_slug_claims(
                &registry,
                "articles",
                &migrated_data,
                ClaimScope::Record,
                ClaimSource::Draft,
                rec.locale.as_deref(),
            ),
            published_claims: application::extract_slug_claims(
                &registry,
                "articles",
                &migrated_data,
                ClaimScope::Record,
                ClaimSource::Published,
                rec.locale.as_deref(),
            ),
        },
        MigrationRewrite::ReplaceSearch {
            record_id: rec.id.clone(),
            entries: migrated_search,
        },
    ];

    assert!(faulty.acquire_migration_lock("runner-fi", 600, 100).await?);
    switches.fail_apply_migration.store(true, Ordering::SeqCst);
    let err = faulty
        .apply_migration(&migration, &rewrites, Some("runner-fi"))
        .await;
    assert!(
        matches!(err, Err(StorageError::Backend(_))),
        "expected injected Backend fault, got {err:?}"
    );
    assert!(inner.list_applied_migrations().await?.is_empty());
    assert_eq!(
        inner.read(&rec.id).await?.ok_or("missing record")?.data["slug"],
        "before-fault"
    );
    assert!(service.verify_store().await?.is_ok());

    // Clear the fault and retry: the migration must commit cleanly and pass verification.
    switches.fail_apply_migration.store(false, Ordering::SeqCst);
    assert!(
        faulty
            .apply_migration(&migration, &rewrites, Some("runner-fi"))
            .await?
    );
    faulty.release_migration_lock("runner-fi").await?;

    assert_eq!(inner.list_applied_migrations().await?.len(), 1);
    assert_eq!(
        inner.read(&rec.id).await?.ok_or("missing record")?.data["slug"],
        "after-retry"
    );
    let report = service.verify_store().await?;
    assert!(
        report.is_ok(),
        "store must verify clean after recovered migration: {:?}",
        report.issues
    );
    Ok(())
}

/// Epic 7 (`seder-4os.5`): resolving 100 localized published records and their referenced
/// media uses a constant number of storage queries rather than O(N) per-record queries.
#[tokio::test]
async fn epic7_batch_localization_and_media_use_constant_queries_for_100_records() -> Res {
    let schema_yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: { type: text, required: true, localized: true }
      slug: { type: slug, uses: title, localized: true }
      cover: { type: image }
"#;
    let registry = Arc::new(Registry::from_yaml(schema_yaml)?);
    let inner: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    let (faulty, switches) = FaultyRepository::new(Arc::clone(&inner));
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&faulty) as Arc<dyn Repository>,
    );

    let media = inner
        .create(&storage::CreateRecord {
            record_type: schema::MEDIA_TYPE.into(),
            data: json!({
                "filename": "hero.jpg",
                "mime": "image/jpeg",
                "bytes": 1024,
                "width": 800,
                "height": 600,
            }),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await?;
    assert!(inner.publish(&media.id).await?);

    let mut article_ids = Vec::with_capacity(100);
    for i in 0..100usize {
        let rec = service
            .create_draft(
                "articles",
                json!({
                    "title": format!("Article {i}"),
                    "slug": format!("article-{i}"),
                    "cover": media.id,
                }),
            )
            .await?;
        assert!(service.publish(&rec.id).await?);
        service
            .save_translation(
                &rec.id,
                "pl",
                json!({
                    "title": format!("Artykuł {i}"),
                    "slug": format!("artykul-{i}"),
                }),
            )
            .await?;
        assert!(service.publish_translation(&rec.id, "pl").await?);
        article_ids.push(rec.id);
    }

    // Reset counter right before resolving all 100 localized records + referenced media.
    switches.read_calls.store(0, Ordering::SeqCst);
    let batch = service
        .public_record_views_localized_batch(&article_ids, Some("pl"))
        .await?;
    assert_eq!(batch.len(), 100);
    for id in &article_ids {
        assert!(batch[id].record.data["title"]
            .as_str()
            .unwrap()
            .starts_with("Artykuł "));
    }
    let media_inputs: Vec<(String, Value)> = article_ids
        .iter()
        .map(|id| ("articles".to_owned(), batch[id].record.data.clone()))
        .collect();
    let media_maps = service
        .referenced_media_batch(&media_inputs, application::RenderMode::Published)
        .await?;
    assert_eq!(media_maps.len(), 100);
    assert!(media_maps.iter().all(|m| m.contains_key(&media.id)));

    let total_reads = switches.read_calls.load(Ordering::SeqCst);
    assert!(
        total_reads <= 6,
        "100 localized records + media batch must issue O(1) storage read calls, got {total_reads}"
    );
    Ok(())
}

/// ADR 0101: the rebuild runs while the server answers requests, so it prunes only rows that
/// existed when it started, never one written while it was reading.
#[tokio::test]
async fn reindex_keeps_a_search_row_written_while_it_runs() -> Res {
    let registry = Arc::new(Registry::from_yaml(test_schema_yaml())?);
    let inner: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await?);
    inner
        .upsert_search_document("gone", "articles", SearchScope::Draft, "en", "Orphan", "")
        .await?;
    let (faulty, switches) = FaultyRepository::new(Arc::clone(&inner));
    let service = ContentService::new(registry, faulty as Arc<dyn Repository>);

    switches
        .write_search_row_during_scan
        .store(true, Ordering::SeqCst);
    service.reindex_search().await?;

    let ids: Vec<String> = inner
        .list_search_index_entries()
        .await?
        .into_iter()
        .map(|entry| entry.record_id)
        .collect();
    assert_eq!(ids, ["written-meanwhile"]);
    Ok(())
}
