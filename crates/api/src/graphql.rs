use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use schema::{validate::validate, Registry};
use serde_json::Value;
use std::sync::Arc;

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
