use minijinja::Environment;
use schema::{
    validate::{validate, FieldError},
    Field, Registry,
};
use serde_json::Value;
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
        self.apply_defaults(record_type, &mut data);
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
        self.apply_defaults(&current.record_type, &mut data);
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

        for (field_name, definition) in &record_definition.fields {
            if let (Field::Relation { to, multiple, .. }, Some(value)) =
                (definition, object.get(field_name))
            {
                let ids = if *multiple {
                    value
                        .as_array()
                        .ok_or_else(|| {
                            ApplicationError::InvalidRelation(format!(
                                "field '{field_name}' must be an array"
                            ))
                        })?
                        .iter()
                        .map(|value| {
                            value.as_str().ok_or_else(|| {
                                ApplicationError::InvalidRelation(format!(
                                    "field '{field_name}' must contain record IDs"
                                ))
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    vec![value.as_str().ok_or_else(|| {
                        ApplicationError::InvalidRelation(format!(
                            "field '{field_name}' must contain a record ID"
                        ))
                    })?]
                };

                for id in ids {
                    let target = self
                        .repository
                        .read(id)
                        .await
                        .map_err(ApplicationError::Storage)?;
                    if !target.is_some_and(|target| target.record_type == *to) {
                        return Err(ApplicationError::InvalidRelation(format!(
                            "field '{field_name}' references '{id}', which is missing or not a '{to}' record"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn apply_defaults(&self, record_type: &str, data: &mut Value) {
        let Some(definition) = self.registry.get_type(record_type) else {
            return;
        };
        let Some(object) = data.as_object_mut() else {
            return;
        };
        for (name, field) in &definition.fields {
            if object.contains_key(name) {
                continue;
            }
            let default = match field {
                Field::Text { default, .. } => default.clone().map(Value::String),
                Field::Integer { default, .. } => default.map(Value::from),
                Field::Boolean { default, .. } => default.map(Value::Bool),
                Field::Set { .. } | Field::Relation { .. } => None,
            };
            if let Some(value) = default {
                object.insert(name.clone(), value);
            }
        }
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

    #[tokio::test]
    async fn draft_preview_and_published_rendering_share_the_same_content_rules() {
        let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      published:\n        type: boolean\n        default: false\n",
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
}
