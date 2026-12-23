//! Read-only store integrity verification (ADR 0093).
//!
//! Verifies stored records, published snapshots, translations, slug claims,
//! relation references, media references, and the full-text search index
//! against the active YAML schema without mutating storage.

use crate::*;
use schema::localisation::LocalisationMode;
use std::collections::{BTreeMap, BTreeSet};
use storage::{ClaimScope, ClaimSource, StoredSlugClaim};

/// Integrity domain checked by [`ContentService::verify_store`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VerificationCategory {
    Schema,
    Slugs,
    Relations,
    Media,
    Search,
}

impl VerificationCategory {
    pub const ALL: [Self; 5] = [
        Self::Schema,
        Self::Slugs,
        Self::Relations,
        Self::Media,
        Self::Search,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Slugs => "slugs",
            Self::Relations => "relations",
            Self::Media => "media",
            Self::Search => "search",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Schema => "Schema and structure",
            Self::Slugs => "Slug claims",
            Self::Relations => "Relations",
            Self::Media => "Media references",
            Self::Search => "Search index",
        }
    }
}

/// One integrity mismatch detected during store verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationIssue {
    pub category: VerificationCategory,
    pub record_type: String,
    pub record_id: Option<String>,
    pub path: Option<String>,
    pub message: String,
}

/// Counts of entities inspected during one verification run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerificationSummary {
    pub records_checked: usize,
    pub published_checked: usize,
    pub translations_checked: usize,
    pub slug_claims_checked: usize,
    pub search_entries_checked: usize,
    pub issues_found: usize,
}

/// Complete outcome of [`ContentService::verify_store`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationReport {
    pub summary: VerificationSummary,
    pub issues: Vec<VerificationIssue>,
}

impl VerificationReport {
    /// Returns `true` when every check passed with zero issues.
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty()
    }

    /// Returns all issues belonging to one category.
    pub fn issues_in(&self, category: VerificationCategory) -> Vec<&VerificationIssue> {
        self.issues
            .iter()
            .filter(|issue| issue.category == category)
            .collect()
    }

    /// Serialises the report as structured JSON for CI and scripting (`--json`).
    pub fn to_json(&self) -> Value {
        let issues: Vec<Value> = self
            .issues
            .iter()
            .map(|issue| {
                serde_json::json!({
                    "category": issue.category.as_str(),
                    "record_type": issue.record_type,
                    "record_id": issue.record_id,
                    "path": issue.path,
                    "message": issue.message,
                })
            })
            .collect();
        serde_json::json!({
            "ok": self.is_ok(),
            "summary": {
                "records_checked": self.summary.records_checked,
                "published_checked": self.summary.published_checked,
                "translations_checked": self.summary.translations_checked,
                "slug_claims_checked": self.summary.slug_claims_checked,
                "search_entries_checked": self.summary.search_entries_checked,
                "issues_found": self.summary.issues_found,
            },
            "issues": issues,
        })
    }
}

type SearchKey = (String, SearchScope, String);
type SearchValue = (String, String, String);
type ClaimSlot = (String, ClaimScope, String, String, String);

struct LoadedSnapshot {
    draft: Record,
    published: Option<Record>,
    translations: Vec<RecordTranslation>,
}

impl ContentService {
    /// Verifies the entire store against the active schema without writing anything.
    pub async fn verify_store(&self) -> Result<VerificationReport, ApplicationError> {
        let mut summary = VerificationSummary::default();
        let mut issues = Vec::new();

        // 1. Check for live records whose type no longer exists in the schema.
        let stored_types = self
            .repository
            .list_record_types()
            .await
            .map_err(ApplicationError::Storage)?;
        for record_type in stored_types {
            if self.registry.get_type(&record_type).is_none() {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Schema,
                    record_type,
                    record_id: None,
                    path: None,
                    message: "live records exist for a record type absent from the schema"
                        .to_string(),
                });
            }
        }

        // 2. Check hierarchical taxonomy cycles.
        for (key, taxonomy) in &self.registry.taxonomies {
            if taxonomy.hierarchical {
                if let Err(error) = self
                    .repository
                    .check_vocabulary_hierarchy(key, TAXONOMY_PARENT)
                    .await
                {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Schema,
                        record_type: key.clone(),
                        record_id: None,
                        path: Some(TAXONOMY_PARENT.to_string()),
                        message: error.to_string(),
                    });
                }
            }
        }

        // 3. Load every live draft, published snapshot and translation once.
        let mut live_by_id: HashMap<String, Record> = HashMap::new();
        let mut snapshots: Vec<LoadedSnapshot> = Vec::new();
        let mut expected_claims: BTreeSet<StoredSlugClaim> = BTreeSet::new();
        let mut expected_search: BTreeMap<SearchKey, SearchValue> = BTreeMap::new();

        let type_keys: Vec<String> = self
            .registry
            .all_types()
            .map(|(key, _)| key.to_string())
            .collect();

        for record_type in &type_keys {
            let drafts = self.all_records(record_type, false).await?;
            if self.registry.singletons.contains_key(record_type) && drafts.len() > 1 {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Schema,
                    record_type: record_type.clone(),
                    record_id: None,
                    path: None,
                    message: format!(
                        "singleton has {} live records (expected at most 1)",
                        drafts.len()
                    ),
                });
            }

            let published_records = self.all_records(record_type, true).await?;
            let mut published_by_id: HashMap<String, Record> = published_records
                .into_iter()
                .map(|record| (record.id.clone(), record))
                .collect();
            let draft_ids: Vec<String> = drafts.iter().map(|draft| draft.id.clone()).collect();
            let publications = if draft_ids.is_empty() {
                HashMap::new()
            } else {
                self.repository
                    .publication(&draft_ids)
                    .await
                    .map_err(ApplicationError::Storage)?
            };

            for draft in drafts {
                summary.records_checked += 1;
                live_by_id.insert(draft.id.clone(), draft.clone());

                let published = published_by_id.remove(&draft.id);
                if published.is_some() {
                    summary.published_checked += 1;
                } else if let Some(pub_meta) = publications.get(&draft.id) {
                    if pub_meta.status != PublicationStatus::Draft {
                        issues.push(VerificationIssue {
                            category: VerificationCategory::Schema,
                            record_type: draft.record_type.clone(),
                            record_id: Some(draft.id.clone()),
                            path: None,
                            message: "record is marked published but its published revision is missing from record_revisions".to_string(),
                        });
                    }
                }

                let translations = self
                    .repository
                    .list_translations(&draft.id)
                    .await
                    .map_err(ApplicationError::Storage)?;
                summary.translations_checked += translations.len();

                self.collect_expected_record_indices(
                    &draft,
                    published.as_ref(),
                    &translations,
                    &mut expected_claims,
                    &mut expected_search,
                );

                snapshots.push(LoadedSnapshot {
                    draft,
                    published,
                    translations,
                });
            }
        }

        // Trashed records retain draft translation slug claims until purged (ADR 0083/0089).
        self.collect_trashed_translation_claims(&mut expected_claims)
            .await?;

        // 4. Validate schema, translations, relations and media references against loaded live set.
        for snapshot in &snapshots {
            self.verify_snapshot_schema_and_refs(snapshot, &live_by_id, &mut issues);
        }

        // 5. Compare expected vs actual slug claims.
        self.verify_slug_claims_table(&expected_claims, &mut summary, &mut issues)
            .await?;

        // 6. Compare expected vs actual full-text search index rows.
        self.verify_search_index_table(&expected_search, &mut summary, &mut issues)
            .await?;

        summary.issues_found = issues.len();
        Ok(VerificationReport { summary, issues })
    }

    fn collect_expected_record_indices(
        &self,
        draft: &Record,
        published: Option<&Record>,
        translations: &[RecordTranslation],
        expected_claims: &mut BTreeSet<StoredSlugClaim>,
        expected_search: &mut BTreeMap<SearchKey, SearchValue>,
    ) {
        for claim in self.slug_claims(
            &draft.record_type,
            &draft.data,
            ClaimScope::Record,
            ClaimSource::Draft,
            draft.locale.as_deref(),
        ) {
            expected_claims.insert(into_stored_claim(&draft.record_type, &draft.id, claim));
        }
        if let Some((locale, title, body)) =
            self.expected_record_search_doc(draft, SearchScope::Draft)
        {
            expected_search.insert(
                (draft.id.clone(), SearchScope::Draft, locale),
                (draft.record_type.clone(), title, body),
            );
        }

        if let Some(published_record) = published {
            for claim in self.slug_claims(
                &published_record.record_type,
                &published_record.data,
                ClaimScope::Record,
                ClaimSource::Published,
                published_record.locale.as_deref(),
            ) {
                expected_claims.insert(into_stored_claim(
                    &published_record.record_type,
                    &published_record.id,
                    claim,
                ));
            }
            if let Some((locale, title, body)) =
                self.expected_record_search_doc(published_record, SearchScope::Published)
            {
                expected_search.insert(
                    (published_record.id.clone(), SearchScope::Published, locale),
                    (published_record.record_type.clone(), title, body),
                );
            }
        }

        for translation in translations {
            for claim in self.slug_claims(
                &draft.record_type,
                &translation.data,
                ClaimScope::Translation,
                ClaimSource::Draft,
                Some(&translation.locale),
            ) {
                expected_claims.insert(into_stored_claim(&draft.record_type, &draft.id, claim));
            }
            if let Some((title, body)) =
                self.expected_translation_search_doc(draft, &translation.data, SearchScope::Draft)
            {
                expected_search.insert(
                    (
                        draft.id.clone(),
                        SearchScope::Draft,
                        translation.locale.clone(),
                    ),
                    (draft.record_type.clone(), title, body),
                );
            }

            if let Some(published_data) = &translation.published_data {
                for claim in self.slug_claims(
                    &draft.record_type,
                    published_data,
                    ClaimScope::Translation,
                    ClaimSource::Published,
                    Some(&translation.locale),
                ) {
                    expected_claims.insert(into_stored_claim(&draft.record_type, &draft.id, claim));
                }
                if let Some(published_base) = published {
                    if let Some((title, body)) = self.expected_translation_search_doc(
                        published_base,
                        published_data,
                        SearchScope::Published,
                    ) {
                        expected_search.insert(
                            (
                                draft.id.clone(),
                                SearchScope::Published,
                                translation.locale.clone(),
                            ),
                            (draft.record_type.clone(), title, body),
                        );
                    }
                }
            }
        }
    }

    async fn collect_trashed_translation_claims(
        &self,
        expected_claims: &mut BTreeSet<StoredSlugClaim>,
    ) -> Result<(), ApplicationError> {
        const PAGE: usize = 200;
        let mut offset = 0;
        loop {
            let trashed = self
                .repository
                .list_trashed(None, PAGE, offset)
                .await
                .map_err(ApplicationError::Storage)?;
            for item in &trashed {
                let translations = self
                    .repository
                    .list_translations(&item.record.id)
                    .await
                    .map_err(ApplicationError::Storage)?;
                for translation in translations {
                    for claim in self.slug_claims(
                        &item.record.record_type,
                        &translation.data,
                        ClaimScope::Translation,
                        ClaimSource::Draft,
                        Some(&translation.locale),
                    ) {
                        expected_claims.insert(into_stored_claim(
                            &item.record.record_type,
                            &item.record.id,
                            claim,
                        ));
                    }
                }
            }
            if trashed.len() < PAGE {
                break;
            }
            offset += trashed.len();
        }
        Ok(())
    }

    fn verify_snapshot_schema_and_refs(
        &self,
        snapshot: &LoadedSnapshot,
        live_by_id: &HashMap<String, Record>,
        issues: &mut Vec<VerificationIssue>,
    ) {
        let record_type = &snapshot.draft.record_type;
        let record_id = &snapshot.draft.id;

        if let Err(errors) =
            schema::validate::validate_record(record_type, &snapshot.draft.data, &self.registry)
        {
            for error in errors {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Schema,
                    record_type: record_type.clone(),
                    record_id: Some(record_id.clone()),
                    path: Some(error.path),
                    message: format!("draft: {}", error.message),
                });
            }
        }
        self.verify_references_in(
            record_type,
            record_id,
            "draft",
            &snapshot.draft.data,
            live_by_id,
            issues,
        );

        if let Some(published) = &snapshot.published {
            if let Err(errors) =
                schema::validate::validate_record(record_type, &published.data, &self.registry)
            {
                for error in errors {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Schema,
                        record_type: record_type.clone(),
                        record_id: Some(record_id.clone()),
                        path: Some(error.path),
                        message: format!("published snapshot: {}", error.message),
                    });
                }
            }
            self.verify_references_in(
                record_type,
                record_id,
                "published snapshot",
                &published.data,
                live_by_id,
                issues,
            );
        }

        let Some(definition) = self.registry.get_type(record_type) else {
            return;
        };
        let mode = definition.localisation_policy().mode;
        for translation in &snapshot.translations {
            match &self.registry.locales {
                None => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Schema,
                        record_type: record_type.clone(),
                        record_id: Some(record_id.clone()),
                        path: Some(format!("translations.{}", translation.locale)),
                        message: "translation exists but the schema defines no locales".to_string(),
                    });
                }
                Some(locales) if !locales.is_supported(&translation.locale) => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Schema,
                        record_type: record_type.clone(),
                        record_id: Some(record_id.clone()),
                        path: Some(format!("translations.{}", translation.locale)),
                        message: format!(
                            "translation uses unsupported locale '{}'",
                            translation.locale
                        ),
                    });
                }
                Some(_) => {}
            }

            self.verify_translation_payload(
                record_type,
                record_id,
                definition,
                mode,
                &translation.locale,
                "draft",
                &snapshot.draft.data,
                &translation.data,
                live_by_id,
                issues,
            );
            if let Some(published_data) = &translation.published_data {
                let base = snapshot
                    .published
                    .as_ref()
                    .map_or(&snapshot.draft.data, |published| &published.data);
                self.verify_translation_payload(
                    record_type,
                    record_id,
                    definition,
                    mode,
                    &translation.locale,
                    "published",
                    base,
                    published_data,
                    live_by_id,
                    issues,
                );
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "verifies one translation payload against its base document and live reference map"
    )]
    fn verify_translation_payload(
        &self,
        record_type: &str,
        record_id: &str,
        definition: &schema::RecordType,
        mode: LocalisationMode,
        locale: &str,
        stage: &str,
        base_data: &Value,
        payload: &Value,
        live_by_id: &HashMap<String, Record>,
        issues: &mut Vec<VerificationIssue>,
    ) {
        let context = format!("translation '{locale}' ({stage})");
        match mode {
            LocalisationMode::Shared => {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Schema,
                    record_type: record_type.to_string(),
                    record_id: Some(record_id.to_string()),
                    path: Some(format!("translations.{locale}")),
                    message: format!("{context}: translation exists on a shared-mode record type"),
                });
            }
            LocalisationMode::Fields => {
                let Some(overlay) = payload.as_object() else {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Schema,
                        record_type: record_type.to_string(),
                        record_id: Some(record_id.to_string()),
                        path: Some(format!("translations.{locale}")),
                        message: format!("{context}: overlay must be a JSON object"),
                    });
                    return;
                };
                for key in overlay.keys() {
                    match definition.fields.get(key) {
                        Some(field) if field.is_localized() => {}
                        Some(_) => {
                            issues.push(VerificationIssue {
                                category: VerificationCategory::Schema,
                                record_type: record_type.to_string(),
                                record_id: Some(record_id.to_string()),
                                path: Some(format!("translations.{locale}.{key}")),
                                message: format!("{context}: field '{key}' is not localised"),
                            });
                        }
                        None => {
                            issues.push(VerificationIssue {
                                category: VerificationCategory::Schema,
                                record_type: record_type.to_string(),
                                record_id: Some(record_id.to_string()),
                                path: Some(format!("translations.{locale}.{key}")),
                                message: format!("{context}: unknown field '{key}'"),
                            });
                        }
                    }
                }
                let mut merged = base_data.as_object().cloned().unwrap_or_default();
                for (key, value) in overlay {
                    merged.insert(key.clone(), value.clone());
                }
                let merged_val = Value::Object(merged);
                if let Err(errors) =
                    schema::validate::validate_record(record_type, &merged_val, &self.registry)
                {
                    for error in errors {
                        issues.push(VerificationIssue {
                            category: VerificationCategory::Schema,
                            record_type: record_type.to_string(),
                            record_id: Some(record_id.to_string()),
                            path: Some(format!("translations.{locale}.{}", error.path)),
                            message: format!("{context}: {}", error.message),
                        });
                    }
                }
                self.verify_references_in(
                    record_type,
                    record_id,
                    &context,
                    payload,
                    live_by_id,
                    issues,
                );
            }
            LocalisationMode::Document => {
                if let Err(errors) =
                    schema::validate::validate_record(record_type, payload, &self.registry)
                {
                    for error in errors {
                        issues.push(VerificationIssue {
                            category: VerificationCategory::Schema,
                            record_type: record_type.to_string(),
                            record_id: Some(record_id.to_string()),
                            path: Some(format!("translations.{locale}.{}", error.path)),
                            message: format!("{context}: {}", error.message),
                        });
                    }
                }
                self.verify_references_in(
                    record_type,
                    record_id,
                    &context,
                    payload,
                    live_by_id,
                    issues,
                );
            }
        }
    }

    fn verify_references_in(
        &self,
        record_type: &str,
        record_id: &str,
        context: &str,
        data: &Value,
        live_by_id: &HashMap<String, Record>,
        issues: &mut Vec<VerificationIssue>,
    ) {
        for reference in record_references(&self.registry, record_type, data) {
            if reference.target_type == MEDIA_TYPE {
                continue;
            }
            match live_by_id.get(&reference.target_id) {
                None => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Relations,
                        record_type: record_type.to_string(),
                        record_id: Some(record_id.to_string()),
                        path: Some(reference.path),
                        message: format!(
                            "{context}: relation target '{}' (expected '{}') does not exist or is trashed",
                            reference.target_id, reference.target_type
                        ),
                    });
                }
                Some(target) if target.record_type != reference.target_type => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Relations,
                        record_type: record_type.to_string(),
                        record_id: Some(record_id.to_string()),
                        path: Some(reference.path),
                        message: format!(
                            "{context}: relation target '{}' has type '{}' (expected '{}')",
                            reference.target_id, target.record_type, reference.target_type
                        ),
                    });
                }
                Some(_) => {}
            }
        }

        for (reference, rule) in media_references(&self.registry, record_type, data) {
            match live_by_id.get(&reference.target_id) {
                None => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Media,
                        record_type: record_type.to_string(),
                        record_id: Some(record_id.to_string()),
                        path: Some(reference.path),
                        message: format!(
                            "{context}: media item '{}' does not exist or is trashed",
                            reference.target_id
                        ),
                    });
                }
                Some(target) => {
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
                        let detail = match &rule.accept {
                            Some(accept) => {
                                format!("expected a file of type: {}", accept.join(", "))
                            }
                            None => "expected an image from the media library".to_string(),
                        };
                        issues.push(VerificationIssue {
                            category: VerificationCategory::Media,
                            record_type: record_type.to_string(),
                            record_id: Some(record_id.to_string()),
                            path: Some(reference.path),
                            message: format!(
                                "{context}: media item '{}' violates field rule ({detail})",
                                reference.target_id
                            ),
                        });
                    }
                }
            }
        }
    }

    async fn verify_slug_claims_table(
        &self,
        expected_claims: &BTreeSet<StoredSlugClaim>,
        summary: &mut VerificationSummary,
        issues: &mut Vec<VerificationIssue>,
    ) -> Result<(), ApplicationError> {
        let actual_vec = self
            .repository
            .list_slug_claims()
            .await
            .map_err(ApplicationError::Storage)?;
        summary.slug_claims_checked = actual_vec.len().max(expected_claims.len());
        let actual_claims: BTreeSet<StoredSlugClaim> = actual_vec.into_iter().collect();

        // Detect uniqueness clashes across expected claims held by distinct records.
        let mut owners_by_slot: BTreeMap<ClaimSlot, BTreeSet<&str>> = BTreeMap::new();
        for claim in expected_claims {
            owners_by_slot
                .entry((
                    claim.record_type.clone(),
                    claim.scope,
                    claim.locale.clone(),
                    claim.field.clone(),
                    claim.value.clone(),
                ))
                .or_default()
                .insert(claim.record_id.as_str());
        }
        for ((record_type, scope, locale, field, value), owners) in owners_by_slot {
            if owners.len() > 1 {
                let ids: Vec<&str> = owners.into_iter().collect();
                issues.push(VerificationIssue {
                    category: VerificationCategory::Slugs,
                    record_type,
                    record_id: None,
                    path: Some(field),
                    message: format!(
                        "duplicate {} slug '{}'{} claimed by multiple records: {}",
                        scope.as_str(),
                        value,
                        format_locale_suffix(&locale),
                        ids.join(", ")
                    ),
                });
            }
        }

        for missing in expected_claims.difference(&actual_claims) {
            issues.push(VerificationIssue {
                category: VerificationCategory::Slugs,
                record_type: missing.record_type.clone(),
                record_id: Some(missing.record_id.clone()),
                path: Some(missing.field.clone()),
                message: format!(
                    "missing {} {} slug claim '{}'{}",
                    missing.scope.as_str(),
                    missing.source.as_str(),
                    missing.value,
                    format_locale_suffix(&missing.locale),
                ),
            });
        }

        for extra in actual_claims.difference(expected_claims) {
            issues.push(VerificationIssue {
                category: VerificationCategory::Slugs,
                record_type: extra.record_type.clone(),
                record_id: Some(extra.record_id.clone()),
                path: Some(extra.field.clone()),
                message: format!(
                    "orphaned or stale {} {} slug claim '{}'{}",
                    extra.scope.as_str(),
                    extra.source.as_str(),
                    extra.value,
                    format_locale_suffix(&extra.locale),
                ),
            });
        }

        Ok(())
    }

    async fn verify_search_index_table(
        &self,
        expected_search: &BTreeMap<SearchKey, SearchValue>,
        summary: &mut VerificationSummary,
        issues: &mut Vec<VerificationIssue>,
    ) -> Result<(), ApplicationError> {
        let actual_vec = self
            .repository
            .list_search_index_entries()
            .await
            .map_err(ApplicationError::Storage)?;
        summary.search_entries_checked = actual_vec.len().max(expected_search.len());

        let mut actual_search: BTreeMap<SearchKey, SearchValue> = BTreeMap::new();
        for entry in actual_vec {
            let key = (entry.record_id, entry.scope, entry.locale);
            let value = (entry.record_type, entry.title, entry.body);
            if actual_search.insert(key.clone(), value).is_some() {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Search,
                    record_type: String::new(),
                    record_id: Some(key.0),
                    path: None,
                    message: format!(
                        "duplicate {} search index row{}",
                        key.1.as_str(),
                        format_locale_suffix(&key.2)
                    ),
                });
            }
        }

        for (key, expected_val) in expected_search {
            match actual_search.get(key) {
                None => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Search,
                        record_type: expected_val.0.clone(),
                        record_id: Some(key.0.clone()),
                        path: None,
                        message: format!(
                            "missing {} search index row{}",
                            key.1.as_str(),
                            format_locale_suffix(&key.2)
                        ),
                    });
                }
                Some(actual_val) if actual_val != expected_val => {
                    issues.push(VerificationIssue {
                        category: VerificationCategory::Search,
                        record_type: expected_val.0.clone(),
                        record_id: Some(key.0.clone()),
                        path: None,
                        message: format!(
                            "stale {} search index row{} (run `seder reindex-search`)",
                            key.1.as_str(),
                            format_locale_suffix(&key.2)
                        ),
                    });
                }
                Some(_) => {}
            }
        }

        for (key, actual_val) in &actual_search {
            if !expected_search.contains_key(key) {
                issues.push(VerificationIssue {
                    category: VerificationCategory::Search,
                    record_type: actual_val.0.clone(),
                    record_id: Some(key.0.clone()),
                    path: None,
                    message: format!(
                        "orphaned {} search index row{}",
                        key.1.as_str(),
                        format_locale_suffix(&key.2)
                    ),
                });
            }
        }

        Ok(())
    }
}

fn into_stored_claim(
    record_type: &str,
    record_id: &str,
    claim: storage::SlugClaim,
) -> StoredSlugClaim {
    StoredSlugClaim {
        record_type: record_type.to_string(),
        scope: claim.scope,
        locale: claim.locale,
        field: claim.field,
        value: claim.value,
        source: claim.source,
        record_id: record_id.to_string(),
    }
}

fn format_locale_suffix(locale: &str) -> String {
    if locale.is_empty() {
        String::new()
    } else {
        format!(" (locale '{locale}')")
    }
}
