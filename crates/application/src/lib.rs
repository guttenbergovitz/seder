pub mod ai;
pub mod embed;
pub mod geocode;
pub mod localisation;
pub mod mailer;
pub mod media;
pub mod policy;
pub mod query;
pub mod s3;
pub mod webhooks;

pub use localisation::{LocaleAlternate, LocaleCompleteness};
pub use policy::TypePolicy;

use media::{MediaKind, MediaStore};
use minijinja::Environment;
use query::{Direction, PublishedQuery};
use schema::{
    fallback, seo,
    validate::{validate, FieldError, MAX_COLLECTION_ITEMS},
    value::{is_valid_web_url, normalise_datetime, slugify},
    BlockVariant, Field, FieldMap, Registry, MEDIA_FILE_FIELDS, MEDIA_TYPE, TAXONOMY_PARENT,
};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    fmt,
    sync::Arc,
};
pub use storage::{
    AccessScope, Action, ApiToken, AuditEvent, AuthError, FieldAccess, FormSubmission, Publication,
    PublicationStatus, RecordRevision, RecordTranslation, RevisionConflict, Role, RoleDefinition,
    RolePermission, Schedule, ScheduleChange, SearchHit, SearchScope, Session, User,
};

/// Enriched full-text search hit returned by `ContentService::search` (ADR 0019).
#[derive(Debug, Clone)]
pub struct SearchResult {
    pub id: String,
    pub record_type: String,
    pub locale: Option<String>,
    pub title: String,
    pub slug: Option<String>,
    pub rank: f64,
    pub snippet: Option<String>,
}
use storage::{
    CreateRecord, HierarchyCycle, HierarchyParent, InboundReference, InvalidReference, Record,
    RelationReference, Repository, UpdateRecord,
};

#[derive(Debug)]
pub enum ApplicationError {
    Validation(Vec<FieldError>),
    PublicationConflict,
    RevisionConflict { expected: i64, actual: i64 },
    ScheduleConflict,
    InvalidSchedule(&'static str),
    InvalidRelation(String),
    RecordReferenced(InboundReference),
    InvalidQuery(String),
    NotFound(String),
    Storage(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for ApplicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(errors) => write!(formatter, "record validation failed: {errors:?}"),
            Self::PublicationConflict => formatter.write_str("The draft changed before it could be published. Review the current draft and try again."),
            Self::RevisionConflict { .. } => formatter.write_str("This record was modified by another editor while you were working. Reload and review the latest version before saving again."),
            Self::ScheduleConflict => formatter.write_str("The draft or its schedule changed. Review the current state and try again."),
            Self::InvalidSchedule(message) => formatter.write_str(message),
            Self::InvalidRelation(message) => formatter.write_str(message),
            Self::RecordReferenced(reference) => reference.fmt(formatter),
            Self::InvalidQuery(message) => formatter.write_str(message),
            Self::NotFound(message) => formatter.write_str(message),
            Self::Storage(error) => write!(formatter, "storage operation failed: {error}"),
        }
    }
}

impl Error for ApplicationError {}

pub fn publication_clock() -> Result<i64, Box<dyn Error + Send + Sync>> {
    Ok(i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
    )?)
}

pub struct ContentService {
    registry: Arc<Registry>,
    repository: Arc<dyn Repository>,
    media: Option<MediaStore>,
}

/// A media original ready for delivery.
pub struct MediaOriginal {
    pub bytes: Vec<u8>,
    pub kind: MediaKind,
    pub filename: String,
}

/// A stored snapshot with effective scalar values and their provenance.
pub struct ResolvedRecord {
    pub record: Record,
    pub derived_fields: Vec<String>,
    pub seo_overridden_fields: Vec<&'static str>,
    pub requested_locale: Option<String>,
    pub resolved_locale: Option<String>,
    pub field_locales: BTreeMap<String, String>,
    pub alternates: Vec<LocaleAlternate>,
    pub constants: BTreeMap<String, Value>,
}

/// A record offered to an editor who is choosing a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOption {
    pub id: String,
    pub label: String,
    /// The original's MIME type, for media records.
    pub mime: Option<String>,
}

const MAX_OPTION_SCAN: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Draft,
    Published,
}

impl ContentService {
    pub fn new(registry: Arc<Registry>, repository: Arc<dyn Repository>) -> Self {
        Self {
            registry,
            repository,
            media: None,
        }
    }

    /// Rebuilds the content service for a new registry over the same stores.
    pub fn with_registry(&self, registry: Arc<Registry>) -> Self {
        Self {
            registry,
            repository: self.repository.clone(),
            media: self.media.clone(),
        }
    }

    /// Enables uploads and original delivery from local storage.
    pub fn with_media_store(mut self, store: MediaStore) -> Self {
        self.media = Some(store);
        self
    }

    pub fn repository(&self) -> &Arc<dyn Repository> {
        &self.repository
    }

    pub fn media_store(&self) -> Option<&MediaStore> {
        self.media.as_ref()
    }

    /// Stores an uploaded original and publishes its media record (ADR 0049).
    pub async fn upload_media(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<Record, ApplicationError> {
        let store = self.media.as_ref().ok_or_else(|| {
            upload_error("Media uploads are not configured on this server.".to_string())
        })?;
        if bytes.is_empty() {
            return Err(upload_error("Choose a file to upload.".to_string()));
        }
        if bytes.len() > store.max_bytes() {
            return Err(upload_error(format!(
                "The file is larger than the {} MiB limit.",
                store.max_bytes() / (1024 * 1024)
            )));
        }
        let kind = MediaKind::sniff(bytes).ok_or_else(|| {
            upload_error("Upload a JPEG, PNG, GIF, WebP, AVIF, SVG or PDF file.".to_string())
        })?;
        let filename = media::clean_filename(filename);
        let title = filename
            .rsplit_once('.')
            .map_or(filename.as_str(), |(stem, _)| stem)
            .trim();
        let mut data = serde_json::json!({
            "title": if title.is_empty() { filename.as_str() } else { title },
            "filename": filename,
            "mime": kind.mime,
            "bytes": bytes.len(),
        });
        if let Some((width, height)) = media::dimensions(kind, bytes) {
            data["width"] = width.into();
            data["height"] = height.into();
        }
        let record = self
            .insert_draft(MEDIA_TYPE, data, None, None, None)
            .await?;
        if let Err(error) = store.write(&record.id, kind, bytes).await {
            // Without its original the record is useless; remove it again.
            let _ = self.repository.delete(&record.id).await;
            return Err(ApplicationError::Storage(Box::new(error)));
        }
        self.repository
            .publish(&record.id)
            .await
            .map_err(ApplicationError::Storage)?;
        Ok(record)
    }

    /// A preset derivative of a media record's image, through Murklet
    /// (ADR 0052). `None` when the record, preset or format does not exist;
    /// with `published_only`, also while the record is unpublished.
    pub async fn media_variant(
        &self,
        id: &str,
        preset: &str,
        extension: &str,
        published_only: bool,
        headers: &axum::http::HeaderMap,
    ) -> Result<Option<axum::response::Response>, ApplicationError> {
        let Some(store) = &self.media else {
            return Ok(None);
        };
        let record = if published_only {
            self.public_record(id).await?
        } else {
            self.preview(id).await?
        };
        let Some(record) = record.filter(|record| record.record_type == MEDIA_TYPE) else {
            return Ok(None);
        };
        let Some(kind) = record.data["mime"].as_str().and_then(MediaKind::from_mime) else {
            return Ok(None);
        };
        let framing = media::Framing::from_data(&record.data);
        Ok(store
            .variant(&record.id, kind, preset, extension, framing, headers)
            .await)
    }

    /// The stored original for a media record; with `published_only`, only
    /// while the record is published.
    pub async fn media_original(
        &self,
        id: &str,
        published_only: bool,
    ) -> Result<Option<MediaOriginal>, ApplicationError> {
        let Some(store) = &self.media else {
            return Ok(None);
        };
        let record = if published_only {
            self.public_record(id).await?
        } else {
            self.preview(id).await?
        };
        let Some(record) = record.filter(|record| record.record_type == MEDIA_TYPE) else {
            return Ok(None);
        };
        let Some(kind) = record.data["mime"].as_str().and_then(MediaKind::from_mime) else {
            return Ok(None);
        };
        match store.read(&record.id, kind).await {
            Ok(bytes) => Ok(Some(MediaOriginal {
                bytes,
                kind,
                filename: record.data["filename"]
                    .as_str()
                    .unwrap_or("upload")
                    .to_string(),
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ApplicationError::Storage(Box::new(error))),
        }
    }

    pub async fn create_draft(
        &self,
        record_type: &str,
        data: Value,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_by(record_type, data, None, None, None)
            .await
    }

    pub async fn create_draft_by(
        &self,
        record_type: &str,
        data: Value,
        created_by: Option<String>,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_by(record_type, data, None, None, created_by)
            .await
    }

    pub async fn create_draft_localized(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_by(record_type, data, locale, base_id, None)
            .await
    }

    pub async fn create_draft_localized_by(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
    ) -> Result<Record, ApplicationError> {
        if self.registry.singletons.contains_key(record_type)
            && (locale.is_some() || base_id.is_some())
        {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: "singleton records do not yet support localisation".to_string(),
            }]));
        }
        if self.registry.components.contains_key(record_type)
            && (locale.is_some() || base_id.is_some())
        {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: "component records use shared values until localisation is configured"
                    .to_string(),
            }]));
        }
        if record_type == MEDIA_TYPE {
            return Err(upload_error(
                "Create media by uploading a file.".to_string(),
            ));
        }
        self.insert_draft(record_type, data, locale, base_id, created_by)
            .await
    }

    async fn insert_draft(
        &self,
        record_type: &str,
        mut data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
    ) -> Result<Record, ApplicationError> {
        let generated_slugs = self.missing_slug_fields(record_type, &data);
        self.prepare_record(record_type, &mut data);
        self.disambiguate_generated_slugs(
            record_type,
            &mut data,
            locale.as_deref(),
            None,
            &generated_slugs,
        )
        .await?;
        let references = self.validate_shape(record_type, &data)?;
        self.check_image_references(record_type, &data).await?;
        self.check_slug_uniqueness(record_type, &data, locale.as_deref(), None)
            .await?;
        let record = self
            .repository
            .create_checked(
                &CreateRecord {
                    record_type: record_type.to_string(),
                    data,
                    locale,
                    base_id,
                    created_by,
                },
                references,
                self.registry.singletons.contains_key(record_type),
            )
            .await
            .map_err(record_write_error)?;
        self.index_record(&record, SearchScope::Draft).await;
        Ok(record)
    }

    pub(crate) fn base_search_locale<'a>(&'a self, record: &'a Record) -> &'a str {
        let Some(locales) = self.registry.locales.as_ref() else {
            return "";
        };
        let Some(definition) = self.registry.get_type(&record.record_type) else {
            return "";
        };
        if definition.localisation_policy().mode == schema::localisation::LocalisationMode::Shared {
            ""
        } else {
            record.locale.as_deref().unwrap_or(locales.default.as_str())
        }
    }

    pub(crate) async fn index_record(&self, record: &Record, scope: SearchScope) {
        let Some(definition) = self.registry.get_type(&record.record_type) else {
            return;
        };
        let locale = self.base_search_locale(record);
        let (title, body) = schema::search::extract_searchable_document(definition, &record.data);
        if let Err(error) = self
            .repository
            .upsert_search_document(
                &record.id,
                &record.record_type,
                scope,
                locale,
                &title,
                &body,
            )
            .await
        {
            eprintln!("search index update failed for {}: {error}", record.id);
        }
    }

    pub(crate) async fn index_translation(
        &self,
        base_record: &Record,
        locale: &str,
        translation_data: &Value,
        scope: SearchScope,
    ) {
        let Some(definition) = self.registry.get_type(&base_record.record_type) else {
            return;
        };
        let effective = if definition.localisation_policy().mode
            == schema::localisation::LocalisationMode::Fields
        {
            let mut merged = base_record.data.as_object().cloned().unwrap_or_default();
            if let Some(overlay) = translation_data.as_object() {
                for (key, value) in overlay {
                    merged.insert(key.clone(), value.clone());
                }
            }
            Value::Object(merged)
        } else {
            translation_data.clone()
        };
        let (title, body) = schema::search::extract_searchable_document(definition, &effective);
        if let Err(error) = self
            .repository
            .upsert_search_document(
                &base_record.id,
                &base_record.record_type,
                scope,
                locale,
                &title,
                &body,
            )
            .await
        {
            eprintln!(
                "search index update failed for {} ({locale}): {error}",
                base_record.id
            );
        }
    }

    /// Rebuilds the full-text search index for all existing drafts, published snapshots,
    /// and persisted locale translations (`record_translations`).
    pub async fn reindex_search(&self) -> Result<usize, ApplicationError> {
        let mut count = 0usize;
        for (key, _) in self.registry.all_types() {
            let drafts = self
                .repository
                .list(key, 10_000, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            for record in &drafts {
                self.index_record(record, SearchScope::Draft).await;
                count += 1;
                if let Ok(translations) = self.repository.list_translations(&record.id).await {
                    for translation in &translations {
                        self.index_translation(
                            record,
                            &translation.locale,
                            &translation.data,
                            SearchScope::Draft,
                        )
                        .await;
                        count += 1;
                        if let Some(published_data) = &translation.published_data {
                            self.index_translation(
                                record,
                                &translation.locale,
                                published_data,
                                SearchScope::Published,
                            )
                            .await;
                            count += 1;
                        }
                    }
                }
            }
            let published = self
                .repository
                .list_published(key, 10_000, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            for record in &published {
                self.index_record(record, SearchScope::Published).await;
                count += 1;
            }
        }
        Ok(count)
    }

    /// Executes full-text search (or prefix autocomplete when `prefix` is true),
    /// optionally scoped to a `record_type` and/or `locale` (ADR 0019).
    pub async fn search(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> Result<Vec<SearchResult>, ApplicationError> {
        let locale = locale.map(str::trim).filter(|value| !value.is_empty());
        let hits = self
            .repository
            .search_documents(query, record_type, locale, scope, prefix, limit)
            .await
            .map_err(ApplicationError::Storage)?;
        let mut results = Vec::with_capacity(hits.len());
        for hit in hits {
            let hit_locale = hit.locale.clone();
            let resolved_record = if let Some(ref loc) = hit_locale {
                match scope {
                    SearchScope::Published => self
                        .public_record_view_localized(&hit.id, Some(loc))
                        .await
                        .ok()
                        .flatten()
                        .map(|view| view.record),
                    SearchScope::Draft => self
                        .preview_record_view_localized(&hit.id, Some(loc))
                        .await
                        .ok()
                        .flatten()
                        .map(|view| view.record),
                }
            } else {
                None
            };
            let record = match resolved_record {
                Some(record) => record,
                None => match scope {
                    SearchScope::Published => match self
                        .repository
                        .read_published(&hit.id)
                        .await
                        .map_err(ApplicationError::Storage)?
                    {
                        Some(record) => record,
                        None => continue,
                    },
                    SearchScope::Draft => match self
                        .repository
                        .read(&hit.id)
                        .await
                        .map_err(ApplicationError::Storage)?
                    {
                        Some(record) => record,
                        None => continue,
                    },
                },
            };
            let title = self.record_label(&record);
            let slug = record
                .data
                .get("slug")
                .and_then(Value::as_str)
                .map(str::to_string);
            results.push(SearchResult {
                id: record.id,
                record_type: record.record_type,
                locale: hit_locale,
                title,
                slug,
                rank: hit.rank,
                snippet: hit.snippet,
            });
        }
        Ok(results)
    }

    /// Validates a candidate draft payload without writing anything to storage.
    ///
    /// Checks schema field types, block variants, rich-text structure, image
    /// references, slug uniqueness, and relation target existence.
    pub async fn validate_draft_dry_run(
        &self,
        record_type: &str,
        mut data: Value,
        locale: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<Value, ApplicationError> {
        if self.registry.get_type(record_type).is_none() {
            return Err(ApplicationError::NotFound(format!(
                "unknown content type '{record_type}'"
            )));
        }
        self.prepare_record(record_type, &mut data);
        let references = self.validate_shape(record_type, &data)?;
        self.check_image_references(record_type, &data).await?;
        self.check_slug_uniqueness(record_type, &data, locale, exclude_id)
            .await?;
        let mut ref_errors = Vec::new();
        for reference in references {
            match self.repository.read(&reference.target_id).await {
                Ok(Some(target)) if target.record_type == reference.target_type => {}
                Ok(Some(target)) => ref_errors.push(FieldError {
                    path: reference.path,
                    message: format!(
                        "referenced record '{}' has type '{}', expected '{}'",
                        reference.target_id, target.record_type, reference.target_type
                    ),
                }),
                Ok(None) => ref_errors.push(FieldError {
                    path: reference.path,
                    message: format!(
                        "referenced {} record '{}' does not exist",
                        reference.target_type, reference.target_id
                    ),
                }),
                Err(error) => return Err(ApplicationError::Storage(error)),
            }
        }
        if !ref_errors.is_empty() {
            return Err(ApplicationError::Validation(ref_errors));
        }
        Ok(data)
    }

    pub async fn update_draft(&self, id: &str, data: Value) -> Result<Record, ApplicationError> {
        self.update_draft_checked(id, data, None).await
    }

    pub async fn update_draft_checked(
        &self,
        id: &str,
        data: Value,
        expected_revision: Option<i64>,
    ) -> Result<Record, ApplicationError> {
        let current = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let mut data = data;
        if current.record_type == MEDIA_TYPE {
            // Only an upload sets the file facts; edits keep the stored ones.
            if let Some(object) = data.as_object_mut() {
                for field in MEDIA_FILE_FIELDS {
                    match current.data.get(field) {
                        Some(value) => object.insert(field.to_string(), value.clone()),
                        None => object.remove(field),
                    };
                }
            }
        }
        self.preserve_existing_slugs(&current.record_type, &current.data, &mut data);
        let generated_slugs = self.missing_slug_fields(&current.record_type, &data);
        self.prepare_record(&current.record_type, &mut data);
        self.disambiguate_generated_slugs(
            &current.record_type,
            &mut data,
            current.locale.as_deref(),
            Some(id),
            &generated_slugs,
        )
        .await?;
        let references = self.validate_shape(&current.record_type, &data)?;
        self.check_image_references(&current.record_type, &data)
            .await?;
        self.check_slug_uniqueness(
            &current.record_type,
            &data,
            current.locale.as_deref(),
            Some(id),
        )
        .await?;
        let parent = self
            .registry
            .taxonomies
            .get(&current.record_type)
            .filter(|definition| definition.hierarchical)
            .and_then(|_| data.get(TAXONOMY_PARENT))
            .and_then(Value::as_str)
            .map(|target_id| HierarchyParent {
                vocabulary: current.record_type,
                field: TAXONOMY_PARENT,
                target_id: target_id.to_owned(),
            });
        let record = self
            .repository
            .update_checked_revision(
                id,
                &UpdateRecord { data },
                references,
                parent,
                expected_revision,
            )
            .await
            .map_err(record_write_error)?;
        self.index_record(&record, SearchScope::Draft).await;
        Ok(record)
    }

    /// Lists stored revisions of `id` in reverse chronological order (ADR 0009, ADR 0072).
    pub async fn list_revisions(&self, id: &str) -> Result<Vec<RecordRevision>, ApplicationError> {
        self.repository
            .list_revisions(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Restores historical `revision` as a new draft revision without rewriting history (ADR 0009).
    pub async fn restore_revision(
        &self,
        id: &str,
        revision: i64,
    ) -> Result<Record, ApplicationError> {
        let Some(snapshot) = self
            .repository
            .get_revision(id, revision)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Err(ApplicationError::NotFound(format!(
                "revision {revision} for record '{id}' was not found"
            )));
        };
        self.update_draft(id, snapshot.data).await
    }

    /// Resolves the effective permission policy for `(role, record_type)`, checking persisted
    /// `role_permissions` first before falling back to `contenttypes.yaml` and ADR 0017 defaults
    /// (ADR 0078). Administrators always receive full access.
    pub async fn resolve_policy(&self, record_type: &str, role: &Role) -> TypePolicy {
        if role.is_admin() {
            return TypePolicy::full_access();
        }
        if let Ok(Some(permission)) = self
            .repository
            .get_role_permission(role.as_str(), record_type)
            .await
        {
            return TypePolicy::from_permission(permission);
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

    pub async fn list_roles(&self) -> Result<Vec<RoleDefinition>, ApplicationError> {
        self.repository
            .list_roles()
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn get_role(&self, slug: &str) -> Result<Option<RoleDefinition>, ApplicationError> {
        self.repository
            .get_role(slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn upsert_role(
        &self,
        role: RoleDefinition,
    ) -> Result<RoleDefinition, ApplicationError> {
        self.repository
            .upsert_role(role)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn delete_role(&self, slug: &str) -> Result<bool, ApplicationError> {
        self.repository
            .delete_role(slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn list_role_permissions(
        &self,
        role_slug: &str,
    ) -> Result<Vec<RolePermission>, ApplicationError> {
        self.repository
            .list_role_permissions(role_slug)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn upsert_role_permission(
        &self,
        permission: RolePermission,
    ) -> Result<RolePermission, ApplicationError> {
        self.repository
            .upsert_role_permission(permission)
            .await
            .map_err(ApplicationError::Storage)
    }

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

    /// Appends an audit event best-effort (ADR 0072).
    pub async fn record_audit(
        &self,
        actor_id: Option<&str>,
        actor_username: &str,
        action: &str,
        resource_type: &str,
        resource_id: &str,
        details: Value,
    ) {
        static AUDIT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = AUDIT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let now = publication_clock().unwrap_or(0);
        let id = format!("{now:010}-{seq:08x}");
        let event = AuditEvent {
            id,
            timestamp: now.to_string(),
            actor_id: actor_id.map(str::to_owned),
            actor_username: actor_username.to_owned(),
            action: action.to_owned(),
            resource_type: resource_type.to_owned(),
            resource_id: resource_id.to_owned(),
            details,
        };
        let _ = self.repository.append_audit_event(&event).await;
    }

    /// Lists recent audit events in reverse chronological order.
    pub async fn list_audit_events(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditEvent>, ApplicationError> {
        self.repository
            .list_audit_events(limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn create_form_submission(
        &self,
        submission: &FormSubmission,
    ) -> Result<(), ApplicationError> {
        self.repository
            .create_form_submission(submission)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn list_form_submissions(
        &self,
        form_key: &str,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FormSubmission>, ApplicationError> {
        self.repository
            .list_form_submissions(form_key, status, limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn count_form_submissions(
        &self,
        form_key: &str,
    ) -> Result<(usize, usize), ApplicationError> {
        self.repository
            .count_form_submissions(form_key)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn set_form_submission_status(
        &self,
        id: &str,
        status: &str,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .set_form_submission_status(id, status)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn delete_form_submission(&self, id: &str) -> Result<bool, ApplicationError> {
        self.repository
            .delete_form_submission(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn publish(&self, id: &str) -> Result<bool, ApplicationError> {
        let Some(record) = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Ok(false);
        };
        self.publish_snapshot(&record).await?;
        Ok(true)
    }

    pub async fn publish_snapshot(&self, record: &Record) -> Result<(), ApplicationError> {
        let references = self.validate_shape(&record.record_type, &record.data)?;
        self.check_slug_uniqueness(
            &record.record_type,
            &record.data,
            record.locale.as_deref(),
            Some(&record.id),
        )
        .await?;
        if self
            .repository
            .publish_checked(&record.id, Some(record.revision), references)
            .await
            .map_err(record_write_error)?
        {
            self.index_record(record, SearchScope::Published).await;
            self.index_record(record, SearchScope::Draft).await;
            webhooks::dispatch_async(
                &self.registry.webhooks,
                schema::WebhookEvent::RecordPublished,
                record,
            );
            Ok(())
        } else {
            Err(ApplicationError::PublicationConflict)
        }
    }

    /// Looks up a single published record by its primary top-level `slug` field
    /// scoped to `(record_type, locale)` (ADR 0070).
    pub async fn public_record_by_slug(
        &self,
        record_type: &str,
        slug: &str,
        locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let Some(definition) = self.registry.get_type(record_type) else {
            return Err(ApplicationError::NotFound(format!(
                "unknown content type '{record_type}'"
            )));
        };
        let slug_field = definition
            .fields
            .get("slug")
            .filter(|field| matches!(field, Field::Slug { .. }))
            .map(|_| "slug")
            .or_else(|| {
                definition
                    .fields
                    .iter()
                    .find(|(_, field)| matches!(field, Field::Slug { .. }))
                    .map(|(name, _)| name.as_str())
            })
            .ok_or_else(|| {
                ApplicationError::InvalidQuery(format!(
                    "content type '{record_type}' has no top-level slug field"
                ))
            })?;
        let uses_policy_localisation = self.registry.locales.is_some()
            && definition.localisation_policy().mode
                != schema::localisation::LocalisationMode::Shared;
        if uses_policy_localisation {
            let records = self
                .repository
                .list(record_type, 10_000, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            for record in records {
                if let Some(resolved) = self
                    .public_record_view_localized(&record.id, locale)
                    .await?
                {
                    if resolved.record.data.get(slug_field).and_then(Value::as_str) == Some(slug) {
                        return Ok(Some(resolved));
                    }
                }
            }
            return Ok(None);
        }
        let mut offset = 0;
        const PAGE: usize = 200;
        loop {
            let records = self
                .repository
                .list_published(record_type, PAGE, offset)
                .await
                .map_err(ApplicationError::Storage)?;
            let count = records.len();
            for record in records {
                if record.locale.as_deref() == locale
                    && record.data.get(slug_field).and_then(Value::as_str) == Some(slug)
                {
                    return self.resolve_record(record).await.map(Some);
                }
            }
            if count < PAGE {
                return Ok(None);
            }
            offset += PAGE;
        }
    }

    fn missing_slug_fields(&self, record_type: &str, data: &Value) -> Vec<String> {
        let Some(definition) = self.registry.get_type(record_type) else {
            return Vec::new();
        };
        definition
            .fields
            .iter()
            .filter(|(_, field)| matches!(field, Field::Slug { uses: Some(_), .. }))
            .filter(|(name, _)| {
                data.get(name.as_str())
                    .and_then(Value::as_str)
                    .is_none_or(|value| value.trim().is_empty())
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    async fn disambiguate_generated_slugs(
        &self,
        record_type: &str,
        data: &mut Value,
        locale: Option<&str>,
        exclude_id: Option<&str>,
        generated: &[String],
    ) -> Result<(), ApplicationError> {
        if generated.is_empty() {
            return Ok(());
        }
        let Some(definition) = self.registry.get_type(record_type) else {
            return Ok(());
        };
        let mut taken: HashMap<&str, std::collections::HashSet<String>> = HashMap::new();
        const PAGE: usize = 200;
        for published_only in [false, true] {
            let mut offset = 0;
            loop {
                let records = if published_only {
                    self.repository
                        .list_published(record_type, PAGE, offset)
                        .await
                } else {
                    self.repository.list(record_type, PAGE, offset).await
                }
                .map_err(ApplicationError::Storage)?;
                let count = records.len();
                for other in records {
                    if exclude_id == Some(other.id.as_str()) || other.locale.as_deref() != locale {
                        continue;
                    }
                    for field_name in generated {
                        if let Some(value) = other
                            .data
                            .get(field_name.as_str())
                            .and_then(Value::as_str)
                            .filter(|v| !v.is_empty())
                        {
                            taken
                                .entry(field_name.as_str())
                                .or_default()
                                .insert(value.to_string());
                        }
                    }
                }
                if count < PAGE {
                    break;
                }
                offset += PAGE;
            }
        }
        let Some(object) = data.as_object_mut() else {
            return Ok(());
        };
        for field_name in generated {
            let Some(used) = taken.get(field_name.as_str()) else {
                continue;
            };
            let Some(base) = object
                .get(field_name.as_str())
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            if !used.contains(&base) {
                continue;
            }
            let max_length = match definition.fields.get(field_name.as_str()) {
                Some(Field::Slug { max_length, .. }) => *max_length,
                _ => None,
            };
            let mut suffix = 2_usize;
            loop {
                let tail = format!("-{suffix}");
                let candidate = match max_length {
                    Some(max) if base.chars().count() + tail.chars().count() > max => {
                        let prefix: String = base
                            .chars()
                            .take(max.saturating_sub(tail.chars().count()))
                            .collect();
                        format!("{}{tail}", prefix.trim_end_matches('-'))
                    }
                    _ => format!("{base}{tail}"),
                };
                if !used.contains(&candidate) {
                    object.insert(field_name.clone(), Value::String(candidate));
                    break;
                }
                suffix += 1;
            }
        }
        Ok(())
    }

    async fn check_slug_uniqueness(
        &self,
        record_type: &str,
        data: &Value,
        locale: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<(), ApplicationError> {
        let Some(definition) = self.registry.get_type(record_type) else {
            return Ok(());
        };
        let slugs: Vec<(&str, &str)> = definition
            .fields
            .iter()
            .filter(|(_, field)| matches!(field, Field::Slug { .. }))
            .filter_map(|(name, _)| {
                data.get(name)
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(|value| (name.as_str(), value))
            })
            .collect();
        if slugs.is_empty() {
            return Ok(());
        }
        const PAGE: usize = 200;
        for published_only in [false, true] {
            let mut offset = 0;
            loop {
                let records = if published_only {
                    self.repository
                        .list_published(record_type, PAGE, offset)
                        .await
                } else {
                    self.repository.list(record_type, PAGE, offset).await
                }
                .map_err(ApplicationError::Storage)?;
                let count = records.len();
                for other in records {
                    if exclude_id == Some(other.id.as_str()) || other.locale.as_deref() != locale {
                        continue;
                    }
                    for &(field_name, candidate) in &slugs {
                        if other.data.get(field_name).and_then(Value::as_str) == Some(candidate) {
                            return Err(ApplicationError::Validation(vec![FieldError {
                                path: field_name.to_string(),
                                message: format!(
                                    "slug '{candidate}' is already in use by another record"
                                ),
                            }]));
                        }
                    }
                }
                if count < PAGE {
                    break;
                }
                offset += PAGE;
            }
        }
        Ok(())
    }

    /// Withdraws the record from the public API and keeps its draft.
    // ponytail: published hosts that embed an unpublished component omit it;
    // a guard like ADR 0040's deletion check is the upgrade if that matters.
    pub async fn unpublish(&self, id: &str) -> Result<bool, ApplicationError> {
        let unpublished = self
            .repository
            .unpublish(id)
            .await
            .map_err(ApplicationError::Storage)?;
        if unpublished {
            let record_snapshot = self.repository.read(id).await.ok().flatten();
            let base_locale = record_snapshot
                .as_ref()
                .map(|rec| self.base_search_locale(rec).to_string());
            let _ = self
                .repository
                .delete_search_document(id, Some(SearchScope::Published), base_locale.as_deref())
                .await;
            if let Some(record) = record_snapshot {
                webhooks::dispatch_async(
                    &self.registry.webhooks,
                    schema::WebhookEvent::RecordUnpublished,
                    &record,
                );
            }
        }
        Ok(unpublished)
    }

    /// Restores the draft to the published revision.
    pub async fn discard_changes(&self, id: &str) -> Result<bool, ApplicationError> {
        let Some(published) = self.public_record(id).await? else {
            return Ok(false);
        };
        let references = record_references(&self.registry, &published.record_type, &published.data)
            .into_iter()
            .filter(|reference| !reference.filter.is_empty())
            .collect();
        let discarded = self
            .repository
            .discard_checked(id, Some(published.revision), references)
            .await
            .map_err(record_write_error)?;
        if discarded {
            self.index_record(&published, SearchScope::Draft).await;
        }
        Ok(discarded)
    }

    pub async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, ApplicationError> {
        self.repository
            .publication(ids)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        now: i64,
    ) -> Result<(), ApplicationError> {
        if [change.publish_at, change.unpublish_at]
            .into_iter()
            .flatten()
            .any(|time| time <= now)
        {
            return Err(ApplicationError::InvalidSchedule(
                "Enter a future time in UTC.",
            ));
        }
        if change
            .publish_at
            .zip(change.unpublish_at)
            .is_some_and(|(publish, expire)| expire <= publish)
        {
            return Err(ApplicationError::InvalidSchedule(
                "Expiry must be later than publication.",
            ));
        }
        let current = self
            .preview(id)
            .await?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let publication = self
            .publication(std::slice::from_ref(&current.id))
            .await?
            .remove(id)
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        if current.revision != change.revision || publication.schedule.version != change.version {
            return Err(ApplicationError::ScheduleConflict);
        }
        if change.publish_at.is_none()
            && change.unpublish_at.is_some()
            && publication.status == PublicationStatus::Draft
        {
            return Err(ApplicationError::InvalidSchedule(
                "Schedule publication before setting an expiry for a draft.",
            ));
        }
        let references = if change.publish_at.is_some() {
            self.validate_shape(&current.record_type, &current.data)?
        } else {
            Vec::new()
        };
        if self
            .repository
            .change_schedule(id, change, references)
            .await
            .map_err(record_write_error)?
        {
            Ok(())
        } else {
            Err(ApplicationError::ScheduleConflict)
        }
    }

    pub async fn apply_due_schedules(&self, now: i64) -> Result<(), ApplicationError> {
        const BATCH: i64 = 50;
        loop {
            let due = self
                .repository
                .due_publications(now, BATCH)
                .await
                .map_err(ApplicationError::Storage)?;
            let full = due.len() == BATCH as usize;
            for action in due {
                let references = if action.expires {
                    Ok(Vec::new())
                } else {
                    action
                        .data
                        .as_ref()
                        .ok_or(ApplicationError::InvalidSchedule(
                            "The scheduled revision is unavailable.",
                        ))
                        .and_then(|data| self.validate_shape(&action.record_type, data))
                };
                let result = match references {
                    Ok(references) => self
                        .repository
                        .apply_due_publication(&action, now, references)
                        .await
                        .map_err(record_write_error)
                        .map(|_| ()),
                    Err(error) => Err(error),
                };
                let message = match result {
                    Ok(()) => {
                        if !self.registry.webhooks.is_empty() {
                            if let Ok(Some(record)) = self.repository.read(&action.id).await {
                                let event = if action.expires {
                                    schema::WebhookEvent::RecordUnpublished
                                } else {
                                    schema::WebhookEvent::RecordPublished
                                };
                                webhooks::dispatch_async(&self.registry.webhooks, event, &record);
                            }
                        }
                        continue;
                    }
                    Err(ApplicationError::Validation(errors)) => errors
                        .into_iter()
                        .map(|error| format!("{}: {}", error.path, error.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                    Err(ApplicationError::InvalidRelation(message)) => message,
                    Err(ApplicationError::InvalidSchedule(message)) => message.to_string(),
                    Err(error) => return Err(error),
                };
                self.repository
                    .fail_due_publication(&action, &message)
                    .await
                    .map_err(ApplicationError::Storage)?;
            }
            if !full {
                return Ok(());
            }
        }
    }

    /// Moves a record to the Trash (ADR 0083). The record is unpublished, its
    /// schedule is cancelled and it disappears from every active read path
    /// until it is restored or permanently purged.
    pub async fn delete_draft(&self, id: &str) -> Result<bool, ApplicationError> {
        self.delete_draft_by(id, None).await
    }

    pub async fn delete_draft_by(
        &self,
        id: &str,
        deleted_by: Option<&str>,
    ) -> Result<bool, ApplicationError> {
        let pre_delete = if self.registry.webhooks.is_empty() {
            None
        } else {
            self.preview(id).await?
        };
        let trashed = self.trash_record(id, deleted_by).await?;
        if trashed {
            let _ = self.repository.delete_search_document(id, None, None).await;
            if let Some(record) = pre_delete {
                webhooks::dispatch_async(
                    &self.registry.webhooks,
                    schema::WebhookEvent::RecordDeleted,
                    &record,
                );
            }
        }
        Ok(trashed)
    }

    /// Lists trashed records, most recently deleted first.
    pub async fn list_trash(
        &self,
        record_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<storage::TrashedRecord>, ApplicationError> {
        self.repository
            .list_trashed(record_type, limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn read_trashed(
        &self,
        id: &str,
    ) -> Result<Option<storage::TrashedRecord>, ApplicationError> {
        self.repository
            .read_trashed(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Returns a trashed record to the active set as an unpublished draft.
    /// Restoring re-validates slug uniqueness and relation targets, so a slug
    /// or target taken in the meantime is reported instead of overwritten.
    pub async fn restore_record(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        let Some(trashed) = self.read_trashed(id).await? else {
            return Ok(None);
        };
        let record = trashed.record;
        let references = self.validate_shape(&record.record_type, &record.data)?;
        self.check_slug_uniqueness(
            &record.record_type,
            &record.data,
            record.locale.as_deref(),
            Some(&record.id),
        )
        .await?;
        let restored = self
            .repository
            .restore_checked(id, references)
            .await
            .map_err(record_write_error)?;
        if restored {
            self.index_record(&record, SearchScope::Draft).await;
            Ok(Some(record))
        } else {
            Ok(None)
        }
    }

    /// Permanently removes a trashed record, its revisions, translations and,
    /// for media items, the stored original and every derived variant.
    pub async fn purge_record(&self, id: &str) -> Result<bool, ApplicationError> {
        let media_kind = match (&self.media, self.read_trashed(id).await?) {
            (Some(_), Some(trashed)) if trashed.record.record_type == MEDIA_TYPE => {
                trashed.record.data["mime"]
                    .as_str()
                    .and_then(MediaKind::from_mime)
            }
            _ => None,
        };
        let purged = self
            .repository
            .purge_trashed(id)
            .await
            .map_err(ApplicationError::Storage)?;
        if purged {
            let _ = self.repository.delete_search_document(id, None, None).await;
        }
        if let (true, Some(store), Some(kind)) = (purged, &self.media, media_kind) {
            // ponytail: a failed removal leaves an orphaned file, never a
            // dangling reference; a storage sweep can reclaim it later.
            if let Err(error) = store.remove(id, kind).await {
                eprintln!("failed to remove media original {id}: {error}");
            }
            if let Err(error) = store.purge(id, kind).await {
                eprintln!("failed to purge media variants of {id}: {error}");
            }
        }
        Ok(purged)
    }

    /// Permanently removes trashed records deleted at least `retention_days`
    /// before `now` (Unix seconds) and reports how many were purged.
    pub async fn purge_expired_trash(
        &self,
        now: i64,
        retention_days: u64,
    ) -> Result<usize, ApplicationError> {
        const PAGE: usize = 200;
        let cutoff = now.saturating_sub(
            i64::try_from(retention_days.saturating_mul(86_400)).unwrap_or(i64::MAX),
        );
        let mut expired = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.list_trash(None, PAGE, offset).await?;
            let count = page.len();
            expired.extend(
                page.into_iter()
                    .filter(|item| {
                        item.deleted_at
                            .parse::<i64>()
                            .is_ok_and(|deleted_at| deleted_at <= cutoff)
                    })
                    .map(|item| item.record.id),
            );
            if count < PAGE {
                break;
            }
            offset += PAGE;
        }
        let mut purged = 0;
        for id in expired {
            if self.purge_record(&id).await? {
                purged += 1;
            }
        }
        Ok(purged)
    }

    async fn trash_record(
        &self,
        id: &str,
        deleted_by: Option<&str>,
    ) -> Result<bool, ApplicationError> {
        let target_id = id.to_string();
        let registry = Arc::clone(&self.registry);
        self.repository
            .trash_checked(
                id,
                deleted_by,
                Some(Box::new(move |target_type, source_type, data| {
                    record_references(&registry, source_type, data)
                        .into_iter()
                        .find(|reference| {
                            reference.target_type == target_type && reference.target_id == target_id
                        })
                        .map(|reference| reference.path)
                })),
            )
            .await
            .map_err(record_write_error)
    }

    /// Lists saved draft records (and their field paths) that reference `(target_type, target_id)`.
    pub async fn referencing_records(
        &self,
        target_type: &str,
        target_id: &str,
    ) -> Result<Vec<(Record, String)>, ApplicationError> {
        let mut results = Vec::new();
        for (source_type, _) in self.registry.all_types() {
            if source_type == MEDIA_TYPE {
                continue;
            }
            let records = self
                .repository
                .list(source_type, 200, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            for record in records {
                if record.id == target_id {
                    continue;
                }
                if let Some(found) = record_references(&self.registry, source_type, &record.data)
                    .into_iter()
                    .find(|reference| {
                        reference.target_type == target_type && reference.target_id == target_id
                    })
                {
                    results.push((record, found.path));
                }
            }
        }
        Ok(results)
    }

    pub async fn preview(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        self.repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn public_record(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        self.repository
            .read_published(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn resolve_record(&self, record: Record) -> Result<ResolvedRecord, ApplicationError> {
        let publication = if self.uses_publication_fallback(&record) {
            self.publication(std::slice::from_ref(&record.id))
                .await?
                .remove(&record.id)
        } else {
            None
        };
        Ok(self.resolve_with_publication(record, publication.as_ref()))
    }

    pub fn resolve_with_publication(
        &self,
        mut record: Record,
        publication: Option<&Publication>,
    ) -> ResolvedRecord {
        let mut derived_fields = Vec::new();
        let mut seo_overridden_fields = Vec::new();
        if let Some(definition) = self.registry.get_type(&record.record_type) {
            let first = publication.and_then(|state| state.first_published_at.as_deref());
            let derived = fallback::values(definition, &record.data, first);
            if let Some(data) = record.data.as_object_mut() {
                for (name, field) in &definition.fields {
                    if field.fallback().is_some() && data.get(name).is_some_and(fallback::is_blank)
                    {
                        data.remove(name);
                    }
                }
                derived_fields.extend(derived.keys().cloned());
                derived_fields.sort_unstable();
                data.extend(derived);
            }
            if definition.seo_preset().is_some() {
                let path = seo::public_path(&record.record_type, &record.id);
                if let Some(resolved) = seo::resolve(definition, &record.data, Some(&path)) {
                    if let Some(data) = record.data.as_object_mut() {
                        data.insert("seo".to_string(), Value::Object(resolved.values));
                        seo_overridden_fields = resolved.overridden_fields;
                    }
                }
            }
        }
        let constants: BTreeMap<String, Value> = self
            .registry
            .get_type(&record.record_type)
            .map(|definition| {
                definition
                    .constants
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        ResolvedRecord {
            record,
            derived_fields,
            seo_overridden_fields,
            requested_locale: None,
            resolved_locale: None,
            field_locales: BTreeMap::new(),
            alternates: Vec::new(),
            constants,
        }
    }

    pub async fn preview_seo(
        &self,
        record_type: &str,
        record_id: Option<&str>,
        mut data: Value,
    ) -> Result<Option<seo::Resolved>, ApplicationError> {
        let Some(definition) = self.registry.get_type(record_type) else {
            return Ok(None);
        };
        if definition.seo_preset().is_none() {
            return Ok(None);
        }
        let publication = match record_id {
            Some(id) if fallback::uses_first_publication(definition) => {
                self.publication(&[id.to_string()]).await?.remove(id)
            }
            _ => None,
        };
        let first = publication
            .as_ref()
            .and_then(|state| state.first_published_at.as_deref());
        self.prepare_record(record_type, &mut data);
        let derived = fallback::values(definition, &data, first);
        if let Some(object) = data.as_object_mut() {
            object.extend(derived);
        }
        let path = record_id.map(|id| seo::public_path(record_type, id));
        Ok(seo::resolve(definition, &data, path.as_deref()))
    }

    fn uses_publication_fallback(&self, record: &Record) -> bool {
        self.registry
            .get_type(&record.record_type)
            .is_some_and(fallback::uses_first_publication)
    }

    pub async fn render_composition(
        &self,
        template_source: &str,
        record: &Record,
        mode: RenderMode,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        let mut components = BTreeMap::new();
        let mut unresolved = Vec::new();
        let mut cache: HashMap<&str, Option<Record>> = HashMap::new();
        if let Some(definition) = self.registry.get_type(&record.record_type) {
            for (name, field) in &definition.fields {
                let Field::Block { blocks, limit, .. } = field else {
                    continue;
                };
                let Some(items) = record.data.get(name).and_then(Value::as_array) else {
                    continue;
                };
                let limit = limit.unwrap_or(MAX_COLLECTION_ITEMS);
                let mut placements = Vec::with_capacity(items.len().min(limit));
                for (index, item) in items.iter().take(limit).enumerate() {
                    let variant = item
                        .get("type")
                        .and_then(Value::as_str)
                        .and_then(|key| blocks.get(key));
                    let mut data = None;
                    if let Some(BlockVariant::Reference { component }) = variant {
                        let id = item.get("ref").and_then(Value::as_str).unwrap_or_default();
                        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(id) {
                            let target = match mode {
                                RenderMode::Draft => self
                                    .preview_record_view_localized(id, record.locale.as_deref())
                                    .await?
                                    .map(|resolved| resolved.record),
                                RenderMode::Published => self
                                    .public_record_view_localized(id, record.locale.as_deref())
                                    .await?
                                    .map(|resolved| resolved.record),
                            };
                            entry.insert(target);
                        }
                        data = cache
                            .get(id)
                            .and_then(Option::as_ref)
                            .filter(|target| target.record_type == *component)
                            .map(|target| target.data.clone());
                        if data.is_none() && mode == RenderMode::Draft {
                            let locale = record
                                .locale
                                .as_deref()
                                .map_or_else(String::new, |locale| format!(" for {locale}"));
                            unresolved.push(format!(
                                "{name}[{index}].ref: component '{id}' is unavailable{locale}"
                            ));
                        }
                    }
                    placements.push(data);
                }
                components.insert(name.as_str(), placements);
            }
        }
        let resolved;
        let record = if self
            .registry
            .get_type(&record.record_type)
            .is_some_and(|definition| {
                definition.seo_preset().is_some()
                    || definition
                        .fields
                        .values()
                        .any(|field| field.fallback().is_some())
            }) {
            resolved = self.resolve_record(record.clone()).await?;
            &resolved.record
        } else {
            record
        };
        let assets = self
            .referenced_media(&record.record_type, &record.data, mode)
            .await?;
        let constants: BTreeMap<String, Value> = self
            .registry
            .get_type(&record.record_type)
            .map(|definition| {
                definition
                    .constants
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        render_with_components(
            template_source,
            record,
            &components,
            &unresolved,
            &assets,
            &constants,
        )
    }

    pub async fn public_records(&self, record_type: &str) -> Result<Vec<Record>, ApplicationError> {
        self.repository
            .list_published(record_type, 50, 0)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn draft_records(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, ApplicationError> {
        self.repository
            .list(record_type, limit, offset)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// The record's configured label, falling back to its ID.
    pub fn record_label(&self, record: &Record) -> String {
        self.registry
            .get_type(&record.record_type)
            .and_then(|definition| schema::label::record_label(definition, &record.data))
            .unwrap_or_else(|| record.id.clone())
    }

    /// Draft records of `record_type` whose label contains `query`, ignoring
    /// case, or whose ID equals it.
    pub async fn record_options(
        &self,
        record_type: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RecordOption>, ApplicationError> {
        self.filtered_record_options(record_type, query, limit, &Map::new())
            .await
    }

    pub async fn filtered_record_options(
        &self,
        record_type: &str,
        query: &str,
        limit: usize,
        filter: &Map<String, Value>,
    ) -> Result<Vec<RecordOption>, ApplicationError> {
        if self.registry.get_type(record_type).is_none() {
            return Err(ApplicationError::NotFound(format!(
                "unknown record type '{record_type}'"
            )));
        }
        // ponytail: scans at most 10,000 drafts in memory, like GraphQL lists;
        // a storage-level label search replaces this for larger types.
        let query = query.trim().to_lowercase();
        let scan = if query.is_empty() && filter.is_empty() {
            limit
        } else {
            MAX_OPTION_SCAN
        };
        let records = self.draft_records(record_type, scan, 0).await?;
        Ok(records
            .iter()
            .filter(|record| {
                filter
                    .iter()
                    .all(|(field, value)| record.data.get(field) == Some(value))
            })
            .map(|record| RecordOption {
                label: self.record_label(record),
                id: record.id.clone(),
                mime: (record.record_type == MEDIA_TYPE)
                    .then(|| record.data["mime"].as_str().map(str::to_string))
                    .flatten(),
            })
            .filter(|option| {
                query.is_empty()
                    || option.id == query
                    || option.label.to_lowercase().contains(&query)
            })
            .take(limit)
            .collect())
    }

    /// Media referenced anywhere in `data`, described by
    /// [`media::asset_json`] and keyed by record ID. Published mode only
    /// resolves published media; unavailable items are omitted.
    pub async fn referenced_media(
        &self,
        record_type: &str,
        data: &Value,
        mode: RenderMode,
    ) -> Result<BTreeMap<String, Value>, ApplicationError> {
        let mut assets = BTreeMap::new();
        for reference in record_references(&self.registry, record_type, data) {
            if reference.target_type != MEDIA_TYPE || assets.contains_key(&reference.target_id) {
                continue;
            }
            let published = mode == RenderMode::Published;
            let record = if published {
                self.public_record(&reference.target_id).await?
            } else {
                self.preview(&reference.target_id).await?
            };
            if let Some(asset) = record
                .filter(|record| record.record_type == MEDIA_TYPE)
                .and_then(|record| {
                    let presets = self
                        .media
                        .as_ref()
                        .map_or(&[][..], MediaStore::preset_names);
                    media::asset_json(&record.id, &record.data, published, presets)
                })
            {
                assets.insert(reference.target_id, asset);
            }
        }
        Ok(assets)
    }

    /// Labels for the records that `data` references, keyed by record ID.
    /// Missing records are omitted.
    pub async fn reference_labels(
        &self,
        record_type: &str,
        data: &Value,
    ) -> Result<HashMap<String, String>, ApplicationError> {
        let mut labels = HashMap::new();
        for reference in record_references(&self.registry, record_type, data) {
            if labels.contains_key(&reference.target_id) {
                continue;
            }
            if let Some(record) = self.preview(&reference.target_id).await? {
                labels.insert(reference.target_id, self.record_label(&record));
            }
        }
        Ok(labels)
    }

    pub async fn query_published(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        let definition = self.registry.get_type(record_type).ok_or_else(|| {
            ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: format!("unknown type '{record_type}'"),
            }])
        })?;
        let legacy_filter = query.validate(record_type, definition)?;
        let target = match query.references_id {
            Some(id) => match self.public_record(id).await? {
                Some(record) => Some(record),
                None => return Ok(Vec::new()),
            },
            None => None,
        };
        let uses_policy_localisation = self.registry.locales.is_some()
            && definition.localisation_policy().mode
                != schema::localisation::LocalisationMode::Shared;
        let mut records: Vec<ResolvedRecord> = if uses_policy_localisation {
            let all_records = self
                .repository
                .list(record_type, 10_000, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            let mut resolved_list = Vec::new();
            for record in all_records {
                if let Some(resolved) = self
                    .public_record_view_localized(&record.id, query.locale)
                    .await?
                {
                    if let Some(target) = &target {
                        let has_ref =
                            record_references(&self.registry, record_type, &resolved.record.data)
                                .iter()
                                .any(|reference| {
                                    reference.target_id == target.id
                                        && reference.target_type == target.record_type
                                });
                        if !has_ref {
                            continue;
                        }
                    }
                    resolved_list.push(resolved);
                }
            }
            resolved_list
        } else {
            let mut raw = self
                .repository
                .list_published(record_type, 10_000, 0)
                .await
                .map_err(ApplicationError::Storage)?;
            if let Some(locale) = query.locale {
                raw.retain(|record| record.locale.as_deref() == Some(locale));
            }
            if let Some(target) = target {
                raw.retain(|source| {
                    record_references(&self.registry, record_type, &source.data)
                        .iter()
                        .any(|reference| {
                            reference.target_id == target.id
                                && reference.target_type == target.record_type
                        })
                });
            }
            let ids: Vec<_> = raw
                .iter()
                .filter(|record| self.uses_publication_fallback(record))
                .map(|record| record.id.clone())
                .collect();
            let publications = if ids.is_empty() {
                HashMap::new()
            } else {
                self.publication(&ids).await?
            };
            raw.into_iter()
                .map(|record| {
                    let publication = publications.get(&record.id);
                    self.resolve_with_publication(record, publication)
                })
                .collect()
        };
        records.retain(|record| {
            let data = &record.record.data;
            legacy_filter.is_none_or(|fields| {
                fields
                    .iter()
                    .all(|(field, expected)| data.get(field) == Some(expected))
            }) && query
                .predicates
                .iter()
                .all(|predicate| predicate.matches(data))
        });
        if let Some(sort) = query.sort {
            let integer = matches!(
                definition.fields.get(sort.field),
                Some(Field::Integer { .. })
            );
            records.sort_by(|left, right| {
                let left_value = left.record.data.get(sort.field);
                let right_value = right.record.data.get(sort.field);
                let ordering = compare_json_values(left_value, right_value, integer);
                let ordering = match sort.direction {
                    Direction::Ascending => ordering,
                    Direction::Descending => ordering.reverse(),
                };
                ordering.then_with(|| left.record.id.cmp(&right.record.id))
            });
        } else {
            records.sort_by(|left, right| left.record.id.cmp(&right.record.id));
        }
        Ok(records
            .into_iter()
            .skip(query.offset)
            .take(query.limit.min(100))
            .collect())
    }

    /// Rejects `image` field values that point at media without an image
    /// original. A media item's type is fixed at upload, so this holds once
    /// checked; missing records are reported by the storage reference check.
    async fn check_image_references(
        &self,
        record_type: &str,
        data: &Value,
    ) -> Result<(), ApplicationError> {
        let mut errors = Vec::new();
        for reference in image_references(&self.registry, record_type, data) {
            if let Some(target) = self.preview(&reference.target_id).await? {
                let is_image = target.record_type == MEDIA_TYPE
                    && target.data["mime"]
                        .as_str()
                        .is_some_and(|mime| mime.starts_with("image/"));
                if !is_image {
                    errors.push(FieldError {
                        path: reference.path,
                        message: "expected an image from the media library".to_string(),
                    });
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ApplicationError::Validation(errors))
        }
    }

    fn validate_shape(
        &self,
        record_type: &str,
        data: &Value,
    ) -> Result<Vec<RelationReference>, ApplicationError> {
        validate(record_type, data, &self.registry).map_err(ApplicationError::Validation)?;
        Ok(record_references(&self.registry, record_type, data))
    }

    fn prepare_record(&self, record_type: &str, data: &mut Value) {
        let Some(definition) = self.registry.get_type(record_type) else {
            return;
        };
        let Some(object) = data.as_object_mut() else {
            return;
        };
        prepare_fields(&definition.fields, object, true);
        if definition.seo_preset().is_some() {
            seo::clean_overrides(object);
        }
        for (name, field) in &definition.fields {
            let Field::Slug {
                uses: Some(source), ..
            } = field
            else {
                continue;
            };
            let missing = object
                .get(name)
                .is_none_or(|value| value.as_str() == Some(""));
            if !missing {
                continue;
            }
            let generated = object
                .get(source)
                .and_then(Value::as_str)
                .map(slugify)
                .filter(|slug| !slug.is_empty());
            if let Some(slug) = generated {
                object.insert(name.clone(), Value::String(slug));
            } else {
                object.remove(name);
            }
        }
    }

    fn preserve_existing_slugs(&self, record_type: &str, current: &Value, incoming: &mut Value) {
        let Some(definition) = self.registry.get_type(record_type) else {
            return;
        };
        let (Some(current), Some(incoming)) = (current.as_object(), incoming.as_object_mut())
        else {
            return;
        };
        for (name, field) in &definition.fields {
            if matches!(field, Field::Slug { uses: Some(_), .. }) && !incoming.contains_key(name) {
                if let Some(value) = current.get(name) {
                    incoming.insert(name.clone(), value.clone());
                }
            }
        }
    }
}

fn field_default(field: &Field, top_level: bool) -> Option<Value> {
    match field {
        Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. }
        | Field::Number { .. }
        | Field::Select { multiple: true, .. } => field.default_value(),
        // The earlier field kinds only apply defaults at the record root.
        _ if !top_level => None,
        Field::Collection { .. } => Some(Value::Array(Vec::new())),
        _ => field.default_value(),
    }
}

fn prepare_fields(fields: &FieldMap, object: &mut Map<String, Value>, top_level: bool) {
    for (name, field) in fields {
        if field.fallback().is_some() {
            if object.get(name).is_some_and(fallback::is_blank) {
                object.remove(name);
            }
        } else if !object.contains_key(name) {
            if let Some(default) = field_default(field, top_level) {
                object.insert(name.clone(), default);
            }
        }
        let Some(value) = object.get_mut(name) else {
            continue;
        };
        match field {
            Field::Slug { .. } => {
                if let Some(text) = value.as_str() {
                    let slug = slugify(text);
                    if !slug.is_empty() {
                        *value = Value::String(slug);
                    }
                }
            }
            Field::Datetime { .. } => {
                if let Some(normalised) = value.as_str().and_then(normalise_datetime) {
                    *value = Value::String(normalised);
                }
            }
            // A bare link becomes provider, ID and link; metadata comes
            // from the editor's oEmbed lookup (ADR 0056).
            Field::Video { .. } => {
                if let Some(video) = value.as_str().and_then(schema::video::parse_url) {
                    *value = video.to_value();
                }
            }
            Field::Set { fields, .. } => {
                if let Some(nested) = value.as_object_mut() {
                    prepare_fields(fields, nested, false);
                }
            }
            Field::Collection { fields, .. } => {
                if let Some(items) = value.as_array_mut() {
                    for item in items.iter_mut().filter_map(Value::as_object_mut) {
                        prepare_fields(fields, item, false);
                    }
                }
            }
            Field::Block { blocks, .. } => {
                if let Some(items) = value.as_array_mut() {
                    for item in items {
                        let variant = item
                            .get("type")
                            .and_then(Value::as_str)
                            .and_then(|key| blocks.get(key));
                        if let Some((BlockVariant::Inline { fields }, data)) =
                            variant.zip(item.get_mut("data").and_then(Value::as_object_mut))
                        {
                            prepare_fields(fields, data, false);
                        }
                    }
                }
            }
            Field::Text { .. }
            | Field::Textarea { .. }
            | Field::Richtext { .. }
            | Field::Date { .. }
            | Field::Email { .. }
            | Field::Url { .. }
            | Field::Number { .. }
            | Field::Select { .. }
            | Field::Integer { .. }
            | Field::Boolean { .. }
            | Field::Relation { .. }
            | Field::File(_)
            | Field::Image(_)
            | Field::Table(_)
            | Field::Json(_)
            | Field::Location { .. } => {}
        }
    }
}

fn upload_error(message: String) -> ApplicationError {
    ApplicationError::Validation(vec![FieldError {
        path: "file".to_string(),
        message,
    }])
}

fn record_write_error(error: Box<dyn Error + Send + Sync>) -> ApplicationError {
    if let Some(error) = error.downcast_ref::<HierarchyCycle>() {
        return ApplicationError::Validation(vec![FieldError {
            path: TAXONOMY_PARENT.to_owned(),
            message: error.to_string(),
        }]);
    }
    if let Some(error) = error.downcast_ref::<storage::SingletonExists>() {
        return ApplicationError::Validation(vec![FieldError {
            path: String::new(),
            message: error.to_string(),
        }]);
    }
    if let Some(error) = error.downcast_ref::<RevisionConflict>() {
        return ApplicationError::RevisionConflict {
            expected: error.expected,
            actual: error.actual,
        };
    }
    if let Some(error) = error.downcast_ref::<InvalidReference>() {
        return ApplicationError::InvalidRelation(error.to_string());
    }
    match error.downcast::<InboundReference>() {
        Ok(reference) => ApplicationError::RecordReferenced(*reference),
        Err(error) => ApplicationError::Storage(error),
    }
}

fn record_references(
    registry: &Registry,
    record_type: &str,
    data: &Value,
) -> Vec<RelationReference> {
    let mut references = Vec::new();
    if let Some(definition) = registry.get_type(record_type) {
        for (name, field) in &definition.fields {
            if let Some(value) = data.get(name) {
                collect_relation_references(name, field, value, &mut references);
            }
        }
    }
    references
}

/// References held by `image` fields in `data`.
fn image_references(
    registry: &Registry,
    record_type: &str,
    data: &Value,
) -> Vec<RelationReference> {
    let mut images = Vec::new();
    if let Some(definition) = registry.get_type(record_type) {
        for (name, field) in &definition.fields {
            if let Some(value) = data.get(name) {
                collect_references(name, field, value, &mut |reference, image| {
                    if image {
                        images.push(reference);
                    }
                });
            }
        }
    }
    images
}

fn collect_object_relation_references(
    path: &str,
    fields: &FieldMap,
    value: &Value,
    references: &mut dyn FnMut(RelationReference, bool),
) {
    for (name, field) in fields {
        if let Some(value) = value.get(name) {
            collect_references(&format!("{path}.{name}"), field, value, references);
        }
    }
}

fn collect_relation_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut Vec<RelationReference>,
) {
    collect_references(field_path, field, value, &mut |reference, _| {
        references.push(reference)
    });
}

/// Visits every reference in `value`; the flag marks `image` fields.
fn collect_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut dyn FnMut(RelationReference, bool),
) {
    let (target, multiple, image, filter) = match field {
        Field::Relation {
            to,
            multiple,
            filter,
            ..
        } => (to.as_str(), *multiple, false, Some(filter)),
        Field::File(asset) => (MEDIA_TYPE, asset.multiple, false, None),
        Field::Image(asset) => (MEDIA_TYPE, asset.multiple, true, None),
        _ => ("", false, false, None),
    };
    match field {
        Field::Richtext { .. } | Field::Table(_) => {
            for (path, id) in schema::rich_text::media_references(value, field_path) {
                references(
                    RelationReference {
                        path,
                        target_type: MEDIA_TYPE.to_string(),
                        target_id: id,
                        filter: Map::new(),
                    },
                    true,
                );
            }
        }
        Field::Relation { .. } | Field::File(_) | Field::Image(_) => {
            let ids: Vec<(String, &str)> = if multiple {
                value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, value)| {
                        Some((format!("{field_path}[{index}]"), value.as_str()?))
                    })
                    .collect()
            } else {
                value
                    .as_str()
                    .map(|id| (field_path.to_string(), id))
                    .into_iter()
                    .collect()
            };
            for (path, id) in ids {
                references(
                    RelationReference {
                        path,
                        target_type: target.to_string(),
                        target_id: id.to_string(),
                        filter: filter.cloned().unwrap_or_default(),
                    },
                    image,
                );
            }
        }
        Field::Set { fields, .. } => {
            collect_object_relation_references(field_path, fields, value, references);
        }
        Field::Collection { fields, .. } => {
            if let Some(items) = value.as_array() {
                for (index, item) in items.iter().enumerate() {
                    collect_object_relation_references(
                        &format!("{field_path}[{index}]"),
                        fields,
                        item,
                        references,
                    );
                }
            }
        }
        Field::Block { blocks, .. } => {
            if let Some(items) = value.as_array() {
                for (index, item) in items.iter().enumerate() {
                    let variant = item
                        .get("type")
                        .and_then(Value::as_str)
                        .and_then(|key| blocks.get(key));
                    match variant {
                        Some(BlockVariant::Inline { fields }) => {
                            if let Some(data) = item.get("data") {
                                collect_object_relation_references(
                                    &format!("{field_path}[{index}].data"),
                                    fields,
                                    data,
                                    references,
                                );
                            }
                        }
                        Some(BlockVariant::Reference { component }) => {
                            if let Some(id) = item.get("ref").and_then(Value::as_str) {
                                references(
                                    RelationReference {
                                        path: format!("{field_path}[{index}].ref"),
                                        target_type: component.clone(),
                                        target_id: id.to_string(),
                                        filter: Map::new(),
                                    },
                                    false,
                                );
                            }
                        }
                        None => {}
                    }
                }
            }
        }
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. }
        | Field::Number { .. }
        | Field::Select { .. }
        | Field::Integer { .. }
        | Field::Boolean { .. }
        | Field::Video { .. }
        | Field::Json(_)
        | Field::Location { .. } => {}
    }
}

fn compare_json_values(
    left: Option<&Value>,
    right: Option<&Value>,
    integer: bool,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(Value::Number(left)), Some(Value::Number(right)))
            if integer && let Some((left, right)) = left.as_i64().zip(right.as_i64()) =>
        {
            left.cmp(&right)
        }
        (Some(Value::Number(left)), Some(Value::Number(right))) => left
            .as_f64()
            .zip(right.as_f64())
            .and_then(|(left, right)| left.partial_cmp(&right))
            .unwrap_or(Ordering::Equal),
        (Some(Value::String(left)), Some(Value::String(right))) => left.cmp(right),
        (Some(Value::Bool(left)), Some(Value::Bool(right))) => left.cmp(right),
        (Some(left), Some(right)) => left.to_string().cmp(&right.to_string()),
    }
}

pub fn render_record(
    template_source: &str,
    record: &Record,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    render_with_components(
        template_source,
        record,
        &BTreeMap::new(),
        &[],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

fn render_with_components(
    template_source: &str,
    record: &Record,
    block_components: &BTreeMap<&str, Vec<Option<Value>>>,
    unresolved_components: &[String],
    assets: &BTreeMap<String, Value>,
    constants: &BTreeMap<String, Value>,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let mut environment = Environment::new();
    environment.add_filter("web_url", |value: Option<String>| {
        value.filter(|value| is_valid_web_url(value))
    });
    // Filters must own their data; the asset map is small per page.
    let images = Arc::new(assets.clone());
    environment.add_filter(
        "rich_text",
        move |document: minijinja::value::ViaDeserialize<Value>| {
            let resolve = |id: &str| {
                let asset = images.get(id)?;
                asset["mime"].as_str()?.starts_with("image/").then(|| {
                    schema::rich_text::ImageSource {
                        // The `large` variant when configured, else the original.
                        url: asset["variants"]["large"]
                            .as_str()
                            .or_else(|| asset["url"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                        alt: asset["alt"].as_str().map(str::to_string),
                        width: asset["width"].as_u64(),
                        height: asset["height"].as_u64(),
                    }
                })
            };
            // A `table` field value is a bare table node (ADR 0053); its
            // stricter rules were enforced on write.
            if document.0.get("type").and_then(Value::as_str) == Some("table") {
                schema::rich_text::render_table_with(
                    &document.0,
                    "table",
                    schema::rich_text::TableRules::RICH_TEXT,
                    &resolve,
                )
            } else {
                schema::rich_text::render_html_with(&document.0, "rich text", &resolve)
            }
            .map(minijinja::value::Value::from_safe_string)
            .map_err(|error| {
                minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    format!("{}: {}", error.path, error.message),
                )
            })
        },
    );
    // Click-to-load video markup for `video` field values (ADR 0056).
    environment.add_filter("video", |value: minijinja::value::ViaDeserialize<Value>| {
        schema::video::render_html(&value.0, "video")
            .map(minijinja::value::Value::from_safe_string)
            .map_err(|error| {
                minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    format!("{}: {}", error.path, error.message),
                )
            })
    });
    // Keyless click-to-load map link for `location` field values (ADR 0074).
    environment.add_filter(
        "location",
        |value: minijinja::value::ViaDeserialize<Value>| {
            schema::location::render_html(&value.0, "location")
                .map(minijinja::value::Value::from_safe_string)
                .map_err(|error| {
                    minijinja::Error::new(
                        minijinja::ErrorKind::InvalidOperation,
                        format!("{}: {}", error.path, error.message),
                    )
                })
        },
    );
    environment.add_template("record.html", template_source)?;
    let template = environment.get_template("record.html")?;
    let context = minijinja::context! {
        record => minijinja::value::Value::from_serialize(record),
        block_components => minijinja::value::Value::from_serialize(block_components),
        unresolved_components => minijinja::value::Value::from_serialize(unresolved_components),
        assets => minijinja::value::Value::from_serialize(assets),
        constants => minijinja::value::Value::from_serialize(constants),
    };
    Ok(template.render(context)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn filtered_choices_are_rechecked_on_scheduled_release_and_restoration() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      active: {type: boolean}
  articles:
    name: Articles
    singular_name: Article
    fields:
      reviewer: {type: relation, to: authors, filter: {active: true}}
"#,
            )
            .unwrap(),
        );
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository);
        let target = service
            .create_draft("authors", json!({"active": true}))
            .await
            .unwrap();
        let data = json!({"reviewer": target.id});
        let published = service
            .create_draft("articles", data.clone())
            .await
            .unwrap();
        service.publish_snapshot(&published).await.unwrap();
        service
            .update_draft(&published.id, json!({}))
            .await
            .unwrap();
        let pending = service.create_draft("articles", data).await.unwrap();
        service
            .change_schedule(
                &pending.id,
                ScheduleChange {
                    version: 0,
                    revision: pending.revision,
                    publish_at: Some(200),
                    unpublish_at: None,
                },
                100,
            )
            .await
            .unwrap();

        service
            .update_draft(&target.id, json!({"active": false}))
            .await
            .unwrap();
        service.apply_due_schedules(200).await.unwrap();
        assert!(service.public_record(&pending.id).await.unwrap().is_none());
        let state = service
            .publication(std::slice::from_ref(&pending.id))
            .await
            .unwrap();
        assert!(state[&pending.id]
            .schedule
            .error
            .as_deref()
            .is_some_and(|error| error.contains("target filter")));
        assert!(matches!(
            service.discard_changes(&published.id).await,
            Err(ApplicationError::InvalidRelation(_))
        ));
        assert_eq!(
            service.preview(&published.id).await.unwrap().unwrap().data,
            json!({})
        );
    }

    #[tokio::test]
    async fn stale_saved_revision_cannot_be_published() {
        let registry =
            Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository);
        let article = service
            .create_draft(
                "articles",
                json!({
                    "title": "Article",
                    "body": {"type": "doc", "content": [{"type": "paragraph", "content": [
                        {"type": "text", "text": "Łódź <tekst>", "marks": [{"type": "bold"}]}
                    ]}]}
                }),
            )
            .await
            .unwrap();
        service.publish_snapshot(&article).await.unwrap();
        let first = service
            .update_draft(&article.id, json!({"title":"Editor A"}))
            .await
            .unwrap();
        let latest = service
            .update_draft(&article.id, json!({"title":"Editor B"}))
            .await
            .unwrap();
        assert!(matches!(
            service.publish_snapshot(&first).await,
            Err(ApplicationError::PublicationConflict)
        ));
        let public = service.public_record(&article.id).await.unwrap().unwrap();
        assert_eq!(public.revision, article.revision);
        let page = service
            .render_composition(
                include_str!("../../../themes/default/templates/record.html"),
                &public,
                RenderMode::Published,
            )
            .await
            .unwrap();
        assert!(page.contains("<p><strong>Łódź &lt;tekst&gt;</strong></p>"));
        service.publish_snapshot(&latest).await.unwrap();
        assert_eq!(
            service
                .public_record(&article.id)
                .await
                .unwrap()
                .unwrap()
                .data["title"],
            "Editor B"
        );
    }

    #[tokio::test]
    async fn media_uploads_protect_file_facts_and_follow_reference_rules() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      image: {type: relation, to: media}\n",
            )
            .unwrap(),
        );
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let root = std::env::temp_dir().join(format!("seder-media-service-{}", std::process::id()));
        let service =
            ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 64));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";

        for (name, bytes, message) in [
            ("empty.png", &b""[..], "Choose a file"),
            ("big.png", &[0_u8; 65][..], "larger than"),
            ("page.html", b"<html>", "Upload a JPEG"),
        ] {
            let Err(ApplicationError::Validation(errors)) = service.upload_media(name, bytes).await
            else {
                panic!("{name} was accepted");
            };
            assert_eq!(errors[0].path, "file");
            assert!(errors[0].message.contains(message), "{}", errors[0].message);
        }
        assert!(matches!(
            service
                .create_draft(MEDIA_TYPE, json!({"title": "x"}))
                .await,
            Err(ApplicationError::Validation(_))
        ));

        let media = service
            .upload_media("../Mapa Łodzi.png", png)
            .await
            .unwrap();
        assert_eq!(media.data["title"], "Mapa Łodzi");
        assert_eq!(media.data["filename"], "Mapa Łodzi.png");
        assert_eq!(media.data["mime"], "image/png");
        assert_eq!(media.data["width"], 3);
        let original = service
            .media_original(&media.id, true)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(original.bytes, png);

        let edited = service
            .update_draft(
                &media.id,
                json!({"title": "Map", "alt": "A map", "focal_x": 0.25, "mime": "text/html", "bytes": 1}),
            )
            .await
            .unwrap();
        assert_eq!(edited.data["mime"], "image/png");
        assert_eq!(edited.data["bytes"], png.len());
        assert_eq!(edited.data["alt"], "A map");

        let page = service
            .create_draft("pages", json!({"title": "Home", "image": media.id}))
            .await
            .unwrap();
        assert!(matches!(
            service.delete_draft(&media.id).await,
            Err(ApplicationError::RecordReferenced(_))
        ));
        service
            .update_draft(&page.id, json!({"title": "Home"}))
            .await
            .unwrap();

        service.unpublish(&media.id).await.unwrap();
        assert!(service
            .media_original(&media.id, true)
            .await
            .unwrap()
            .is_none());
        assert!(service
            .media_original(&media.id, false)
            .await
            .unwrap()
            .is_some());
        assert!(service.delete_draft(&media.id).await.unwrap());
        assert!(
            root.join("originals")
                .join(format!("{}.png", media.id))
                .exists(),
            "trashing keeps the original until the record is purged"
        );
        assert!(service.purge_record(&media.id).await.unwrap());
        assert!(!root
            .join("originals")
            .join(format!("{}.png", media.id))
            .exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn media_variants_crop_at_the_focal_point_and_follow_publication() {
        use image::{GenericImageView, ImageFormat, Rgba, RgbaImage};
        let registry =
            Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let root = std::env::temp_dir().join(format!("seder-variants-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = MediaStore::new(&root, 1024 * 1024)
            .with_derivatives(media::DEFAULT_PRESETS)
            .unwrap();
        assert_eq!(store.preset_names(), ["card", "large", "lqip", "thumb"]);
        let service = ContentService::new(registry, repository).with_media_store(store);

        // Red on the left half, blue on the right.
        let picture = RgbaImage::from_fn(400, 200, |x, _| {
            if x < 200 {
                Rgba([220, 20, 20, 255])
            } else {
                Rgba([20, 20, 220, 255])
            }
        });
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(picture)
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let media = service.upload_media("split.png", &png).await.unwrap();
        let headers = axum::http::HeaderMap::new();
        let centre = |focal_x: f64| {
            let service = &service;
            let id = media.id.clone();
            let headers = headers.clone();
            async move {
                service
                    .update_draft(
                        &id,
                        json!({"title": "Split", "focal_x": focal_x, "focal_y": 0.5}),
                    )
                    .await
                    .unwrap();
                service.publish(&id).await.unwrap();
                let response = service
                    .media_variant(&id, "thumb", "png", true, &headers)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(response.status(), 200);
                assert_eq!(response.headers()["content-type"], "image/png");
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let variant = image::load_from_memory(&body).unwrap();
                assert_eq!(variant.dimensions(), (320, 320));
                variant.get_pixel(160, 160)
            }
        };
        assert!(
            centre(0.05).await[0] > 150,
            "a left focal point keeps the red half"
        );
        assert!(
            centre(0.95).await[2] > 150,
            "a right focal point keeps the blue half"
        );

        // Built-in LQIP preset renders a tiny 32px blurred placeholder (ADR 0080).
        let lqip_resp = service
            .media_variant(&media.id, "lqip", "png", true, &headers)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lqip_resp.status(), 200);
        let lqip_bytes = axum::body::to_bytes(lqip_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let lqip_img = image::load_from_memory(&lqip_bytes).unwrap();
        assert_eq!(lqip_img.width(), 32);

        // Non-destructive CropBox isolates the blue right half even when focal_x is left.
        service
            .update_draft(
                &media.id,
                json!({
                    "title": "Split",
                    "focal_x": 0.05,
                    "focal_y": 0.5,
                    "crop_x": 0.5,
                    "crop_y": 0.0,
                    "crop_w": 0.5,
                    "crop_h": 1.0
                }),
            )
            .await
            .unwrap();
        service.publish(&media.id).await.unwrap();
        let cropped_resp = service
            .media_variant(&media.id, "thumb", "png", true, &headers)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cropped_resp.status(), 200);
        let cropped_bytes = axum::body::to_bytes(cropped_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let cropped_img = image::load_from_memory(&cropped_bytes).unwrap();
        let px = cropped_img.get_pixel(160, 160);
        assert!(
            px[2] > 150 && px[0] < 80,
            "crop box isolates the right blue half: got {px:?}"
        );

        for (preset, extension) in [("missing", "png"), ("thumb", "gif"), ("thumb", "")] {
            assert!(service
                .media_variant(&media.id, preset, extension, true, &headers)
                .await
                .unwrap()
                .is_none());
        }
        let svg = service
            .upload_media("logo.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>")
            .await
            .unwrap();
        assert!(service
            .media_variant(&svg.id, "thumb", "webp", true, &headers)
            .await
            .unwrap()
            .is_none());

        let assets = service
            .referenced_media(
                "articles",
                &json!({"cover_image": media.id}),
                RenderMode::Published,
            )
            .await
            .unwrap();
        assert_eq!(
            assets[&media.id]["variants"]["card"],
            format!("/media/{}/card.webp", media.id)
        );

        let article = service
            .create_draft(
                "articles",
                json!({"title": "Split", "cover_image": media.id, "body": {"type": "doc", "content": [
                    {"type": "image", "attrs": {"media": media.id, "alt": "Split"}}
                ]}}),
            )
            .await
            .unwrap();
        service.publish(&article.id).await.unwrap();
        let public = service.public_record(&article.id).await.unwrap().unwrap();
        let html = service
            .render_composition(
                include_str!("../../../themes/default/templates/record.html"),
                &public,
                RenderMode::Published,
            )
            .await
            .unwrap();
        assert!(
            html.contains(&format!("/media/{}/large.webp\" alt=\"Split\"", media.id)),
            "{html}"
        );
        assert!(html.contains(&format!("&#x2f;media&#x2f;{}&#x2f;large.webp", media.id)));
        service.delete_draft(&article.id).await.unwrap();

        service.unpublish(&media.id).await.unwrap();
        assert!(service
            .media_variant(&media.id, "thumb", "webp", true, &headers)
            .await
            .unwrap()
            .is_none());
        assert!(service
            .media_variant(&media.id, "thumb", "webp", false, &headers)
            .await
            .unwrap()
            .is_some());

        let cached_files = || {
            fn count(path: &std::path::Path) -> usize {
                std::fs::read_dir(path).map_or(0, |entries| {
                    entries
                        .flatten()
                        .map(|entry| {
                            let path = entry.path();
                            if path.is_dir() {
                                count(&path)
                            } else {
                                1
                            }
                        })
                        .sum()
                })
            }
            count(&root.join("cache"))
        };
        assert!(cached_files() > 0);
        service.delete_draft(&media.id).await.unwrap();
        service.delete_draft(&svg.id).await.unwrap();
        service.purge_record(&media.id).await.unwrap();
        service.purge_record(&svg.id).await.unwrap();
        assert_eq!(cached_files(), 0, "deleting media purges its variants");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn rich_text_images_reference_media_and_render_per_use_text() {
        let registry =
            Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let root = std::env::temp_dir().join(format!("seder-rich-images-{}", std::process::id()));
        let service = ContentService::new(registry, repository)
            .with_media_store(MediaStore::new(&root, 1024));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let image = service.upload_media("pier.png", png).await.unwrap();
        let pdf = service
            .upload_media("notes.pdf", b"%PDF-1.7\n")
            .await
            .unwrap();
        let body = |media: &str| {
            json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "Before"}]},
                {"type": "image", "attrs": {"media": media, "alt": "Pier <north>", "caption": "Gdańsk & Sopot"}}
            ]})
        };
        let Err(ApplicationError::Validation(errors)) = service
            .create_draft("articles", json!({"title": "x", "body": body(&pdf.id)}))
            .await
        else {
            panic!("a PDF was accepted as a rich text image");
        };
        assert_eq!(errors[0].path, "body.content[1].attrs.media");
        assert!(matches!(
            service
                .create_draft("articles", json!({"title": "x", "body": body("missing")}))
                .await,
            Err(ApplicationError::InvalidRelation(_))
        ));

        let article = service
            .create_draft(
                "articles",
                json!({"title": "Harbour", "body": body(&image.id)}),
            )
            .await
            .unwrap();
        assert_eq!(
            article.data["body"]["content"][1]["attrs"]["media"],
            image.id
        );
        service.publish(&article.id).await.unwrap();
        assert!(matches!(
            service.delete_draft(&image.id).await,
            Err(ApplicationError::RecordReferenced(_))
        ));
        let public = service.public_record(&article.id).await.unwrap().unwrap();
        let template = include_str!("../../../themes/default/templates/record.html");
        let html = service
            .render_composition(template, &public, RenderMode::Published)
            .await
            .unwrap();
        assert!(html.contains(&format!(
            "<figure><img src=\"/media/{}/original.png\" alt=\"Pier &lt;north&gt;\" width=\"3\" height=\"2\" loading=\"lazy\"><figcaption>Gdańsk &amp; Sopot</figcaption></figure>",
            image.id
        )), "{html}");

        service.unpublish(&image.id).await.unwrap();
        let html = service
            .render_composition(template, &public, RenderMode::Published)
            .await
            .unwrap();
        assert!(
            !html.contains("<figure><img"),
            "unpublished media stay out of public pages"
        );
        let preview = service
            .render_composition(template, &public, RenderMode::Draft)
            .await
            .unwrap();
        assert!(preview.contains(&format!("/admin/media/{}/original", image.id)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn table_fields_reference_cell_images_and_render_in_the_default_theme() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      prices: {type: table, cells: [text, image]}\n",
            )
            .unwrap(),
        );
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let root = std::env::temp_dir().join(format!("seder-table-field-{}", std::process::id()));
        let service = ContentService::new(registry, repository)
            .with_media_store(MediaStore::new(&root, 1024));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let image = service.upload_media("ferry.png", png).await.unwrap();
        let pdf = service
            .upload_media("fares.pdf", b"%PDF-1.7\n")
            .await
            .unwrap();
        let prices = |media: &str| {
            json!({"type": "table", "content": [{"type": "tableRow", "content": [
                {"type": "tableHeader", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Ferry <fast>"}]}]},
                {"type": "tableHeader", "content": [{"type": "image", "attrs": {"media": media, "alt": "Ferry"}}]}
            ]}]})
        };
        let Err(ApplicationError::Validation(errors)) = service
            .create_draft("pages", json!({"title": "x", "prices": prices(&pdf.id)}))
            .await
        else {
            panic!("a PDF was accepted as a table image");
        };
        assert_eq!(
            errors[0].path,
            "prices.content[0].content[1].content[0].attrs.media"
        );

        let page = service
            .create_draft(
                "pages",
                json!({"title": "Fares", "prices": prices(&image.id)}),
            )
            .await
            .unwrap();
        service.publish(&page.id).await.unwrap();
        assert!(matches!(
            service.delete_draft(&image.id).await,
            Err(ApplicationError::RecordReferenced(_))
        ));
        let public = service.public_record(&page.id).await.unwrap().unwrap();
        let template = include_str!("../../../themes/default/templates/record.html");
        let html = service
            .render_composition(template, &public, RenderMode::Published)
            .await
            .unwrap();
        assert!(html.contains(&format!(
            "<table><tbody><tr><th scope=\"col\"><p>Ferry &lt;fast&gt;</p></th><th scope=\"col\"><figure><img src=\"/media/{}/original.png\" alt=\"Ferry\" width=\"3\" height=\"2\" loading=\"lazy\"></figure></th></tr></tbody></table>",
            image.id
        )), "{html}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn asset_fields_check_kinds_limits_and_resolve_published_media() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      cover_image: {type: image}\n      download: {type: file}\n      gallery: {type: image, multiple: true, limit: 2}\n",
            )
            .unwrap(),
        );
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let root = std::env::temp_dir().join(format!("seder-asset-fields-{}", std::process::id()));
        let service = ContentService::new(registry, repository)
            .with_media_store(MediaStore::new(&root, 1024));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let first = service.upload_media("first.png", png).await.unwrap();
        let second = service.upload_media("second.png", png).await.unwrap();
        let pdf = service
            .upload_media("report.pdf", b"%PDF-1.7\n")
            .await
            .unwrap();
        service
            .update_draft(
                &first.id,
                json!({"title": "First", "alt": "A \"quoted\" <harbour>"}),
            )
            .await
            .unwrap();
        service.publish(&first.id).await.unwrap();

        let Err(ApplicationError::Validation(errors)) = service
            .create_draft(
                "pages",
                json!({"title": "x", "cover_image": pdf.id, "gallery": [first.id, pdf.id]}),
            )
            .await
        else {
            panic!("a PDF was accepted in an image field");
        };
        let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
        assert_eq!(paths, ["cover_image", "gallery[1]"]);
        assert!(matches!(
            service
                .create_draft(
                    "pages",
                    json!({"title": "x", "gallery": [first.id, second.id, first.id]})
                )
                .await,
            Err(ApplicationError::Validation(_))
        ));
        assert!(matches!(
            service
                .create_draft("pages", json!({"title": "x", "download": "missing"}))
                .await,
            Err(ApplicationError::InvalidRelation(_))
        ));

        let page = service
            .create_draft(
                "pages",
                json!({"title": "Harbour", "cover_image": first.id, "download": pdf.id, "gallery": [second.id, first.id]}),
            )
            .await
            .unwrap();
        service.publish(&page.id).await.unwrap();
        let public = service.public_record(&page.id).await.unwrap().unwrap();
        assert_eq!(public.data["gallery"], json!([second.id, first.id]));

        service.unpublish(&second.id).await.unwrap();
        let assets = service
            .referenced_media("pages", &public.data, RenderMode::Published)
            .await
            .unwrap();
        assert_eq!(assets.len(), 2, "unpublished media are left out");
        assert_eq!(
            assets[&first.id]["url"],
            format!("/media/{}/original.png", first.id)
        );
        assert_eq!(assets[&pdf.id]["mime"], "application/pdf");
        let drafts = service
            .referenced_media("pages", &public.data, RenderMode::Draft)
            .await
            .unwrap();
        assert_eq!(
            drafts[&second.id]["url"],
            format!("/admin/media/{}/original", second.id)
        );

        let html = service
            .render_composition(
                include_str!("../../../themes/default/templates/record.html"),
                &public,
                RenderMode::Published,
            )
            .await
            .unwrap();
        assert!(html.contains(&format!(
            // MiniJinja escapes `/` in attributes; browsers decode it.
            "<img src=\"&#x2f;media&#x2f;{}&#x2f;original.png\" alt=\"A &quot;quoted&quot; &lt;harbour&gt;\" width=\"3\" height=\"2\"",
            first.id
        )));
        assert_eq!(
            html.matches("<img").count(),
            2,
            "cover and the published gallery image"
        );
        assert!(matches!(
            service.delete_draft(&first.id).await,
            Err(ApplicationError::RecordReferenced(_))
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn schedules_validate_times_and_record_failed_publications() {
        let registry =
            Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository);
        let target = service
            .create_draft("articles", json!({"title": "Target"}))
            .await
            .unwrap();
        let host = service
            .create_draft(
                "articles",
                json!({"title": "Host", "related_article": target.id}),
            )
            .await
            .unwrap();
        async fn current(service: &ContentService, id: &str) -> Publication {
            let mut states = service.publication(&[id.to_string()]).await.unwrap();
            states.remove(id).unwrap()
        }
        let state = current(&service, &host.id).await;
        let change = |publish_at, unpublish_at, state: &Publication| ScheduleChange {
            version: state.schedule.version,
            revision: state.draft_revision,
            publish_at,
            unpublish_at,
        };
        for (publish_at, unpublish_at) in
            [(Some(10), None), (Some(200), Some(150)), (None, Some(200))]
        {
            assert!(matches!(
                service
                    .change_schedule(&host.id, change(publish_at, unpublish_at, &state), 100)
                    .await,
                Err(ApplicationError::InvalidSchedule(_))
            ));
        }
        service
            .change_schedule(&host.id, change(Some(200), None, &state), 100)
            .await
            .unwrap();
        assert!(matches!(
            service
                .change_schedule(&host.id, change(Some(300), None, &state), 100)
                .await,
            Err(ApplicationError::ScheduleConflict)
        ));

        // The draft drops the reference, so the target can be deleted, but the
        // pinned revision still points at it.
        service
            .update_draft(&host.id, json!({"title": "Host"}))
            .await
            .unwrap();
        assert!(service.delete_draft(&target.id).await.unwrap());
        service.apply_due_schedules(200).await.unwrap();
        assert!(service.public_record(&host.id).await.unwrap().is_none());
        let failed = current(&service, &host.id).await;
        assert!(failed
            .schedule
            .error
            .as_deref()
            .is_some_and(|error| error.contains("related_article")));
        service.apply_due_schedules(300).await.unwrap();
        assert!(service.public_record(&host.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn two_hosts_resolve_the_same_component_at_publication_without_losing_order() {
        let registry =
            Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository.clone());
        let template = include_str!("../../../themes/default/templates/record.html");
        let component = service.create_draft("calls_to_action", json!({
            "title": "Registration", "label": "Join & learn", "destination": "https://example.com/signup"
        })).await.unwrap();
        let inline = json!({"type":"text", "data":{"content":"Local text"}});
        let reference = json!({"type":"cta", "ref":component.id});
        let first = service
            .create_draft(
                "articles",
                json!({"title":"First","body_blocks":[inline,reference]}),
            )
            .await
            .unwrap();
        let second = service
            .create_draft(
                "articles",
                json!({"title":"Second","body_blocks":[reference,inline]}),
            )
            .await
            .unwrap();
        assert!(service.publish(&first.id).await.unwrap());
        assert!(service.publish(&second.id).await.unwrap());
        let first_public = service.public_record(&first.id).await.unwrap().unwrap();
        let second_public = service.public_record(&second.id).await.unwrap().unwrap();
        let render = |record, mode| service.render_composition(template, record, mode);
        assert!(!render(&first_public, RenderMode::Published)
            .await
            .unwrap()
            .contains("Join"));
        assert!(render(&first, RenderMode::Draft)
            .await
            .unwrap()
            .contains("Join &amp; learn"));

        assert!(service.publish(&component.id).await.unwrap());
        let first_html = render(&first_public, RenderMode::Published).await.unwrap();
        let second_html = render(&second_public, RenderMode::Published).await.unwrap();
        let link = "<a href=\"https:&#x2f;&#x2f;example.com&#x2f;signup\">Join &amp; learn</a>";
        assert!(
            first_html.contains(link) && second_html.contains(link),
            "{first_html}\n{second_html}"
        );
        assert!(first_html.find("Local text") < first_html.find(link));
        assert!(second_html.find(link) < second_html.find("Local text"));

        service.update_draft(&component.id, json!({
            "title": "Registration", "label": "Register today", "destination": "https://example.com/register"
        })).await.unwrap();
        assert!(render(&first_public, RenderMode::Published)
            .await
            .unwrap()
            .contains(link));
        assert!(render(&second, RenderMode::Draft)
            .await
            .unwrap()
            .contains("Register today"));
        assert!(service.publish(&component.id).await.unwrap());
        for host in [&first_public, &second_public] {
            assert!(render(host, RenderMode::Published)
                .await
                .unwrap()
                .contains("Register today"));
        }

        let stale = repository
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title":"Stale","body_blocks":[{"type":"cta","ref":"missing"}]}),
                locale: Some("pl".to_string()),
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert!(render(&stale, RenderMode::Draft)
            .await
            .unwrap()
            .contains("body_blocks[0].ref: component &#x27;missing&#x27; is unavailable for pl"));
        assert!(!render(&stale, RenderMode::Published)
            .await
            .unwrap()
            .contains("unavailable"));
    }

    #[test]
    fn collection_relation_values_keep_indexed_paths() {
        let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      sections:\n        type: collection\n        fields:\n          author:\n            type: relation\n            to: authors\n  authors:\n    name: Authors\n    singular_name: Author\n    fields:\n      name:\n        type: text\n",
        )
        .unwrap();
        let field = &registry.collections["articles"].fields["sections"];
        let mut references = Vec::new();

        collect_relation_references(
            "sections",
            field,
            &json!([{"author": "author-1"}, {"author": "author-2"}]),
            &mut references,
        );

        assert_eq!(
            references,
            vec![
                RelationReference {
                    path: "sections[0].author".to_string(),
                    target_type: "authors".to_string(),
                    target_id: "author-1".to_string(),
                    filter: Map::new(),
                },
                RelationReference {
                    path: "sections[1].author".to_string(),
                    target_type: "authors".to_string(),
                    target_id: "author-2".to_string(),
                    filter: Map::new(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn draft_preview_and_published_rendering_share_the_same_content_rules() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      published:\n        type: boolean\n        default: false\n      summary:\n        type: textarea\n        default: Draft summary\n      status:\n        type: select\n        options:\n          draft: Draft\n          live: Live\n        default: draft\n      sections:\n        type: collection\n        fields:\n          heading:\n            type: text\n",
            )
            .unwrap(),
        );
        let repository = storage::create_repository(":memory:").await.unwrap();
        let service = ContentService::new(registry, Arc::from(repository));
        let draft = service
            .create_draft("articles", json!({"title": "<script>alert(1)</script>"}))
            .await
            .unwrap();

        assert!(service.public_record(&draft.id).await.unwrap().is_none());
        assert_eq!(draft.data["published"], false);
        assert_eq!(draft.data["summary"], "Draft summary");
        assert_eq!(draft.data["status"], "draft");
        assert_eq!(draft.data["sections"], json!([]));
        let preview = service.preview(&draft.id).await.unwrap().unwrap();
        let html = render_record("<h1>{{ record.data.title }}</h1>", &preview).unwrap();
        assert!(html.contains("&lt;script&gt;"));

        service.publish(&draft.id).await.unwrap();
        assert_eq!(
            service
                .public_record(&draft.id)
                .await
                .unwrap()
                .unwrap()
                .data,
            draft.data
        );
    }

    #[tokio::test]
    async fn publishing_scalar_values_are_prepared_across_the_lifecycle() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      slug:\n        type: slug\n        required: true\n        uses: title\n        max_length: 100\n      publication_date:\n        type: date\n        default: '2026-12-13'\n      published_at:\n        type: datetime\n        default: '2026-12-13T12:15:30+02:00'\n      rating:\n        type: number\n        min: 0\n        max: 5\n        default: 1.5\n      metadata:\n        type: set\n        fields:\n          slug:\n            type: slug\n          published_at:\n            type: datetime\n",
            )
            .unwrap(),
        );
        let repository = storage::create_repository(":memory:").await.unwrap();
        let service = ContentService::new(registry, Arc::from(repository));
        let draft = service
            .create_draft(
                "articles",
                json!({
                    "title": "Zażółć gęślą jaźń",
                    "published_at": "2026-12-13T14:30:00+02:00",
                    "rating": 4.5,
                    "metadata": {
                        "slug": "Déjà vu",
                        "published_at": "2026-12-13T12:15:30+02:00"
                    }
                }),
            )
            .await
            .unwrap();

        assert_eq!(draft.data["slug"], "zazolc-gesla-jazn");
        assert_eq!(draft.data["publication_date"], "2026-12-13");
        assert_eq!(draft.data["published_at"], "2026-12-13T12:30:00Z");
        assert_eq!(draft.data["rating"], 4.5);
        assert_eq!(draft.data["metadata"]["slug"], "deja-vu");
        assert_eq!(
            draft.data["metadata"]["published_at"],
            "2026-12-13T10:15:30Z"
        );

        let updated = service
            .update_draft(&draft.id, json!({"title": "A completely different title"}))
            .await
            .unwrap();
        assert_eq!(updated.data["slug"], "zazolc-gesla-jazn");
        assert_eq!(updated.data["published_at"], "2026-12-13T10:15:30Z");

        let regenerated = service
            .update_draft(
                &draft.id,
                json!({"title": "A completely different title", "slug": ""}),
            )
            .await
            .unwrap();
        assert_eq!(regenerated.data["slug"], "a-completely-different-title");

        let overridden = service
            .update_draft(
                &draft.id,
                json!({"title": "Ignored for slug", "slug": "Własny Slug"}),
            )
            .await
            .unwrap();
        assert_eq!(overridden.data["slug"], "wlasny-slug");
    }

    #[tokio::test]
    async fn trashed_records_leave_active_reads_and_restore_or_purge_cleanly() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      slug: {type: slug}
"#,
            )
            .unwrap(),
        );
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository);
        let first = service
            .create_draft("articles", json!({"title": "One", "slug": "hello"}))
            .await
            .unwrap();

        assert!(service
            .delete_draft_by(&first.id, Some("user-1"))
            .await
            .unwrap());
        assert!(service.preview(&first.id).await.unwrap().is_none());
        let trashed = service.read_trashed(&first.id).await.unwrap().unwrap();
        assert_eq!(trashed.deleted_by.as_deref(), Some("user-1"));
        assert_eq!(service.list_trash(None, 10, 0).await.unwrap().len(), 1);

        // A trashed record does not hold its slug.
        let replacement = service
            .create_draft("articles", json!({"title": "Two", "slug": "hello"}))
            .await
            .unwrap();
        // Restoring now collides with the live slug and must fail without overwriting.
        assert!(matches!(
            service.restore_record(&first.id).await,
            Err(ApplicationError::Validation(_))
        ));
        assert!(service.read_trashed(&first.id).await.unwrap().is_some());

        assert!(service.delete_draft(&replacement.id).await.unwrap());
        let restored = service.restore_record(&first.id).await.unwrap().unwrap();
        assert_eq!(restored.data["slug"], "hello");
        assert!(service.read_trashed(&first.id).await.unwrap().is_none());
        assert!(service.preview(&first.id).await.unwrap().is_some());

        // Retention: nothing is old enough at t=0; everything is at a far-future clock.
        assert!(service.delete_draft(&first.id).await.unwrap());
        assert_eq!(service.purge_expired_trash(0, 1).await.unwrap(), 0);
        assert_eq!(service.purge_expired_trash(i64::MAX, 1).await.unwrap(), 2);
        assert!(service.list_trash(None, 10, 0).await.unwrap().is_empty());
    }
}
