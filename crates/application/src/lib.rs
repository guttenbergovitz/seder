use minijinja::Environment;
use schema::{
    validate::{validate, FieldError},
    value::{normalise_datetime, slugify},
    Field, FieldMap, Registry,
};
use serde_json::{Map, Number, Value};
use std::{error::Error, fmt, sync::Arc};
use storage::{CreateRecord, Record, Repository, UpdateRecord};

#[derive(Debug)]
pub enum ApplicationError {
    Validation(Vec<FieldError>),
    InvalidRelation(String),
    InvalidQuery(String),
    NotFound(String),
    Storage(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for ApplicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(errors) => write!(formatter, "record validation failed: {errors:?}"),
            Self::InvalidRelation(message) => formatter.write_str(message),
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
        self.prepare_record(record_type, &mut data);
        self.validate(record_type, &data).await?;
        self.repository
            .create(&CreateRecord {
                record_type: record_type.to_string(),
                data,
                locale,
                base_id,
            })
            .await
            .map_err(ApplicationError::Storage)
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
        self.validate(&current.record_type, &data).await?;
        self.repository
            .update(id, &UpdateRecord { data })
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
        self.validate(&record.record_type, &record.data).await?;
        self.repository
            .publish(id)
            .await
            .map_err(ApplicationError::Storage)
    }

    pub async fn delete_draft(&self, id: &str) -> Result<bool, ApplicationError> {
        self.repository
            .delete(id)
            .await
            .map_err(ApplicationError::Storage)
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

    async fn validate(&self, record_type: &str, data: &Value) -> Result<(), ApplicationError> {
        validate(record_type, data, &self.registry).map_err(ApplicationError::Validation)?;
        let Some(record_definition) = self.registry.get_type(record_type) else {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: format!("unknown type '{record_type}'"),
            }]));
        };
        let Some(object) = data.as_object() else {
            return Err(ApplicationError::Validation(vec![FieldError {
                path: String::new(),
                message: "expected object".to_string(),
            }]));
        };

        let mut references = Vec::new();
        for (field_name, definition) in &record_definition.fields {
            if let Some(value) = object.get(field_name) {
                collect_relation_references(field_name, definition, value, &mut references);
            }
        }
        for (field_path, target_type, id) in references {
            let target = self
                .repository
                .read(&id)
                .await
                .map_err(ApplicationError::Storage)?;
            if !target.is_some_and(|target| target.record_type == target_type) {
                return Err(ApplicationError::InvalidRelation(format!(
                    "field '{field_path}' references '{id}', which is missing or not a '{target_type}' record"
                )));
            }
        }
        Ok(())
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
        | Field::Datetime { default, .. } => default.clone().map(Value::String),
        Field::Number { default, .. } => default.and_then(Number::from_f64).map(Value::Number),
        // Existing field kinds only apply defaults at the record root.
        _ if !top_level => None,
        Field::Text { default, .. }
        | Field::Textarea { default, .. }
        | Field::Select { default, .. } => default.clone().map(Value::String),
        Field::Integer { default, .. } => default.map(Value::from),
        Field::Boolean { default, .. } => default.map(Value::Bool),
        Field::Collection { .. } => Some(Value::Array(Vec::new())),
        Field::Set { .. } | Field::Relation { .. } => None,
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
            Field::Text { .. }
            | Field::Textarea { .. }
            | Field::Date { .. }
            | Field::Number { .. }
            | Field::Select { .. }
            | Field::Integer { .. }
            | Field::Boolean { .. }
            | Field::Relation { .. } => {}
        }
    }
}

fn collect_relation_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut Vec<(String, String, String)>,
) {
    match field {
        Field::Relation { to, multiple, .. } => {
            if *multiple {
                if let Some(values) = value.as_array() {
                    for (index, value) in values.iter().enumerate() {
                        if let Some(id) = value.as_str() {
                            references.push((
                                format!("{field_path}[{index}]"),
                                to.clone(),
                                id.to_string(),
                            ));
                        }
                    }
                }
            } else if let Some(id) = value.as_str() {
                references.push((field_path.to_string(), to.clone(), id.to_string()));
            }
        }
        Field::Set { fields, .. } => {
            if let Some(object) = value.as_object() {
                for (name, nested_field) in fields {
                    if let Some(nested_value) = object.get(name) {
                        collect_relation_references(
                            &format!("{field_path}.{name}"),
                            nested_field,
                            nested_value,
                            references,
                        );
                    }
                }
            }
        }
        Field::Collection { fields, .. } => {
            if let Some(items) = value.as_array() {
                for (index, item) in items.iter().enumerate() {
                    if let Some(object) = item.as_object() {
                        for (name, nested_field) in fields {
                            if let Some(nested_value) = object.get(name) {
                                collect_relation_references(
                                    &format!("{field_path}[{index}].{name}"),
                                    nested_field,
                                    nested_value,
                                    references,
                                );
                            }
                        }
                    }
                }
            }
        }
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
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
    let mut environment = Environment::new();
    environment.add_template("record.html", template_source)?;
    let template = environment.get_template("record.html")?;
    let context = minijinja::context! {
        record => minijinja::value::Value::from_serialize(record)
    };
    Ok(template.render(context)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
                (
                    "sections[0].author".to_string(),
                    "authors".to_string(),
                    "author-1".to_string()
                ),
                (
                    "sections[1].author".to_string(),
                    "authors".to_string(),
                    "author-2".to_string()
                ),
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
