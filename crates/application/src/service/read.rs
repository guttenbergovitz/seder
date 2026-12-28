//! Public, preview and resolved reads, options and published queries.

use crate::{
    compare_json_values, fallback, media, query::range_bound, record_references,
    render_with_components, seo, Action, ApplicationError, BTreeMap, BlockVariant, ContentService,
    Direction, Error, Field, FieldError, HashMap, Map, MediaStore, Publication, PublishedQuery,
    Record, RecordOption, RenderMode, ResolvedRecord, Role, SlugRedirect, Value,
    MAX_COLLECTION_ITEMS, MEDIA_TYPE,
};

/// Most rows one published query returns: the REST maximum of 100 plus one row to tell whether
/// another page exists.
const MAX_PUBLISHED_FETCH: usize = 101;

impl ContentService {
    /// Every draft (or published snapshot) of a type, read page by page. Storage orders
    /// both queries by id, so paging is stable. A fixed cap silently dropped records
    /// beyond it, so lookups and lists could miss content.
    pub(crate) async fn all_records(
        &self,
        record_type: &str,
        published: bool,
    ) -> Result<Vec<Record>, ApplicationError> {
        let mut records: Vec<Record> = Vec::new();
        loop {
            let after = records.last().map_or("", |record| record.id.as_str());
            let page = self
                .repository
                .list_after(record_type, published, after, PAGE_SIZE)
                .await
                .map_err(ApplicationError::Storage)?;
            let last = page.len() < PAGE_SIZE;
            records.extend(page);
            if last {
                return Ok(records);
            }
        }
    }

    /// Looks up a single published record by its primary top-level `slug` field
    /// scoped to `(record_type, locale)` (ADR 0070).
    /// Removes the fields the content type keeps from anonymous readers
    /// (`permissions.hidden_from_public`). Every public API surface applies this
    /// to what it returns; internal reads keep the full record.
    #[must_use]
    pub fn public_record_view(&self, mut record: Record) -> Record {
        let hidden = self
            .registry
            .get_type(&record.record_type)
            .and_then(|definition| definition.permissions.as_ref())
            .map_or(&[][..], |permissions| {
                permissions.hidden_from_public.as_slice()
            });
        if let (false, Value::Object(data)) = (hidden.is_empty(), &mut record.data) {
            for field in hidden {
                data.remove(field);
            }
        }
        record
    }

    /// [`Self::public_record_view`] for a resolved record.
    #[must_use]
    pub fn public_resolved_view(&self, mut resolved: ResolvedRecord) -> ResolvedRecord {
        // Alternates carry each locale's slug. When the slug field is hidden from the
        // public, those values are hidden too, so the list is dropped.
        let slug_hidden = self
            .registry
            .get_type(&resolved.record.record_type)
            .and_then(|definition| {
                crate::localisation::primary_slug_field(definition).map(|slug| (definition, slug))
            })
            .is_some_and(|(definition, slug)| {
                definition
                    .permissions
                    .as_ref()
                    .is_some_and(|p| p.hidden_from_public.iter().any(|f| f == slug))
            });
        if slug_hidden {
            resolved.alternates.clear();
        }
        resolved.record = self.public_record_view(resolved.record);
        resolved
    }

    /// # Errors
    ///
    /// Fails if the slug or locale is invalid, nothing matches or the repository fails.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
            // Resolve through indexed `slug_claims` (O(log N)) and verify the resolved
            // localized record still carries the exact requested slug (`seder-4os.4`).
            let ids = self
                .repository
                .find_record_ids_by_slug_claim(
                    record_type,
                    slug_field,
                    slug,
                    storage::ClaimSource::Published,
                )
                .await
                .map_err(ApplicationError::Storage)?;
            for id in ids {
                if let Some(resolved) = self.public_record_view_localized(&id, locale).await? {
                    if resolved.record.data.get(slug_field).and_then(Value::as_str) == Some(slug) {
                        return Ok(Some(resolved));
                    }
                }
            }
            return Ok(None);
        }
        let shared_locale_meta = if let Some(locales) = self.registry.locales.as_ref() {
            if definition.localisation_policy().mode
                == schema::localisation::LocalisationMode::Shared
            {
                let requested = match locale {
                    Some(loc) => {
                        if !locales.is_supported(loc) {
                            return Err(ApplicationError::InvalidQuery(format!(
                                "unsupported locale '{loc}'"
                            )));
                        }
                        loc.to_owned()
                    }
                    None => locales.default.clone(),
                };
                Some((requested, locales.default.clone()))
            } else {
                None
            }
        } else {
            None
        };
        // Resolve through indexed `slug_claims` and verify the published record's slug
        // value and locale match (`seder-4os.4`).
        let ids = self
            .repository
            .find_record_ids_by_slug_claim(
                record_type,
                slug_field,
                slug,
                storage::ClaimSource::Published,
            )
            .await
            .map_err(ApplicationError::Storage)?;
        let published_by_id = self
            .repository
            .read_published_batch(&ids)
            .await
            .map_err(ApplicationError::Storage)?;
        let mut shared_fallback: Option<Record> = None;
        for id in ids {
            let Some(raw) = published_by_id.get(&id).cloned() else {
                continue;
            };
            let record = self.public_record_view(raw);
            if record.data.get(slug_field).and_then(Value::as_str) != Some(slug) {
                continue;
            }
            if record.locale.as_deref() == locale {
                let mut resolved = self.resolve_record(record).await?;
                if let Some((requested, default_locale)) = shared_locale_meta {
                    resolved.requested_locale = Some(requested);
                    resolved.resolved_locale = Some(default_locale);
                }
                return Ok(Some(resolved));
            }
            if shared_locale_meta.is_some() && record.locale.is_none() && shared_fallback.is_none()
            {
                shared_fallback = Some(record);
            }
        }
        if let (Some(record), Some((requested, default_locale))) =
            (shared_fallback, shared_locale_meta)
        {
            let mut resolved = self.resolve_record(record).await?;
            resolved.requested_locale = Some(requested);
            resolved.resolved_locale = Some(default_locale);
            return Ok(Some(resolved));
        }
        Ok(None)
    }

    /// The public record that `slug` used to lead to (ADR 0105), as
    /// [`Self::public_record_by_slug`] returns it for the record's present slug. Ask for the
    /// present slug first: a live slug always wins.
    ///
    /// # Errors
    ///
    /// Fails if the slug or locale is invalid or the repository fails.
    pub async fn public_record_by_former_slug(
        &self,
        record_type: &str,
        slug: &str,
        locale: Option<&str>,
    ) -> Result<Option<ResolvedRecord>, ApplicationError> {
        let Some(field) = self.public_slug_field(record_type) else {
            return Ok(None);
        };
        let former = self
            .repository
            .former_slugs(storage::FormerSlugQuery::Value {
                record_type,
                field,
                value: slug,
            })
            .await
            .map_err(ApplicationError::Storage)?;
        for entry in former {
            let Some(current) = entry.current else {
                continue;
            };
            // The lookup of the present slug decides about language, fallback and visibility.
            let found = self
                .public_record_by_slug(record_type, &current, locale)
                .await?;
            if let Some(resolved) = found.filter(|found| found.record.id == entry.record_id) {
                return Ok(Some(resolved));
            }
        }
        Ok(None)
    }

    /// The slug field of a type, unless the type hides it from anonymous readers.
    fn public_slug_field(&self, record_type: &str) -> Option<&str> {
        let definition = self.registry.get_type(record_type)?;
        let field = crate::localisation::primary_slug_field(definition)?;
        let hidden = definition
            .permissions
            .as_ref()
            .is_some_and(|p| p.hidden_from_public.iter().any(|name| name == field));
        (!hidden).then_some(field)
    }

    /// Every former slug of `record_types` that leads to a public record, with its present slug
    /// (ADR 0105). With `locale`, the pairs that hold for requests in that language; without,
    /// each pair in the language it belongs to.
    ///
    /// # Errors
    ///
    /// Fails if the locale is unknown or the repository fails.
    pub async fn slug_redirects(
        &self,
        record_types: &[String],
        locale: Option<&str>,
    ) -> Result<Vec<SlugRedirect>, ApplicationError> {
        let locales = self.registry.locales.as_ref();
        if let (Some(locales), Some(locale)) = (locales, locale) {
            if !locales.is_supported(locale) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "unsupported locale '{locale}'"
                )));
            }
        }
        // Entries by the language their record is read in.
        let mut entries: BTreeMap<Option<String>, Vec<storage::FormerSlug>> = BTreeMap::new();
        for record_type in record_types {
            let Some(field) = self.public_slug_field(record_type) else {
                continue;
            };
            let former = self
                .repository
                .former_slugs(storage::FormerSlugQuery::Type(record_type))
                .await
                .map_err(ApplicationError::Storage)?;
            for entry in former {
                let read_in = locale
                    .or(Some(entry.locale.as_str()).filter(|own| !own.is_empty()))
                    .map(str::to_owned);
                let known = match (locales, read_in.as_deref()) {
                    (Some(locales), Some(read_in)) => locales.is_supported(read_in),
                    _ => true,
                };
                if known && entry.field == field && entry.current.is_some() {
                    entries.entry(read_in).or_default().push(entry);
                }
            }
        }
        let mut redirects = Vec::new();
        for (read_in, entries) in entries {
            let types: std::collections::BTreeSet<String> =
                entries.iter().map(|e| e.record_type.clone()).collect();
            let types: Vec<String> = types.into_iter().collect();
            // ponytail: reads every published record of these types, as the manifest does. Read
            // only the listed records if a site with a long history needs it faster.
            let public = self
                .published_manifest_snapshot(&types, read_in.as_deref())
                .await?;
            let mut slug_of = HashMap::new();
            let mut live = std::collections::HashSet::new();
            for resolved in &public {
                let record = &resolved.record;
                let slug = self
                    .public_slug_field(&record.record_type)
                    .and_then(|field| record.data.get(field))
                    .and_then(Value::as_str);
                if let Some(slug) = slug {
                    slug_of.insert(record.id.as_str(), slug);
                    live.insert((record.record_type.as_str(), slug));
                }
            }
            for entry in entries {
                let to = slug_of.get(entry.record_id.as_str()).copied();
                if to.is_none()
                    || to != entry.current.as_deref()
                    || live.contains(&(entry.record_type.as_str(), entry.value.as_str()))
                {
                    continue;
                }
                redirects.push(SlugRedirect {
                    record_type: entry.record_type,
                    id: entry.record_id,
                    locale: read_in
                        .clone()
                        .or_else(|| locales.map(|locales| locales.default.clone())),
                    from: entry.value,
                    to: entry.current.unwrap_or_default(),
                });
            }
        }
        redirects.sort();
        redirects.dedup();
        Ok(redirects)
    }

    /// Former slugs of one record, for its editor. A slug that the draft still has is left out:
    /// it is the present one of a record that is not published.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn record_former_slugs(
        &self,
        id: &str,
    ) -> Result<Vec<storage::FormerSlug>, ApplicationError> {
        let mut former = self
            .repository
            .former_slugs(storage::FormerSlugQuery::Record(id))
            .await
            .map_err(ApplicationError::Storage)?;
        if former.is_empty() {
            return Ok(former);
        }
        let draft = self.preview(id).await?;
        let translations = self
            .repository
            .list_translations(id)
            .await
            .map_err(ApplicationError::Storage)?;
        former.retain(|entry| {
            let data = match entry.scope {
                storage::ClaimScope::Record => draft.as_ref().map(|record| &record.data),
                storage::ClaimScope::Translation => translations
                    .iter()
                    .find(|translation| translation.locale == entry.locale)
                    .map(|translation| &translation.data),
            };
            data.and_then(|data| data.get(&entry.field))
                .and_then(Value::as_str)
                != Some(entry.value.as_str())
        });
        Ok(former)
    }

    /// Removes one former slug of a record, with its audit event in the same transaction.
    /// Returns `false` when the record does not have it.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn forget_former_slug_audited(
        &self,
        former: &storage::FormerSlug,
        audit: &storage::AuditEvent,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .forget_former_slug(former, audit)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Every published record of a type, resolved as the public query does. Used where a
    /// complete list is the contract, such as the llms.txt index. It reads the type once:
    /// asking the query for page after page would load a localised type again each time.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn all_published(
        &self,
        record_type: &str,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        let everything = crate::query::PublishedQuery {
            legacy_filter: None,
            predicates: &[],
            locale: None,
            references_id: None,
            sort: None,
            limit: usize::MAX,
            offset: 0,
        };
        self.query_published_capped(record_type, everything, true, usize::MAX, false)
            .await
            .map(|(records, _)| records)
    }

    /// Lists saved draft records (and their field paths) that reference `(target_type, target_id)`.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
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
            // Every draft of the type, not a first page: a referencing record past any cap must
            // still be listed.
            for record in self.all_records(source_type, false).await? {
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

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn preview(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        self.repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn public_record(&self, id: &str) -> Result<Option<Record>, ApplicationError> {
        self.repository
            .read_published(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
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

    /// Applies fallback values, SEO overrides and constants to a record snapshot.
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
            .map_or_default(|definition| {
                definition
                    .constants
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            });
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

    /// # Errors
    ///
    /// Returns an error if the repository fails.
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

    pub(crate) fn uses_publication_fallback(&self, record: &Record) -> bool {
        self.registry
            .get_type(&record.record_type)
            .is_some_and(fallback::uses_first_publication)
    }

    /// # Errors
    ///
    /// Fails if a referenced record cannot be read or a component cannot be rendered.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    pub async fn render_composition(
        &self,
        template_source: &str,
        record: &Record,
        mode: RenderMode,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        // A published render never trusts its caller to have stripped the record: the
        // public view is applied here, before any component or template value is read.
        let public_copy;
        let record = if mode == RenderMode::Published {
            public_copy = self.public_record_view(record.clone());
            &public_copy
        } else {
            record
        };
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
            let fresh = self.resolve_record(record.clone()).await?;
            // Public output: resolution can fill a hidden field from a visible fallback.
            resolved = if mode == RenderMode::Published {
                self.public_resolved_view(fresh)
            } else {
                fresh
            };
            &resolved.record
        } else {
            record
        };
        let assets = self
            .referenced_media(&record.record_type, &record.data, mode)
            .await?;
        let card_labels = self
            .card_labels(&record.data, record.locale.as_deref())
            .await?;
        let constants: BTreeMap<String, Value> = self
            .registry
            .get_type(&record.record_type)
            .map_or_default(|definition| {
                definition
                    .constants
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            });
        render_with_components(
            template_source,
            record,
            &components,
            &unresolved,
            &assets,
            &card_labels,
            &constants,
        )
    }

    /// The published record linked to `base_id` as its `locale` translation, if there is one.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn linked_translation(
        &self,
        record_type: &str,
        base_id: &str,
        locale: &str,
    ) -> Result<Option<Record>, ApplicationError> {
        let select = storage::PublishedSelect {
            base_id: Some(base_id.to_string()),
            locale: Some(locale.to_string()),
            limit: 1,
            ..Default::default()
        };
        Ok(self
            .repository
            .list_published_matching(record_type, &select)
            .await
            .map_err(ApplicationError::Storage)?
            .pop())
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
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

    /// Every draft record of `record_type`, read page by page without a silent cap (`seder-4os.2`).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn all_draft_records(
        &self,
        record_type: &str,
    ) -> Result<Vec<Record>, ApplicationError> {
        self.all_records(record_type, false).await
    }

    /// Aggregate editorial KPI counts per collection, computed in storage without scanning
    /// every record into memory (`seder-4os.3`).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn collection_dashboard_stats(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
    ) -> Result<HashMap<String, storage::CollectionDashboardStats>, ApplicationError> {
        self.repository
            .collection_dashboard_stats(record_types, created_by)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Most recently updated live records across `record_types`, optionally scoped to
    /// `created_by` and/or restricted to unpublished/changed drafts (`seder-4os.3`).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn recent_dashboard_records(
        &self,
        record_types: &[String],
        created_by: Option<&str>,
        pending_only: bool,
        limit: usize,
    ) -> Result<Vec<Record>, ApplicationError> {
        self.repository
            .recent_dashboard_records(record_types, created_by, pending_only, limit)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// The record's configured label, falling back to its ID.
    #[must_use]
    pub fn record_label(&self, record: &Record) -> String {
        self.registry
            .get_type(&record.record_type)
            .and_then(|definition| schema::label::record_label(definition, &record.data))
            .unwrap_or_else(|| record.id.clone())
    }

    /// What a menu shows for a public record: its label and slug (ADR 0104).
    #[must_use]
    pub fn menu_target(&self, record: &Record) -> schema::menu::MenuTarget {
        let fields = self.registry.get_type(&record.record_type);
        let slug = fields
            .into_iter()
            .flat_map(|definition| &definition.fields)
            .find(|(_, field)| matches!(field, Field::Slug { .. }))
            .and_then(|(name, _)| record.data[name].as_str())
            .map(str::to_string);
        schema::menu::MenuTarget {
            label: self.record_label(record),
            slug,
        }
    }

    fn record_option(&self, record: &Record) -> RecordOption {
        let text = |value: &Value| value.as_str().map(str::to_string);
        let fields = self.registry.get_type(&record.record_type);
        let image = fields
            .into_iter()
            .flat_map(|definition| &definition.fields)
            .filter(|(_, field)| matches!(field, Field::Image(_)))
            .filter_map(|(name, _)| record.data.get(name))
            .find_map(|value| text(value.get(0).unwrap_or(value)));
        RecordOption {
            id: record.id.clone(),
            label: self.record_label(record),
            mime: (record.record_type == MEDIA_TYPE)
                .then(|| text(&record.data["mime"]))
                .flatten(),
            image,
        }
    }

    /// Draft records of `record_type` whose label contains `query`, ignoring
    /// case, or whose ID equals it.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn record_options(
        &self,
        record_type: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RecordOption>, ApplicationError> {
        self.filtered_record_options(record_type, query, limit, &Map::new())
            .await
    }

    /// # Errors
    ///
    /// Fails if the type is unknown or the repository fails.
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
        let query = query.trim().to_lowercase();
        self.scan_options(record_type, &query, limit, filter, Some)
            .await
    }

    /// Reads pages of `record_type` until `limit` options are found or the type ends,
    /// so no record is skipped however large the type is. `keep` drops records the
    /// caller may not see, and strips their hidden fields, before labels and filters
    /// are evaluated.
    async fn scan_options(
        &self,
        record_type: &str,
        query: &str,
        limit: usize,
        filter: &Map<String, Value>,
        keep: impl Fn(Record) -> Option<Record>,
    ) -> Result<Vec<RecordOption>, ApplicationError> {
        let mut options = Vec::new();
        let mut after = String::new();
        while options.len() < limit {
            let page = self
                .repository
                .list_after(record_type, false, &after, PAGE_SIZE)
                .await
                .map_err(ApplicationError::Storage)?;
            let count = page.len();
            if let Some(last) = page.last() {
                after.clone_from(&last.id);
            }
            let kept: Vec<Record> = page.into_iter().filter_map(&keep).collect();
            options.extend(option_list(
                &kept,
                query,
                limit - options.len(),
                filter,
                |r| self.record_option(r),
            ));
            if count < PAGE_SIZE {
                break;
            }
        }
        Ok(options)
    }

    /// Picker options for `role`: only records the role may read, with hidden
    /// fields stripped before labels and filters are evaluated, so neither the
    /// label nor a filter can reveal them.
    ///
    /// # Errors
    ///
    /// Fails if the type is unknown or the repository fails.
    pub async fn readable_record_options(
        &self,
        record_type: &str,
        role: &Role,
        actor_id: Option<&str>,
        query: &str,
        limit: usize,
        filter: &Map<String, Value>,
    ) -> Result<Vec<RecordOption>, ApplicationError> {
        if self.registry.get_type(record_type).is_none() {
            return Err(ApplicationError::NotFound(format!(
                "unknown record type '{record_type}'"
            )));
        }
        let policy = self.resolve_policy(record_type, role).await;
        let query = query.trim().to_lowercase();
        let missing = self.missing_records(record_type).await?;
        self.scan_options(record_type, &query, limit, filter, |record| {
            let is_missing = missing
                .as_ref()
                .is_some_and(|missing| missing.contains(&record.id));
            (!is_missing
                && policy.allows_record(Action::Read, actor_id, record.created_by.as_deref()))
            .then(|| policy.filter_read_record(record))
        })
        .await
    }

    /// Media referenced anywhere in `data`, described by
    /// [`media::asset_json`] and keyed by record ID. Published mode only
    /// resolves published media; unavailable items are omitted.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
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
                    let public_base = self.media.as_ref().and_then(MediaStore::public_base);
                    media::asset_json(&record.id, &record.data, published, presets, public_base)
                })
            {
                assets.insert(reference.target_id, asset);
            }
        }
        Ok(assets)
    }

    /// Resolves published or draft media assets for a batch of records in a constant number
    /// of storage queries (ADR 0094, `seder-gri.7`).
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn referenced_media_batch(
        &self,
        records: &[(String, Value)],
        mode: RenderMode,
    ) -> Result<Vec<BTreeMap<String, Value>>, ApplicationError> {
        let mut per_record_ids: Vec<Vec<String>> = Vec::with_capacity(records.len());
        let mut needed: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (record_type, data) in records {
            let mut ids = Vec::new();
            for reference in record_references(&self.registry, record_type, data) {
                if reference.target_type == MEDIA_TYPE && !ids.contains(&reference.target_id) {
                    needed.insert(reference.target_id.clone());
                    ids.push(reference.target_id);
                }
            }
            per_record_ids.push(ids);
        }
        if needed.is_empty() {
            return Ok(vec![BTreeMap::new(); records.len()]);
        }
        let needed_ids: Vec<String> = needed.into_iter().collect();
        let published = mode == RenderMode::Published;
        let presets = self
            .media
            .as_ref()
            .map_or(&[][..], MediaStore::preset_names);
        let public_base = self.media.as_ref().and_then(MediaStore::public_base);
        let media_records = if published {
            self.repository
                .read_published_batch(&needed_ids)
                .await
                .map_err(ApplicationError::Storage)?
        } else {
            self.repository
                .read_batch(&needed_ids)
                .await
                .map_err(ApplicationError::Storage)?
        };
        let mut by_id: HashMap<String, Value> = HashMap::with_capacity(media_records.len());
        for (id, record) in media_records {
            if record.record_type != MEDIA_TYPE {
                continue;
            }
            if let Some(asset) =
                media::asset_json(&record.id, &record.data, published, presets, public_base)
            {
                by_id.insert(id, asset);
            }
        }
        Ok(per_record_ids
            .into_iter()
            .map(|ids| {
                let mut map = BTreeMap::new();
                for id in ids {
                    if let Some(asset) = by_id.get(&id) {
                        map.insert(id, asset.clone());
                    }
                }
                map
            })
            .collect())
    }

    /// The records that `data` references, keyed by record ID, as `role` may see them: a
    /// target the role cannot read, or a label field it cannot read, is left out. Missing
    /// records are omitted.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn readable_references(
        &self,
        record_type: &str,
        data: &Value,
        role: &Role,
        actor_id: Option<&str>,
    ) -> Result<HashMap<String, RecordOption>, ApplicationError> {
        let mut found = HashMap::new();
        for reference in record_references(&self.registry, record_type, data) {
            if found.contains_key(&reference.target_id) {
                continue;
            }
            let Some(record) = self.preview(&reference.target_id).await? else {
                continue;
            };
            if !self
                .can_access_record(&record, role, actor_id, Action::Read)
                .await
            {
                continue;
            }
            let policy = self.resolve_policy(&record.record_type, role).await;
            let visible = policy.filter_read_record(record);
            let mut option = self.record_option(&visible);
            let missing = self.missing_records(&visible.record_type).await?;
            if missing.is_some_and(|missing| missing.contains(&visible.id)) {
                // First, so that a narrow field still shows it.
                option.label = format!("Withdrawn: {}", option.label);
            }
            found.insert(reference.target_id, option);
        }
        Ok(found)
    }

    /// Labels of the published records behind the record cards anywhere in `data`, keyed by
    /// record ID (ADR 0103). Unpublished records are omitted.
    ///
    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn card_labels(
        &self,
        data: &Value,
        locale: Option<&str>,
    ) -> Result<BTreeMap<String, String>, ApplicationError> {
        fn collect(value: &Value, ids: &mut Vec<String>) {
            match value {
                Value::Object(_) if value["type"] == "doc" => {
                    let cards = schema::rich_text::record_cards(value, "");
                    ids.extend(cards.into_iter().map(|card| card.id));
                }
                Value::Object(object) => object.values().for_each(|value| collect(value, ids)),
                Value::Array(items) => items.iter().for_each(|value| collect(value, ids)),
                _ => {}
            }
        }
        let mut ids = Vec::new();
        collect(data, &mut ids);
        let locale = locale.filter(|locale| {
            let locales = self.registry.locales.as_ref();
            locales.is_some_and(|locales| locales.is_supported(locale))
        });
        Ok(self
            .public_record_views_localized_batch(&ids, locale)
            .await?
            .into_iter()
            .map(|(id, view)| (id, self.record_label(&view.record)))
            .collect())
    }

    /// # Errors
    ///
    /// Returns an error if the repository fails.
    pub async fn query_published(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        self.query_published_capped(record_type, query, true, MAX_PUBLISHED_FETCH, false)
            .await
            .map(|(page, _)| page)
    }

    /// How many records [`Self::query_published`] would return for `query` with no limit or
    /// offset (ADR 0100).
    ///
    /// # Errors
    ///
    /// Returns the errors [`Self::query_published`] returns for the same query.
    pub async fn count_published(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
    ) -> Result<usize, ApplicationError> {
        self.query_published_capped(record_type, query, true, MAX_PUBLISHED_FETCH, true)
            .await
            .map(|(_, total)| total)
    }

    /// `pushdown` lets a query that touches only plain fields be filtered, ordered and paged
    /// by storage. Tests pass `false` to compare that path with the in-memory one.
    #[cfg(test)]
    pub(crate) async fn query_published_with(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
        pushdown: bool,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        self.query_published_capped(record_type, query, pushdown, MAX_PUBLISHED_FETCH, false)
            .await
            .map(|(page, _)| page)
    }

    /// The number of records an unpaged query returns, past the public page cap.
    #[cfg(test)]
    pub(crate) async fn query_published_capped_for_test(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
    ) -> usize {
        self.query_published_capped(record_type, query, false, usize::MAX, false)
            .await
            .unwrap()
            .0
            .len()
    }

    #[cfg(test)]
    pub(crate) async fn count_published_with(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
        pushdown: bool,
    ) -> Result<usize, ApplicationError> {
        self.query_published_capped(record_type, query, pushdown, MAX_PUBLISHED_FETCH, true)
            .await
            .map(|(_, total)| total)
    }

    /// The public query, returning at most `cap` records; or, when `counting`, no records and
    /// the number that match.
    #[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
    async fn query_published_capped(
        &self,
        record_type: &str,
        query: PublishedQuery<'_>,
        pushdown: bool,
        cap: usize,
        counting: bool,
    ) -> Result<(Vec<ResolvedRecord>, usize), ApplicationError> {
        let definition = self.registry.get_type(record_type).ok_or_else(|| {
            ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: format!("unknown type '{record_type}'"),
            }])
        })?;
        let legacy_filter = query.validate(record_type, definition)?;
        // Neither the page nor the order changes how many records match. A limit of one keeps a
        // zero limit meaning only "cannot match" below.
        let query = if counting {
            PublishedQuery {
                sort: None,
                limit: 1,
                offset: 0,
                ..query
            }
        } else {
            query
        };
        let target = match query.references_id {
            Some(id) => match self.public_record(id).await? {
                Some(record) => Some(record),
                None => return Ok((Vec::new(), 0)),
            },
            None => None,
        };
        let shared_locale_meta = if let Some(locales) = self.registry.locales.as_ref() {
            if definition.localisation_policy().mode
                == schema::localisation::LocalisationMode::Shared
            {
                let requested = match query.locale {
                    Some(loc) => {
                        if !locales.is_supported(loc) {
                            return Err(ApplicationError::InvalidQuery(format!(
                                "unsupported locale '{loc}'"
                            )));
                        }
                        loc.to_owned()
                    }
                    None => locales.default.clone(),
                };
                Some((requested, locales.default.clone()))
            } else {
                None
            }
        } else {
            None
        };
        let uses_policy_localisation = self.registry.locales.is_some()
            && definition.localisation_policy().mode
                != schema::localisation::LocalisationMode::Shared;
        if pushdown
            && !uses_policy_localisation
            && !(shared_locale_meta.is_some() && query.locale.is_some())
        {
            let references_to = target
                .as_ref()
                .map(|record| (record.record_type.clone(), record.id.clone()));
            if let Some(mut select) = plain_select(definition, &query, legacy_filter, references_to)
            {
                // A zero limit means the query cannot match, so it stays.
                if select.limit > 0 {
                    select.limit = query.limit.min(cap);
                }
                if counting {
                    return Ok((Vec::new(), self.count_selected(record_type, &select).await?));
                }
                let mut rows = self.published_from_storage(record_type, &select).await?;
                if let Some((requested, default_locale)) = shared_locale_meta {
                    for resolved in &mut rows {
                        resolved.requested_locale = Some(requested.clone());
                        resolved.resolved_locale = Some(default_locale.clone());
                    }
                }
                return Ok((rows, 0));
            }
        }
        // The reference index holds stored values, not the localised ones, so a reference
        // filter on a localised type stays in memory.
        if pushdown && uses_policy_localisation && target.is_none() {
            if let Some(answer) = self
                .localised_page_from_storage(
                    definition,
                    record_type,
                    &query,
                    legacy_filter,
                    cap,
                    counting,
                )
                .await?
            {
                return Ok(answer);
            }
        }
        let mut records: Vec<ResolvedRecord> = if uses_policy_localisation {
            let all_records = self.all_records(record_type, false).await?;
            let ordered_ids: Vec<String> = all_records.into_iter().map(|r| r.id).collect();
            let mut resolved_map = self
                .public_record_views_localized_batch(&ordered_ids, query.locale)
                .await?;
            let mut resolved_list = Vec::with_capacity(resolved_map.len());
            for id in ordered_ids {
                if let Some(resolved) = resolved_map.remove(&id) {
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
            let raw = self.all_records(record_type, true).await?;
            let mut raw: Vec<Record> = raw
                .into_iter()
                .map(|record| self.public_record_view(record))
                .collect();
            if let Some(locale) = query.locale {
                if shared_locale_meta.is_some() {
                    let has_explicit = raw
                        .iter()
                        .any(|record| record.locale.as_deref() == Some(locale));
                    if has_explicit {
                        raw.retain(|record| record.locale.as_deref() == Some(locale));
                    } else {
                        raw.retain(|record| record.locale.is_none());
                    }
                } else {
                    raw.retain(|record| record.locale.as_deref() == Some(locale));
                }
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
                    let mut resolved = self.resolve_with_publication(record, publication);
                    if let Some((requested, default_locale)) = &shared_locale_meta {
                        resolved.requested_locale = Some(requested.clone());
                        resolved.resolved_locale = Some(default_locale.clone());
                    }
                    resolved
                })
                .collect()
        };
        records.retain(|record| {
            let data = &record.record.data;
            legacy_filter.is_none_or(|fields| {
                fields.iter().all(|(field, expected)| {
                    crate::query::json_field_matches(data.get(field), expected)
                })
            }) && query
                .predicates
                .iter()
                .all(|predicate| predicate.matches(data))
        });
        if counting {
            return Ok((Vec::new(), records.len()));
        }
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
        let page = records
            .into_iter()
            .skip(query.offset)
            .take(query.limit.min(cap))
            .collect();
        Ok((page, 0))
    }

    /// The count of the records storage would page for `select`.
    async fn count_selected(
        &self,
        record_type: &str,
        select: &storage::PublishedSelect,
    ) -> Result<usize, ApplicationError> {
        // A zero limit marks a query that cannot match.
        if select.limit == 0 {
            return Ok(0);
        }
        self.repository
            .count_published_matching(record_type, select)
            .await
            .map_err(ApplicationError::Storage)
    }
}

impl ContentService {
    /// A page of a localised type chosen by storage, so only its rows are resolved. `None` when
    /// stored values cannot decide which records match or in what order, and the whole type has
    /// to be resolved first.
    pub(crate) async fn localised_page_from_storage(
        &self,
        definition: &schema::RecordType,
        record_type: &str,
        query: &PublishedQuery<'_>,
        legacy_filter: Option<&Map<String, Value>>,
        cap: usize,
        counting: bool,
    ) -> Result<Option<(Vec<ResolvedRecord>, usize)>, ApplicationError> {
        let Some(locales) = self.registry.locales.as_ref() else {
            return Ok(None);
        };
        let requested = query.locale.unwrap_or(&locales.default);
        if !locales.is_supported(requested) {
            return Err(ApplicationError::InvalidQuery(format!(
                "unsupported locale '{requested}'"
            )));
        }
        let policy = definition.localisation_policy();
        // The default locale with nothing to fall back to reads every value as stored.
        let as_stored = locales.candidate_locales(requested, policy.public_fallback)
            == [locales.default.as_str()];
        if !as_stored {
            // A fields-mode type shows the same records in every locale and differs only in
            // localised values. A document edition can exist without a published base.
            let localised =
                |name: &str| definition.fields.get(name).is_some_and(Field::is_localized);
            if policy.mode != schema::localisation::LocalisationMode::Fields
                || legacy_filter
                    .into_iter()
                    .flatten()
                    .any(|(name, _)| localised(name))
                || query.predicates.iter().any(|p| localised(&p.field))
                || query
                    .sort
                    .as_ref()
                    .is_some_and(|sort| localised(sort.field))
            {
                return Ok(None);
            }
        }
        let Some(mut select) = plain_select(definition, query, legacy_filter, None) else {
            return Ok(None);
        };
        // The locale picks values here; it does not filter the stored rows.
        select.locale = None;
        if select.limit > 0 {
            select.limit = query.limit.min(cap);
        }
        if counting {
            let total = self.count_selected(record_type, &select).await?;
            return Ok(Some((Vec::new(), total)));
        }
        let ids: Vec<String> = self
            .repository
            .list_published_matching(record_type, &select)
            .await
            .map_err(ApplicationError::Storage)?
            .into_iter()
            .map(|record| record.id)
            .collect();
        let mut resolved = self
            .public_record_views_localized_batch(&ids, query.locale)
            .await?;
        let page = ids.iter().filter_map(|id| resolved.remove(id)).collect();
        Ok(Some((page, 0)))
    }

    /// Reads one page of published records already filtered, ordered and paged by storage,
    /// and resolves only those rows.
    async fn published_from_storage(
        &self,
        record_type: &str,
        select: &storage::PublishedSelect,
    ) -> Result<Vec<ResolvedRecord>, ApplicationError> {
        let records = self
            .repository
            .list_published_matching(record_type, select)
            .await
            .map_err(ApplicationError::Storage)?;
        let records: Vec<Record> = records
            .into_iter()
            .map(|record| self.public_record_view(record))
            .collect();
        let ids: Vec<_> = records
            .iter()
            .filter(|record| self.uses_publication_fallback(record))
            .map(|record| record.id.clone())
            .collect();
        let publications = if ids.is_empty() {
            HashMap::new()
        } else {
            self.publication(&ids).await?
        };
        Ok(records
            .into_iter()
            .map(|record| {
                let publication = publications.get(&record.id);
                self.resolve_with_publication(record, publication)
            })
            .collect())
    }
}

/// The storage query equal to the in-memory filter, order and page, when every field involved
/// is stored as written: no fallback, not hidden from the public view, not the SEO object.
/// Otherwise `None`, and the records are read and filtered in memory.
pub(crate) fn plain_select(
    definition: &schema::RecordType,
    query: &PublishedQuery<'_>,
    legacy_filter: Option<&Map<String, Value>>,
    references_to: Option<(String, String)>,
) -> Option<storage::PublishedSelect> {
    use crate::query::{Direction, Operator};
    let hidden = |name: &str| {
        definition
            .permissions
            .as_ref()
            .is_some_and(|p| p.hidden_from_public.iter().any(|hidden| hidden == name))
    };
    let plain = |name: &str| {
        definition
            .fields
            .get(name)
            .is_some_and(|field| field.fallback().is_none())
            && !hidden(name)
    };
    // A hidden field is absent from every public record, so a condition on it matches nothing:
    // the page is empty, which a zero limit returns without reading any row.
    let mut matches_nothing = false;
    let mut equals = Vec::new();
    for (field, value) in legacy_filter.into_iter().flatten() {
        let schema_field = definition.fields.get(field)?;
        if hidden(field) {
            matches_nothing = true;
            continue;
        }
        if !plain(field) || !schema::validate::scalar_value(schema_field, value) {
            return None;
        }
        equals.push((field.clone(), value.clone()));
    }
    let mut contains = Vec::new();
    let mut ranges = Vec::new();
    for predicate in query.predicates {
        let schema_field = definition.fields.get(&predicate.field)?;
        if hidden(&predicate.field) {
            matches_nothing = true;
            continue;
        }
        if !plain(&predicate.field) {
            return None;
        }
        match predicate.operator {
            Operator::Equal => {
                if !schema::validate::scalar_value(schema_field, &predicate.value) {
                    return None;
                }
                equals.push((predicate.field.clone(), predicate.value.clone()));
            }
            Operator::Contains => {
                contains.push((predicate.field.clone(), predicate.value.clone()));
            }
            Operator::Compare(comparison) => {
                ranges.push((
                    predicate.field.clone(),
                    comparison,
                    range_bound(&predicate.value),
                ));
            }
        }
    }
    let sort = match &query.sort {
        // Every public record reads as missing in a hidden field, so the order is by id alone.
        Some(sort) if hidden(sort.field) => None,
        None => None,
        Some(sort) => {
            let schema_field = definition.fields.get(sort.field)?;
            if !plain(sort.field) {
                return None;
            }
            Some(storage::PublishedSort {
                field: sort.field.to_string(),
                ascending: matches!(sort.direction, Direction::Ascending),
                numeric: matches!(schema_field, Field::Integer { .. } | Field::Number { .. }),
            })
        }
    };
    // The index holds the references of the stored data. The public view drops hidden fields and
    // fills fallbacks, so a type with either keeps its reference filter in memory.
    let references_stored = definition.fields.values().all(|f| f.fallback().is_none())
        && definition
            .permissions
            .as_ref()
            .is_none_or(|p| p.hidden_from_public.is_empty());
    if references_to.is_some() && !references_stored {
        return None;
    }
    Some(storage::PublishedSelect {
        equals,
        contains,
        ranges,
        locale: query.locale.map(str::to_string),
        base_id: None,
        references_to,
        sort,
        limit: if matches_nothing {
            0
        } else {
            query.limit.min(MAX_PUBLISHED_FETCH)
        },
        offset: query.offset,
    })
}

fn option_list(
    records: &[Record],
    query: &str,
    limit: usize,
    filter: &Map<String, Value>,
    option: impl Fn(&Record) -> RecordOption,
) -> Vec<RecordOption> {
    records
        .iter()
        .filter(|record| {
            filter
                .iter()
                .all(|(field, value)| record.data.get(field) == Some(value))
        })
        .map(option)
        .filter(|option| {
            query.is_empty() || option.id == query || option.label.to_lowercase().contains(query)
        })
        .take(limit)
        .collect()
}

/// Rows fetched per storage call when a whole type is read.
const PAGE_SIZE: usize = 500;
