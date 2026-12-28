//! Schema registry validation and runtime record/form payload validation.

use crate::{
    value::{
        is_time_zone, is_valid_date_to, is_valid_email, is_valid_web_url, normalise_datetime,
        slugify,
    },
    BlockVariant, BlockVariants, Field, FieldMap, FieldOptions, Registry,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Default maximum number of items in a repeatable `collection` or `block` field.
pub const MAX_COLLECTION_ITEMS: usize = 100;
/// Default maximum number of choices in a `select` field with `multiple: true`.
pub const MAX_SELECT_ITEMS: usize = 100;
/// Maximum allowed nesting depth for structural fields (`set`, `collection`, `block`).
pub const MAX_NESTED_FIELD_DEPTH: usize = 4;
/// Default maximum number of referenced media IDs in a `file` or `image` field with `multiple: true`.
pub const MAX_ASSET_ITEMS: usize = 100;

/// A single schema or payload validation failure tied to a field path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldError {
    /// Dot- and bracket-delimited path to the offending field or setting.
    pub path: String,
    /// Human-readable description of the validation failure.
    pub message: String,
}

const MAX_ADMIN_LABEL: usize = 100;
const MAX_ADMIN_HELP: usize = 500;

/// Fields a collection grid can show in one cell.
fn grid_cell(field: &Field) -> bool {
    matches!(
        field,
        Field::Text { .. }
            | Field::Textarea { .. }
            | Field::Slug { .. }
            | Field::Date { .. }
            | Field::Datetime { .. }
            | Field::Email { .. }
            | Field::Url { .. }
            | Field::Number { .. }
            | Field::Integer { .. }
            | Field::Boolean { .. }
            | Field::Select {
                multiple: false,
                ..
            }
            | Field::Relation {
                multiple: false,
                ..
            }
    )
}

/// Validates every type, field, locale policy, form and webhook in `registry`.
///
/// # Errors
///
/// Returns every collected [`FieldError`] when the schema contains invalid definitions,
/// broken references, duplicate keys or conflicting settings.
#[expect(
    clippy::too_many_lines,
    reason = "validates all top-level registry sections in a single pass"
)]
pub fn validate_registry(registry: &Registry) -> Result<(), Vec<FieldError>> {
    let mut errors = Vec::new();
    if let Some(locales) = &registry.locales {
        crate::localisation::validate_locales(locales, &mut errors);
    }
    for (kind, types) in [
        ("collections", &registry.collections),
        ("singletons", &registry.singletons),
        ("components", &registry.components),
        ("taxonomies", &registry.taxonomies),
    ] {
        for (key, definition) in types {
            validate_taxonomy_assignments(
                registry,
                &format!("{kind}.{key}"),
                definition,
                &mut errors,
            );
            if definition.publish_on_approve && definition.workflow.is_none() {
                errors.push(FieldError {
                    path: format!("{kind}.{key}.publish_on_approve"),
                    message: "publish_on_approve requires workflow: approval".to_owned(),
                });
            }
            if !definition.hierarchical {
                continue;
            }
            if kind != "taxonomies"
                || registry.collections.contains_key(key)
                || registry.singletons.contains_key(key)
                || registry.components.contains_key(key)
            {
                errors.push(FieldError {
                    path: format!("{kind}.{key}.hierarchical"),
                    message: "hierarchy requires a taxonomy with a unique record type key"
                        .to_owned(),
                });
            } else if !matches!(
                definition.fields.get(crate::TAXONOMY_PARENT),
                Some(Field::Relation { required: false, multiple: false, to, .. }) if to == key
            ) {
                errors.push(FieldError {
                    path: format!("taxonomies.{key}.fields.parent"),
                    message: "parent must be an optional single relation to the same vocabulary"
                        .to_owned(),
                });
            }
        }
    }

    for (key, component) in &registry.components {
        if key.trim().is_empty()
            || registry.collections.contains_key(key)
            || registry.singletons.contains_key(key)
            || registry.taxonomies.contains_key(key)
        {
            errors.push(FieldError {
                path: format!("components.{key}"),
                message: "component type must have a non-empty, unique record type key".to_string(),
            });
        }
        for (name, field) in &component.fields {
            if let Field::Block { blocks, .. } = field {
                for (variant, definition) in blocks {
                    if matches!(definition, BlockVariant::Reference { .. }) {
                        errors.push(FieldError {
                            path: format!("{key}.{name}.blocks.{variant}"),
                            message: "component types cannot embed component references"
                                .to_string(),
                        });
                    }
                }
            }
        }
    }
    for (record_type, definition) in registry
        .collections
        .iter()
        .chain(registry.singletons.iter())
        .chain(registry.taxonomies.iter())
        .chain(registry.components.iter())
    {
        crate::label::validate(record_type, definition, &mut errors);
        crate::fallback::validate(record_type, definition, &mut errors);
        crate::seo::validate_preset(record_type, definition, &mut errors);
        crate::localisation::validate_type_policy(registry, record_type, definition, &mut errors);
        if let Some(permissions) = &definition.permissions {
            for (action_name, roles) in [
                ("create", &permissions.create),
                ("read", &permissions.read),
                ("update", &permissions.update),
                ("delete", &permissions.delete),
                ("publish", &permissions.publish),
                ("approve", &permissions.approve),
                ("request_review", &permissions.request_review),
            ] {
                if let Some(roles) = roles {
                    for (index, role) in roles.iter().enumerate() {
                        if !matches!(role.as_str(), "admin" | "editor" | "viewer") {
                            errors.push(FieldError {
                                path: format!("{record_type}.permissions.{action_name}[{index}]"),
                                message: format!(
                                    "unknown role '{role}'; expected 'admin', 'editor' or 'viewer'"
                                ),
                            });
                        }
                    }
                }
            }
            for (index, field) in permissions.hidden_from_public.iter().enumerate() {
                if !definition.fields.contains_key(field) {
                    errors.push(FieldError {
                        path: format!("{record_type}.permissions.hidden_from_public[{index}]"),
                        message: format!("unknown field '{field}'"),
                    });
                }
            }
        }
        for (const_key, const_val) in &definition.constants {
            if definition.fields.contains_key(const_key) {
                errors.push(FieldError {
                    path: format!("{record_type}.constants.{const_key}"),
                    message: format!("constant '{const_key}' collides with a declared field name"),
                });
            }
            if json_depth(const_val) > crate::MAX_JSON_DEPTH {
                errors.push(FieldError {
                    path: format!("{record_type}.constants.{const_key}"),
                    message: format!(
                        "constant exceeds maximum nesting depth of {}",
                        crate::MAX_JSON_DEPTH
                    ),
                });
            }
            let size = serde_json::to_vec(const_val).map_or(0, |v| v.len());
            if size > crate::MAX_JSON_BYTES {
                errors.push(FieldError {
                    path: format!("{record_type}.constants.{const_key}"),
                    message: format!(
                        "constant exceeds maximum size of {} bytes",
                        crate::MAX_JSON_BYTES
                    ),
                });
            }
        }
        validate_order_rules(record_type, &definition.fields, &mut errors);
        for (field_name, field) in &definition.fields {
            validate_field_definition(
                registry,
                &format!("{record_type}.{field_name}"),
                field,
                0,
                false,
                &mut errors,
            );
            if let Field::Slug {
                uses: Some(source), ..
            } = field
            {
                if !matches!(
                    definition.fields.get(source),
                    Some(Field::Text { .. } | Field::Textarea { .. })
                ) {
                    errors.push(FieldError {
                        path: format!("{record_type}.{field_name}"),
                        message: format!(
                            "unknown slug source '{source}'; expected a top-level text or textarea field"
                        ),
                    });
                }
            }
        }
    }
    for (form_key, form) in &registry.forms {
        if form.name.trim().is_empty() {
            errors.push(FieldError {
                path: format!("forms.{form_key}.name"),
                message: "form name must not be empty".to_string(),
            });
        }
        if let Some(honeypot) = &form.honeypot {
            if form.fields.contains_key(honeypot) {
                errors.push(FieldError {
                    path: format!("forms.{form_key}.honeypot"),
                    message: format!(
                        "honeypot field '{honeypot}' collides with a declared form field"
                    ),
                });
            }
        }
        if let Some(url) = &form.webhook_url {
            if !is_valid_web_url(url) {
                errors.push(FieldError {
                    path: format!("forms.{form_key}.webhook_url"),
                    message: "webhook_url must be a valid http or https URL".to_string(),
                });
            }
        }
        if let Some(notify) = &form.notify {
            for (index, recipient) in notify.to.iter().enumerate() {
                if !is_valid_email(recipient) {
                    errors.push(FieldError {
                        path: format!("forms.{form_key}.notify.to[{index}]"),
                        message: format!("invalid email address '{recipient}'"),
                    });
                }
            }
        }
        validate_order_rules(&format!("forms.{form_key}"), &form.fields, &mut errors);
        for (field_name, field_def) in &form.fields {
            validate_field_definition(
                registry,
                &format!("forms.{form_key}.{field_name}"),
                field_def,
                0,
                false,
                &mut errors,
            );
        }
    }
    crate::source::validate(registry, &mut errors);
    let mut seen_webhooks = HashSet::new();
    for (index, webhook) in registry.webhooks.iter().enumerate() {
        let base = format!("webhooks[{index}]");
        let name = webhook.name.trim();
        if name.is_empty() {
            errors.push(FieldError {
                path: format!("{base}.name"),
                message: "webhook name must not be empty".to_string(),
            });
        } else if !seen_webhooks.insert(name.to_string()) {
            errors.push(FieldError {
                path: format!("{base}.name"),
                message: format!("duplicate webhook name '{name}'"),
            });
        }
        if !is_valid_web_url(&webhook.url) {
            errors.push(FieldError {
                path: format!("{base}.url"),
                message: "webhook url must be a valid http or https URL".to_string(),
            });
        }
        if webhook.events.is_empty() {
            errors.push(FieldError {
                path: format!("{base}.events"),
                message: "webhook must subscribe to at least one event".to_string(),
            });
        }
        match &webhook.types {
            crate::WebhookTypes::All(pattern) if pattern != "*" => {
                errors.push(FieldError {
                    path: format!("{base}.types"),
                    message: format!(
                        "webhook types must be \"*\" or a list of content type keys, got '{pattern}'"
                    ),
                });
            }
            crate::WebhookTypes::All(_) => {}
            crate::WebhookTypes::List(types) => {
                if types.is_empty() {
                    errors.push(FieldError {
                        path: format!("{base}.types"),
                        message: "webhook types list must not be empty".to_string(),
                    });
                }
                for type_key in types {
                    if type_key != "*" && registry.get_type(type_key).is_none() {
                        errors.push(FieldError {
                            path: format!("{base}.types"),
                            message: format!("unknown content type '{type_key}'"),
                        });
                    }
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_taxonomy_assignments(
    registry: &Registry,
    path: &str,
    definition: &crate::RecordType,
    errors: &mut Vec<FieldError>,
) {
    let mut seen = std::collections::HashSet::new();
    for (index, key) in definition.taxonomies.iter().enumerate() {
        let message = if !seen.insert(key) {
            format!("vocabulary '{key}' is listed more than once")
        } else if !registry.taxonomies.contains_key(key)
            || registry.collections.contains_key(key)
            || registry.singletons.contains_key(key)
            || registry.components.contains_key(key)
        {
            format!("'{key}' must name an unambiguous vocabulary")
        } else if (definition.hierarchical && key == crate::TAXONOMY_PARENT)
            || !matches!(definition.fields.get(key), Some(Field::Relation { to, .. }) if to == key)
        {
            format!("the '{key}' assignment needs a relation field to that vocabulary")
        } else {
            continue;
        };
        errors.push(FieldError {
            path: format!("{path}.taxonomies[{index}]"),
            message,
        });
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive validation across all Field variants and admin options"
)]
fn validate_field_definition(
    registry: &Registry,
    path: &str,
    field: &Field,
    depth: usize,
    inside_repeatable: bool,
    errors: &mut Vec<FieldError>,
) {
    if depth > MAX_NESTED_FIELD_DEPTH {
        errors.push(FieldError {
            path: path.to_string(),
            message: format!("nested field depth exceeds {MAX_NESTED_FIELD_DEPTH}"),
        });
        return;
    }

    if depth != 0 && field.fallback().is_some() {
        errors.push(FieldError {
            path: format!("{path}.fallback"),
            message: "only top-level fields can derive fallback values".to_string(),
        });
    }

    if let Some(admin) = field.admin() {
        let report = |key: &str, message: &str| FieldError {
            path: format!("{path}.admin.{key}"),
            message: message.to_string(),
        };
        for (key, text, max) in [
            ("label", &admin.label, MAX_ADMIN_LABEL),
            ("help", &admin.help, MAX_ADMIN_HELP),
        ] {
            if text
                .as_deref()
                .is_some_and(|text| text.trim().is_empty() || text.chars().count() > max)
            {
                errors.push(report(key, &format!("must be 1 to {max} characters")));
            }
        }
        if admin.hidden && admin.readonly {
            errors.push(report(
                "hidden",
                "a field cannot be both hidden and read-only",
            ));
        }
        if depth != 0 && admin.keeps_stored_value() {
            errors.push(report(
                if admin.hidden { "hidden" } else { "readonly" },
                "only top-level fields can be hidden or read-only",
            ));
        }
        let nested = depth != 0
            && (admin.placement.is_some()
                || admin.tab.is_some()
                || admin.section.is_some()
                || admin.collapsible
                || admin.collapsed);
        if nested {
            errors.push(FieldError {
                path: format!("{path}.admin"),
                message: "only top-level fields can change placement".to_string(),
            });
        }
        if let Some(tab) = &admin.tab {
            let message = if admin.placement == Some(crate::FieldPlacement::Sidebar) {
                Some("sidebar fields cannot belong to a tab")
            } else if tab.trim().is_empty()
                || tab.trim() != tab
                || tab.chars().any(char::is_control)
            {
                Some(
                    "tab must be a non-empty name without surrounding spaces or control characters",
                )
            } else {
                None
            };
            if let Some(message) = message {
                errors.push(FieldError {
                    path: format!("{path}.admin.tab"),
                    message: message.to_string(),
                });
            }
        }
        if let Some(section) = &admin.section {
            let message = if admin.placement == Some(crate::FieldPlacement::Sidebar) {
                Some("sidebar fields cannot belong to a section")
            } else if section.trim().is_empty()
                || section.trim() != section
                || section.chars().any(char::is_control)
            {
                Some(
                    "section must be a non-empty name without surrounding spaces or control characters",
                )
            } else {
                None
            };
            if let Some(message) = message {
                errors.push(FieldError {
                    path: format!("{path}.admin.section"),
                    message: message.to_string(),
                });
            }
        } else if admin.collapsible || admin.collapsed {
            errors.push(report(
                if admin.collapsed {
                    "collapsed"
                } else {
                    "collapsible"
                },
                "collapsible and collapsed require admin.section to be set",
            ));
        }
    }

    if field.admin().and_then(|admin| admin.display).is_some() {
        let message = match field {
            Field::Collection { fields, .. } => fields
                .iter()
                .find(|(_, field)| !grid_cell(field))
                .map(|(name, _)| {
                    format!("display: table needs single-value fields; '{name}' is not one")
                }),
            _ => Some("only collections have a display".to_string()),
        };
        if let Some(message) = message {
            errors.push(FieldError {
                path: format!("{path}.admin.display"),
                message,
            });
        }
    }

    let nested_fields = match field {
        Field::Set { fields, .. } => Some((fields, false)),
        Field::Slug {
            max_length,
            default,
            uses,
            ..
        } => {
            if depth > 0 && uses.is_some() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "slug sources are only supported on top-level fields".to_string(),
                });
            }
            if uses.is_some() && default.is_some() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "slug uses and default are mutually exclusive".to_string(),
                });
            }
            if let Some(default) = default {
                if default.is_empty() || slugify(default) != *default {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "slug default must be a non-empty canonical slug".to_string(),
                    });
                }
                if max_length.is_some_and(|max| default.chars().count() > max) {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "slug default exceeds max_length".to_string(),
                    });
                }
            }
            None
        }
        Field::Date {
            default, precision, ..
        } => {
            if default
                .as_deref()
                .is_some_and(|default| !is_valid_date_to(default, *precision))
            {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: format!("date default must be a valid {} date", precision.format()),
                });
            }
            None
        }
        Field::Datetime {
            default, timezone, ..
        } => {
            if let Some(zone) = timezone.as_deref().filter(|zone| !is_time_zone(zone)) {
                errors.push(FieldError {
                    path: format!("{path}.timezone"),
                    message: format!("unknown time zone '{zone}'"),
                });
            }
            if default
                .as_deref()
                .is_some_and(|default| normalise_datetime(default).is_none())
            {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "datetime default must be a valid RFC 3339 value".to_string(),
                });
            }
            None
        }
        Field::Email { default, .. } => {
            if default
                .as_deref()
                .is_some_and(|value| !is_valid_email(value))
            {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "default must be a valid email address".to_string(),
                });
            }
            None
        }
        Field::Url { default, .. } => {
            if default
                .as_deref()
                .is_some_and(|value| !is_valid_web_url(value))
            {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "default must be an absolute HTTP or HTTPS URL".to_string(),
                });
            }
            None
        }
        Field::Number {
            min, max, default, ..
        } => {
            if min.is_some_and(|min| !min.is_finite())
                || max.is_some_and(|max| !max.is_finite())
                || default.is_some_and(|default| !default.is_finite())
                || min.zip(*max).is_some_and(|(min, max)| min > max)
                || default
                    .zip(*min)
                    .is_some_and(|(default, min)| default < min)
                || default
                    .zip(*max)
                    .is_some_and(|(default, max)| default > max)
            {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "number bounds and default must be finite and mutually consistent"
                        .to_string(),
                });
            }
            None
        }
        Field::Select {
            options,
            default,
            multiple,
            required,
            limit,
            ..
        } => {
            if options.is_empty() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "select requires at least one option".to_string(),
                });
            }
            if limit.is_some_and(|limit| !*multiple || !(1..=MAX_SELECT_ITEMS).contains(&limit)) {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: format!("select limit requires multiple: true and must be between 1 and {MAX_SELECT_ITEMS}"),
                });
            }
            if let Some(default) = default {
                if *multiple {
                    validate_multiple_select(
                        &format!("{path}.default"),
                        default,
                        options,
                        *required,
                        limit.unwrap_or(MAX_SELECT_ITEMS),
                        errors,
                    );
                } else if !default
                    .as_str()
                    .is_some_and(|key| options.contains_key(key))
                {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "select default must match an option value".to_string(),
                    });
                }
            }
            if options.contains_key("") {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "select option values cannot be empty".to_string(),
                });
            }
            None
        }
        Field::Collection { fields, limit, .. } => {
            if inside_repeatable {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "repeatable fields cannot contain another collection".to_string(),
                });
            }
            if limit.is_some_and(|limit| limit == 0 || limit > MAX_COLLECTION_ITEMS) {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: format!("limit must be between 1 and {MAX_COLLECTION_ITEMS}"),
                });
            }
            Some((fields, true))
        }
        Field::Block { blocks, limit, .. } => {
            if depth != 0 {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "block fields are only supported at the record root".to_string(),
                });
                return;
            }
            if blocks.is_empty() || blocks.keys().any(|key| key.trim().is_empty()) {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "block requires at least one variant and non-empty variant keys"
                        .to_string(),
                });
            }
            if limit.is_some_and(|limit| !(1..=MAX_COLLECTION_ITEMS).contains(&limit)) {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: format!("limit must be between 1 and {MAX_COLLECTION_ITEMS}"),
                });
            }
            for (key, variant) in blocks {
                match variant {
                    BlockVariant::Inline { fields } => {
                        validate_order_rules(&format!("{path}.blocks.{key}"), fields, errors);
                        for (name, field) in fields {
                            validate_field_definition(
                                registry,
                                &format!("{path}.blocks.{key}.{name}"),
                                field,
                                depth + 1,
                                true,
                                errors,
                            );
                        }
                    }
                    BlockVariant::Reference { component } => {
                        if !registry.components.contains_key(component) {
                            errors.push(FieldError {
                                path: format!("{path}.blocks.{key}.component"),
                                message: format!("unknown component type '{component}'"),
                            });
                        }
                    }
                }
            }
            None
        }
        Field::File(asset) | Field::Image(asset) => {
            if let Some(folder) = &asset.folder {
                if !crate::is_valid_folder(folder) {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "folder uses up to three segments of lowercase letters, digits, '-' or '_', separated by '/'".to_string(),
                    });
                }
            }
            if let Some(accept) = &asset.accept {
                let is_image_field = matches!(field, Field::Image(_));
                if accept.is_empty() {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "accept must list at least one format".to_string(),
                    });
                }
                for name in accept {
                    match crate::MEDIA_FORMATS.iter().find(|(known, _)| known == name) {
                        None => errors.push(FieldError {
                            path: path.to_string(),
                            message: format!("unknown format '{name}' in accept"),
                        }),
                        Some((_, false)) if is_image_field => errors.push(FieldError {
                            path: path.to_string(),
                            message: format!(
                                "image fields accept image formats only, not '{name}'"
                            ),
                        }),
                        Some(_) => {}
                    }
                }
            }
            match (asset.multiple, asset.limit) {
                (false, Some(_)) => errors.push(FieldError {
                    path: path.to_string(),
                    message: "limit requires multiple: true".to_string(),
                }),
                (true, Some(limit)) if !(1..=MAX_ASSET_ITEMS).contains(&limit) => {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: format!("limit must be between 1 and {MAX_ASSET_ITEMS}"),
                    });
                }
                _ => {}
            }
            None
        }
        Field::Table(table) => {
            let mut message = None;
            if !table.cells.contains(&crate::TableCellKind::Text) {
                message = Some("cells must include text".to_string());
            } else if table
                .cells
                .iter()
                .enumerate()
                .any(|(index, kind)| table.cells[..index].contains(kind))
            {
                message = Some("cells must not repeat a kind".to_string());
            }
            for (key, value, max) in [
                ("max_rows", table.max_rows, crate::rich_text::MAX_TABLE_ROWS),
                (
                    "max_columns",
                    table.max_columns,
                    crate::rich_text::MAX_TABLE_COLUMNS,
                ),
            ] {
                if value.is_some_and(|value| !(1..=max).contains(&value)) {
                    errors.push(FieldError {
                        path: format!("{path}.{key}"),
                        message: format!("{key} must be between 1 and {max}"),
                    });
                }
            }
            if let Some(message) = message {
                errors.push(FieldError {
                    path: format!("{path}.cells"),
                    message,
                });
            }
            None
        }
        Field::Json(json) => {
            if !(1..=crate::MAX_JSON_BYTES).contains(&json.max_bytes) {
                errors.push(FieldError {
                    path: format!("{path}.max_bytes"),
                    message: format!("max_bytes must be between 1 and {}", crate::MAX_JSON_BYTES),
                });
            }
            if !(1..=crate::MAX_JSON_DEPTH).contains(&json.max_depth) {
                errors.push(FieldError {
                    path: format!("{path}.max_depth"),
                    message: format!("max_depth must be between 1 and {}", crate::MAX_JSON_DEPTH),
                });
            }
            None
        }
        Field::Richtext { records, .. } | Field::Menu(crate::menu::MenuField { records, .. }) => {
            if let Field::Menu(menu) = field {
                if depth != 0 {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "a menu must be a top-level field".to_string(),
                    });
                }
                if !(1..=crate::menu::MAX_MENU_DEPTH).contains(&menu.max_depth) {
                    errors.push(FieldError {
                        path: format!("{path}.max_depth"),
                        message: format!(
                            "max_depth must be between 1 and {}",
                            crate::menu::MAX_MENU_DEPTH
                        ),
                    });
                }
            }
            for (index, name) in records.iter().enumerate() {
                let message = if name == crate::MEDIA_TYPE {
                    match field {
                        Field::Menu(_) => "a menu cannot link to media items",
                        _ => "media items are placed as images, not as records",
                    }
                    .to_string()
                } else if registry.get_type(name).is_none() {
                    format!("unknown record type '{name}'")
                } else {
                    continue;
                };
                errors.push(FieldError {
                    path: format!("{path}.records[{index}]"),
                    message,
                });
            }
            None
        }
        Field::Relation { to, filter, .. } => {
            if to.trim().is_empty() || registry.get_type(to).is_none() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: format!("unknown relation target type '{to}'"),
                });
            }
            if let Some(target) = registry.get_type(to) {
                for (field, value) in filter {
                    if !target
                        .fields
                        .get(field)
                        .is_some_and(|field| scalar_value(field, value))
                    {
                        errors.push(FieldError {
                            path: format!("{path}.filter.{field}"),
                            message:
                                "expected a declared scalar target field and a value of its type"
                                    .to_owned(),
                        });
                    }
                }
            }
            None
        }
        _ => None,
    };

    if let Some((fields, collection)) = nested_fields {
        validate_order_rules(path, fields, errors);
        for (nested_name, nested_field) in fields {
            validate_field_definition(
                registry,
                &format!("{path}.{nested_name}"),
                nested_field,
                depth + 1,
                inside_repeatable || collection,
                errors,
            );
        }
    }
}

/// Whether a scalar operand has the expected type for a field.
#[must_use]
pub fn scalar_value(field: &Field, value: &Value) -> bool {
    match field {
        Field::Boolean { .. } => value.is_boolean(),
        Field::Integer { .. } => value.is_i64(),
        Field::Number { .. } => value.is_number(),
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. } => value.is_string(),
        Field::Select { multiple, .. } | Field::Relation { multiple, .. } => {
            !multiple && value.is_string()
        }
        Field::File(asset) | Field::Image(asset) => !asset.multiple && value.is_string(),
        _ => false,
    }
}

/// Validates both the schema `registry` and a record `data` payload against `type_key`.
///
/// Prefer [`validate_record`] on hot write/verification paths where `registry` has already
/// been validated with [`validate_registry`] at startup.
///
/// # Errors
///
/// Returns every collected [`FieldError`] from [`validate_registry`] or [`validate_record`].
pub fn validate(type_key: &str, data: &Value, registry: &Registry) -> Result<(), Vec<FieldError>> {
    validate_registry(registry)?;
    validate_record(type_key, data, registry)
}

/// Validates a single record `data` payload against `type_key` without re-validating the
/// entire `registry`. Callers must have validated `registry` with [`validate_registry`] once
/// at load time.
///
/// # Errors
///
/// Returns every collected [`FieldError`] when `type_key` is unknown, `data` is not an
/// object, contains unknown fields, or fails any field constraint.
pub fn validate_record(
    type_key: &str,
    data: &Value,
    registry: &Registry,
) -> Result<(), Vec<FieldError>> {
    let record_type = registry.get_type(type_key).ok_or_else(|| {
        vec![FieldError {
            path: String::new(),
            message: format!("unknown type: {type_key}"),
        }]
    })?;

    let obj = data.as_object().ok_or_else(|| {
        vec![FieldError {
            path: String::new(),
            message: "expected object".to_string(),
        }]
    })?;

    let mut errors = Vec::new();

    // Check for unknown fields
    for key in obj.keys() {
        if !record_type.fields.contains_key(key)
            && (key != "seo" || record_type.seo_preset().is_none())
        {
            errors.push(FieldError {
                path: key.clone(),
                message: "unknown field".to_string(),
            });
        }
    }

    if record_type.seo_preset().is_some() {
        crate::seo::validate_override(obj.get("seo"), &mut errors);
    }

    // Validate each defined field
    for (field_name, field_def) in &record_type.fields {
        let value = obj.get(field_name);
        validate_field(field_name, field_def, value, &mut errors);
        if let (Field::Menu(menu), Some(value)) = (field_def, value.filter(|v| !v.is_null())) {
            let locales = registry.locales.as_ref();
            if let Err(error) = crate::menu::validate(value, field_name, menu, locales) {
                errors.push(error);
            }
        }
    }
    validate_order("", obj, &record_type.fields, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validates a public submission payload against a YAML-defined `FormDefinition` (ADR 0010).
///
/// # Errors
///
/// Returns every collected [`FieldError`] when `data` is not an object, contains undeclared
/// keys (other than the configured honeypot), or violates a form field constraint.
pub fn validate_form_submission(
    form: &crate::FormDefinition,
    data: &Value,
) -> Result<(), Vec<FieldError>> {
    let obj = data.as_object().ok_or_else(|| {
        vec![FieldError {
            path: String::new(),
            message: "expected object".to_string(),
        }]
    })?;
    let mut errors = Vec::new();
    for key in obj.keys() {
        if !form.fields.contains_key(key) && form.honeypot.as_deref() != Some(key.as_str()) {
            errors.push(FieldError {
                path: key.clone(),
                message: "unknown field".to_string(),
            });
        }
    }
    for (field_name, field_def) in &form.fields {
        let value = obj.get(field_name);
        validate_field(field_name, field_def, value, &mut errors);
    }
    validate_order("", obj, &form.fields, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_multiple_select(
    path: &str,
    value: &Value,
    options: &FieldOptions,
    required: bool,
    limit: usize,
    errors: &mut Vec<FieldError>,
) {
    let Some(items) = value.as_array() else {
        errors.push(FieldError {
            path: path.to_string(),
            message: "expected an array of option keys".to_string(),
        });
        return;
    };
    if items.len() > limit || (items.is_empty() && required) {
        let min = usize::from(required);
        errors.push(FieldError {
            path: path.to_string(),
            message: format!("expected between {min} and {limit} choices"),
        });
        return;
    }

    let mut seen = HashSet::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let message = match item.as_str() {
            None => "expected a string option key",
            Some(key) if !options.contains_key(key) => "value is not one of the configured options",
            Some(key) if !seen.insert(key) => "option is already selected",
            Some(_) => continue,
        };
        errors.push(FieldError {
            path: format!("{path}[{index}]"),
            message: message.to_string(),
        });
    }
}

/// Checks each `not_before` rule between the fields of one object: it names an earlier field of
/// the same kind, and neither of the two is localised.
fn validate_order_rules(path: &str, fields: &FieldMap, errors: &mut Vec<FieldError>) {
    for (index, (name, field)) in fields.iter().enumerate() {
        let (Field::Date { not_before, .. } | Field::Datetime { not_before, .. }) = field else {
            continue;
        };
        let Some(earlier_name) = not_before else {
            continue;
        };
        let problem = match fields.get_full(earlier_name) {
            Some((earlier_index, _, earlier)) if earlier_index < index => {
                if std::mem::discriminant(earlier) != std::mem::discriminant(field) {
                    Some("must name a field of the same kind")
                } else if matches!(
                    (earlier, field),
                    (Field::Date { precision: a, .. }, Field::Date { precision: b, .. }) if a != b
                ) {
                    Some("must name a field of the same precision")
                } else if field.is_localized() || earlier.is_localized() {
                    Some("cannot compare localised fields")
                } else {
                    None
                }
            }
            _ => Some("must name a field declared before this one"),
        };
        if let Some(message) = problem {
            errors.push(FieldError {
                path: format!("{path}.{name}.not_before"),
                message: format!("not_before {message}"),
            });
        }
    }
}

/// Refuses a value that precedes the one named by `not_before`. Either may be absent; a value
/// that is not a date or time is reported by its own field.
fn validate_order(
    prefix: &str,
    object: &Map<String, Value>,
    fields: &FieldMap,
    errors: &mut Vec<FieldError>,
) {
    for (name, field) in fields {
        // A date has a precision; a date-time does not.
        let (earlier, precision) = match field {
            Field::Date {
                not_before: Some(earlier),
                precision,
                ..
            } => (earlier, Some(*precision)),
            Field::Datetime {
                not_before: Some(earlier),
                ..
            } => (earlier, None),
            _ => continue,
        };
        let read = |field: &str| {
            let text = object.get(field)?.as_str()?;
            match precision {
                Some(precision) => is_valid_date_to(text, precision).then(|| text.to_string()),
                // Without the `Z`, the order of the normalised text is the order in time.
                None => normalise_datetime(text).map(|time| time.trim_end_matches('Z').to_string()),
            }
        };
        if let (Some(start), Some(end)) = (read(earlier), read(name)) {
            if end < start {
                errors.push(FieldError {
                    path: format!("{prefix}{name}"),
                    message: format!("must not be before {earlier}"),
                });
            }
        }
    }
}

fn validate_object_fields(
    path: &str,
    object: &Map<String, Value>,
    fields: &FieldMap,
    errors: &mut Vec<FieldError>,
) {
    for key in object.keys().filter(|key| !fields.contains_key(*key)) {
        errors.push(FieldError {
            path: format!("{path}.{key}"),
            message: "unknown field".to_string(),
        });
    }
    for (name, field) in fields {
        validate_field(&format!("{path}.{name}"), field, object.get(name), errors);
    }
    validate_order(&format!("{path}."), object, fields, errors);
}

fn validate_blocks(
    path: &str,
    value: &Value,
    blocks: &BlockVariants,
    limit: usize,
    errors: &mut Vec<FieldError>,
) {
    let Some(items) = value.as_array() else {
        errors.push(FieldError {
            path: path.to_string(),
            message: "expected array of blocks".to_string(),
        });
        return;
    };
    if items.len() > limit {
        errors.push(FieldError {
            path: path.to_string(),
            message: format!("block limit {limit} exceeded"),
        });
    }
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let Some(object) = item.as_object() else {
            errors.push(FieldError {
                path: item_path,
                message: "expected block object".to_string(),
            });
            continue;
        };
        let Some(variant) = object
            .get("type")
            .and_then(Value::as_str)
            .and_then(|key| blocks.get(key))
        else {
            errors.push(FieldError {
                path: format!("{item_path}.type"),
                message: "expected a declared block variant".to_string(),
            });
            continue;
        };
        let payload = match variant {
            BlockVariant::Inline { .. } => "data",
            BlockVariant::Reference { .. } => "ref",
        };
        for key in object
            .keys()
            .filter(|key| key.as_str() != "type" && key.as_str() != payload)
        {
            errors.push(FieldError {
                path: format!("{item_path}.{key}"),
                message: "unknown block entry key".to_string(),
            });
        }
        match variant {
            BlockVariant::Inline { fields } => {
                if let Some(data) = object.get("data").and_then(Value::as_object) {
                    validate_object_fields(&format!("{item_path}.data"), data, fields, errors);
                } else {
                    errors.push(FieldError {
                        path: format!("{item_path}.data"),
                        message: "expected block payload object".to_string(),
                    });
                }
            }
            BlockVariant::Reference { .. } => {
                if object
                    .get("ref")
                    .and_then(Value::as_str)
                    .is_none_or(|id| id.trim().is_empty())
                {
                    errors.push(FieldError {
                        path: format!("{item_path}.ref"),
                        message: "expected a component record ID".to_string(),
                    });
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive runtime validation across all Field variants"
)]
pub(crate) fn validate_field(
    path: &str,
    field: &Field,
    value: Option<&Value>,
    errors: &mut Vec<FieldError>,
) {
    let value =
        value.filter(|value| field.fallback().is_none() || !crate::fallback::is_blank(value));
    // A required field holding only whitespace counts as missing (seder-c04).
    let value = value.filter(|value| {
        !(field.is_required()
            && field.fallback().is_none()
            && value.as_str().is_some_and(|text| text.trim().is_empty()))
    });
    match value {
        None | Some(Value::Null) => {
            if field.is_required() && field.fallback().is_none() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "required field missing".to_string(),
                });
            }
        }
        Some(val) => match field {
            Field::Richtext { records, .. } => {
                if let Err(error) = crate::rich_text::validate_field(val, path, records) {
                    errors.push(error);
                }
            }
            Field::Text { max_length, .. } | Field::Textarea { max_length, .. } => {
                if let Some(s) = val.as_str() {
                    if let Some(max) = max_length {
                        if s.chars().count() > *max {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("max_length {max} exceeded"),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected string".to_string(),
                    });
                }
            }
            Field::Slug { max_length, .. } => {
                if let Some(value) = val.as_str() {
                    if value.is_empty() || slugify(value) != value {
                        errors.push(FieldError {
                            path: path.to_string(),
                            message: "expected a canonical lowercase slug".to_string(),
                        });
                    }
                    if let Some(max) = max_length {
                        if value.chars().count() > *max {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("max_length {max} exceeded"),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected string slug".to_string(),
                    });
                }
            }
            Field::Date { precision, .. } => {
                if !val
                    .as_str()
                    .is_some_and(|text| is_valid_date_to(text, *precision))
                {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected a valid YYYY-MM-DD date".to_string(),
                    });
                }
            }
            Field::Datetime { .. } => {
                if val
                    .as_str()
                    .is_none_or(|value| normalise_datetime(value).is_none())
                {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected a valid RFC 3339 datetime representable in UTC"
                            .to_string(),
                    });
                }
            }
            Field::Email { .. } => {
                if !val.as_str().is_some_and(is_valid_email) {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected a valid email address".to_string(),
                    });
                }
            }
            Field::Url { .. } => {
                if !val.as_str().is_some_and(is_valid_web_url) {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected an absolute HTTP or HTTPS URL".to_string(),
                    });
                }
            }
            Field::Number { min, max, .. } => {
                if let Some(value) = val.as_f64() {
                    if let Some(min) = min {
                        if value < *min {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {value} below min {min}"),
                            });
                        }
                    }
                    if let Some(max) = max {
                        if value > *max {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {value} above max {max}"),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected number".to_string(),
                    });
                }
            }
            Field::Select {
                multiple: true,
                options,
                required,
                limit,
                ..
            } => validate_multiple_select(
                path,
                val,
                options,
                *required,
                limit.unwrap_or(MAX_SELECT_ITEMS),
                errors,
            ),
            Field::Select { options, .. } => {
                if let Some(value) = val.as_str() {
                    if !options.contains_key(value) {
                        errors.push(FieldError {
                            path: path.to_string(),
                            message: "value is not one of the configured options".to_string(),
                        });
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected string option value".to_string(),
                    });
                }
            }
            Field::Integer { min, max, .. } => {
                if let Some(n) = val.as_i64() {
                    if let Some(min_val) = min {
                        if n < *min_val {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {n} below min {min_val}"),
                            });
                        }
                    }
                    if let Some(max_val) = max {
                        if n > *max_val {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {n} above max {max_val}"),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected integer".to_string(),
                    });
                }
            }
            Field::Boolean { .. } => {
                if !val.is_boolean() {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected boolean".to_string(),
                    });
                }
            }
            Field::Set { fields, .. } => {
                if let Some(obj) = val.as_object() {
                    validate_object_fields(path, obj, fields, errors);
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected object".to_string(),
                    });
                }
            }
            Field::Collection { fields, limit, .. } => {
                if let Some(items) = val.as_array() {
                    let item_limit = limit.unwrap_or(MAX_COLLECTION_ITEMS);
                    if items.len() > item_limit {
                        errors.push(FieldError {
                            path: path.to_string(),
                            message: format!("collection limit {item_limit} exceeded"),
                        });
                    }
                    for (index, item) in items.iter().enumerate() {
                        let item_path = format!("{path}[{index}]");
                        let Some(object) = item.as_object() else {
                            errors.push(FieldError {
                                path: item_path,
                                message: "expected object".to_string(),
                            });
                            continue;
                        };
                        validate_object_fields(&item_path, object, fields, errors);
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected array of objects".to_string(),
                    });
                }
            }
            Field::Block { blocks, limit, .. } => {
                validate_blocks(
                    path,
                    val,
                    blocks,
                    limit.unwrap_or(MAX_COLLECTION_ITEMS),
                    errors,
                );
            }
            Field::File(asset) | Field::Image(asset) => {
                validate_references(path, val, asset.multiple, errors);
                let limit = asset.limit.unwrap_or(MAX_ASSET_ITEMS);
                if let Some(items) = val.as_array().filter(|items| items.len() > limit) {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: format!("expected at most {limit} items, found {}", items.len()),
                    });
                }
            }
            Field::Relation { multiple, .. } => validate_references(path, val, *multiple, errors),
            Field::Table(table) => {
                if let Err(error) = crate::rich_text::validate_table(val, path, table.rules()) {
                    errors.push(error);
                }
            }
            Field::Video { .. } => {
                if let Err(error) = crate::video::validate(val, path) {
                    errors.push(error);
                }
            }
            Field::Json(json_field) => {
                validate_json_field_value(path, val, json_field, errors);
            }
            // `validate_record` checks menus: their labels depend on the languages of the registry.
            Field::Menu(_) => {}
            Field::Location { .. } => {
                if let Err(error) = crate::location::validate(val, path) {
                    errors.push(error);
                }
            }
        },
    }
}

fn json_depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn validate_json_field_value(
    path: &str,
    val: &Value,
    field: &crate::JsonField,
    errors: &mut Vec<FieldError>,
) {
    match field.shape {
        crate::JsonShape::Object if !val.is_object() => {
            errors.push(FieldError {
                path: path.to_owned(),
                message: "expected JSON object".to_owned(),
            });
            return;
        }
        crate::JsonShape::Array if !val.is_array() => {
            errors.push(FieldError {
                path: path.to_owned(),
                message: "expected JSON array".to_owned(),
            });
            return;
        }
        _ => {}
    }
    if json_depth(val) > field.max_depth {
        errors.push(FieldError {
            path: path.to_owned(),
            message: format!("JSON value exceeds maximum depth of {}", field.max_depth),
        });
    }
    let bytes = serde_json::to_vec(val).map_or(usize::MAX, |v| v.len());
    if bytes > field.max_bytes {
        errors.push(FieldError {
            path: path.to_owned(),
            message: format!(
                "JSON value exceeds maximum size of {} bytes",
                field.max_bytes
            ),
        });
    }
}

/// Shape of reference values: an ID string, or an array of them when multiple.
fn validate_references(path: &str, val: &Value, multiple: bool, errors: &mut Vec<FieldError>) {
    if !multiple {
        if !val.is_string() {
            errors.push(FieldError {
                path: path.to_string(),
                message: "expected string (reference ID)".to_string(),
            });
        }
        return;
    }
    let Some(items) = val.as_array() else {
        errors.push(FieldError {
            path: path.to_string(),
            message: "expected array of references".to_string(),
        });
        return;
    };
    for (index, item) in items.iter().enumerate() {
        if !item.is_string() {
            errors.push(FieldError {
                path: format!("{path}[{index}]"),
                message: "expected string (reference ID)".to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_valid_document() {
        let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
        max_length: 100
      published:
        type: boolean
      views:
        type: integer
        min: 0
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let data = json!({
            "title": "Hello",
            "published": false,
            "views": 0
        });

        let result = validate("articles", &data, &registry);
        assert!(result.is_ok());
    }

    #[test]
    fn an_end_must_not_precede_its_start() {
        let registry = Registry::from_yaml(
            r"
collections:
  events:
    name: Events
    singular_name: Event
    fields:
      starts_on: {type: date}
      ends_on: {type: date, not_before: starts_on}
      opens_at: {type: datetime}
      closes_at: {type: datetime, not_before: opens_at}
",
        )
        .unwrap();
        validate_registry(&registry).unwrap();
        let check = |data| validate_record("events", &data, &registry);
        assert!(check(serde_json::json!({"starts_on": "2027-05-02"})).is_ok());
        assert!(
            check(serde_json::json!({"starts_on": "2027-05-02", "ends_on": "2027-05-02"})).is_ok()
        );
        // The same instant written with offsets, then half a second too early.
        assert!(check(serde_json::json!({
            "opens_at": "2027-05-02T12:00:00+02:00", "closes_at": "2027-05-02T10:00:00Z"
        }))
        .is_ok());
        let errors = check(serde_json::json!({
            "starts_on": "2027-05-02", "ends_on": "2027-05-01",
            "opens_at": "2027-05-02T10:00:00.5Z", "closes_at": "2027-05-02T10:00:00Z"
        }))
        .unwrap_err();
        let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
        assert_eq!(paths, ["ends_on", "closes_at"]);

        for wrong in [
            "{type: date, not_before: later}",
            "{type: date, not_before: title}",
            "{type: datetime, not_before: day}",
        ] {
            let registry = Registry::from_yaml(&format!(
                r"
collections:
  events:
    name: Events
    singular_name: Event
    fields:
      title: {{type: text}}
      day: {{type: date}}
      end: {wrong}
      later: {{type: date}}
"
            ))
            .unwrap();
            let errors = validate_registry(&registry).unwrap_err();
            assert!(
                errors.iter().any(|e| e.path == "events.end.not_before"),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_date_is_written_to_the_precision_of_its_field() {
        let registry = Registry::from_yaml(
            r#"
collections:
  releases:
    name: Releases
    singular_name: Release
    fields:
      day: {type: date}
      month: {type: date, precision: month, default: "2027-05"}
      year: {type: date, precision: year}
      until: {type: date, precision: year, not_before: year}
"#,
        )
        .unwrap();
        validate_registry(&registry).unwrap();
        let check = |data| validate_record("releases", &data, &registry);
        assert!(check(serde_json::json!({
            "day": "2027-05-14", "month": "2027-12", "year": "2027", "until": "2027"
        }))
        .is_ok());
        for (field, value) in [
            ("day", "2027-05"),
            ("month", "2027-13"),
            ("month", "2027-05-14"),
            ("year", "27"),
            ("year", "2027-05"),
        ] {
            assert!(
                check(serde_json::json!({ field: value })).is_err(),
                "{field}={value}"
            );
        }
        assert!(check(serde_json::json!({"year": "2028", "until": "2027"})).is_err());

        for wrong in [
            "month: {type: date, precision: month, default: \"2027-05-01\"}",
            "month: {type: date, precision: month, not_before: day}",
        ] {
            let yaml = format!(
                "collections:\n  a:\n    name: A\n    singular_name: A\n    fields:\n      \
                 day: {{type: date}}\n      {wrong}\n"
            );
            assert!(
                validate_registry(&Registry::from_yaml(&yaml).unwrap()).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn required_text_rejects_whitespace_only_values() {
        let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      summary:
        type: text
";
        let registry = Registry::from_yaml(yaml).unwrap();
        for blank in ["   ", "\t\n"] {
            let errors = validate("articles", &json!({"title": blank}), &registry).unwrap_err();
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert_eq!(errors[0].path, "title");
            assert_eq!(errors[0].message, "required field missing");
        }
        // Optional text may hold whitespace.
        assert!(validate(
            "articles",
            &json!({"title": "Hello", "summary": "  "}),
            &registry
        )
        .is_ok());
    }

    #[test]
    fn test_missing_required() {
        let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let data = json!({});

        let result = validate("articles", &data, &registry);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, "title");
        assert_eq!(errors[0].message, "required field missing");
    }

    #[test]
    fn test_max_length_exceeded() {
        let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        max_length: 5
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let data = json!({"title": "too long"});

        let result = validate("articles", &data, &registry);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors[0].path, "title");
        assert!(errors[0].message.contains("max_length"));
    }

    #[test]
    fn test_unknown_field() {
        let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let data = json!({"title": "OK", "unknown": "bad"});

        let result = validate("articles", &data, &registry);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors[0].path, "unknown");
        assert_eq!(errors[0].message, "unknown field");
    }

    #[test]
    fn asset_fields_validate_limits_and_reference_shapes() {
        let config = |field: &str| {
            crate::Registry::from_yaml(&format!(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      media: {{{field}}}\n"
            ))
        };
        // The field is named like the built-in type on purpose: field names are not type keys.
        for invalid in [
            "type: image, limit: 3",
            "type: file, multiple: true, limit: 0",
            "type: image, multiple: true, limit: 101",
        ] {
            assert!(
                super::validate_registry(&config(invalid).unwrap()).is_err(),
                "{invalid}"
            );
        }
        let registry = config("type: image, multiple: true, limit: 2").unwrap();
        assert!(super::validate_registry(&registry).is_ok());
        let errors = |value: serde_json::Value| {
            super::validate("pages", &serde_json::json!({"media": value}), &registry)
                .err()
                .unwrap_or_default()
                .into_iter()
                .map(|error| error.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(errors(serde_json::json!(["a", "b"])), Vec::<String>::new());
        assert_eq!(errors(serde_json::json!(["a", 1])), ["media[1]"]);
        assert_eq!(errors(serde_json::json!(["a", "b", "c"])), ["media"]);
        assert_eq!(errors(serde_json::json!("a")), ["media"]);
        let single = config("type: file, required: true").unwrap();
        assert!(super::validate("pages", &serde_json::json!({}), &single).is_err());
        assert!(super::validate("pages", &serde_json::json!({"media": "a"}), &single).is_ok());
    }

    #[test]
    fn validates_editor_field_placement() {
        let config = r"
collections:
  guides:
    name: Guides
    singular_name: Guide
    fields:
      title: {type: text}
      summary: {type: textarea, admin: {tab: Metadata}}
      category: {type: text, admin: {placement: sidebar}}
      section:
        type: block
        admin: {tab: Content}
        blocks:
          text:
            fields:
              body: {type: text}
";
        let registry = crate::Registry::from_yaml(config).unwrap();
        assert!(super::validate_registry(&registry).is_ok());
        let mut project = registry.clone();
        project.collections.shift_remove(crate::MEDIA_TYPE);
        let serialized = serde_saphyr::to_string(&project).unwrap();
        assert!(
            super::validate_registry(&crate::Registry::from_yaml(&serialized).unwrap()).is_ok()
        );

        let invalid = config
            .replace("tab: Metadata", "tab: ' '")
            .replace("placement: sidebar", "placement: sidebar, tab: Details")
            .replace(
                "body: {type: text}",
                "body: {type: text, admin: {tab: Content}}",
            );
        let errors =
            super::validate_registry(&crate::Registry::from_yaml(&invalid).unwrap()).unwrap_err();
        let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "guides.summary.admin.tab",
                "guides.category.admin.tab",
                "guides.section.blocks.text.body.admin",
            ]
        );
        assert!(crate::Registry::from_yaml(
            &config.replace("placement: sidebar", "placement: other")
        )
        .is_err());
    }
}
