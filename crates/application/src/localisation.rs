use crate::{
    record_write_error, ApplicationError, ContentService, RenderMode, ResolvedRecord, TypePolicy,
};
use schema::{
    localisation::{LocalesConfig, LocalisationFallback, LocalisationMode},
    validate::FieldError,
    Field, RecordType,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use storage::{PublicationStatus, Record, RecordTranslation};

/// A published locale variant of a record, used for canonical URLs and `hreflang`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleAlternate {
    /// Locale code.
    pub locale: String,
    /// Slug of the record in this locale.
    pub slug: Option<String>,
    /// Whether this is the default locale.
    pub is_default: bool,
}

/// Editorial translation completeness and publication state for one locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleCompleteness {
    /// Locale code.
    pub locale: String,
    /// Whether this is the default locale.
    pub is_default: bool,
    /// Whether any translation exists for the locale.
    pub has_translation: bool,
    /// Publication state of the translation.
    pub publication_status: PublicationStatus,
    /// Number of localisable fields with a translation.
    pub translated_fields: usize,
    /// Number of localisable fields in the type.
    pub total_localisable_fields: usize,
    /// Names of localisable fields still untranslated.
    pub missing_fields: Vec<String>,
}

impl ContentService {
    /// Returns the instance locale configuration, if any.
    #[must_use]
    pub fn locales(&self) -> Option<&LocalesConfig> {
        self.registry.locales.as_ref()
    }

    /// Validates an optional locale query parameter against `registry.locales`.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError::InvalidQuery`] if the requested locale is not configured.
    pub fn resolve_locale_param(
        &self,
        requested: Option<&str>,
    ) -> Result<Option<String>, ApplicationError> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return Ok(requested.map(str::to_owned));
        };
        match requested {
            Some(locale) => {
                if !locales.is_supported(locale) {
                    return Err(ApplicationError::InvalidQuery(format!(
                        "unsupported locale '{locale}'"
                    )));
                }
                Ok(Some(locale.to_owned()))
            }
            None => Ok(Some(locales.default.clone())),
        }
    }

    /// Resolves a draft record view for `requested_locale` under its type policy.
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn preview_record_view_localized(
        &self,
        id: &str,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let Some(record) = self.preview(id).await? else {
            return Ok(None);
        };
        self.resolve_record_for_locale(record, requested_locale, RenderMode::Draft)
            .await
    }

    /// Resolves a published record view for `requested_locale` under its type policy.
    /// Hidden fields are removed at this boundary, so every public surface gets the
    /// same stripped result.
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn public_record_view_localized(
        &self,
        id: &str,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        Ok(self
            .unfiltered_public_record_view_localized(id, requested_locale)
            .await?
            .map(|resolved| self.public_resolved_view(resolved)))
    }

    /// Batch-resolves published localized views for every ID in `ids` in a constant number of
    /// storage queries (`read_batch`, `read_published_batch`, `list_translations_batch`, and
    /// `publication`), avoiding N+1 resolution on pages and `?expand=` lists (`seder-4os.5`).
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn public_record_views_localized_batch(
        &self,
        ids: &[String],
        requested_locale: Option<&str>,
    ) -> Result<HashMap<String, ResolvedRecord>, ApplicationError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        if let (Some(locales), Some(loc)) = (self.registry.locales.as_ref(), requested_locale) {
            if !locales.is_supported(loc) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "unsupported locale '{loc}'"
                )));
            }
        }
        let mut unique_ids: Vec<String> = ids.to_vec();
        unique_ids.sort();
        unique_ids.dedup();

        let base_drafts = self
            .repository
            .read_batch(&unique_ids)
            .await
            .map_err(ApplicationError::Storage)?;
        let published_bases = self
            .repository
            .read_published_batch(&unique_ids)
            .await
            .map_err(ApplicationError::Storage)?;

        let mut localized_ids = Vec::new();
        let mut fallback_ids = Vec::new();
        for (id, draft) in &base_drafts {
            if let Some(def) = self.registry.get_type(&draft.record_type) {
                if self.registry.locales.is_some()
                    && def.localisation_policy().mode != LocalisationMode::Shared
                {
                    localized_ids.push(id.clone());
                }
                if self.uses_publication_fallback(draft) {
                    fallback_ids.push(id.clone());
                }
            }
        }

        let mut translations_map = if localized_ids.is_empty() {
            HashMap::new()
        } else {
            self.repository
                .list_translations_batch(&localized_ids)
                .await
                .map_err(ApplicationError::Storage)?
        };
        let publications_map = if fallback_ids.is_empty() {
            HashMap::new()
        } else {
            self.publication(&fallback_ids).await?
        };

        let mut out = HashMap::with_capacity(unique_ids.len());
        for id in unique_ids {
            let Some(base_draft) = base_drafts.get(&id).cloned() else {
                continue;
            };
            let base_draft = self.public_record_view(base_draft);
            let Some(definition) = self.registry.get_type(&base_draft.record_type) else {
                continue;
            };
            let published_base = published_bases
                .get(&id)
                .cloned()
                .map(|r| self.public_record_view(r));
            let publication = publications_map.get(&id);
            let translations = translations_map.remove(&id).unwrap_or_default();

            let resolved = self.resolve_public_record_in_memory(
                base_draft,
                published_base,
                definition,
                requested_locale,
                translations,
                publication,
            );
            if let Some(resolved) = resolved {
                out.insert(id, self.public_resolved_view(resolved));
            }
        }
        Ok(out)
    }

    /// Batch-resolves draft localized views for every ID in `ids` in a constant number of
    /// storage queries (`seder-4os.5`).
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn preview_record_views_localized_batch(
        &self,
        ids: &[String],
        requested_locale: Option<&str>,
    ) -> Result<HashMap<String, ResolvedRecord>, ApplicationError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        if let (Some(locales), Some(loc)) = (self.registry.locales.as_ref(), requested_locale) {
            if !locales.is_supported(loc) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "unsupported locale '{loc}'"
                )));
            }
        }
        let mut unique_ids: Vec<String> = ids.to_vec();
        unique_ids.sort();
        unique_ids.dedup();

        let drafts = self
            .repository
            .read_batch(&unique_ids)
            .await
            .map_err(ApplicationError::Storage)?;
        let mut localized_ids = Vec::new();
        let mut fallback_ids = Vec::new();
        for (id, draft) in &drafts {
            if let Some(def) = self.registry.get_type(&draft.record_type) {
                if self.registry.locales.is_some()
                    && def.localisation_policy().mode != LocalisationMode::Shared
                {
                    localized_ids.push(id.clone());
                }
                if self.uses_publication_fallback(draft) {
                    fallback_ids.push(id.clone());
                }
            }
        }
        let mut translations_map = if localized_ids.is_empty() {
            HashMap::new()
        } else {
            self.repository
                .list_translations_batch(&localized_ids)
                .await
                .map_err(ApplicationError::Storage)?
        };
        let publications_map = if fallback_ids.is_empty() {
            HashMap::new()
        } else {
            self.publication(&fallback_ids).await?
        };

        let mut out = HashMap::with_capacity(drafts.len());
        for (id, record) in drafts {
            let publication = publications_map.get(&id);
            let translations = translations_map.remove(&id).unwrap_or_default();
            if let Some(resolved) = self.resolve_draft_record_in_memory(
                record,
                requested_locale,
                &translations,
                publication,
            ) {
                out.insert(id, resolved);
            }
        }
        Ok(out)
    }

    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    fn resolve_public_record_in_memory(
        &self,
        base_draft: Record,
        published_base: Option<Record>,
        definition: &RecordType,
        requested_locale: Option<&str>,
        translations: Vec<RecordTranslation>,
        publication: Option<&storage::Publication>,
    ) -> Option<ResolvedRecord> {
        let Some(locales) = self.registry.locales.as_ref() else {
            let published = published_base?;
            return Some(self.resolve_with_publication(published, publication));
        };
        let target_locale = requested_locale.map_or_else(|| locales.default.clone(), str::to_owned);
        let policy = definition.localisation_policy();
        match policy.mode {
            LocalisationMode::Shared => {
                let published = published_base?;
                let mut resolved = self.resolve_with_publication(published, publication);
                resolved.requested_locale = Some(target_locale);
                resolved.resolved_locale = Some(locales.default.clone());
                Some(resolved)
            }
            LocalisationMode::Fields => {
                let mut record = published_base?;
                let translations = hide_translation_fields(definition, translations);
                let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
                    .iter()
                    .map(|t| (t.locale.as_str(), t))
                    .collect();
                let candidates = locales.candidate_locales(&target_locale, policy.public_fallback);
                let base_obj = record.data.as_object().cloned().unwrap_or_default();
                let mut merged = Map::new();
                let mut field_locales = BTreeMap::new();

                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        if let Some(value) = base_obj.get(field_name) {
                            merged.insert(field_name.clone(), value.clone());
                        }
                    }
                }
                for (key, value) in &base_obj {
                    if !definition.fields.contains_key(key) {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        continue;
                    }
                    for candidate in &candidates {
                        if *candidate == locales.default {
                            if let Some(value) = base_obj.get(field_name).filter(|v| !v.is_null()) {
                                merged.insert(field_name.clone(), value.clone());
                                field_locales.insert(field_name.clone(), (*candidate).to_owned());
                                break;
                            }
                        } else if let Some(value) = translations_by_locale
                            .get(candidate)
                            .and_then(|t| t.published_data.as_ref())
                            .and_then(Value::as_object)
                            .and_then(|obj| obj.get(field_name))
                        {
                            if !value.is_null() {
                                merged.insert(field_name.clone(), value.clone());
                            }
                            field_locales.insert(field_name.clone(), (*candidate).to_owned());
                            break;
                        }
                    }
                }
                let resolved_locale = candidates
                    .iter()
                    .find(|candidate| field_locales.values().any(|loc| loc == **candidate))
                    .map_or_else(
                        || locales.default.clone(),
                        |candidate| (*candidate).to_owned(),
                    );
                record.data = Value::Object(merged);
                record.locale = Some(resolved_locale.clone());
                let mut resolved = self.resolve_with_publication(record, publication);
                resolved.requested_locale = Some(target_locale);
                resolved.resolved_locale = Some(resolved_locale);
                resolved.field_locales = field_locales;
                resolved.alternates =
                    Self::compute_alternates(definition, locales, &base_obj, true, &translations);
                Some(resolved)
            }
            LocalisationMode::Document => {
                let translations = hide_translation_fields(definition, translations);
                let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
                    .iter()
                    .map(|t| (t.locale.as_str(), t))
                    .collect();
                let candidates = locales.candidate_locales(&target_locale, policy.public_fallback);
                let base_published_obj = published_base
                    .as_ref()
                    .and_then(|r| r.data.as_object())
                    .cloned()
                    .unwrap_or_default();
                let alternates = Self::compute_alternates(
                    definition,
                    locales,
                    &base_published_obj,
                    published_base.is_some(),
                    &translations,
                );
                for candidate in &candidates {
                    if *candidate == locales.default {
                        if let Some(mut pub_record) = published_base {
                            pub_record.locale = Some(locales.default.clone());
                            let mut resolved =
                                self.resolve_with_publication(pub_record, publication);
                            resolved.requested_locale = Some(target_locale);
                            resolved.resolved_locale = Some(locales.default.clone());
                            resolved.alternates = alternates;
                            return Some(resolved);
                        }
                    } else if let Some(translation) = translations_by_locale.get(candidate) {
                        if let Some(pub_data) = &translation.published_data {
                            let resolved_loc = (*candidate).to_owned();
                            let mut edition = base_draft;
                            edition.data = pub_data.clone();
                            edition.locale = Some(resolved_loc.clone());
                            edition.updated_at.clone_from(&translation.updated_at);
                            edition.revision = translation
                                .published_revision
                                .unwrap_or(translation.revision);
                            let mut resolved = self.resolve_with_publication(edition, publication);
                            resolved.requested_locale = Some(target_locale);
                            resolved.resolved_locale = Some(resolved_loc);
                            resolved.alternates = alternates;
                            return Some(resolved);
                        }
                    }
                }
                None
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    fn resolve_draft_record_in_memory(
        &self,
        mut record: Record,
        requested_locale: Option<&str>,
        translations: &[RecordTranslation],
        publication: Option<&storage::Publication>,
    ) -> Option<ResolvedRecord> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return Some(self.resolve_with_publication(record, publication));
        };
        let Some(definition) = self.registry.get_type(&record.record_type) else {
            return Some(self.resolve_with_publication(record, publication));
        };
        let policy = definition.localisation_policy();
        let target_locale = requested_locale.map_or_else(|| locales.default.clone(), str::to_owned);
        if policy.mode == LocalisationMode::Shared {
            let mut resolved = self.resolve_with_publication(record, publication);
            resolved.requested_locale = Some(target_locale);
            resolved.resolved_locale = Some(locales.default.clone());
            return Some(resolved);
        }
        let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
            .iter()
            .map(|t| (t.locale.as_str(), t))
            .collect();
        let candidates = locales.candidate_locales(&target_locale, policy.fallback);
        match policy.mode {
            LocalisationMode::Fields => {
                let base_obj = record.data.as_object().cloned().unwrap_or_default();
                let mut merged = Map::new();
                let mut field_locales = BTreeMap::new();
                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        if let Some(value) = base_obj.get(field_name) {
                            merged.insert(field_name.clone(), value.clone());
                        }
                    }
                }
                for (key, value) in &base_obj {
                    if !definition.fields.contains_key(key) {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        continue;
                    }
                    for candidate in &candidates {
                        if *candidate == locales.default {
                            if let Some(value) = base_obj.get(field_name).filter(|v| !v.is_null()) {
                                merged.insert(field_name.clone(), value.clone());
                                field_locales.insert(field_name.clone(), (*candidate).to_owned());
                                break;
                            }
                        } else if let Some(value) = translations_by_locale
                            .get(candidate)
                            .and_then(|t| t.data.as_object())
                            .and_then(|obj| obj.get(field_name))
                        {
                            if !value.is_null() {
                                merged.insert(field_name.clone(), value.clone());
                            }
                            field_locales.insert(field_name.clone(), (*candidate).to_owned());
                            break;
                        }
                    }
                }
                let resolved_locale = candidates
                    .iter()
                    .find(|candidate| field_locales.values().any(|loc| loc == **candidate))
                    .map_or_else(
                        || locales.default.clone(),
                        |candidate| (*candidate).to_owned(),
                    );
                record.data = Value::Object(merged);
                record.locale = Some(resolved_locale.clone());
                let mut resolved = self.resolve_with_publication(record, publication);
                resolved.requested_locale = Some(target_locale);
                resolved.resolved_locale = Some(resolved_locale);
                resolved.field_locales = field_locales;
                resolved.alternates =
                    Self::compute_alternates(definition, locales, &base_obj, true, translations);
                Some(resolved)
            }
            LocalisationMode::Document => {
                for candidate in &candidates {
                    if *candidate == locales.default {
                        let base_obj = record.data.as_object().cloned().unwrap_or_default();
                        record.locale = Some(locales.default.clone());
                        let mut resolved = self.resolve_with_publication(record, publication);
                        resolved.requested_locale = Some(target_locale);
                        resolved.resolved_locale = Some(locales.default.clone());
                        resolved.alternates = Self::compute_alternates(
                            definition,
                            locales,
                            &base_obj,
                            false,
                            translations,
                        );
                        return Some(resolved);
                    }
                    if let Some(translation) = translations_by_locale.get(candidate) {
                        let resolved_loc = (*candidate).to_owned();
                        let base_obj = record.data.as_object().cloned().unwrap_or_default();
                        record.data = translation.data.clone();
                        record.locale = Some(resolved_loc.clone());
                        record.updated_at.clone_from(&translation.updated_at);
                        let mut resolved = self.resolve_with_publication(record, publication);
                        resolved.requested_locale = Some(target_locale);
                        resolved.resolved_locale = Some(resolved_loc);
                        resolved.alternates = Self::compute_alternates(
                            definition,
                            locales,
                            &base_obj,
                            false,
                            translations,
                        );
                        return Some(resolved);
                    }
                }
                None
            }
            LocalisationMode::Shared => unreachable!(),
        }
    }

    async fn unfiltered_public_record_view_localized(
        &self,
        id: &str,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        // Hidden fields are stripped from every stored record before resolution, so
        // derived values (fallbacks, SEO, alternates) cannot copy them.
        let Some(base_draft) = self.preview(id).await?.map(|r| self.public_record_view(r)) else {
            return Ok(None);
        };
        let Some(definition) = self.registry.get_type(&base_draft.record_type) else {
            return Ok(None);
        };
        let policy = definition.localisation_policy();
        if self.registry.locales.is_none() || policy.mode == LocalisationMode::Shared {
            let Some(published) = self.public_record(id).await? else {
                return Ok(None);
            };
            let published = self.public_record_view(published);
            return self
                .resolve_record_for_locale(published, requested_locale, RenderMode::Published)
                .await;
        }

        // In `document` mode, a non-default edition may be published even if the default
        // edition is unpublished; in `fields` mode, the base record must be published.
        let published_base = self
            .public_record(id)
            .await?
            .map(|record| self.public_record_view(record));
        match policy.mode {
            LocalisationMode::Fields => {
                let Some(published) = published_base else {
                    return Ok(None);
                };
                self.resolve_record_for_locale(published, requested_locale, RenderMode::Published)
                    .await
            }
            LocalisationMode::Document => {
                self.resolve_document_mode_published(
                    base_draft,
                    published_base,
                    definition,
                    requested_locale,
                )
                .await
            }
            LocalisationMode::Shared => unreachable!(),
        }
    }

    /// Resolves a published singleton view for `requested_locale`.
    /// The published singleton as anonymous readers see it: fields listed in
    /// `permissions.hidden_from_public` are removed, including derived values.
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn public_singleton_view_localized(
        &self,
        record_type: &str,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let found = self
            .unfiltered_public_singleton_view_localized(record_type, requested_locale)
            .await?;
        Ok(found.map(|resolved| self.public_resolved_view(resolved)))
    }

    async fn unfiltered_public_singleton_view_localized(
        &self,
        record_type: &str,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        if !self.registry.singletons.contains_key(record_type) {
            return Ok(None);
        }
        let records = self
            .repository
            .list(record_type, 1, 0)
            .await
            .map_err(ApplicationError::Storage)?;
        let Some(record) = records.into_iter().next() else {
            return Ok(None);
        };
        self.public_record_view_localized(&record.id, requested_locale)
            .await
    }

    /// Resolves a published or draft record according to its content type's
    /// localisation policy (ADR 0008, ADR 0013, ADR 0037).
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub(crate) async fn resolve_record_for_locale(
        &self,
        mut record: Record,
        requested_locale: Option<&str>,
        mode: RenderMode,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return self.resolve_record(record).await.map(Some);
        };
        let Some(definition) = self.registry.get_type(&record.record_type) else {
            return self.resolve_record(record).await.map(Some);
        };
        let policy = definition.localisation_policy();
        let target_locale = match requested_locale {
            Some(locale) => {
                if !locales.is_supported(locale) {
                    return Err(ApplicationError::InvalidQuery(format!(
                        "unsupported locale '{locale}'"
                    )));
                }
                locale.to_owned()
            }
            None => locales.default.clone(),
        };

        if policy.mode == LocalisationMode::Shared {
            let mut resolved = self.resolve_record(record).await?;
            resolved.requested_locale = Some(target_locale);
            resolved.resolved_locale = Some(locales.default.clone());
            return Ok(Some(resolved));
        }

        let translations = self
            .repository
            .list_translations(&record.id)
            .await
            .map_err(ApplicationError::Storage)?;
        // Public reads must not let a translation's hidden fields reach the merge, where
        // derived fallbacks and SEO would copy them into public fields.
        let translations = if mode == RenderMode::Published {
            hide_translation_fields(definition, translations)
        } else {
            translations
        };
        let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
            .iter()
            .map(|t| (t.locale.as_str(), t))
            .collect();

        let fallback_policy = match mode {
            RenderMode::Draft => policy.fallback,
            RenderMode::Published => policy.public_fallback,
        };
        let candidates = locales.candidate_locales(&target_locale, fallback_policy);

        match policy.mode {
            LocalisationMode::Fields => {
                let base_obj = record.data.as_object().cloned().unwrap_or_default();
                let mut merged = Map::new();
                let mut field_locales = BTreeMap::new();

                // Copy shared (non-localised) fields from the base document.
                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        if let Some(value) = base_obj.get(field_name) {
                            merged.insert(field_name.clone(), value.clone());
                        }
                    }
                }
                // Preserve any non-schema metadata keys (if present) on base.
                for (key, value) in &base_obj {
                    if !definition.fields.contains_key(key) {
                        merged.insert(key.clone(), value.clone());
                    }
                }

                for (field_name, field_def) in &definition.fields {
                    if !field_def.is_localized() {
                        continue;
                    }
                    for candidate in &candidates {
                        if *candidate == locales.default {
                            if let Some(value) = base_obj.get(field_name).filter(|v| !v.is_null()) {
                                merged.insert(field_name.clone(), value.clone());
                                field_locales.insert(field_name.clone(), (*candidate).to_owned());
                                break;
                            }
                        } else if let Some(value) = translations_by_locale
                            .get(candidate)
                            .and_then(|t| match mode {
                                RenderMode::Draft => Some(&t.data),
                                RenderMode::Published => t.published_data.as_ref(),
                            })
                            .and_then(Value::as_object)
                            .and_then(|obj| obj.get(field_name))
                        {
                            // An explicit `null` in a locale overlay clears an optional field
                            // rather than falling back to lower-priority locales.
                            if !value.is_null() {
                                merged.insert(field_name.clone(), value.clone());
                            }
                            field_locales.insert(field_name.clone(), (*candidate).to_owned());
                            break;
                        }
                    }
                }

                // Pick the highest-priority locale in `candidates` that contributed at least one
                // localised field, falling back to the default locale when none did.
                let resolved_locale = candidates
                    .iter()
                    .find(|candidate| field_locales.values().any(|loc| loc == **candidate))
                    .map_or_else(
                        || locales.default.clone(),
                        |candidate| (*candidate).to_owned(),
                    );

                record.data = Value::Object(merged);
                record.locale = Some(resolved_locale.clone());
                let mut resolved = self.resolve_record(record).await?;
                resolved.requested_locale = Some(target_locale);
                resolved.resolved_locale = Some(resolved_locale);
                resolved.field_locales = field_locales;
                resolved.alternates =
                    Self::compute_alternates(definition, locales, &base_obj, true, &translations);
                Ok(Some(resolved))
            }
            LocalisationMode::Document => {
                // In Draft mode, the base document always exists as the default locale edition.
                for candidate in &candidates {
                    if *candidate == locales.default {
                        let base_obj = record.data.as_object().cloned().unwrap_or_default();
                        record.locale = Some(locales.default.clone());
                        let mut resolved = self.resolve_record(record).await?;
                        resolved.requested_locale = Some(target_locale);
                        resolved.resolved_locale = Some(locales.default.clone());
                        resolved.alternates = Self::compute_alternates(
                            definition,
                            locales,
                            &base_obj,
                            mode == RenderMode::Published,
                            &translations,
                        );
                        return Ok(Some(resolved));
                    }
                    if let Some(translation) = translations_by_locale.get(candidate) {
                        let chosen = match mode {
                            RenderMode::Draft => Some(&translation.data),
                            RenderMode::Published => translation.published_data.as_ref(),
                        };
                        if let Some(edition_data) = chosen {
                            let resolved_loc = (*candidate).to_owned();
                            let base_obj = record.data.as_object().cloned().unwrap_or_default();
                            record.data = edition_data.clone();
                            record.locale = Some(resolved_loc.clone());
                            record.updated_at.clone_from(&translation.updated_at);
                            let mut resolved = self.resolve_record(record).await?;
                            resolved.requested_locale = Some(target_locale);
                            resolved.resolved_locale = Some(resolved_loc);
                            resolved.alternates = Self::compute_alternates(
                                definition,
                                locales,
                                &base_obj,
                                mode == RenderMode::Published,
                                &translations,
                            );
                            return Ok(Some(resolved));
                        }
                    }
                }
                Ok(None)
            }
            LocalisationMode::Shared => unreachable!(),
        }
    }

    async fn resolve_document_mode_published(
        &self,
        base_draft: Record,
        published_base: Option<Record>,
        definition: &RecordType,
        requested_locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return Ok(None);
        };
        let target_locale = match requested_locale {
            Some(locale) => {
                if !locales.is_supported(locale) {
                    return Err(ApplicationError::InvalidQuery(format!(
                        "unsupported locale '{locale}'"
                    )));
                }
                locale.to_owned()
            }
            None => locales.default.clone(),
        };
        let policy = definition.localisation_policy();
        let candidates = locales.candidate_locales(&target_locale, policy.public_fallback);
        let translations = self
            .repository
            .list_translations(&base_draft.id)
            .await
            .map_err(ApplicationError::Storage)?;
        let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
            .iter()
            .map(|t| (t.locale.as_str(), t))
            .collect();

        let base_published_obj = published_base
            .as_ref()
            .and_then(|r| r.data.as_object())
            .cloned()
            .unwrap_or_default();
        let alternates = Self::compute_alternates(
            definition,
            locales,
            &base_published_obj,
            published_base.is_some(),
            &translations,
        );

        for candidate in &candidates {
            if *candidate == locales.default {
                if let Some(mut pub_record) = published_base {
                    pub_record.locale = Some(locales.default.clone());
                    let mut resolved = self.resolve_record(pub_record).await?;
                    resolved.requested_locale = Some(target_locale);
                    resolved.resolved_locale = Some(locales.default.clone());
                    resolved.alternates = alternates;
                    return Ok(Some(resolved));
                }
            } else if let Some(translation) = translations_by_locale.get(candidate) {
                if let Some(pub_data) = &translation.published_data {
                    let resolved_loc = (*candidate).to_owned();
                    let mut edition = base_draft;
                    edition.data = pub_data.clone();
                    edition.locale = Some(resolved_loc.clone());
                    edition.updated_at.clone_from(&translation.updated_at);
                    edition.revision = translation
                        .published_revision
                        .unwrap_or(translation.revision);
                    let mut resolved = self.resolve_record(edition).await?;
                    resolved.requested_locale = Some(target_locale);
                    resolved.resolved_locale = Some(resolved_loc);
                    resolved.alternates = alternates;
                    return Ok(Some(resolved));
                }
            }
        }
        Ok(None)
    }

    /// Resolves every published record across `record_types` from a single transactional
    /// database snapshot (SQLite `DEFERRED`, PostgreSQL `REPEATABLE READ READ ONLY`),
    /// avoiding torn reads across concurrent publishes and N+1 localisation queries.
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn published_manifest_snapshot(
        &self,
        record_types: &[String],
        requested_locale: Option<&str>,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        if let (Some(locales), Some(loc)) = (self.registry.locales.as_ref(), requested_locale) {
            if !locales.is_supported(loc) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "unsupported locale '{loc}'"
                )));
            }
        }

        let snapshot = self
            .repository
            .published_manifest_snapshot(record_types)
            .await
            .map_err(ApplicationError::Storage)?;

        // For Shared types with an explicit `?locale=...`, check per type whether any
        // legacy per-locale record exists before falling back to `locale IS NULL`.
        let mut shared_has_explicit_locale: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        if let (Some(_), Some(loc)) = (self.registry.locales.as_ref(), requested_locale) {
            for row in &snapshot.records {
                if let Some(pub_rec) = &row.published {
                    if pub_rec.locale.as_deref() == Some(loc) {
                        shared_has_explicit_locale.insert(row.draft.record_type.clone());
                    }
                }
            }
        }

        let mut resolved_items = Vec::new();
        for row in snapshot.records {
            let Some(definition) = self.registry.get_type(&row.draft.record_type) else {
                continue;
            };
            let Some(locales) = self.registry.locales.as_ref() else {
                let Some(pub_rec) = row.published else {
                    continue;
                };
                if let Some(loc) = requested_locale {
                    if pub_rec.locale.as_deref() != Some(loc) {
                        continue;
                    }
                }
                let public = self.public_record_view(pub_rec);
                let resolved = self.resolve_with_publication(public, Some(&row.publication));
                resolved_items.push(self.public_resolved_view(resolved));
                continue;
            };

            let target_locale =
                requested_locale.map_or_else(|| locales.default.clone(), str::to_owned);
            let policy = definition.localisation_policy();

            match policy.mode {
                LocalisationMode::Shared => {
                    let Some(pub_rec) = row.published else {
                        continue;
                    };
                    if let Some(loc) = requested_locale {
                        let has_explicit =
                            shared_has_explicit_locale.contains(row.draft.record_type.as_str());
                        if has_explicit {
                            if pub_rec.locale.as_deref() != Some(loc) {
                                continue;
                            }
                        } else if pub_rec.locale.is_some() {
                            continue;
                        }
                    }
                    let public = self.public_record_view(pub_rec);
                    let mut resolved =
                        self.resolve_with_publication(public, Some(&row.publication));
                    resolved.requested_locale = Some(target_locale);
                    resolved.resolved_locale = Some(locales.default.clone());
                    resolved_items.push(self.public_resolved_view(resolved));
                }
                LocalisationMode::Fields => {
                    let Some(pub_rec) = row.published else {
                        continue;
                    };
                    let mut record = self.public_record_view(pub_rec);
                    let translations = hide_translation_fields(
                        definition,
                        snapshot
                            .translations
                            .get(&record.id)
                            .cloned()
                            .unwrap_or_default(),
                    );
                    let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
                        .iter()
                        .map(|t| (t.locale.as_str(), t))
                        .collect();
                    let candidates =
                        locales.candidate_locales(&target_locale, policy.public_fallback);
                    let base_obj = record.data.as_object().cloned().unwrap_or_default();
                    let mut merged = Map::new();
                    let mut field_locales = BTreeMap::new();

                    for (field_name, field_def) in &definition.fields {
                        if !field_def.is_localized() {
                            if let Some(value) = base_obj.get(field_name) {
                                merged.insert(field_name.clone(), value.clone());
                            }
                        }
                    }
                    for (key, value) in &base_obj {
                        if !definition.fields.contains_key(key) {
                            merged.insert(key.clone(), value.clone());
                        }
                    }
                    for (field_name, field_def) in &definition.fields {
                        if !field_def.is_localized() {
                            continue;
                        }
                        for candidate in &candidates {
                            if *candidate == locales.default {
                                if let Some(value) =
                                    base_obj.get(field_name).filter(|v| !v.is_null())
                                {
                                    merged.insert(field_name.clone(), value.clone());
                                    field_locales
                                        .insert(field_name.clone(), (*candidate).to_owned());
                                    break;
                                }
                            } else if let Some(value) = translations_by_locale
                                .get(candidate)
                                .and_then(|t| t.published_data.as_ref())
                                .and_then(Value::as_object)
                                .and_then(|obj| obj.get(field_name))
                            {
                                if !value.is_null() {
                                    merged.insert(field_name.clone(), value.clone());
                                }
                                field_locales.insert(field_name.clone(), (*candidate).to_owned());
                                break;
                            }
                        }
                    }
                    let resolved_locale = candidates
                        .iter()
                        .find(|candidate| field_locales.values().any(|loc| loc == **candidate))
                        .map_or_else(
                            || locales.default.clone(),
                            |candidate| (*candidate).to_owned(),
                        );
                    record.data = Value::Object(merged);
                    record.locale = Some(resolved_locale.clone());
                    let mut resolved =
                        self.resolve_with_publication(record, Some(&row.publication));
                    resolved.requested_locale = Some(target_locale);
                    resolved.resolved_locale = Some(resolved_locale);
                    resolved.field_locales = field_locales;
                    resolved.alternates = Self::compute_alternates(
                        definition,
                        locales,
                        &base_obj,
                        true,
                        &translations,
                    );
                    resolved_items.push(self.public_resolved_view(resolved));
                }
                LocalisationMode::Document => {
                    let published_base = row.published.map(|r| self.public_record_view(r));
                    let translations = hide_translation_fields(
                        definition,
                        snapshot
                            .translations
                            .get(&row.draft.id)
                            .cloned()
                            .unwrap_or_default(),
                    );
                    let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
                        .iter()
                        .map(|t| (t.locale.as_str(), t))
                        .collect();
                    let base_published_obj = published_base
                        .as_ref()
                        .and_then(|r| r.data.as_object())
                        .cloned()
                        .unwrap_or_default();
                    let alternates = Self::compute_alternates(
                        definition,
                        locales,
                        &base_published_obj,
                        published_base.is_some(),
                        &translations,
                    );
                    let candidates =
                        locales.candidate_locales(&target_locale, policy.public_fallback);
                    for candidate in &candidates {
                        if *candidate == locales.default {
                            if let Some(mut pub_record) = published_base {
                                pub_record.locale = Some(locales.default.clone());
                                let mut resolved = self
                                    .resolve_with_publication(pub_record, Some(&row.publication));
                                resolved.requested_locale = Some(target_locale);
                                resolved.resolved_locale = Some(locales.default.clone());
                                resolved.alternates = alternates;
                                resolved_items.push(self.public_resolved_view(resolved));
                                break;
                            }
                        } else if let Some(translation) = translations_by_locale.get(candidate) {
                            if let Some(pub_data) = &translation.published_data {
                                let resolved_loc = (*candidate).to_owned();
                                let mut edition = row.draft;
                                edition.data = pub_data.clone();
                                edition.locale = Some(resolved_loc.clone());
                                edition.updated_at.clone_from(&translation.updated_at);
                                edition.revision = translation
                                    .published_revision
                                    .unwrap_or(translation.revision);
                                let edition = self.public_record_view(edition);
                                let mut resolved =
                                    self.resolve_with_publication(edition, Some(&row.publication));
                                resolved.requested_locale = Some(target_locale);
                                resolved.resolved_locale = Some(resolved_loc);
                                resolved.alternates = alternates;
                                resolved_items.push(self.public_resolved_view(resolved));
                                break;
                            }
                        }
                    }
                }
            }
        }

        Ok(resolved_items)
    }

    fn compute_alternates(
        definition: &RecordType,
        locales: &LocalesConfig,
        base_obj: &Map<String, Value>,
        base_is_published: bool,
        translations: &[RecordTranslation],
    ) -> Vec<LocaleAlternate> {
        let slug_field = primary_slug_field(definition);
        let policy = definition.localisation_policy();
        let translations_by_locale: HashMap<&str, &RecordTranslation> = translations
            .iter()
            .map(|t| (t.locale.as_str(), t))
            .collect();
        let mut alternates = Vec::new();
        for locale in &locales.supported {
            let is_default = locale == &locales.default;
            if is_default {
                if base_is_published {
                    let slug = slug_field
                        .and_then(|field| base_obj.get(field))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    alternates.push(LocaleAlternate {
                        locale: locale.clone(),
                        slug,
                        is_default: true,
                    });
                }
                continue;
            }
            if let Some(translation) = translations_by_locale.get(locale.as_str()) {
                if let Some(pub_data) = &translation.published_data {
                    let slug = slug_field.and_then(|field| {
                        pub_data
                            .get(field)
                            .and_then(Value::as_str)
                            .or_else(|| {
                                if policy.mode == LocalisationMode::Fields
                                    && policy.public_fallback != LocalisationFallback::None
                                {
                                    base_obj.get(field).and_then(Value::as_str)
                                } else {
                                    None
                                }
                            })
                            .map(str::to_owned)
                    });
                    alternates.push(LocaleAlternate {
                        locale: locale.clone(),
                        slug,
                        is_default: false,
                    });
                }
            }
        }
        alternates
    }

    /// Bumps the base revision of an approval-workflow record after a translation
    /// edit, so an earlier approval no longer covers the changed text.
    async fn invalidate_review_after_translation_edit(
        &self,
        record: &Record,
    ) -> Result<(), ApplicationError> {
        if self.requires_review(&record.record_type) {
            self.update_draft(&record.id, record.data.clone()).await?;
        }
        Ok(())
    }

    /// Saves a translation as `policy` allows: the overlay keeps the values of the fields the role
    /// may not write, and a write to one of them is not stored.
    ///
    /// # Errors
    ///
    /// Fails if the translation data is invalid, a slug is taken, the record does not exist or the repository fails.
    pub async fn save_translation_as(
        &self,
        id: &str,
        locale: &str,
        data: Value,
        policy: &TypePolicy,
    ) -> Result<RecordTranslation, ApplicationError> {
        let current = self
            .repository
            .get_translation(id, locale)
            .await
            .map_err(ApplicationError::Storage)?;
        let merged = policy.preserve_unwritable_fields(&data, current.as_ref().map(|t| &t.data));
        self.save_translation(id, locale, merged).await
    }

    /// Creates or updates a non-default locale overlay (`fields` mode) or complete
    /// document edition (`document` mode).
    ///
    /// # Errors
    ///
    /// Fails if the translation data is invalid, a slug is taken, the record does not exist or the repository fails.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn save_translation(
        &self,
        id: &str,
        locale: &str,
        data: Value,
    ) -> Result<RecordTranslation, ApplicationError> {
        let locales = self.registry.locales.as_ref().ok_or_else(|| {
            ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: "localisation is not configured in the schema".to_owned(),
            }])
        })?;
        if !locales.is_supported(locale) {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: format!("unsupported locale '{locale}'"),
            }]));
        }
        if locale == locales.default {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: format!(
                    "'{locale}' is the default locale; update the base record instead"
                ),
            }]));
        }

        let current = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let definition = self
            .registry
            .get_type(&current.record_type)
            .ok_or_else(|| {
                ApplicationError::NotFound(format!("unknown type '{}'", current.record_type))
            })?;
        let policy = definition.localisation_policy();

        match policy.mode {
            LocalisationMode::Shared => Err(ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: format!(
                    "content type '{}' uses shared values and does not support translations",
                    current.record_type
                ),
            }])),
            LocalisationMode::Fields => {
                let incoming = data.as_object().ok_or_else(|| {
                    ApplicationError::Validation(vec![FieldError {
                        path: String::new(),
                        message: "translation payload must be a JSON object".to_owned(),
                    }])
                })?;

                let mut errors = Vec::new();
                let mut overlay = Map::new();
                for (key, value) in incoming {
                    match definition.fields.get(key) {
                        Some(field) if field.is_localized() => {
                            // Keep explicit `null` in the overlay so an optional field is
                            // cleared for this locale rather than falling back; required fields
                            // with `null` fail validation below.
                            overlay.insert(key.clone(), value.clone());
                        }
                        Some(_) => {
                            errors.push(FieldError {
                                path: key.clone(),
                                message: format!(
                                    "field '{key}' is shared and cannot be set in a locale overlay"
                                ),
                            });
                        }
                        None => {
                            errors.push(FieldError {
                                path: key.clone(),
                                message: format!("unknown field '{key}'"),
                            });
                        }
                    }
                }
                if !errors.is_empty() {
                    return Err(ApplicationError::Validation(errors));
                }

                // Auto-derive any localised slug whose source field is present in the overlay
                // and whose slug was omitted.
                let base_obj = current.data.as_object().cloned().unwrap_or_default();
                let mut merged = base_obj;
                for (key, value) in &overlay {
                    if value.is_null() {
                        merged.remove(key);
                    } else {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                let merged_val = Value::Object(merged);
                schema::validate::validate_record(
                    &current.record_type,
                    &merged_val,
                    &self.registry,
                )
                .map_err(ApplicationError::Validation)?;

                // Check slug uniqueness for any localised slug fields supplied in this overlay.
                let overlay_val = Value::Object(overlay.clone());
                self.check_translation_slug_uniqueness(
                    &current.record_type,
                    &overlay_val,
                    locale,
                    Some(id),
                )
                .await?;

                let claims = self.slug_claims(
                    &current.record_type,
                    &overlay_val,
                    storage::ClaimScope::Translation,
                    storage::ClaimSource::Draft,
                    Some(locale),
                );
                let saved = self
                    .repository
                    .upsert_translation(
                        id,
                        locale,
                        &Value::Object(overlay),
                        Vec::new(),
                        Some(claims),
                    )
                    .await
                    .map_err(record_write_error)?;
                self.invalidate_review_after_translation_edit(&current)
                    .await?;
                self.index_translation(&current, locale, &saved.data, storage::SearchScope::Draft)
                    .await;
                Ok(saved)
            }
            LocalisationMode::Document => {
                let mut prepared = data;
                let auto_slug_fields = self.missing_slug_fields(&current.record_type, &prepared);
                self.prepare_record(&current.record_type, &mut prepared);
                self.disambiguate_generated_slugs(
                    &current.record_type,
                    &mut prepared,
                    Some(locale),
                    Some(id),
                    &auto_slug_fields,
                )
                .await?;
                let references = self.validate_shape(&current.record_type, &prepared)?;
                self.check_media_references(&current.record_type, &prepared)
                    .await?;
                self.check_translation_slug_uniqueness(
                    &current.record_type,
                    &prepared,
                    locale,
                    Some(id),
                )
                .await?;
                let claims = self.slug_claims(
                    &current.record_type,
                    &prepared,
                    storage::ClaimScope::Translation,
                    storage::ClaimSource::Draft,
                    Some(locale),
                );
                let saved = self
                    .repository
                    .upsert_translation(id, locale, &prepared, references, Some(claims))
                    .await
                    .map_err(record_write_error)?;
                self.invalidate_review_after_translation_edit(&current)
                    .await?;
                self.index_translation(&current, locale, &saved.data, storage::SearchScope::Draft)
                    .await;
                Ok(saved)
            }
        }
    }

    /// Publishes the stored draft of a non-default locale translation/edition.
    ///
    /// # Errors
    ///
    /// Fails if the translation is missing or not publishable, a slug is taken, it changed concurrently or the repository fails.
    pub async fn publish_translation(
        &self,
        id: &str,
        locale: &str,
    ) -> Result<bool, ApplicationError> {
        let locales = self.registry.locales.as_ref().ok_or_else(|| {
            ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: "localisation is not configured in the schema".to_owned(),
            }])
        })?;
        if !locales.is_supported(locale) {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: "locale".to_owned(),
                message: format!("unsupported locale '{locale}'"),
            }]));
        }
        if locale == locales.default {
            return self.publish(id).await;
        }
        let Some(record) = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Ok(false);
        };
        // Approval covers the record's current revision; translation edits bump it
        // (see `invalidate_review_after_translation_edit`), so an approved record
        // with an unchanged revision carries approved translation text too.
        self.ensure_publishable(&record).await?;
        let Some(translation) = self
            .repository
            .get_translation(id, locale)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Ok(false);
        };
        // Guard against duplicate lifecycle events: republishing an already-live translation
        // revision is an idempotent no-op and must not enqueue duplicate webhooks.
        if translation.published_revision == Some(translation.revision) {
            return Ok(true);
        }
        let definition = self.registry.get_type(&record.record_type).ok_or_else(|| {
            ApplicationError::NotFound(format!("unknown type '{}'", record.record_type))
        })?;
        let references = match definition.localisation_policy().mode {
            LocalisationMode::Document => {
                self.check_translation_slug_uniqueness(
                    &record.record_type,
                    &translation.data,
                    locale,
                    Some(id),
                )
                .await?;
                self.validate_shape(&record.record_type, &translation.data)?
            }
            LocalisationMode::Fields => {
                self.check_translation_slug_uniqueness(
                    &record.record_type,
                    &translation.data,
                    locale,
                    Some(id),
                )
                .await?;
                Vec::new()
            }
            LocalisationMode::Shared => Vec::new(),
        };
        // Pinned to the draft revision that was validated above: a save that lands in
        // between makes this publish refuse instead of publishing unchecked text.
        let outbox = self.translation_outbox(
            schema::WebhookEvent::TranslationPublished,
            &record,
            locale,
            &translation.data,
        )?;
        let published = self
            .repository
            .publish_translation(id, locale, references, Some(translation.revision), outbox)
            .await
            .map_err(record_write_error)?;
        if !published {
            let still_there = self
                .repository
                .get_translation(id, locale)
                .await
                .map_err(ApplicationError::Storage)?;
            return match still_there {
                Some(_) => Err(ApplicationError::PublicationConflict),
                None => Ok(false),
            };
        }
        self.index_translation(
            &record,
            locale,
            &translation.data,
            storage::SearchScope::Published,
        )
        .await;
        self.notify_change(format!(
            "content({}): publish translation {locale} {id}",
            record.record_type
        ));
        Ok(true)
    }

    /// Unpublishes a non-default locale translation/edition (or the base record for the default locale).
    ///
    /// # Errors
    ///
    /// Fails if the repository cannot withdraw the translation.
    pub async fn unpublish_translation(
        &self,
        id: &str,
        locale: &str,
    ) -> Result<bool, ApplicationError> {
        if let Some(locales) = self.registry.locales.as_ref() {
            if locale == locales.default {
                return self.unpublish(id).await;
            }
        }
        // The event carries the live text being withdrawn.
        let live = self
            .repository
            .get_translation(id, locale)
            .await
            .map_err(ApplicationError::Storage)?
            .and_then(|translation| translation.published_data);
        let outbox = match (
            self.repository
                .read(id)
                .await
                .map_err(ApplicationError::Storage)?,
            live,
        ) {
            (Some(record), Some(data)) => self.translation_outbox(
                schema::WebhookEvent::TranslationUnpublished,
                &record,
                locale,
                &data,
            )?,
            _ => Vec::new(),
        };
        let unpublished = self
            .repository
            .unpublish_translation(id, locale, outbox)
            .await
            .map_err(ApplicationError::Storage)?;
        if unpublished {
            let _ = self
                .repository
                .delete_search_document(id, Some(storage::SearchScope::Published), Some(locale))
                .await;
        }
        Ok(unpublished)
    }

    /// Removes a non-default locale translation/edition.
    ///
    /// # Errors
    ///
    /// Fails if the default locale is targeted or the repository fails.
    pub async fn delete_translation(
        &self,
        id: &str,
        locale: &str,
    ) -> Result<bool, ApplicationError> {
        if let Some(locales) = self.registry.locales.as_ref() {
            if locale == locales.default {
                return Err(ApplicationError::Validation(vec![FieldError {
                    path: "locale".to_owned(),
                    message:
                        "cannot delete the default locale separately; delete the record instead"
                            .to_owned(),
                }]));
            }
        }
        let deleted = self
            .repository
            .delete_translation(id, locale)
            .await
            .map_err(ApplicationError::Storage)?;
        if deleted {
            let _ = self
                .repository
                .delete_search_document(id, None, Some(locale))
                .await;
        }
        Ok(deleted)
    }

    /// Reports per-locale completeness and publication state for `id`.
    ///
    /// # Errors
    ///
    /// Fails if the requested locale is unknown or the repository fails.
    pub async fn translation_completeness(
        &self,
        id: &str,
    ) -> Result<Vec<LocaleCompleteness>, ApplicationError> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(record) = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
        else {
            return Ok(Vec::new());
        };
        let Some(definition) = self.registry.get_type(&record.record_type) else {
            return Ok(Vec::new());
        };
        let policy = definition.localisation_policy();
        if policy.mode == LocalisationMode::Shared {
            return Ok(Vec::new());
        }

        let localisable_fields: Vec<&str> = match policy.mode {
            LocalisationMode::Fields => definition
                .fields
                .iter()
                .filter(|(_, field)| field.is_localized())
                .map(|(name, _)| name.as_str())
                .collect(),
            LocalisationMode::Document => definition.fields.keys().map(String::as_str).collect(),
            LocalisationMode::Shared => Vec::new(),
        };
        let total = localisable_fields.len();

        let base_pub = self
            .publication(std::slice::from_ref(&record.id))
            .await?
            .remove(id)
            .map_or(PublicationStatus::Draft, |p| p.status);
        let translations = self
            .repository
            .list_translations(id)
            .await
            .map_err(ApplicationError::Storage)?;
        let by_locale: HashMap<&str, &RecordTranslation> = translations
            .iter()
            .map(|t| (t.locale.as_str(), t))
            .collect();

        let mut report = Vec::with_capacity(locales.supported.len());
        for locale in &locales.supported {
            let is_default = locale == &locales.default;
            if is_default {
                let obj = record.data.as_object();
                let missing: Vec<String> = localisable_fields
                    .iter()
                    .filter(|field| obj.and_then(|m| m.get(**field)).is_none_or(Value::is_null))
                    .map(|field| (*field).to_owned())
                    .collect();
                report.push(LocaleCompleteness {
                    locale: locale.clone(),
                    is_default: true,
                    has_translation: true,
                    publication_status: base_pub,
                    translated_fields: total.saturating_sub(missing.len()),
                    total_localisable_fields: total,
                    missing_fields: missing,
                });
            } else if let Some(translation) = by_locale.get(locale.as_str()) {
                let obj = translation.data.as_object();
                let missing: Vec<String> = localisable_fields
                    .iter()
                    .filter(|field| obj.and_then(|m| m.get(**field)).is_none_or(Value::is_null))
                    .map(|field| (*field).to_owned())
                    .collect();
                report.push(LocaleCompleteness {
                    locale: locale.clone(),
                    is_default: false,
                    has_translation: true,
                    publication_status: translation.publication_status(),
                    translated_fields: total.saturating_sub(missing.len()),
                    total_localisable_fields: total,
                    missing_fields: missing,
                });
            } else {
                report.push(LocaleCompleteness {
                    locale: locale.clone(),
                    is_default: false,
                    has_translation: false,
                    publication_status: PublicationStatus::Draft,
                    translated_fields: 0,
                    total_localisable_fields: total,
                    missing_fields: localisable_fields.iter().map(|s| (*s).to_owned()).collect(),
                });
            }
        }
        Ok(report)
    }

    /// Checks slug uniqueness for a non-default locale translation against all other
    /// records of the same type in that locale (draft and published).
    pub(crate) async fn check_translation_slug_uniqueness(
        &self,
        record_type: &str,
        data: &Value,
        locale: &str,
        exclude_id: Option<&str>,
    ) -> Result<(), ApplicationError> {
        let Some(definition) = self.registry.get_type(record_type) else {
            return Ok(());
        };
        let slug_values: Vec<(&str, &str)> = definition
            .fields
            .iter()
            .filter(|(_, field)| matches!(field, Field::Slug { .. }))
            .filter_map(|(name, _)| {
                let value = data.get(name.as_str()).and_then(Value::as_str)?;
                if value.is_empty() {
                    None
                } else {
                    Some((name.as_str(), value))
                }
            })
            .collect();
        if slug_values.is_empty() {
            return Ok(());
        }

        // Candidates come from the storage prefilter, which looks at every live record, so a
        // conflict is found however large the type is. Each candidate is then checked exactly.
        let mut candidate_ids = std::collections::BTreeSet::new();
        for (_, candidate) in &slug_values {
            candidate_ids.extend(
                self.repository
                    .record_ids_mentioning(record_type, candidate)
                    .await
                    .map_err(ApplicationError::Storage)?,
            );
        }
        let mut errors = Vec::new();
        for other_id in candidate_ids {
            if exclude_id == Some(other_id.as_str()) {
                continue;
            }
            if let Some(translation) = self
                .repository
                .get_translation(&other_id, locale)
                .await
                .map_err(ApplicationError::Storage)?
            {
                for (field, candidate) in &slug_values {
                    let draft_conflict =
                        translation.data.get(*field).and_then(Value::as_str) == Some(*candidate);
                    let pub_conflict = translation
                        .published_data
                        .as_ref()
                        .and_then(|d| d.get(*field))
                        .and_then(Value::as_str)
                        == Some(*candidate);
                    if draft_conflict || pub_conflict {
                        errors.push(FieldError {
                            path: (*field).to_owned(),
                            message: format!(
                                "slug '{candidate}' is already in use for '{record_type}' in locale '{locale}'"
                            ),
                        });
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ApplicationError::Validation(errors))
        }
    }
}

/// Name of the field used as the type's slug: `slug` if present, else the first slug field.
#[must_use]
pub fn primary_slug_field(definition: &RecordType) -> Option<&str> {
    definition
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
}

/// Removes the fields a type hides from anonymous readers from every stored translation
/// edition, so no later step of a public read can see them.
fn hide_translation_fields(
    definition: &RecordType,
    mut translations: Vec<RecordTranslation>,
) -> Vec<RecordTranslation> {
    let hidden = definition
        .permissions
        .as_ref()
        .map_or(&[][..], |permissions| {
            permissions.hidden_from_public.as_slice()
        });
    if hidden.is_empty() {
        return translations;
    }
    for translation in &mut translations {
        for data in
            std::iter::once(&mut translation.data).chain(translation.published_data.as_mut())
        {
            if let Value::Object(map) = data {
                for field in hidden {
                    map.remove(field);
                }
            }
        }
    }
    translations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::PublishedQuery;
    use schema::{validate::validate_registry, Registry};
    use serde_json::json;
    use std::sync::Arc;
    use storage::sqlite::SqliteRepository;

    async fn localised_service() -> ContentService {
        let yaml = r#"
locales:
  default: en
  supported: [en, pt, pt-BR, pl]
  fallbacks:
    pt-BR: [pt, en]
    pl: [en]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
      public_fallback: chain
    fields:
      title: {type: text, required: true, localized: true}
      subtitle: {type: text, localized: true}
      slug: {type: slug, uses: title, localized: true}
      views: {type: integer, default: 0}
      sections:
        type: block
        localized: true
        blocks:
          text:
            fields:
              body: {type: text, required: true}
          cta:
            component: calls_to_action
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: document
      fallback: chain
      public_fallback: none
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      summary: {type: text}
      sections:
        type: block
        blocks:
          text:
            fields:
              body: {type: text, required: true}
          cta:
            component: calls_to_action
singletons:
  site:
    name: Site
    singular_name: Site
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      brand: {type: text, required: true}
      tagline: {type: text, localized: true}
components:
  calls_to_action:
    name: Calls to action
    singular_name: Call to action
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      label: {type: text, required: true, localized: true}
      href: {type: url, required: true}
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        validate_registry(&registry).unwrap();
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        ContentService::new(Arc::new(registry), Arc::new(repo))
    }

    #[tokio::test]
    async fn fields_mode_resolves_fallback_chain_explicit_empty_and_block_order() {
        let service = localised_service().await;
        let record = service
            .create_draft(
                "articles",
                json!({
                    "title": "Hello World",
                    "subtitle": "English subtitle",
                    "views": 42,
                    "sections": [
                        {"type": "text", "data": {"body": "First"}},
                        {"type": "text", "data": {"body": "Second"}}
                    ]
                }),
            )
            .await
            .unwrap();
        assert!(service.publish(&record.id).await.unwrap());

        // Reject writing a shared field into an overlay.
        assert!(matches!(
            service
                .save_translation(&record.id, "pt", json!({"views": 99}))
                .await,
            Err(ApplicationError::Validation(_))
        ));

        // Portuguese overlay translates only title and slug; subtitle stays inherited.
        service
            .save_translation(
                &record.id,
                "pt",
                json!({"title": "Olá Mundo", "slug": "ola-mundo"}),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&record.id, "pt").await.unwrap());

        // Brazilian Portuguese overrides subtitle with an explicit empty string (must NOT fall back)
        // and reverses block order independently of English.
        service
            .save_translation(
                &record.id,
                "pt-BR",
                json!({
                    "subtitle": "",
                    "sections": [
                        {"type": "text", "data": {"body": "Segundo"}},
                        {"type": "text", "data": {"body": "Primeiro"}}
                    ]
                }),
            )
            .await
            .unwrap();
        assert!(service
            .publish_translation(&record.id, "pt-BR")
            .await
            .unwrap());

        let resolved = service
            .public_record_view_localized(&record.id, Some("pt-BR"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resolved.requested_locale.as_deref(), Some("pt-BR"));
        // Title inherited from `pt` via chain `pt-BR -> pt -> en`.
        assert_eq!(resolved.record.data["title"], "Olá Mundo");
        assert_eq!(
            resolved.field_locales.get("title").map(String::as_str),
            Some("pt")
        );
        // Explicit empty string overrides fallback!
        assert_eq!(resolved.record.data["subtitle"], "");
        assert_eq!(
            resolved.field_locales.get("subtitle").map(String::as_str),
            Some("pt-BR")
        );
        // Shared field comes from base record.
        assert_eq!(resolved.record.data["views"], 42);
        // Independent block order preserved.
        assert_eq!(
            resolved.record.data["sections"][0]["data"]["body"],
            "Segundo"
        );
        assert_eq!(
            resolved.record.data["sections"][1]["data"]["body"],
            "Primeiro"
        );

        // Updating inherited `pt` title propagates automatically to `pt-BR` because `pt-BR` never wrote `title`.
        service
            .save_translation(
                &record.id,
                "pt",
                json!({"title": "Olá Atualizado", "slug": "ola-mundo"}),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&record.id, "pt").await.unwrap());
        let resolved_again = service
            .public_record_view_localized(&record.id, Some("pt-BR"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resolved_again.record.data["title"], "Olá Atualizado");

        // Slug lookup resolves localised published slug.
        let by_slug = service
            .public_record_by_slug("articles", "ola-mundo", Some("pt"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(by_slug.record.id, record.id);
        assert_eq!(by_slug.resolved_locale.as_deref(), Some("pt"));
        assert!(by_slug
            .alternates
            .iter()
            .any(|a| a.locale == "en" && a.is_default));
        assert!(by_slug
            .alternates
            .iter()
            .any(|a| a.locale == "pt" && a.slug.as_deref() == Some("ola-mundo")));

        // Completeness reports translated vs missing fields.
        let completeness = service.translation_completeness(&record.id).await.unwrap();
        let pt_status = completeness.iter().find(|c| c.locale == "pt").unwrap();
        assert_eq!(pt_status.translated_fields, 2);
        assert_eq!(pt_status.total_localisable_fields, 4);
        assert!(pt_status.missing_fields.contains(&"subtitle".to_owned()));
    }

    #[tokio::test]
    async fn document_mode_isolates_editions_publication_and_public_fallback() {
        let service = localised_service().await;
        let page = service
            .create_draft(
                "pages",
                json!({
                    "title": "About Us",
                    "summary": "English summary",
                    "sections": [{"type": "text", "data": {"body": "EN 1"}}, {"type": "text", "data": {"body": "EN 2"}}]
                }),
            )
            .await
            .unwrap();
        assert!(service.publish(&page.id).await.unwrap());

        // `pages` has `public_fallback: none`: Polish is unavailable publicly until published.
        assert!(service
            .public_record_view_localized(&page.id, Some("pl"))
            .await
            .unwrap()
            .is_none());

        // Editor draft view still falls back to English via `fallback: chain`.
        let draft_pl = service
            .preview_record_view_localized(&page.id, Some("pl"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(draft_pl.resolved_locale.as_deref(), Some("en"));
        assert_eq!(draft_pl.record.data["title"], "About Us");

        // Save Polish edition without `summary` — must NOT mix English `summary` into Polish edition!
        service
            .save_translation(
                &page.id,
                "pl",
                json!({
                    "title": "O nas",
                    "sections": [{"type": "text", "data": {"body": "PL 2"}}, {"type": "text", "data": {"body": "PL 1"}}]
                }),
            )
            .await
            .unwrap();
        // Still unpublished in `pl`.
        assert!(service
            .public_record_view_localized(&page.id, Some("pl"))
            .await
            .unwrap()
            .is_none());

        // Publish Polish edition and unpublish English — Polish stays publicly available!
        assert!(service.publish_translation(&page.id, "pl").await.unwrap());
        assert!(service.unpublish(&page.id).await.unwrap());

        assert!(service
            .public_record_view_localized(&page.id, Some("en"))
            .await
            .unwrap()
            .is_none());
        let pub_pl = service
            .public_record_view_localized(&page.id, Some("pl"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pub_pl.resolved_locale.as_deref(), Some("pl"));
        assert_eq!(pub_pl.record.data["title"], "O nas");
        assert!(pub_pl.record.data.get("summary").is_none());
        assert_eq!(pub_pl.record.data["sections"][0]["data"]["body"], "PL 2");

        // `query_published` returns only published editions for the requested locale.
        let list_pl = service
            .query_published(
                "pages",
                PublishedQuery {
                    legacy_filter: None,
                    predicates: &[],
                    locale: Some("pl"),
                    references_id: None,
                    sort: None,
                    limit: 50,
                    offset: 0,
                },
            )
            .await
            .unwrap();
        assert_eq!(list_pl.len(), 1);
        assert_eq!(list_pl[0].record.data["title"], "O nas");
    }

    #[tokio::test]
    async fn singletons_and_referenced_components_follow_their_own_localisation_policy() {
        let service = localised_service().await;
        let site = service
            .create_draft(
                "site",
                json!({"brand": "Seder", "tagline": "Calm publishing"}),
            )
            .await
            .unwrap();
        assert!(service.publish(&site.id).await.unwrap());
        service
            .save_translation(&site.id, "pl", json!({"tagline": "Spokojne publikowanie"}))
            .await
            .unwrap();
        assert!(service.publish_translation(&site.id, "pl").await.unwrap());

        let site_pl = service
            .public_singleton_view_localized("site", Some("pl"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(site_pl.record.data["brand"], "Seder");
        assert_eq!(site_pl.record.data["tagline"], "Spokojne publikowanie");

        // Component in `fields` mode translates label while keeping href shared.
        let cta = service
            .create_draft(
                "calls_to_action",
                json!({"label": "Sign up", "href": "https://example.test/join"}),
            )
            .await
            .unwrap();
        assert!(service.publish(&cta.id).await.unwrap());
        service
            .save_translation(&cta.id, "pl", json!({"label": "Dołącz"}))
            .await
            .unwrap();
        assert!(service.publish_translation(&cta.id, "pl").await.unwrap());

        let page = service
            .create_draft(
                "pages",
                json!({"title": "Home", "sections": [{"type": "cta", "ref": cta.id}]}),
            )
            .await
            .unwrap();
        service
            .save_translation(
                &page.id,
                "pl",
                json!({"title": "Start", "sections": [{"type": "cta", "ref": cta.id}]}),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&page.id, "pl").await.unwrap());

        let pub_page_pl = service
            .public_record_view_localized(&page.id, Some("pl"))
            .await
            .unwrap()
            .unwrap();
        let rendered = service
            .render_composition(
                "{{ block_components.sections[0].label }}|{{ block_components.sections[0].href }}",
                &pub_page_pl.record,
                RenderMode::Published,
            )
            .await
            .unwrap();
        assert_eq!(rendered, "Dołącz|https:&#x2f;&#x2f;example.test&#x2f;join");
    }
}
