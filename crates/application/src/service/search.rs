//! Full-text indexing and search (ADR 0019).

use crate::{
    ApplicationError, ContentService, Error, HashMap, Record, RecordTranslation, Registry,
    Repository, SearchPage, SearchResult, SearchScope, StorageError, Value, MAX_SEARCH_OFFSET,
};

pub(crate) fn base_search_locale_for<'a>(registry: &'a Registry, record: &'a Record) -> &'a str {
    let Some(locales) = registry.locales.as_ref() else {
        return "";
    };
    let Some(definition) = registry.get_type(&record.record_type) else {
        return "";
    };
    if definition.localisation_policy().mode == schema::localisation::LocalisationMode::Shared {
        ""
    } else {
        record.locale.as_deref().unwrap_or(locales.default.as_str())
    }
}

fn strip_public_hidden(registry: &Registry, record_type: &str, mut data: Value) -> Value {
    let hidden = registry
        .get_type(record_type)
        .and_then(|definition| definition.permissions.as_ref())
        .map_or(&[][..], |permissions| {
            permissions.hidden_from_public.as_slice()
        });
    if let (false, Value::Object(object)) = (hidden.is_empty(), &mut data) {
        for field in hidden {
            object.remove(field);
        }
    }
    data
}

/// Computes every full-text search index row expected for a live record, its published
/// snapshot (if any), and all of its translations using the exact projection of
/// [`ContentService::reindex_search`].
///
/// Used by schema migrations to stage `MigrationRewrite::ReplaceSearch` entries so search
/// updates commit or roll back inside the same transaction as the data rewrite.
#[must_use]
pub fn expected_search_entries_for_record(
    registry: &Registry,
    draft: &Record,
    published: Option<&Record>,
    translations: &[RecordTranslation],
) -> Vec<storage::StoredSearchEntry> {
    let Some(definition) = registry.get_type(&draft.record_type) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let draft_locale = base_search_locale_for(registry, draft);
    let (draft_title, draft_body) =
        schema::search::extract_searchable_document(definition, &draft.data);
    entries.push(storage::StoredSearchEntry {
        record_id: draft.id.clone(),
        record_type: draft.record_type.clone(),
        scope: SearchScope::Draft,
        locale: draft_locale.to_owned(),
        title: draft_title,
        body: draft_body,
    });

    if let Some(pub_record) = published {
        let pub_locale = base_search_locale_for(registry, pub_record);
        let pub_data =
            strip_public_hidden(registry, &pub_record.record_type, pub_record.data.clone());
        let (pub_title, pub_body) =
            schema::search::extract_searchable_document(definition, &pub_data);
        entries.push(storage::StoredSearchEntry {
            record_id: pub_record.id.clone(),
            record_type: pub_record.record_type.clone(),
            scope: SearchScope::Published,
            locale: pub_locale.to_owned(),
            title: pub_title,
            body: pub_body,
        });
    }

    let fields_mode =
        definition.localisation_policy().mode == schema::localisation::LocalisationMode::Fields;
    for translation in translations {
        let draft_effective = if fields_mode {
            let mut merged = draft.data.as_object().cloned().unwrap_or_default();
            if let Some(overlay) = translation.data.as_object() {
                for (key, value) in overlay {
                    merged.insert(key.clone(), value.clone());
                }
            }
            Value::Object(merged)
        } else {
            translation.data.clone()
        };
        let (t_title, t_body) =
            schema::search::extract_searchable_document(definition, &draft_effective);
        entries.push(storage::StoredSearchEntry {
            record_id: draft.id.clone(),
            record_type: draft.record_type.clone(),
            scope: SearchScope::Draft,
            locale: translation.locale.clone(),
            title: t_title,
            body: t_body,
        });

        if let (Some(pub_base), Some(t_pub)) = (published, &translation.published_data) {
            let pub_effective = if fields_mode {
                let mut merged = pub_base.data.as_object().cloned().unwrap_or_default();
                if let Some(overlay) = t_pub.as_object() {
                    for (key, value) in overlay {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                Value::Object(merged)
            } else {
                t_pub.clone()
            };
            let pub_effective = strip_public_hidden(registry, &draft.record_type, pub_effective);
            let (localised_title, localised_body) =
                schema::search::extract_searchable_document(definition, &pub_effective);
            entries.push(storage::StoredSearchEntry {
                record_id: draft.id.clone(),
                record_type: draft.record_type.clone(),
                scope: SearchScope::Published,
                locale: translation.locale.clone(),
                title: localised_title,
                body: localised_body,
            });
        }
    }
    entries
}

/// Rebuilds the search index rows for one migrated live record, its published snapshot,
/// and all of its translations using the same projection as [`ContentService::reindex_search`].
///
/// # Errors
///
/// Fails if the search document cannot be stored.
pub async fn reindex_migrated_record(
    repository: &dyn Repository,
    registry: &Registry,
    draft: &Record,
    published: Option<&Record>,
    translations: &[RecordTranslation],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    for entry in expected_search_entries_for_record(registry, draft, published, translations) {
        repository
            .upsert_search_document(
                &entry.record_id,
                &entry.record_type,
                entry.scope,
                &entry.locale,
                &entry.title,
                &entry.body,
            )
            .await?;
    }
    Ok(())
}

impl ContentService {
    pub(crate) fn base_search_locale<'a>(&'a self, record: &'a Record) -> &'a str {
        base_search_locale_for(&self.registry, record)
    }

    /// Writes a record's search row. A failure is logged and does not undo the write that
    /// caused it: the index is derived and `reindex_search` repairs it.
    pub(crate) async fn index_record(&self, record: &Record, scope: SearchScope) {
        if let Err(error) = self.index_record_checked(record, scope).await {
            tracing::error!(record_id = %record.id, error = %error, "Search index update failed");
        }
        // A translation row depends on its base: Fields-mode rows merge the base, and the
        // published rows follow the base snapshot. Rebuild them with the base they depend on.
        self.reindex_translations(record, scope).await;
    }

    async fn reindex_translations(&self, record: &Record, scope: SearchScope) {
        let translations = match self.repository.list_translations(&record.id).await {
            Ok(translations) => translations,
            Err(error) => {
                tracing::error!(record_id = %record.id, error = %error, "Search index translation lookup failed");
                return;
            }
        };
        for translation in &translations {
            match scope {
                SearchScope::Published => {
                    if let Some(published) = &translation.published_data {
                        self.index_translation(record, &translation.locale, published, scope)
                            .await;
                    }
                }
                SearchScope::Draft => {
                    self.index_translation(record, &translation.locale, &translation.data, scope)
                        .await;
                }
            }
        }
    }

    pub(crate) fn expected_record_search_doc(
        &self,
        record: &Record,
        scope: SearchScope,
    ) -> Option<(String, String, String)> {
        let definition = self.registry.get_type(&record.record_type)?;
        let locale = self.base_search_locale(record).to_owned();
        let data = if scope == SearchScope::Published {
            self.public_record_view(record.clone()).data
        } else {
            record.data.clone()
        };
        let (title, body) = schema::search::extract_searchable_document(definition, &data);
        Some((locale, title, body))
    }

    pub(crate) fn expected_translation_search_doc(
        &self,
        base_record: &Record,
        translation_data: &Value,
        scope: SearchScope,
    ) -> Option<(String, String)> {
        let definition = self.registry.get_type(&base_record.record_type)?;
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
        let effective = if scope == SearchScope::Published {
            self.public_record_view(Record {
                data: effective,
                ..base_record.clone()
            })
            .data
        } else {
            effective
        };
        Some(schema::search::extract_searchable_document(
            definition, &effective,
        ))
    }

    pub(crate) async fn index_record_checked(
        &self,
        record: &Record,
        scope: SearchScope,
    ) -> storage::StorageResult<()> {
        let Some((locale, title, body)) = self.expected_record_search_doc(record, scope) else {
            return Ok(());
        };
        self.repository
            .upsert_search_document(
                &record.id,
                &record.record_type,
                scope,
                &locale,
                &title,
                &body,
            )
            .await
    }

    pub(crate) async fn index_translation(
        &self,
        base_record: &Record,
        locale: &str,
        translation_data: &Value,
        scope: SearchScope,
    ) {
        if let Err(error) = self
            .index_translation_checked(base_record, locale, translation_data, scope)
            .await
        {
            tracing::error!(
                record_id = %base_record.id,
                locale = %locale,
                error = %error,
                "Search index translation update failed"
            );
        }
    }

    pub(crate) async fn index_translation_checked(
        &self,
        base_record: &Record,
        locale: &str,
        translation_data: &Value,
        scope: SearchScope,
    ) -> storage::StorageResult<()> {
        // The published index merges the published base snapshot, never the draft:
        // shared fields of a Fields-mode overlay would otherwise leak unpublished text.
        let published_base;
        let base_record = if scope == SearchScope::Published {
            match self.repository.read_published(&base_record.id).await {
                Ok(Some(published)) => {
                    published_base = published;
                    &published_base
                }
                // No published base means no published translation to index.
                _ => return Ok(()),
            }
        } else {
            base_record
        };
        let Some((title, body)) =
            self.expected_translation_search_doc(base_record, translation_data, scope)
        else {
            return Ok(());
        };
        self.repository
            .upsert_search_document(
                &base_record.id,
                &base_record.record_type,
                scope,
                locale,
                &title,
                &body,
            )
            .await
    }

    /// Rebuilds the full-text search index for all existing drafts, published snapshots,
    /// and persisted locale translations (`record_translations`).
    ///
    /// # Errors
    ///
    /// Fails if records cannot be read or the index cannot be rewritten.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn reindex_search(&self) -> Result<usize, ApplicationError> {
        // Best effort: every live row is indexed, orphaned rows are purged, and failures are
        // reported together at the end.
        let mut count = 0usize;
        let mut failures: Vec<String> = Vec::new();
        let mut valid_keys: std::collections::BTreeSet<(String, SearchScope, String)> =
            std::collections::BTreeSet::new();
        // Only rows that exist now can be pruned. The server answers requests while this runs,
        // and a row written meanwhile is not among the records read below (ADR 0101).
        let existing = self.repository.list_search_index_entries().await;
        for (key, _) in self.registry.all_types() {
            let drafts = self.all_records(key, false).await?;
            let published = self.all_records(key, true).await?;
            let published_by_id: HashMap<&str, &Record> =
                published.iter().map(|r| (r.id.as_str(), r)).collect();

            for record in &drafts {
                // Re-check current draft revision before writing so a concurrent live update
                // cannot be overwritten with stale snapshot text from earlier in the scan.
                let live_draft = match self.repository.read(&record.id).await {
                    Ok(Some(live)) => live,
                    Ok(None) => continue,
                    Err(error) => {
                        failures.push(format!("{}: {error}", record.id));
                        continue;
                    }
                };
                let locale = self.base_search_locale(&live_draft).to_owned();
                valid_keys.insert((record.id.clone(), SearchScope::Draft, locale));
                if live_draft.revision == record.revision {
                    if let Err(error) = self.index_record_checked(record, SearchScope::Draft).await
                    {
                        failures.push(format!("{}: {error}", record.id));
                    }
                    count += 1;
                }
                if let Ok(translations) = self.repository.list_translations(&record.id).await {
                    for translation in &translations {
                        let live_tr = match self
                            .repository
                            .get_translation(&record.id, &translation.locale)
                            .await
                        {
                            Ok(Some(live)) => live,
                            Ok(None) => continue,
                            Err(error) => {
                                failures.push(format!(
                                    "{} ({}): {error}",
                                    record.id, translation.locale
                                ));
                                continue;
                            }
                        };
                        valid_keys.insert((
                            record.id.clone(),
                            SearchScope::Draft,
                            translation.locale.clone(),
                        ));
                        if live_tr.revision == translation.revision
                            && live_draft.revision == record.revision
                        {
                            if let Err(error) = self
                                .index_translation_checked(
                                    record,
                                    &translation.locale,
                                    &translation.data,
                                    SearchScope::Draft,
                                )
                                .await
                            {
                                failures.push(format!(
                                    "{} ({}): {error}",
                                    record.id, translation.locale
                                ));
                            }
                            count += 1;
                        }
                        if let Some(published_data) = &translation.published_data {
                            if let Some(pub_base) = published_by_id.get(record.id.as_str()) {
                                valid_keys.insert((
                                    record.id.clone(),
                                    SearchScope::Published,
                                    translation.locale.clone(),
                                ));
                                if live_tr.published_revision == translation.published_revision {
                                    if let Err(error) = self
                                        .index_translation_checked(
                                            pub_base,
                                            &translation.locale,
                                            published_data,
                                            SearchScope::Published,
                                        )
                                        .await
                                    {
                                        failures.push(format!(
                                            "{} ({}): {error}",
                                            record.id, translation.locale
                                        ));
                                    }
                                    count += 1;
                                }
                            }
                        }
                    }
                } else {
                    failures.push(format!("{}: translations could not be read", record.id));
                }
            }
            for record in &published {
                let live_pub = match self.repository.read_published(&record.id).await {
                    Ok(Some(live)) => live,
                    Ok(None) => continue,
                    Err(error) => {
                        failures.push(format!("{}: {error}", record.id));
                        continue;
                    }
                };
                let locale = self.base_search_locale(&live_pub).to_owned();
                valid_keys.insert((record.id.clone(), SearchScope::Published, locale));
                if live_pub.revision == record.revision {
                    if let Err(error) = self
                        .index_record_checked(record, SearchScope::Published)
                        .await
                    {
                        failures.push(format!("{}: {error}", record.id));
                    }
                    count += 1;
                }
            }
        }
        // Purge orphaned search rows left behind by trashed/deleted records or removed locales.
        if failures.is_empty() {
            let existing = existing.map_err(ApplicationError::Storage)?;
            for entry in existing {
                if !valid_keys.contains(&(
                    entry.record_id.clone(),
                    entry.scope,
                    entry.locale.clone(),
                )) {
                    if let Err(error) = self
                        .repository
                        .delete_search_document(
                            &entry.record_id,
                            Some(entry.scope),
                            Some(&entry.locale),
                        )
                        .await
                    {
                        failures.push(format!(
                            "prune orphan {} ({}): {error}",
                            entry.record_id, entry.locale
                        ));
                    }
                }
            }
        }
        if failures.is_empty() {
            Ok(count)
        } else {
            Err(ApplicationError::Storage(StorageError::from(format!(
                "{} of {count} search rows failed; first: {}",
                failures.len(),
                failures[0]
            ))))
        }
    }

    /// Executes full-text search (or prefix autocomplete when `prefix` is true),
    /// optionally scoped to a `record_type` and/or `locale` (ADR 0019).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn search(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> Result<Vec<SearchResult>, ApplicationError> {
        Ok(self
            .search_page(query, record_type, locale, scope, prefix, limit, 0)
            .await?
            .results)
    }

    /// One page of search results, starting at `offset`. `has_next` is true when results
    /// follow this page. A query over `MAX_SEARCH_TOKENS` terms or an offset over
    /// `MAX_SEARCH_OFFSET` is refused rather than cut short.
    #[expect(
        clippy::too_many_arguments,
        reason = "search filters are distinct query inputs"
    )]
    /// # Errors
    ///
    /// Fails if the query is invalid or the search backend fails.
    pub async fn search_page(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
        offset: usize,
    ) -> Result<SearchPage, ApplicationError> {
        let terms = storage::search_tokens(query).len();
        crate::observability::record_search_query();
        if terms > storage::MAX_SEARCH_TOKENS {
            return Err(ApplicationError::InvalidQuery(format!(
                "A search takes at most {} terms; this one has {terms}.",
                storage::MAX_SEARCH_TOKENS
            )));
        }
        if offset > MAX_SEARCH_OFFSET {
            return Err(ApplicationError::InvalidQuery(format!(
                "offset must be at most {MAX_SEARCH_OFFSET}."
            )));
        }
        // One row beyond the page tells whether another page exists. Because `search_hits`
        // drops stale or unpublished index entries, expand the fetch window when raw hits
        // saturate the window before enough surviving results have been collected.
        let needed = offset.saturating_add(limit).saturating_add(1);
        let max_fetch = storage::MAX_SEARCH_FETCH;
        let mut fetch = needed.min(max_fetch);
        let mut results = loop {
            let (resolved, raw_count) = self
                .search_hits(query, record_type, locale, scope, prefix, fetch)
                .await?;
            if resolved.len() >= needed || raw_count < fetch || fetch >= max_fetch {
                break resolved;
            }
            fetch = fetch.saturating_mul(2).min(max_fetch);
        };
        let has_next = results.len() > offset + limit;
        results.drain(..offset.min(results.len()));
        results.truncate(limit);
        Ok(SearchPage { results, has_next })
    }

    async fn search_hits(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: SearchScope,
        prefix: bool,
        limit: usize,
    ) -> Result<(Vec<SearchResult>, usize), ApplicationError> {
        let locale = locale.map(str::trim).filter(|value| !value.is_empty());
        let hits = self
            .repository
            .search_documents(query, record_type, locale, scope, prefix, limit)
            .await
            .map_err(ApplicationError::Storage)?;
        let raw_count = hits.len();
        let mut results = Vec::with_capacity(raw_count);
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
            let record = if scope == SearchScope::Published {
                self.public_record_view(record)
            } else {
                record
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
        Ok((results, raw_count))
    }
}
