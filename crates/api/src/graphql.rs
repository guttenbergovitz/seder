use application::ContentService;
use async_graphql::{ComplexObject, Context, InputObject, Object, Result, SimpleObject};
use schema::{validate::validate, Registry};
use serde_json::Value;
use std::sync::Arc;
use storage::Record;

pub struct QueryRoot;

#[derive(Default, InputObject)]
struct ListDocumentsOptions {
    filter: Option<String>,
    locale: Option<String>,
    sort_by: Option<String>,
    sort_order: Option<String>,
    limit: Option<i32>,
    offset: Option<i32>,
}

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

    async fn get_document(&self, ctx: &Context<'_>, id: String) -> Result<Option<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        Ok(service
            .public_record(&id)
            .await
            .map_err(|error| error.to_string())?
            .map(Document::from))
    }

    // ponytail: locale fallback query - finds translation or base
    async fn get_localized_document(
        &self,
        ctx: &Context<'_>,
        base_id: String,
        locale: String,
    ) -> Result<Option<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let base = service
            .public_record(&base_id)
            .await
            .map_err(|error| error.to_string())?;
        let record_type = match base.as_ref() {
            Some(record) => record.record_type.clone(),
            None => return Ok(None),
        };

        // Search for translation
        let records = service
            .public_records(&record_type)
            .await
            .map_err(|error| error.to_string())?;
        for record in records {
            if record.base_id.as_ref() == Some(&base_id) && record.locale.as_ref() == Some(&locale)
            {
                return Ok(Some(Document::from(record)));
            }
        }

        // Fallback to base
        Ok(base.map(Document::from))
    }

    async fn list_documents(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        options: Option<ListDocumentsOptions>,
    ) -> Result<Vec<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let ListDocumentsOptions {
            filter,
            locale,
            sort_by,
            sort_order,
            limit,
            offset,
        } = options.unwrap_or_default();

        let filter_value = filter
            .map(|f| serde_json::from_str::<Value>(&f))
            .transpose()
            .map_err(|e| format!("Invalid filter JSON: {}", e))?;

        let mut records = service
            .public_records_filtered(
                &record_type,
                filter_value.as_ref(),
                sort_by.as_deref(),
                sort_order
                    .as_deref()
                    .unwrap_or("asc")
                    .eq_ignore_ascii_case("asc"),
                limit.unwrap_or(10).clamp(0, 100) as usize,
                offset.unwrap_or(0).max(0) as usize,
            )
            .await
            .map_err(|error| error.to_string())?;

        // Filter by locale if specified
        if let Some(loc) = locale {
            records.retain(|r| r.locale.as_ref() == Some(&loc));
        }

        Ok(records.into_iter().map(Document::from).collect())
    }
}

pub struct MutationRoot;

#[derive(Clone, Copy)]
pub struct MutationAccess(pub bool);

fn require_mutation_access(ctx: &Context<'_>) -> Result<()> {
    if ctx
        .data_opt::<MutationAccess>()
        .is_some_and(|access| access.0)
    {
        Ok(())
    } else {
        Err("Bearer token with content write access required".into())
    }
}

#[Object]
impl MutationRoot {
    async fn create_document(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        publish: Option<bool>,
    ) -> Result<Document> {
        require_mutation_access(ctx)?;
        let service = ctx.data::<Arc<ContentService>>()?;
        let record = service
            .create_draft_localized(&record_type, data, locale, base_id)
            .await
            .map_err(|error| error.to_string())?;
        if publish.unwrap_or(true) {
            service
                .publish_snapshot(&record)
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(Document::from(record))
    }

    async fn update_document(
        &self,
        ctx: &Context<'_>,
        id: String,
        data: Value,
        publish: Option<bool>,
    ) -> Result<Document> {
        require_mutation_access(ctx)?;
        let service = ctx.data::<Arc<ContentService>>()?;
        let record = service
            .update_draft(&id, data)
            .await
            .map_err(|error| error.to_string())?;
        if publish.unwrap_or(true) {
            service
                .publish_snapshot(&record)
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(Document::from(record))
    }

    async fn delete_document(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        require_mutation_access(ctx)?;
        let service = ctx.data::<Arc<ContentService>>()?;
        service
            .delete_draft(&id)
            .await
            .map_err(|error| error.to_string().into())
    }

    async fn publish_document(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        require_mutation_access(ctx)?;
        let service = ctx.data::<Arc<ContentService>>()?;
        service
            .publish(&id)
            .await
            .map_err(|error| error.to_string().into())
    }
}

#[derive(SimpleObject)]
#[graphql(complex)]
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

#[ComplexObject]
impl Document {
    /// When the record was first published, in RFC 3339 UTC (ADR 0043).
    async fn first_published_at(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        Ok(publication(ctx, &self.id)
            .await?
            .and_then(|state| state.first_published_at)
            .and_then(|time| schema::value::rfc3339_from_unix(&time)))
    }

    /// When the record was last published, in RFC 3339 UTC.
    async fn last_published_at(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        Ok(publication(ctx, &self.id)
            .await?
            .and_then(|state| state.last_published_at)
            .and_then(|time| schema::value::rfc3339_from_unix(&time)))
    }
}

// ponytail: one lookup per document and field; batch with a DataLoader if
// list queries that select these fields become slow.
async fn publication(ctx: &Context<'_>, id: &str) -> Result<Option<application::Publication>> {
    let service = ctx.data::<Arc<ContentService>>()?;
    Ok(service
        .publication(&[id.to_string()])
        .await
        .map_err(|error| error.to_string())?
        .remove(id))
}

impl From<Record> for Document {
    fn from(record: Record) -> Self {
        Self {
            id: record.id,
            record_type: record.record_type,
            data: record.data,
            created_at: record.created_at,
            updated_at: record.updated_at,
            locale: record.locale,
            base_id: record.base_id,
        }
    }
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
