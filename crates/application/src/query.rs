use crate::ApplicationError;
use schema::{Field, RecordType};
use serde_json::{Map, Value};

/// Criteria shared by public content transports.
pub struct PublishedQuery<'a> {
    /// Legacy equality filter object.
    pub legacy_filter: Option<&'a Value>,
    /// Predicates that must all match.
    pub predicates: &'a [Predicate],
    /// Locale to resolve records in.
    pub locale: Option<&'a str>,
    /// Restrict to records referencing this identifier.
    pub references_id: Option<&'a str>,
    /// Sort order applied before paging.
    pub sort: Option<Sort<'a>>,
    /// Maximum number of records to return.
    pub limit: usize,
    /// Number of matching records to skip.
    pub offset: usize,
}

/// Sort field and direction.
pub struct Sort<'a> {
    /// Field to sort by.
    pub field: &'a str,
    /// Sort direction.
    pub direction: Direction,
}

/// Order of sorted results.
#[derive(Clone, Copy)]
pub enum Direction {
    /// Smallest first.
    Ascending,
    /// Largest first.
    Descending,
}

/// One condition on a field value.
pub struct Predicate {
    /// Field to test.
    pub field: String,
    /// Comparison to apply.
    pub operator: Operator,
    /// Value to compare against.
    pub value: Value,
}

/// Comparison used by a predicate.
#[derive(Clone, Copy)]
pub enum Operator {
    /// The field equals the value.
    Equal,
    /// The field contains the value.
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
            Operator::Equal => json_field_matches(actual, &self.value),
            Operator::Contains => actual
                .and_then(Value::as_array)
                .is_some_and(|values| values.iter().any(|item| json_scalar_eq(item, &self.value))),
        }
    }
}

/// Compares an optional JSON field value against an expected filter scalar.
///
/// Treats explicit JSON `null` identically to a missing field, and compares JSON numbers
/// numerically (`1 == 1.0`) to match SQLite and PostgreSQL pushdown semantics.
pub(crate) fn json_field_matches(actual: Option<&Value>, expected: &Value) -> bool {
    if expected.is_null() {
        return actual.is_none_or(Value::is_null);
    }
    actual
        .filter(|value| !value.is_null())
        .is_some_and(|value| json_scalar_eq(value, expected))
}

/// Scalar equality where JSON numbers compare numerically (`1 == 1.0`).
pub(crate) fn json_scalar_eq(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Number(left), Value::Number(right)) => json_numbers_equal(left, right),
        _ => actual == expected,
    }
}

fn json_numbers_equal(left: &serde_json::Number, right: &serde_json::Number) -> bool {
    if let (Some(a), Some(b)) = (left.as_i64(), right.as_i64()) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (left.as_u64(), right.as_u64()) {
        return a == b;
    }
    if let (Some(int), Some(float)) = (left.as_i64(), right.as_f64()) {
        return i64_equals_f64(int, float);
    }
    if let (Some(float), Some(int)) = (left.as_f64(), right.as_i64()) {
        return i64_equals_f64(int, float);
    }
    if let (Some(uint), Some(float)) = (left.as_u64(), right.as_f64()) {
        return u64_equals_f64(uint, float);
    }
    if let (Some(float), Some(uint)) = (left.as_f64(), right.as_u64()) {
        return u64_equals_f64(uint, float);
    }
    left.as_f64()
        .zip(right.as_f64())
        .is_some_and(|(a, b)| floats_identical(a, b))
}

#[expect(clippy::float_cmp, reason = "query equality is exact by design")]
fn floats_identical(a: f64, b: f64) -> bool {
    a == b
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the range and fraction checks make both casts exact"
)]
fn i64_equals_f64(int: i64, float: f64) -> bool {
    if !float.is_finite() || float.fract() != 0.0 {
        return false;
    }
    if float < (i64::MIN as f64) || float >= -(i64::MIN as f64) {
        return false;
    }
    (float as i64) == int
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the range and fraction checks make the cast exact"
)]
fn u64_equals_f64(uint: u64, float: f64) -> bool {
    if !float.is_finite()
        || float.fract() != 0.0
        || float < 0.0
        || float >= 18_446_744_073_709_551_616.0
    {
        return false;
    }
    (float as u64) == uint
}
