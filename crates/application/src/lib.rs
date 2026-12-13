use minijinja::Environment;
use schema::{
    validate::{validate, FieldError, MAX_COLLECTION_ITEMS},
    value::{is_valid_web_url, normalise_datetime, slugify},
    BlockVariant, Field, FieldMap, Registry,
};
use serde_json::{Map, Number, Value};
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    fmt,
    sync::Arc,
};
use storage::{
    CreateRecord, InboundReference, InvalidReference, Record, RelationReference, Repository,
    UpdateRecord,
};
pub use storage::{Publication, PublicationStatus};

#[derive(Debug)]
pub enum ApplicationError {
    Validation(Vec<FieldError>),
    PublicationConflict,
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
            Self::InvalidRelation(message) => formatter.write_str(message),
            Self::RecordReferenced(reference) => reference.fmt(formatter),
            Self::InvalidQuery(message) => formatter.write_str(message),
            Self::NotFound(message) => formatter.write_str(message),
            Self::Storage(error) => write!(formatter, "storage operation failed: {error}"),
        }
    }
}

impl Error for ApplicationError {}

pub struct ContentService {
    registry: Arc<Registry>,
    repository: Arc<dyn Repository>,
}

/// A record offered to an editor who is choosing a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOption {
    pub id: String,
    pub label: String,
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
        }
    }

    pub async fn create_draft(
        &self,
        record_type: &str,
        data: Value,
    ) -> Result<Record, ApplicationError> {
        self.create_draft_localized(record_type, data, None, None)
            .await
    }

    pub async fn create_draft_localized(
        &self,
        record_type: &str,
        mut data: Value,
        locale: Option<String>,
        base_id: Option<String>,
    ) -> Result<Record, ApplicationError> {
        if self.registry.components.contains_key(record_type)
            && (locale.is_some() || base_id.is_some())
        {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: "component records use shared values until localisation is configured"
                    .to_string(),
            }]));
        }
        self.prepare_record(record_type, &mut data);
        let references = self.validate_shape(record_type, &data)?;
        self.repository
            .create_with_references(
                &CreateRecord {
                    record_type: record_type.to_string(),
                    data,
                    locale,
                    base_id,
                },
                references,
            )
            .await
            .map_err(record_write_error)
    }

    pub async fn update_draft(&self, id: &str, data: Value) -> Result<Record, ApplicationError> {
        let current = self
            .repository
            .read(id)
            .await
            .map_err(ApplicationError::Storage)?
            .ok_or_else(|| ApplicationError::NotFound(format!("record '{id}' was not found")))?;
        let mut data = data;
        self.preserve_existing_slugs(&current.record_type, &current.data, &mut data);
        self.prepare_record(&current.record_type, &mut data);
        let references = self.validate_shape(&current.record_type, &data)?;
        self.repository
            .update_with_references(id, &UpdateRecord { data }, references)
            .await
            .map_err(record_write_error)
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
        for reference in self.validate_shape(&record.record_type, &record.data)? {
            let target = self
                .repository
                .read(&reference.target_id)
                .await
                .map_err(ApplicationError::Storage)?;
            if !target.is_some_and(|target| target.record_type == reference.target_type) {
                return Err(ApplicationError::InvalidRelation(
                    InvalidReference(reference).to_string(),
                ));
            }
        }
        if self
            .repository
            .publish_revision(&record.id, Some(record.revision))
            .await
            .map_err(ApplicationError::Storage)?
        {
            Ok(())
        } else {
            Err(ApplicationError::PublicationConflict)
        }
    }

    /// Withdraws the record from the public API and keeps its draft.
    // ponytail: published hosts that embed an unpublished component omit it;
    // a guard like ADR 0040's deletion check is the upgrade if that matters.
    pub async fn unpublish(&self, id: &str) -> Result<bool, ApplicationError> {
        self.repository
            .unpublish(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Restores the draft to the published revision.
    pub async fn discard_changes(&self, id: &str) -> Result<bool, ApplicationError> {
        self.repository
            .discard_draft(id)
            .await
            .map_err(ApplicationError::Storage)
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

    pub async fn delete_draft(&self, id: &str) -> Result<bool, ApplicationError> {
        let target_id = id.to_string();
        let registry = Arc::clone(&self.registry);
        self.repository
            .delete_with_reference_check(
                id,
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
                                RenderMode::Draft => self.repository.read(id).await?,
                                RenderMode::Published => self.repository.read_published(id).await?,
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
        render_with_components(template_source, record, &components, &unresolved)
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
        if self.registry.get_type(record_type).is_none() {
            return Err(ApplicationError::NotFound(format!(
                "unknown record type '{record_type}'"
            )));
        }
        // ponytail: scans at most 10,000 drafts in memory, like GraphQL lists;
        // a storage-level label search replaces this for larger types.
        let records = self.draft_records(record_type, MAX_OPTION_SCAN, 0).await?;
        let query = query.trim().to_lowercase();
        Ok(records
            .iter()
            .map(|record| RecordOption {
                label: self.record_label(record),
                id: record.id.clone(),
            })
            .filter(|option| {
                query.is_empty()
                    || option.id == query
                    || option.label.to_lowercase().contains(&query)
            })
            .take(limit)
            .collect())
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

    pub async fn public_records_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort_by: Option<&str>,
        ascending: bool,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, ApplicationError> {
        let definition = self.registry.get_type(record_type).ok_or_else(|| {
            ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: format!("unknown type '{record_type}'"),
            }])
        })?;
        let filter_fields = match filter {
            Some(value) => Some(value.as_object().ok_or_else(|| {
                ApplicationError::InvalidQuery("filter must be a JSON object".to_string())
            })?),
            None => None,
        };
        if let Some(fields) = filter_fields {
            if let Some(unknown) = fields
                .keys()
                .find(|field| !definition.fields.contains_key(*field))
            {
                return Err(ApplicationError::InvalidQuery(format!(
                    "filter field '{unknown}' is not defined on '{record_type}'"
                )));
            }
        }
        if let Some(field) = sort_by {
            if !definition.fields.contains_key(field) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "sort field '{field}' is not defined on '{record_type}'"
                )));
            }
        }

        let mut records = self
            .repository
            .list_published(record_type, 10_000, 0)
            .await
            .map_err(ApplicationError::Storage)?;
        if let Some(fields) = filter_fields {
            records.retain(|record| {
                fields
                    .iter()
                    .all(|(field, expected)| record.data.get(field) == Some(expected))
            });
        }
        if let Some(field) = sort_by {
            records.sort_by(|left, right| {
                let ordering = compare_json_values(left.data.get(field), right.data.get(field));
                let ordering = if ascending {
                    ordering
                } else {
                    ordering.reverse()
                };
                ordering.then_with(|| left.id.cmp(&right.id))
            });
        } else {
            records.sort_by(|left, right| left.id.cmp(&right.id));
        }
        let limit = limit.min(100);
        let start = offset.min(records.len());
        Ok(records.into_iter().skip(start).take(limit).collect())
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
        Field::Slug { default, .. }
        | Field::Date { default, .. }
        | Field::Datetime { default, .. }
        | Field::Email { default, .. }
        | Field::Url { default, .. } => default.clone().map(Value::String),
        Field::Number { default, .. } => default.and_then(Number::from_f64).map(Value::Number),
        Field::Select {
            default, multiple, ..
        } if top_level || *multiple => default.clone(),
        // Existing field kinds only apply defaults at the record root.
        _ if !top_level => None,
        Field::Text { default, .. } | Field::Textarea { default, .. } => {
            default.clone().map(Value::String)
        }
        Field::Integer { default, .. } => default.map(Value::from),
        Field::Boolean { default, .. } => default.map(Value::Bool),
        Field::Collection { .. } => Some(Value::Array(Vec::new())),
        Field::Set { .. }
        | Field::Block { .. }
        | Field::Relation { .. }
        | Field::Richtext { .. }
        | Field::Select { .. } => None,
    }
}

fn prepare_fields(fields: &FieldMap, object: &mut Map<String, Value>, top_level: bool) {
    for (name, field) in fields {
        if !object.contains_key(name) {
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
            | Field::Relation { .. } => {}
        }
    }
}

fn record_write_error(error: Box<dyn Error + Send + Sync>) -> ApplicationError {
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

fn collect_object_relation_references(
    path: &str,
    fields: &FieldMap,
    value: &Value,
    references: &mut Vec<RelationReference>,
) {
    for (name, field) in fields {
        if let Some(value) = value.get(name) {
            collect_relation_references(&format!("{path}.{name}"), field, value, references);
        }
    }
}

fn collect_relation_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut Vec<RelationReference>,
) {
    match field {
        Field::Relation { to, multiple, .. } => {
            if *multiple {
                if let Some(values) = value.as_array() {
                    for (index, value) in values.iter().enumerate() {
                        if let Some(id) = value.as_str() {
                            references.push(RelationReference {
                                path: format!("{field_path}[{index}]"),
                                target_type: to.clone(),
                                target_id: id.to_string(),
                            });
                        }
                    }
                }
            } else if let Some(id) = value.as_str() {
                references.push(RelationReference {
                    path: field_path.to_string(),
                    target_type: to.clone(),
                    target_id: id.to_string(),
                });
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
                                references.push(RelationReference {
                                    path: format!("{field_path}[{index}].ref"),
                                    target_type: component.clone(),
                                    target_id: id.to_string(),
                                });
                            }
                        }
                        None => {}
                    }
                }
            }
        }
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Richtext { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. }
        | Field::Number { .. }
        | Field::Select { .. }
        | Field::Integer { .. }
        | Field::Boolean { .. } => {}
    }
}

fn compare_json_values(left: Option<&Value>, right: Option<&Value>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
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
    render_with_components(template_source, record, &BTreeMap::new(), &[])
}

fn render_with_components(
    template_source: &str,
    record: &Record,
    block_components: &BTreeMap<&str, Vec<Option<Value>>>,
    unresolved_components: &[String],
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let mut environment = Environment::new();
    environment.add_filter("web_url", |value: Option<String>| {
        value.filter(|value| is_valid_web_url(value))
    });
    environment.add_filter(
        "rich_text",
        |document: minijinja::value::ViaDeserialize<Value>| {
            schema::rich_text::render_html(&document.0, "rich text")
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
    };
    Ok(template.render(context)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
                },
                RelationReference {
                    path: "sections[1].author".to_string(),
                    target_type: "authors".to_string(),
                    target_id: "author-2".to_string(),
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
}
