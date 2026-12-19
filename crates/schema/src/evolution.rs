//! Field-level comparison of two registries (ADR 0055).

use crate::{BlockVariant, Field, FieldMap, Registry};
use serde_json::Value;

/// How a schema change affects stored content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// A new type or optional field, or a presentation-only change.
    Safe,
    /// A changed definition; stored values must still validate.
    Checked,
    /// A removed type or field; stored values would be orphaned.
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// `type` or `type.field.nested`.
    pub path: String,
    pub kind: ChangeKind,
    pub message: &'static str,
}

/// The stored, comparable form of a registry. Comments and formatting in
/// the YAML do not affect it; declaration order does.
///
/// Operator settings stay out of it: webhook signing secrets and target URLs, form
/// notification targets, and preview URL templates can hold credentials. Schema changes
/// concern types and fields, which this form keeps. Both sides of a comparison go through
/// the same function, so older stored definitions compare as they did.
pub fn normalised(registry: &Registry) -> Result<String, serde_json::Error> {
    let mut stored = registry.clone();
    stored.webhooks.clear();
    stored.forms.clear();
    for types in [
        &mut stored.collections,
        &mut stored.singletons,
        &mut stored.taxonomies,
        &mut stored.components,
    ] {
        for record_type in types.values_mut() {
            record_type.preview_url = None;
        }
    }
    serde_json::to_string(&stored)
}

/// Lists the differences between `old` and `new`, by record type and field.
pub fn compare(old: &Registry, new: &Registry) -> Vec<Change> {
    let mut changes = Vec::new();
    for (key, old_type) in old.all_types() {
        match new.get_type(key) {
            None => changes.push(Change {
                path: key.to_string(),
                kind: ChangeKind::Removed,
                message: "record type removed",
            }),
            Some(new_type) => {
                let (mut old_rest, mut new_rest) = (
                    serde_json::to_value(old_type).unwrap_or_default(),
                    serde_json::to_value(new_type).unwrap_or_default(),
                );
                for value in [&mut old_rest, &mut new_rest] {
                    if let Some(object) = value.as_object_mut() {
                        object.remove("fields");
                    }
                }
                if old_rest != new_rest {
                    changes.push(Change {
                        path: key.to_string(),
                        kind: ChangeKind::Checked,
                        message: "record type settings changed",
                    });
                }
                compare_fields(key, &old_type.fields, &new_type.fields, &mut changes);
            }
        }
    }
    for (key, _) in new.all_types() {
        if old.get_type(key).is_none() {
            changes.push(Change {
                path: key.to_string(),
                kind: ChangeKind::Safe,
                message: "record type added",
            });
        }
    }
    changes
}

fn compare_fields(path: &str, old: &FieldMap, new: &FieldMap, changes: &mut Vec<Change>) {
    for (name, old_field) in old {
        let path = format!("{path}.{name}");
        let Some(new_field) = new.get(name) else {
            changes.push(Change {
                path,
                kind: ChangeKind::Removed,
                message: "field removed",
            });
            continue;
        };
        let (old_value, new_value) = (definition(old_field), definition(new_field));
        if old_value == new_value {
            if old_field.admin().map(serde_json::to_value).transpose().ok()
                != new_field.admin().map(serde_json::to_value).transpose().ok()
            {
                changes.push(Change {
                    path,
                    kind: ChangeKind::Safe,
                    message: "editor presentation changed",
                });
            }
            continue;
        }
        match (nested(old_field), nested(new_field)) {
            // Same container with changed members: compare the members.
            (Some(old_nested), Some(new_nested))
                if strip_nested(old_value) == strip_nested(new_value) =>
            {
                for (key, old_fields) in &old_nested {
                    let Some((_, new_fields)) = new_nested.iter().find(|(other, _)| other == key)
                    else {
                        continue;
                    };
                    let nested_path = if key.is_empty() {
                        path.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    compare_fields(&nested_path, old_fields, new_fields, changes);
                }
            }
            _ => changes.push(Change {
                path,
                kind: ChangeKind::Checked,
                message: "field definition changed",
            }),
        }
    }
    for (name, field) in new {
        if !old.contains_key(name) {
            let required = field.is_required()
                && field.fallback().is_none()
                && definition(field).get("default").is_none_or(Value::is_null);
            changes.push(Change {
                path: format!("{path}.{name}"),
                kind: if required {
                    ChangeKind::Checked
                } else {
                    ChangeKind::Safe
                },
                message: if required {
                    "required field added"
                } else {
                    "field added"
                },
            });
        }
    }
}

/// A field's definition without editor presentation.
fn definition(field: &Field) -> Value {
    let mut value = serde_json::to_value(field).unwrap_or_default();
    strip_admin(&mut value);
    value
}

fn strip_admin(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("admin");
            object.values_mut().for_each(strip_admin);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_admin),
        _ => {}
    }
}

/// Nested field maps by key: `""` for sets and collections, the variant
/// key for inline blocks. Block variants must match one to one.
fn nested(field: &Field) -> Option<Vec<(String, &FieldMap)>> {
    match field {
        Field::Set { fields, .. } | Field::Collection { fields, .. } => {
            Some(vec![(String::new(), fields)])
        }
        Field::Block { blocks, .. } => blocks
            .iter()
            .map(|(key, variant)| match variant {
                BlockVariant::Inline { fields } => Some((key.clone(), fields)),
                BlockVariant::Reference { .. } => None,
            })
            .collect(),
        _ => None,
    }
}

/// The definition with nested field maps removed, to compare containers.
fn strip_nested(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("fields");
        if let Some(Value::Object(blocks)) = object.get_mut("blocks") {
            for variant in blocks.values_mut() {
                if let Some(variant) = variant.as_object_mut() {
                    variant.remove("fields");
                }
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(fields: &str) -> Registry {
        Registry::from_yaml(&format!(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n{fields}"
        ))
        .unwrap()
    }

    #[test]
    fn compares_fields_by_effect_on_stored_content() {
        let old = registry(
            "      title: {type: text, required: true}\n      old: {type: text}\n      rows:\n        type: collection\n        fields:\n          name: {type: text}\n",
        );
        let new = registry(
            "      title: {type: text, required: true, max_length: 50, admin: {label: Heading}}\n      rows:\n        type: collection\n        admin: {display: table}\n        fields:\n          name: {type: text, admin: {help: Shown in lists.}}\n          size: {type: integer}\n      code: {type: text, required: true}\n      note: {type: text, admin: {label: Note}}\n",
        );
        let changes: Vec<_> = compare(&old, &new)
            .into_iter()
            .map(|change| (change.path, change.kind, change.message))
            .collect();
        assert_eq!(
            changes,
            [
                (
                    "pages.title".into(),
                    ChangeKind::Checked,
                    "field definition changed"
                ),
                ("pages.old".into(), ChangeKind::Removed, "field removed"),
                (
                    "pages.rows.name".into(),
                    ChangeKind::Safe,
                    "editor presentation changed"
                ),
                ("pages.rows.size".into(), ChangeKind::Safe, "field added"),
                (
                    "pages.code".into(),
                    ChangeKind::Checked,
                    "required field added"
                ),
                ("pages.note".into(), ChangeKind::Safe, "field added"),
            ]
        );
        assert!(compare(&old, &old).is_empty());
        // Formatting and comments do not change the normalised form.
        let reformatted = Registry::from_yaml(
            "# pages\ncollections:\n  pages:\n    singular_name: Page\n    name: Pages\n    fields:\n      title:\n        type: text\n        required: true\n      old: {type: text}\n      rows: {type: collection, fields: {name: {type: text}}}\n",
        )
        .unwrap();
        assert_eq!(normalised(&old).unwrap(), normalised(&reformatted).unwrap());
    }

    #[test]
    fn reports_added_and_removed_types() {
        let old = registry("      title: {type: text}\n");
        let new = Registry::from_yaml(
            "collections:\n  posts:\n    name: Posts\n    singular_name: Post\n    fields:\n      title: {type: text}\n",
        )
        .unwrap();
        let kinds: Vec<_> = compare(&old, &new)
            .into_iter()
            .map(|change| (change.path, change.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("pages".to_string(), ChangeKind::Removed),
                ("posts".to_string(), ChangeKind::Safe)
            ]
        );
    }

    #[test]
    fn normalised_form_leaves_out_operator_secrets_and_matches_older_stored_definitions() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    preview_url: "https://site.example.test/preview?token=preview-secret"
    fields:
      title: {type: text}
forms:
  contact:
    name: Contact
    notify: {to: ["ops@example.test"]}
    webhook_url: "https://hooks.example/?token=form-secret"
    fields:
      email: {type: text}
webhooks:
  - name: deploy
    url: "https://hooks.example/deploy"
    events: [record.published]
    secret: "hmac-secret-value"
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        let stored = normalised(&registry).unwrap();
        for leaked in [
            "hmac-secret-value",
            "form-secret",
            "ops@example.test",
            "preview-secret",
        ] {
            assert!(!stored.contains(leaked), "stored form leaks {leaked}");
        }
        // A definition stored by an earlier version still contains the secrets; it must
        // compare equal to the same schema, so upgrading does not look like a change.
        let older: Registry =
            serde_json::from_str(&serde_json::to_string(&registry).unwrap()).unwrap();
        assert_eq!(normalised(&older).unwrap(), stored);
    }
}
