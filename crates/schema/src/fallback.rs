//! Read-time defaults for scalar fields (ADR 0044).

use crate::{
    label::{self, Part},
    validate::{validate_field, FieldError},
    value::{is_valid_date, normalise_datetime, rfc3339_from_unix},
    DatePrecision, Field, RecordType,
};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::collections::HashSet;

const FIRST_PUBLICATION: &str = "first_published_at";

/// Returns whether any field on `definition` falls back to `first_published_at`.
#[must_use]
pub fn uses_first_publication(definition: &RecordType) -> bool {
    definition.fields.values().any(|field| {
        field
            .fallback()
            .is_some_and(|source| source.trim() == FIRST_PUBLICATION)
    })
}

/// Returns whether a JSON field value is `null` or a whitespace-only string.
#[must_use]
pub fn is_blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
}

enum Source<'a> {
    Field(&'a str),
    Pattern(Vec<Part<'a>>),
    Label,
    FirstPublication,
}

impl<'a> Source<'a> {
    fn parse(source: &'a str) -> Result<Self, &'static str> {
        match source.trim() {
            "" => Err("expected a field name, pattern, label or first_published_at"),
            "label" => Ok(Self::Label),
            FIRST_PUBLICATION => Ok(Self::FirstPublication),
            source => match label::parts(source)? {
                parts if source.contains('{') => Ok(Self::Pattern(parts)),
                _ => Ok(Self::Field(source)),
            },
        }
    }

    fn references(&self, definition: &'a RecordType) -> Vec<&'a str> {
        fn field<'a>(part: &Part<'a>) -> Option<&'a str> {
            match part {
                Part::Field(field) => Some(field),
                Part::Text(_) => None,
            }
        }
        match self {
            Self::Field(name) => vec![name],
            Self::Pattern(parts) => parts.iter().filter_map(field).collect(),
            Self::Label => match &definition.label {
                Some(pattern) => label::parts(pattern)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(field)
                    .collect(),
                None => ["title", "name"]
                    .into_iter()
                    .filter(|name| definition.fields.contains_key(*name))
                    .collect(),
            },
            Self::FirstPublication => Vec::new(),
        }
    }
}

fn sources(definition: &RecordType) -> IndexMap<&str, Source<'_>> {
    definition
        .fields
        .iter()
        .filter_map(|(name, field)| {
            let source = Source::parse(field.fallback()?).ok()?;
            Some((name.as_str(), source))
        })
        .collect()
}

/// Return dependencies before their consumers. The active set also guards
/// reads if a registry was constructed without calling registry validation.
fn order<'a>(
    definition: &'a RecordType,
    sources: &IndexMap<&'a str, Source<'a>>,
) -> Result<Vec<&'a str>, &'a str> {
    fn visit<'a>(
        name: &'a str,
        definition: &'a RecordType,
        sources: &IndexMap<&'a str, Source<'a>>,
        active: &mut HashSet<&'a str>,
        visited: &mut HashSet<&'a str>,
        sorted: &mut Vec<&'a str>,
    ) -> Result<(), &'a str> {
        if visited.contains(name) {
            return Ok(());
        }
        if !active.insert(name) {
            return Err(name);
        }
        for dependency in sources[name].references(definition) {
            if sources.contains_key(dependency) {
                visit(dependency, definition, sources, active, visited, sorted)?;
            }
        }
        active.remove(name);
        visited.insert(name);
        sorted.push(name);
        Ok(())
    }

    let mut sorted = Vec::new();
    let mut active = HashSet::new();
    let mut visited = HashSet::new();
    for &name in sources.keys() {
        visit(
            name,
            definition,
            sources,
            &mut active,
            &mut visited,
            &mut sorted,
        )?;
    }
    Ok(sorted)
}

fn scalar(field: &Field) -> bool {
    !matches!(
        field,
        Field::Richtext { .. }
            | Field::Table(_)
            | Field::Video { .. }
            | Field::Json(_)
            | Field::Menu(_)
            | Field::Location { .. }
            | Field::Set { .. }
            | Field::Collection { .. }
            | Field::Block { .. }
            | Field::Relation { .. }
            | Field::Select { multiple: true, .. }
    )
}

pub(crate) fn validate(path: &str, definition: &RecordType, errors: &mut Vec<FieldError>) {
    let report = |name, message: String| FieldError {
        path: format!("{path}.{name}.fallback"),
        message,
    };
    for (name, field) in &definition.fields {
        let Some(fallback) = field.fallback() else {
            continue;
        };
        let source = match Source::parse(fallback) {
            Ok(source) => source,
            Err(error) => {
                errors.push(report(name.as_str(), error.to_string()));
                continue;
            }
        };
        if !scalar(field) {
            errors.push(report(
                name.as_str(),
                "only scalar fields can derive a fallback".to_string(),
            ));
        }
        if matches!(source, Source::FirstPublication)
            && !matches!(
                field,
                Field::Text { .. }
                    | Field::Textarea { .. }
                    | Field::Date { .. }
                    | Field::Datetime { .. }
            )
        {
            errors.push(report(
                name.as_str(),
                "first_published_at requires a text, date or datetime field".to_string(),
            ));
        }
        if !matches!(source, Source::Label) {
            for reference in source.references(definition) {
                if !definition.fields.get(reference).is_some_and(scalar) {
                    errors.push(report(name.as_str(), format!("unknown fallback source '{reference}'; expected a top-level scalar field")));
                }
            }
        }
    }
    if let Err(name) = order(definition, &sources(definition)) {
        errors.push(report(name, "fallback sources form a cycle".to_string()));
    }
}

/// Values derived for currently blank fields. Stored overrides stay untouched.
/// A source that cannot be represented by its destination is unavailable.
#[must_use]
pub fn values(
    definition: &RecordType,
    data: &Value,
    first_published_at: Option<&str>,
) -> Map<String, Value> {
    let sources = sources(definition);
    let Ok(order) = order(definition, &sources) else {
        return Map::new();
    };
    let mut resolved = Map::new();
    for name in order {
        if data.get(name).is_some_and(|value| !is_blank(value)) {
            continue;
        }
        let lookup = |key: &str| {
            resolved
                .get(key)
                .or_else(|| data.get(key).filter(|value| !is_blank(value)))
        };
        let field = &definition.fields[name];
        let value = match &sources[name] {
            Source::Field(key) => lookup(key).cloned(),
            Source::Pattern(parts) => {
                let mut value = String::new();
                for part in parts {
                    match part {
                        Part::Text(text) => value.push_str(text),
                        Part::Field(key) => {
                            let Some(source) = lookup(key) else {
                                value.clear();
                                break;
                            };
                            label::push_value(
                                &mut value,
                                definition.fields.get(*key),
                                Some(source),
                            );
                        }
                    }
                }
                Some(Value::String(value))
            }
            Source::Label => label::label_with(definition, lookup).map(Value::String),
            Source::FirstPublication => first_published_at
                .and_then(rfc3339_from_unix)
                .map(Value::String),
        };
        let usable = |value: &Value| {
            let mut errors = Vec::new();
            validate_field(name, field, Some(value), &mut errors);
            errors.is_empty() && !is_blank(value)
        };
        let value = value
            .and_then(|value| convert(field, value))
            .filter(usable)
            .or_else(|| {
                field
                    .default_value()
                    .and_then(|value| convert(field, value))
                    .filter(usable)
            });
        if let Some(value) = value {
            resolved.insert(name.to_string(), value);
        }
    }
    resolved
}

fn convert(field: &Field, value: Value) -> Option<Value> {
    match (field, value) {
        (Field::Date { precision, .. }, Value::String(value))
            if value.contains('T')
                || (*precision != DatePrecision::Day && is_valid_date(&value)) =>
        {
            // Cut a date-time to its date, then the date to the field's precision.
            let date = if value.contains('T') {
                normalise_datetime(&value)?.split_once('T')?.0.to_string()
            } else {
                value
            };
            date.get(..precision.format().len())
                .map(|date| Value::String(date.to_string()))
        }
        (Field::Datetime { .. }, Value::String(value)) => {
            normalise_datetime(&value).map(Value::String)
        }
        (
            Field::Text { .. } | Field::Textarea { .. },
            value @ (Value::Bool(_) | Value::Number(_)),
        ) => Some(Value::String(value.to_string())),
        (Field::Integer { .. }, Value::String(value)) => value.parse::<i64>().ok().map(Value::from),
        (Field::Number { .. }, Value::String(value)) => value
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number),
        (Field::Boolean { .. }, Value::String(value)) => {
            value.parse::<bool>().ok().map(Value::Bool)
        }
        (_, value) => Some(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate::validate_registry, Registry};
    use serde_json::json;

    const SCHEMA: &str = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    label: "{title} ({category})"
    fields:
      title: {type: text}
      category: {type: select, options: {news: News}}
      show_title: {type: text, fallback: label}
      citation: {type: text, fallback: "{show_title}: {number}"}
      number: {type: integer, fallback: score, default: 3}
      score: {type: integer}
      release: {type: date, required: true, fallback: first_published_at}
      short: {type: text, max_length: 2, fallback: title, default: OK}
"#;

    #[test]
    fn resolves_patterns_labels_typed_fields_and_publication_in_dependency_order() {
        let registry = Registry::from_yaml(SCHEMA).unwrap();
        assert!(validate_registry(&registry).is_ok());
        let definition = registry.get_type("articles").unwrap();
        let data = json!({"title":"Note","category":"news","show_title":" ", "score":9});
        assert!(crate::validate::validate("articles", &data, &registry).is_ok());
        assert_eq!(
            Value::Object(values(definition, &data, Some("0"))),
            json!({"show_title":"Note (News)","citation":"Note (News): 9","number":9,"release":"1970-01-01","short":"OK"})
        );
        let data = json!({"title":"Note","show_title":"Override","number":0});
        assert_eq!(
            Value::Object(values(definition, &data, None)),
            json!({"citation":"Override: 0","short":"OK"})
        );
    }

    #[test]
    fn rejects_unknown_sources_nested_fallbacks_and_cycles_through_labels() {
        let yaml = SCHEMA
            .replace(
                "type: text}\n      category",
                "type: text, fallback: show_title}\n      category",
            )
            .replace("fallback: score", "fallback: missing")
            .replace(
                "      score: {type: integer}",
                "      score: {type: set, fields: {value: {type: integer, fallback: number}}}",
            );
        let registry = Registry::from_yaml(&yaml).unwrap();
        let errors = validate_registry(&registry).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.path == "articles.number.fallback"
                && error.message.contains("missing")));
        assert!(errors
            .iter()
            .any(|error| error.path == "articles.score.value.fallback"));
        assert!(errors.iter().any(|error| error.message.contains("cycle")));
        assert!(Registry::from_yaml(
            &SCHEMA.replace("type: text, fallback: label", "type: slug, fallback: label")
        )
        .is_err());
    }
}
