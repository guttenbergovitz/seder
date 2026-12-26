//! Draft creation and updates, revisions, slug rules and shape validation.

use crate::{
    media_references, prepare_fields, record_references, record_write_error, seo, slugify,
    upload_error, ApplicationError, AuditEvent, ContentService, CreateRecord, CreateRecordCommand,
    Field, FieldError, HierarchyParent, Record, RecordRevision, Registry, RelationReference,
    SearchScope, TypePolicy, UpdateRecord, UpdateRecordCommand, Value, MEDIA_FILE_FIELDS,
    MEDIA_TYPE, TAXONOMY_PARENT,
};

/// Metadata key and version of the relation reference index backfill.
const REVISION_REFERENCES_METADATA_KEY: &str = "revision_references_version";
const REVISION_REFERENCES_VERSION: &str = "1";

/// Slug values a record or translation claims in storage: one claim per non-empty slug field.
#[must_use]
pub fn extract_slug_claims(
    registry: &Registry,
    record_type: &str,
    data: &Value,
    scope: storage::ClaimScope,
    source: storage::ClaimSource,
    locale: Option<&str>,
) -> Vec<storage::SlugClaim> {
    let Some(definition) = registry.get_type(record_type) else {
        return Vec::new();
    };
    definition
        .fields
        .iter()
        .filter(|(_, field)| matches!(field, Field::Slug { .. }))
        .filter_map(|(name, _)| {
            data.get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(|value| storage::SlugClaim {
                    scope,
                    field: name.clone(),
                    locale: locale.unwrap_or("").to_owned(),
                    value: value.to_owned(),
                    source,
                })
        })
        .collect()
}

impl ContentService {
    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
    pub async fn create_draft(
        &self,
        record_type: &str,
        data: Value,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_by(record_type, data, None, None, None)
            .await
    }

    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
    pub async fn create_draft_by(
        &self,
        record_type: &str,
        data: Value,
        created_by: Option<String>,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_by(record_type, data, None, None, created_by)
            .await
    }

    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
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

    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
    pub async fn create_draft_localized_by(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_inner(
            record_type,
            data,
            locale,
            base_id,
            created_by,
            None,
            None,
        )
        .await
    }

    /// Creates a draft and persists `audit` in the same storage transaction so an audit
    /// write failure rolls back the record creation.
    ///
    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
    pub async fn create_draft_audited(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
        audit: &AuditEvent,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_inner(
            record_type,
            data,
            locale,
            base_id,
            created_by,
            Some(audit),
            None,
        )
        .await
    }

    /// Creates a draft and persists `audit` and `idempotency` completion in the same storage
    /// transaction so crashes after commit can never duplicate record creation on retry.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors create_draft_audited with optional transactional idempotency completion"
    )]
    /// # Errors
    ///
    /// Fails if the data or locale is invalid, a singleton already exists, a slug or idempotency claim conflicts, or the repository fails.
    pub async fn create_draft_audited_idempotent(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
        audit: &AuditEvent,
        idempotency: Option<&storage::IdempotencyComplete>,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized_inner(
            record_type,
            data,
            locale,
            base_id,
            created_by,
            Some(audit),
            idempotency,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared internal draft create supporting optional audit and idempotency completion"
    )]
    async fn create_draft_localized_inner(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&storage::IdempotencyComplete>,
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
        if let Some(requested) = locale.as_deref() {
            let supported = self.registry.locales.as_ref().is_some_and(|locales| {
                locales.is_supported(requested) || requested == locales.default
            });
            if !supported {
                return Err(ApplicationError::Validation(vec![FieldError {
                    path: "locale".to_string(),
                    message: format!("unsupported locale '{requested}'"),
                }]));
            }
        }
        if let Some(base) = base_id.as_deref() {
            // A translation can only hang off a base record of the same type, and not off
            // another translation.
            let target = self
                .repository
                .read(base)
                .await
                .map_err(ApplicationError::Storage)?;
            let valid = target.as_ref().is_some_and(|target| {
                target.record_type == record_type
                    && target.base_id.is_none()
                    && target.locale.as_deref() != locale.as_deref()
            });
            if !valid {
                return Err(ApplicationError::Validation(vec![FieldError {
                    path: "base_id".to_string(),
                    message: format!("base record '{base}' is not a base '{record_type}' record"),
                }]));
            }
        }
        self.insert_draft_audited(
            record_type,
            data,
            locale,
            base_id,
            created_by,
            None,
            audit,
            idempotency,
        )
        .await
    }

    /// Creates a draft under an ID taken from an export, so relations and media that name
    /// the record keep resolving on a fresh database. Only import uses this path.
    ///
    /// # Errors
    ///
    /// Fails if the identifier is taken or invalid, the type is unknown, the data is invalid or the repository fails.
    pub async fn create_draft_with_id(
        &self,
        id: &str,
        record_type: &str,
        data: Value,
    ) -> Result<Record, ApplicationError> {
        if !is_portable_record_id(id) {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: "id".to_string(),
                message: "record ids use 1 to 64 ASCII letters, digits, '-' or '_'".to_string(),
            }]));
        }
        if self.registry.get_type(record_type).is_none() {
            return Err(ApplicationError::NotFound(format!(
                "unknown content type '{record_type}'"
            )));
        }
        self.insert_draft(record_type, data, None, None, None, Some(id.to_string()))
            .await
    }

    pub(crate) async fn insert_draft(
        &self,
        record_type: &str,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
        fixed_id: Option<String>,
    ) -> Result<Record, ApplicationError> {
        self.insert_draft_audited(
            record_type,
            data,
            locale,
            base_id,
            created_by,
            fixed_id,
            None,
            None,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared internal draft insert supporting optional fixed ID, audit, and idempotency completion"
    )]
    async fn insert_draft_audited(
        &self,
        record_type: &str,
        mut data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        created_by: Option<String>,
        fixed_id: Option<String>,
        audit: Option<&AuditEvent>,
        idempotency: Option<&storage::IdempotencyComplete>,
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
        self.check_media_references(record_type, &data).await?;
        self.check_slug_uniqueness(record_type, &data, locale.as_deref(), None)
            .await?;
        let claims = self.slug_claims(
            record_type,
            &data,
            storage::ClaimScope::Record,
            storage::ClaimSource::Draft,
            locale.as_deref(),
        );
        let record = self
            .repository
            .create_record(CreateRecordCommand {
                record: &CreateRecord {
                    record_type: record_type.to_string(),
                    data,
                    locale,
                    base_id,
                    created_by,
                },
                references,
                singleton: self.registry.singletons.contains_key(record_type),
                claims: Some(claims),
                fixed_id,
                audit,
                idempotency,
            })
            .await
            .map_err(record_write_error)?;
        self.index_record(&record, SearchScope::Draft).await;
        Ok(record)
    }

    /// Validates a candidate draft payload without writing anything to storage.
    ///
    /// Checks schema field types, block variants, rich-text structure, image
    /// references, slug uniqueness, and relation target existence.
    ///
    /// # Errors
    ///
    /// Fails if the type is unknown, the data is invalid or the repository fails.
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
        // Mirror the write: an update keeps the stored slugs, then generated ones are
        // disambiguated. Base records only; translations take a different write path.
        if locale.is_none() {
            if let Some(id) = exclude_id {
                if let Some(current) = self
                    .repository
                    .read(id)
                    .await
                    .map_err(ApplicationError::Storage)?
                    .filter(|current| current.record_type == record_type)
                {
                    self.preserve_existing_slugs(record_type, &current.data, &mut data);
                }
            }
        }
        let generated_slugs = self.missing_slug_fields(record_type, &data);
        self.prepare_record(record_type, &mut data);
        if locale.is_none() {
            self.disambiguate_generated_slugs(
                record_type,
                &mut data,
                None,
                exclude_id,
                &generated_slugs,
            )
            .await?;
        }
        let references = self.validate_shape(record_type, &data)?;
        self.check_media_references(record_type, &data).await?;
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

    /// # Errors
    ///
    /// Fails if the record does not exist, the data is invalid, the revision is stale, or the repository fails.
    pub async fn update_draft(&self, id: &str, data: Value) -> Result<Record, ApplicationError> {
        self.update_draft_checked(id, data, None).await
    }

    /// # Errors
    ///
    /// Fails if the record does not exist, the data is invalid, the revision is stale, or the repository fails.
    pub async fn update_draft_checked(
        &self,
        id: &str,
        data: Value,
        expected_revision: Option<i64>,
    ) -> Result<Record, ApplicationError> {
        self.update_draft_inner(id, data, expected_revision, None, None)
            .await
    }

    /// Updates a draft and persists `audit` in the same storage transaction so an audit
    /// write failure rolls back the revision change.
    ///
    /// # Errors
    ///
    /// Fails if the record does not exist, the data is invalid, the revision is stale, or the repository fails.
    pub async fn update_draft_audited(
        &self,
        id: &str,
        data: Value,
        expected_revision: Option<i64>,
        audit: &AuditEvent,
    ) -> Result<Record, ApplicationError> {
        self.update_draft_inner(id, data, expected_revision, Some(audit), None)
            .await
    }

    /// An audited update that also sets a media record's file fields from `file`.
    pub(crate) async fn update_draft_with_file(
        &self,
        id: &str,
        data: Value,
        file: &Value,
        expected_revision: Option<i64>,
        audit: &AuditEvent,
    ) -> Result<Record, ApplicationError> {
        self.update_draft_inner(id, data, expected_revision, Some(audit), Some(file))
            .await
    }

    async fn update_draft_inner(
        &self,
        id: &str,
        data: Value,
        expected_revision: Option<i64>,
        audit: Option<&AuditEvent>,
        file: Option<&Value>,
    ) -> Result<Record, ApplicationError> {
        let current = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let mut data = data;
        if current.record_type == MEDIA_TYPE {
            // Only an upload sets the file facts: edits keep the stored ones, a replacement
            // and a restored revision bring their own.
            let file = file.unwrap_or(&current.data);
            if let Some(object) = data.as_object_mut() {
                for field in MEDIA_FILE_FIELDS {
                    match file.get(field) {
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
        self.check_media_references(&current.record_type, &data)
            .await?;
        self.check_slug_uniqueness(
            &current.record_type,
            &data,
            current.locale.as_deref(),
            Some(id),
        )
        .await?;
        let claims = self.slug_claims(
            &current.record_type,
            &data,
            storage::ClaimScope::Record,
            storage::ClaimSource::Draft,
            current.locale.as_deref(),
        );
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
            .update_record(UpdateRecordCommand {
                id,
                record: &UpdateRecord { data },
                references,
                parent,
                expected_revision,
                claims: Some(claims),
                audit,
            })
            .await
            .map_err(record_write_error)?;
        self.index_record(&record, SearchScope::Draft).await;
        Ok(record)
    }

    /// Lists stored revisions of `id` in reverse chronological order (ADR 0009, ADR 0072).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn list_revisions(&self, id: &str) -> Result<Vec<RecordRevision>, ApplicationError> {
        self.repository
            .list_revisions(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Restores historical `revision` as a new draft revision without rewriting history (ADR 0009).
    /// Restores an older revision as the new draft. Fields the role may not write keep their
    /// current values: an old revision must not overwrite a read-only or hidden field.
    ///
    /// # Errors
    ///
    /// Fails if the record or revision does not exist, or the repository fails.
    pub async fn restore_revision(
        &self,
        id: &str,
        revision: i64,
        policy: &TypePolicy,
    ) -> Result<Record, ApplicationError> {
        self.restore_revision_inner(id, revision, policy, None)
            .await
    }

    /// Restores `revision` as a new draft revision and writes `audit` in the same
    /// transaction.
    ///
    /// # Errors
    ///
    /// Fails if the record or revision does not exist, or the repository fails.
    pub async fn restore_revision_audited(
        &self,
        id: &str,
        revision: i64,
        policy: &TypePolicy,
        audit: &AuditEvent,
    ) -> Result<Record, ApplicationError> {
        self.restore_revision_inner(id, revision, policy, Some(audit))
            .await
    }

    async fn restore_revision_inner(
        &self,
        id: &str,
        revision: i64,
        policy: &TypePolicy,
        audit: Option<&AuditEvent>,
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
        let current = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?;
        let data = policy.preserve_unwritable_fields(
            &snapshot.data,
            current.as_ref().map(|record| &record.data),
        );
        self.update_draft_inner(id, data, None, audit, Some(&snapshot.data))
            .await
    }

    pub(crate) fn missing_slug_fields(&self, record_type: &str, data: &Value) -> Vec<String> {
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

    async fn slug_is_taken_by_other(
        &self,
        record_type: &str,
        field_name: &str,
        candidate: &str,
        locale: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<bool, ApplicationError> {
        for source in [storage::ClaimSource::Draft, storage::ClaimSource::Published] {
            let mut ids = self
                .repository
                .find_record_ids_by_slug_claim(record_type, field_name, candidate, source)
                .await
                .map_err(ApplicationError::Storage)?;
            if let Some(excluded) = exclude_id {
                ids.retain(|id| id != excluded);
            }
            if ids.is_empty() {
                continue;
            }
            let records = match source {
                storage::ClaimSource::Draft => self.repository.read_batch(&ids).await,
                storage::ClaimSource::Published => self.repository.read_published_batch(&ids).await,
            }
            .map_err(ApplicationError::Storage)?;
            for other in records.into_values() {
                if other.locale.as_deref() == locale
                    && other.data.get(field_name).and_then(Value::as_str) == Some(candidate)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(crate) async fn disambiguate_generated_slugs(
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
        let bases: Vec<(String, String, Option<usize>)> = {
            let Some(object) = data.as_object() else {
                return Ok(());
            };
            generated
                .iter()
                .filter_map(|field_name| {
                    let base = object
                        .get(field_name.as_str())
                        .and_then(Value::as_str)
                        .filter(|v| !v.is_empty())?
                        .to_owned();
                    let max_length = match definition.fields.get(field_name.as_str()) {
                        Some(Field::Slug { max_length, .. }) => *max_length,
                        _ => None,
                    };
                    Some((field_name.clone(), base, max_length))
                })
                .collect()
        };
        for (field_name, base, max_length) in bases {
            if !self
                .slug_is_taken_by_other(record_type, &field_name, &base, locale, exclude_id)
                .await?
            {
                continue;
            }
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
                if !self
                    .slug_is_taken_by_other(
                        record_type,
                        &field_name,
                        &candidate,
                        locale,
                        exclude_id,
                    )
                    .await?
                {
                    if let Some(object) = data.as_object_mut() {
                        object.insert(field_name, Value::String(candidate));
                    }
                    break;
                }
                suffix += 1;
            }
        }
        Ok(())
    }

    /// Slug values a record claims in storage: one claim per non-empty slug field.
    /// Storage refuses a write whose claims are held by another record (ADR 0089).
    pub(crate) fn slug_claims(
        &self,
        record_type: &str,
        data: &Value,
        scope: storage::ClaimScope,
        source: storage::ClaimSource,
        locale: Option<&str>,
    ) -> Vec<storage::SlugClaim> {
        extract_slug_claims(&self.registry, record_type, data, scope, source, locale)
    }

    /// Fills the relation reference index for revisions written before it existed. Runs once:
    /// the metadata key records the version that finished, so later starts skip the scan.
    /// Returns the number of revisions indexed.
    ///
    /// # Errors
    ///
    /// Fails if the repository cannot read revisions or store references.
    pub async fn backfill_revision_references(&self) -> Result<usize, ApplicationError> {
        const BATCH: usize = 500;
        let stored = self
            .repository
            .get_metadata(REVISION_REFERENCES_METADATA_KEY)
            .await
            .map_err(ApplicationError::Storage)?;
        if stored.as_deref() == Some(REVISION_REFERENCES_VERSION) {
            return Ok(0);
        }
        let mut indexed = 0;
        let mut after: Option<(String, i64)> = None;
        loop {
            let rows = self
                .repository
                .revision_rows_after(
                    after
                        .as_ref()
                        .map(|(id, revision)| (id.as_str(), *revision)),
                    BATCH,
                )
                .await
                .map_err(ApplicationError::Storage)?;
            for row in &rows {
                let references = record_references(&self.registry, &row.record_type, &row.data);
                self.repository
                    .replace_revision_references(&row.record_id, row.revision, &references)
                    .await
                    .map_err(ApplicationError::Storage)?;
                indexed += 1;
            }
            let Some(last) = rows.last() else { break };
            if rows.len() < BATCH {
                break;
            }
            after = Some((last.record_id.clone(), last.revision));
        }
        self.repository
            .set_metadata(
                REVISION_REFERENCES_METADATA_KEY,
                REVISION_REFERENCES_VERSION,
            )
            .await
            .map_err(ApplicationError::Storage)?;
        Ok(indexed)
    }

    /// Gives every existing record and translation its slug claims. A unit that clashes
    /// with another record's claim is reported and left unclaimed (ADR 0089).
    ///
    /// # Errors
    ///
    /// Fails if the repository cannot read records or store slug claims.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn backfill_slug_claims(&self) -> Result<Vec<String>, ApplicationError> {
        use storage::{ClaimScope, ClaimSource};
        let mut problems = Vec::new();
        let types: Vec<String> = self
            .registry
            .collections
            .keys()
            .chain(self.registry.singletons.keys())
            .cloned()
            .collect();
        let translation_locales: Vec<String> =
            self.registry.locales.as_ref().map_or_default(|locales| {
                locales
                    .supported
                    .iter()
                    .filter(|locale| **locale != locales.default)
                    .cloned()
                    .collect()
            });
        for record_type in &types {
            for record in self.all_records(record_type, false).await? {
                let claims = self.slug_claims(
                    record_type,
                    &record.data,
                    ClaimScope::Record,
                    ClaimSource::Draft,
                    record.locale.as_deref(),
                );
                self.restore_claims(
                    &mut problems,
                    &record.id,
                    ClaimScope::Record,
                    None,
                    ClaimSource::Draft,
                    claims,
                )
                .await;
                for locale in &translation_locales {
                    let Some(translation) = self
                        .repository
                        .get_translation(&record.id, locale)
                        .await
                        .map_err(ApplicationError::Storage)?
                    else {
                        continue;
                    };
                    let claims = self.slug_claims(
                        record_type,
                        &translation.data,
                        ClaimScope::Translation,
                        ClaimSource::Draft,
                        Some(locale),
                    );
                    self.restore_claims(
                        &mut problems,
                        &record.id,
                        ClaimScope::Translation,
                        Some(locale),
                        ClaimSource::Draft,
                        claims,
                    )
                    .await;
                    if let Some(published) = &translation.published_data {
                        let claims = self.slug_claims(
                            record_type,
                            published,
                            ClaimScope::Translation,
                            ClaimSource::Published,
                            Some(locale),
                        );
                        self.restore_claims(
                            &mut problems,
                            &record.id,
                            ClaimScope::Translation,
                            Some(locale),
                            ClaimSource::Published,
                            claims,
                        )
                        .await;
                    }
                }
            }
            for record in self.all_records(record_type, true).await? {
                let claims = self.slug_claims(
                    record_type,
                    &record.data,
                    ClaimScope::Record,
                    ClaimSource::Published,
                    record.locale.as_deref(),
                );
                self.restore_claims(
                    &mut problems,
                    &record.id,
                    ClaimScope::Record,
                    None,
                    ClaimSource::Published,
                    claims,
                )
                .await;
            }
        }
        Ok(problems)
    }

    async fn restore_claims(
        &self,
        problems: &mut Vec<String>,
        record_id: &str,
        scope: storage::ClaimScope,
        locale: Option<&str>,
        source: storage::ClaimSource,
        claims: Vec<storage::SlugClaim>,
    ) {
        if let Err(error) = self
            .repository
            .replace_slug_claims(record_id, scope, locale, source, claims)
            .await
        {
            problems.push(format!("{record_id} ({}): {error}", scope.as_str()));
        }
    }

    pub(crate) async fn check_slug_uniqueness(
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
        for &(field_name, candidate) in &slugs {
            if self
                .slug_is_taken_by_other(record_type, field_name, candidate, locale, exclude_id)
                .await?
            {
                return Err(ApplicationError::Validation(vec![FieldError {
                    path: field_name.to_string(),
                    message: format!("slug '{candidate}' is already in use by another record"),
                }]));
            }
        }
        Ok(())
    }

    /// Rejects media references that break the rule of the field holding
    /// them: image fields and rich text need images, and a field with `accept`
    /// needs one of the listed formats (ADR 0086). A media item's type is fixed
    /// at upload, so this holds once checked; missing records are reported by
    /// the storage reference check.
    pub(crate) async fn check_media_references(
        &self,
        record_type: &str,
        data: &Value,
    ) -> Result<(), ApplicationError> {
        let mut errors = Vec::new();
        for (reference, rule) in media_references(&self.registry, record_type, data) {
            let Some(target) = self.preview(&reference.target_id).await? else {
                continue;
            };
            let kind = (target.record_type == MEDIA_TYPE)
                .then(|| {
                    target.data["mime"]
                        .as_str()
                        .and_then(crate::media::MediaKind::from_mime)
                })
                .flatten();
            let allowed = match (&kind, &rule.accept) {
                (None, _) => false,
                (Some(kind), Some(accept)) => {
                    accept.iter().any(|name| name == kind.extension)
                        && (!rule.images_only || kind.mime.starts_with("image/"))
                }
                (Some(kind), None) => !rule.images_only || kind.mime.starts_with("image/"),
            };
            if !allowed {
                let message = match &rule.accept {
                    Some(accept) => format!("expected a file of type: {}", accept.join(", ")),
                    None => "expected an image from the media library".to_string(),
                };
                errors.push(FieldError {
                    path: reference.path,
                    message,
                });
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ApplicationError::Validation(errors))
        }
    }

    pub(crate) fn validate_shape(
        &self,
        record_type: &str,
        data: &Value,
    ) -> Result<Vec<RelationReference>, ApplicationError> {
        schema::validate::validate_record(record_type, data, &self.registry)
            .map_err(ApplicationError::Validation)?;
        Ok(record_references(&self.registry, record_type, data))
    }

    pub(crate) fn prepare_record(&self, record_type: &str, data: &mut Value) {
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

    pub(crate) fn preserve_existing_slugs(
        &self,
        record_type: &str,
        current: &Value,
        incoming: &mut Value,
    ) {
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

/// Record IDs that can appear in URLs and file names without escaping.
#[must_use]
pub fn is_portable_record_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
