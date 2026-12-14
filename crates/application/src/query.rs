use crate::ApplicationError;
use schema::{Field, RecordType};
use serde_json::{Map, Value};

/// Criteria shared by public content transports.
pub struct PublishedQuery<'a> {
    pub legacy_filter: Option<&'a Value>,
    pub predicates: &'a [Predicate],
    pub locale: Option<&'a str>,
    pub references_id: Option<&'a str>,
    pub sort: Option<Sort<'a>>,
    pub limit: usize,
    pub offset: usize,
}

pub struct Sort<'a> {
    pub field: &'a str,
    pub direction: Direction,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Ascending,
    Descending,
}

pub struct Predicate {
    pub field: String,
    pub operator: Operator,
    pub value: Value,
}

#[derive(Clone, Copy)]
pub enum Operator {
    Equal,
    Contains,
}

impl PublishedQuery<'_> {
    pub(crate) fn validate(
        &self,
        record_type: &str,
        definition: &RecordType,
    ) -> Result<Option<&Map<String, Value>>, ApplicationError> {
        let accepts_field = |field: &str| {
            definition.fields.contains_key(field)
                || field == "seo" && definition.seo_preset().is_some()
        };
        let legacy = self
            .legacy_filter
            .map(|value| {
                value.as_object().ok_or_else(|| {
                    ApplicationError::InvalidQuery("filter must be a JSON object".to_string())
                })
            })
            .transpose()?;
        if let Some(unknown) =
            legacy.and_then(|fields| fields.keys().find(|field| !accepts_field(field)))
        {
            return Err(ApplicationError::InvalidQuery(format!(
                "filter field '{unknown}' is not defined on '{record_type}'"
            )));
        }
        if let Some(sort) = &self.sort {
            if !accepts_field(sort.field) {
                return Err(ApplicationError::InvalidQuery(format!(
                    "sort field '{}' is not defined on '{record_type}'",
                    sort.field
                )));
            }
        }
        for predicate in self.predicates {
            let field = definition.fields.get(&predicate.field).ok_or_else(|| {
                ApplicationError::InvalidQuery(format!(
                    "predicate field '{}' is not defined on '{record_type}'",
                    predicate.field
                ))
            })?;
            let value = &predicate.value;
            let (valid, expectation) = match predicate.operator {
                Operator::Equal => (
                    schema::validate::scalar_value(field, value),
                    "EQUAL requires a scalar field and a value of its type",
                ),
                Operator::Contains => (
                    value.is_string()
                        && match field {
                            Field::Relation { multiple, .. } | Field::Select { multiple, .. } => {
                                *multiple
                            }
                            Field::File(asset) | Field::Image(asset) => asset.multiple,
                            _ => false,
                        },
                    "CONTAINS requires a string and a multi-value reference or select field",
                ),
            };
            if !valid {
                return Err(ApplicationError::InvalidQuery(format!(
                    "predicate for '{}': {expectation}",
                    predicate.field
                )));
            }
        }
        Ok(legacy)
    }
}

impl Predicate {
    pub(crate) fn matches(&self, data: &Value) -> bool {
        let actual = data.get(&self.field);
        match self.operator {
            Operator::Equal => actual == Some(&self.value),
            Operator::Contains => actual
                .and_then(Value::as_array)
                .is_some_and(|values| values.contains(&self.value)),
        }
    }
}
