use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use schema::{validate::validate, Field, Registry};
use serde_json::Value;
use std::sync::Arc;
use storage::{CreateRecord, Repository, UpdateRecord};

async fn validate_references(
    type_key: &str,
    data: &Value,
    registry: &Registry,
    repo: &Arc<dyn Repository>,
) -> Result<()> {
    let record_type = registry.get_type(type_key).ok_or("Unknown type")?;
    let obj = data.as_object().ok_or("Expected object")?;

    for (field_name, field_def) in &record_type.fields {
        if let Field::Relation { to, multiple, .. } = field_def {
            if let Some(value) = obj.get(field_name) {
                let ids: Vec<&str> = if *multiple {
                    value.as_array()
                        .ok_or("Expected array for multiple relation")?
                        .iter()
                        .filter_map(|v| v.as_str())
                        .collect()
                } else {
                    vec![value.as_str().ok_or("Expected string for relation")?]
                };

                for id in ids {
                    match repo.read(id).await {
                        Ok(Some(record)) if &record.record_type == to => {
                            // Reference valid
                        }
                        Ok(Some(record)) => {
                            return Err(format!(
                                "Reference {} points to type '{}', expected '{}'",
                                id, record.record_type, to
                            ).into());
                        }
                        Ok(None) => {
                            return Err(format!(
                                "Referenced document '{}' not found",
                                id
                            ).into());
                        }
                        Err(e) => {
                            return Err(format!("Error checking reference: {}", e).into());
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

pub struct QueryRoot;

#[Object]
impl QueryRoot {
    async fn validate_document(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] type_key: String,
        data: Value,
    ) -> Result<ValidationResult> {
        let registry = ctx.data::<Arc<Registry>>()?;

        match validate(&type_key, &data, registry) {
            Ok(()) => Ok(ValidationResult {
                valid: true,
                errors: vec![],
            }),
            Err(errors) => Ok(ValidationResult {
                valid: false,
                errors: errors
                    .into_iter()
                    .map(|e| FieldError {
                        path: e.path,
                        message: e.message,
                    })
                    .collect::<Vec<_>>(),
            }),
        }
    }

    async fn get_document(
        &self,
        ctx: &Context<'_>,
        id: String,
    ) -> Result<Option<Document>> {
        let repo = ctx.data::<Arc<dyn Repository>>()?;
        let record = repo.read(&id).await.map_err(|e| e.to_string())?;
        Ok(record.map(|r| Document {
            id: r.id,
            record_type: r.record_type,
            data: r.data,
            created_at: r.created_at,
            updated_at: r.updated_at,
            locale: r.locale,
            base_id: r.base_id,
        }))
    }

    // ponytail: locale fallback query - finds translation or base
    async fn get_localized_document(
        &self,
        ctx: &Context<'_>,
        base_id: String,
        locale: String,
    ) -> Result<Option<Document>> {
        let repo = ctx.data::<Arc<dyn Repository>>()?;

        // Try base document first to get type
        let base = repo.read(&base_id).await.map_err(|e| e.to_string())?;
        let record_type = match base {
            Some(ref r) => r.record_type.clone(),
            None => return Ok(None),
        };

        // Search for translation
        let records = repo.list(&record_type, 100, 0).await.map_err(|e| e.to_string())?;
        for record in records {
            if record.base_id.as_ref() == Some(&base_id) && record.locale.as_ref() == Some(&locale) {
                return Ok(Some(Document {
                    id: record.id,
                    record_type: record.record_type,
                    data: record.data,
                    created_at: record.created_at,
                    updated_at: record.updated_at,
                    locale: record.locale,
                    base_id: record.base_id,
                }));
            }
        }

        // Fallback to base
        Ok(base.map(|r| Document {
            id: r.id,
            record_type: r.record_type,
            data: r.data,
            created_at: r.created_at,
            updated_at: r.updated_at,
            locale: r.locale,
            base_id: r.base_id,
        }))
    }

    async fn list_documents(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        filter: Option<String>,
        locale: Option<String>,
        sort_by: Option<String>,
        #[graphql(default = "asc")] sort_order: String,
        #[graphql(default = 10)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> Result<Vec<Document>> {
        let repo = ctx.data::<Arc<dyn Repository>>()?;

        let filter_value = filter
            .map(|f| serde_json::from_str::<Value>(&f))
            .transpose()
            .map_err(|e| format!("Invalid filter JSON: {}", e))?;

        let sort = sort_by.map(|field| storage::SortOptions {
            field,
            ascending: sort_order.to_lowercase() == "asc",
        });

        // ponytail: locale filtering implemented in next phase with fallback logic
        let mut records = repo.list_filtered(
            &record_type,
            filter_value.as_ref(),
            sort.as_ref(),
            limit as usize,
            offset as usize
        ).await.map_err(|e| e.to_string())?;

        // Filter by locale if specified
        if let Some(loc) = locale {
            records.retain(|r| r.locale.as_ref() == Some(&loc));
        }

        Ok(records
            .into_iter()
            .map(|r| Document {
                id: r.id,
                record_type: r.record_type,
                data: r.data,
                created_at: r.created_at,
                updated_at: r.updated_at,
                locale: r.locale,
                base_id: r.base_id,
            })
            .collect())
    }
}

pub struct MutationRoot;

#[Object]
impl MutationRoot {
    async fn create_document(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
    ) -> Result<Document> {
        let registry = ctx.data::<Arc<Registry>>()?;
        let repo = ctx.data::<Arc<dyn Repository>>()?;

        // Validate first
        validate(&record_type, &data, registry)
            .map_err(|errors| format!("Validation failed: {} errors", errors.len()))?;

        // Validate references
        validate_references(&record_type, &data, registry, repo).await?;

        // Create
        let create = CreateRecord {
            record_type,
            data,
            locale,
            base_id,
        };
        let record = repo.create(&create).await.map_err(|e| e.to_string())?;

        Ok(Document {
            id: record.id,
            record_type: record.record_type,
            data: record.data,
            created_at: record.created_at,
            updated_at: record.updated_at,
            locale: record.locale,
            base_id: record.base_id,
        })
    }

    async fn update_document(
        &self,
        ctx: &Context<'_>,
        id: String,
        data: Value,
    ) -> Result<Document> {
        let registry = ctx.data::<Arc<Registry>>()?;
        let repo = ctx.data::<Arc<dyn Repository>>()?;

        // Get existing to validate type
        let existing = repo.read(&id).await.map_err(|e| e.to_string())?
            .ok_or("Document not found")?;

        // Validate
        validate(&existing.record_type, &data, registry)
            .map_err(|errors| format!("Validation failed: {} errors", errors.len()))?;

        // Validate references
        validate_references(&existing.record_type, &data, registry, repo).await?;

        // Update
        let update = UpdateRecord { data };
        let record = repo.update(&id, &update).await.map_err(|e| e.to_string())?;

        Ok(Document {
            id: record.id,
            record_type: record.record_type,
            data: record.data,
            created_at: record.created_at,
            updated_at: record.updated_at,
            locale: record.locale,
            base_id: record.base_id,
        })
    }

    async fn delete_document(
        &self,
        ctx: &Context<'_>,
        id: String,
    ) -> Result<bool> {
        let repo = ctx.data::<Arc<dyn Repository>>()?;
        Ok(repo.delete(&id).await.map_err(|e| e.to_string())?)
    }
}

#[derive(SimpleObject)]
pub struct Document {
    pub id: String,
    #[graphql(name = "type")]
    pub record_type: String,
    pub data: Value,
    pub created_at: String,
    pub updated_at: String,
    pub locale: Option<String>,
    pub base_id: Option<String>,
}

#[derive(SimpleObject)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<FieldError>,
}

#[derive(SimpleObject, InputObject)]
#[graphql(input_name = "FieldErrorInput")]
pub struct FieldError {
    pub path: String,
    pub message: String,
}
