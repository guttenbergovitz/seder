//! Record labels shown when editors pick a referenced record (ADR 0042).

use crate::{validate::FieldError, Field, RecordType};
use serde_json::Value;

pub(crate) enum Part<'a> {
    Text(&'a str),
    Field(&'a str),
}

/// Splits a label setting into literal text and `{field}` placeholders. A
/// setting without braces names a single field.
// ponytail: no escape for literal braces; add `{{` if a project needs them.
pub(crate) fn parts(label: &str) -> Result<Vec<Part<'_>>, &'static str> {
    if !label.contains(['{', '}']) {
        return Ok(vec![Part::Field(label.trim())]);
    }
    let mut parts = Vec::new();
    let mut rest = label;
    while let Some(start) = rest.find(['{', '}']) {
        if rest[start..].starts_with('}') {
            return Err("unmatched '}' in label pattern");
        }
        let end = rest[start..]
            .find('}')
            .map(|end| start + end)
            .ok_or("unclosed '{' in label pattern")?;
        if start > 0 {
            parts.push(Part::Text(&rest[..start]));
        }
        let name = rest[start + 1..end].trim();
        if name.contains('{') {
            return Err("nested '{' in label pattern");
        }
        parts.push(Part::Field(name));
        rest = &rest[end + 1..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest));
    }
    Ok(parts)
}

pub(crate) fn validate(path: &str, record_type: &RecordType, errors: &mut Vec<FieldError>) {
    let Some(label) = &record_type.label else {
        return;
    };
    let error = |message: String| FieldError {
        path: format!("{path}.label"),
        message,
    };
    let parts = match parts(label) {
        Ok(parts) => parts,
        Err(message) => return errors.push(error(message.to_string())),
    };
    let mut has_field = false;
    for part in parts {
        let Part::Field(name) = part else { continue };
        has_field = true;
        let scalar = matches!(
            record_type.fields.get(name),
            Some(
                Field::Text { .. }
                    | Field::Textarea { .. }
                    | Field::Slug { .. }
                    | Field::Date { .. }
                    | Field::Datetime { .. }
                    | Field::Email { .. }
                    | Field::Url { .. }
                    | Field::Number { .. }
                    | Field::Integer { .. }
                    | Field::Select {
                        multiple: false,
                        ..
                    }
            )
        );
        if !scalar {
            errors.push(error(format!(
                "unknown label field '{name}'; expected a top-level text, date, number or single select field"
            )));
        }
    }
    if !has_field {
        errors.push(error("label must name at least one field".to_string()));
    }
}

/// Returns the configured label, or the `title` or `name` value, for a
/// record's data. `None` means the caller should fall back to the record ID.
#[must_use]
pub fn record_label(record_type: &RecordType, data: &Value) -> Option<String> {
    label_with(record_type, |name| data.get(name))
}

pub(crate) fn label_with<'a>(
    record_type: &RecordType,
    value: impl Fn(&str) -> Option<&'a Value>,
) -> Option<String> {
    let label = match &record_type.label {
        Some(label) => {
            let mut text = String::new();
            for part in parts(label).ok()? {
                match part {
                    Part::Text(literal) => text.push_str(literal),
                    Part::Field(name) => {
                        push_value(&mut text, record_type.fields.get(name), value(name));
                    }
                }
            }
            text
        }
        None => ["title", "name"]
            .into_iter()
            .find_map(|key| value(key).and_then(Value::as_str))
            .unwrap_or_default()
            .to_string(),
    };
    let label = label.trim();
    (!label.is_empty()).then(|| label.to_string())
}

pub(crate) fn push_value(text: &mut String, field: Option<&Field>, value: Option<&Value>) {
    match (field, value) {
        (Some(Field::Select { options, .. }), Some(Value::String(key))) => {
            text.push_str(options.get(key).map_or(key.as_str(), String::as_str));
        }
        (_, Some(Value::String(value))) => text.push_str(value),
        (_, Some(value @ (Value::Number(_) | Value::Bool(_)))) => text.push_str(&value.to_string()),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::{validate::validate_registry, Registry};
    use serde_json::json;

    fn registry(label: &str) -> Registry {
        Registry::from_yaml(&format!(
            "collections:\n  people:\n    name: People\n    singular_name: Person\n    label: \"{label}\"\n    fields:\n      first: {{type: text}}\n      last: {{type: text}}\n      role: {{type: select, options: {{lead: Lead editor}}}}\n      notes: {{type: set, fields: {{}}}}\n"
        ))
        .unwrap()
    }

    fn label(setting: &str, data: &serde_json::Value) -> Option<String> {
        let registry = registry(setting);
        super::record_label(&registry.collections["people"], data)
    }

    #[test]
    fn renders_field_names_and_patterns() {
        let data = json!({"first": "Zoë", "last": "Kowalska", "role": "lead"});
        assert_eq!(label("last", &data).as_deref(), Some("Kowalska"));
        assert_eq!(
            label("{last}, {first} ({role})", &data).as_deref(),
            Some("Kowalska, Zoë (Lead editor)")
        );
        assert_eq!(label("{first}", &json!({"first": "  "})), None);
    }

    #[test]
    fn falls_back_to_title_or_name() {
        let registry = Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      name: {type: text}\n",
        )
        .unwrap();
        let pages = &registry.collections["pages"];
        assert_eq!(
            super::record_label(pages, &json!({"name": "Home"})).as_deref(),
            Some("Home")
        );
        assert_eq!(super::record_label(pages, &json!({})), None);
    }

    #[test]
    fn rejects_invalid_settings() {
        for setting in [
            "missing",
            "{first",
            "first}",
            "{notes}",
            "plain {}",
            "{first} {{last}}",
        ] {
            assert!(validate_registry(&registry(setting)).is_err(), "{setting}");
        }
        assert!(validate_registry(&registry("{first} {last}")).is_ok());
    }
}
