//! Full-text search document extraction from schema-declared `searchable` fields (ADR 0019).

use crate::{label, Field, FieldMap, RecordType};
use serde_json::Value;

/// Extracts `(title, body)` plain text for full-text indexing.
///
/// `title` is derived from `label::record_label` (or empty if unavailable).
/// `body` concatenates every field marked `searchable: true`, flattening
/// structured `richtext` AST nodes to plain text. If no fields on the content
/// type are explicitly marked `searchable: true`, `body` falls back to `title`
/// so admin and MCP search still index the record's label.
#[must_use]
pub fn extract_searchable_document(definition: &RecordType, data: &Value) -> (String, String) {
    let title = label::record_label(definition, data).unwrap_or_default();
    let mut parts = Vec::new();
    let mut has_explicit = false;
    if let Some(object) = data.as_object() {
        collect_searchable_fields(&definition.fields, object, &mut parts, &mut has_explicit);
    }
    let body = if has_explicit {
        parts.join(" ")
    } else {
        title.clone()
    };
    (title, body)
}

fn collect_searchable_fields(
    fields: &FieldMap,
    object: &serde_json::Map<String, Value>,
    out: &mut Vec<String>,
    has_explicit: &mut bool,
) {
    for (name, field) in fields {
        if field.is_searchable() {
            *has_explicit = true;
            if let Some(value) = object.get(name) {
                match field {
                    Field::Richtext { .. } => extract_richtext_plain(value, out),
                    _ => {
                        if let Some(text) = value.as_str() {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                out.push(trimmed.to_string());
                            }
                        }
                    }
                }
            }
        } else if let Field::Set { fields: nested, .. } = field {
            if let Some(sub) = object.get(name).and_then(Value::as_object) {
                collect_searchable_fields(nested, sub, out, has_explicit);
            }
        } else if let Field::Collection { fields: nested, .. } = field {
            if let Some(items) = object.get(name).and_then(Value::as_array) {
                for item in items {
                    if let Some(sub) = item.as_object() {
                        collect_searchable_fields(nested, sub, out, has_explicit);
                    }
                }
            }
        }
    }
}

/// Flattens Seder's structured `richtext` JSON AST into plain-text segments.
pub fn extract_richtext_plain(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                extract_richtext_plain(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
            for key in ["content", "children", "rows", "cells", "caption", "alt"] {
                if let Some(child) = map.get(key) {
                    extract_richtext_plain(child, out);
                }
            }
        }
        _ => {}
    }
}
