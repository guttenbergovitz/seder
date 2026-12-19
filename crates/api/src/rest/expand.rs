//! Bounded relation and media expansion for `?expand=`.

use super::*;

pub(super) const MAX_EXPAND_SPECS: usize = 16;

pub(super) const MAX_EXPAND_ITEMS_PER_FIELD: usize = 50;

#[derive(Debug, Clone)]
pub(super) struct ExpandSpec {
    pub(super) field: String,
    pub(super) nested: Option<String>,
}

pub(super) fn parse_expand_param(raw: Option<&str>) -> Vec<ExpandSpec> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .take(MAX_EXPAND_SPECS)
        .filter_map(|segment| {
            let mut parts = segment.split('.');
            let field = parts.next()?.trim();
            if field.is_empty() {
                return None;
            }
            let nested = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            // Enforce ADR 0082 max depth 2: reject paths with 3+ segments.
            if parts.next().is_some() {
                return None;
            }
            Some(ExpandSpec {
                field: field.to_string(),
                nested,
            })
        })
        .collect()
}

pub(super) async fn resolve_single_expanded_target(
    state: &AppState,
    field_def: &schema::Field,
    target_id: &str,
    locale: Option<&str>,
    visited: &std::collections::HashSet<String>,
) -> Option<(RestRecord, bool)> {
    if visited.contains(target_id) {
        return None;
    }
    match field_def {
        schema::Field::Relation { to, .. } => {
            let resolved = state
                .service
                .public_record_view_localized(target_id, locale)
                .await
                .map(|found| found.map(|r| state.service.public_resolved_view(r)))
                .ok()??;
            if resolved.record.record_type != *to {
                return None;
            }
            Some((RestRecord::from(resolved), false))
        }
        schema::Field::Image(_) | schema::Field::File(_) => {
            let resolved = state
                .service
                .public_record_view_localized(target_id, None)
                .await
                .map(|found| found.map(|r| state.service.public_resolved_view(r)))
                .ok()??;
            if resolved.record.record_type != schema::MEDIA_TYPE {
                return None;
            }
            Some((RestRecord::from(resolved), true))
        }
        _ => None,
    }
}

pub(super) fn expanded_record_to_value(record: RestRecord, is_media: bool) -> Value {
    let mut val = serde_json::to_value(&record).unwrap_or(Value::Null);
    if is_media {
        if let Some(obj) = val.as_object_mut() {
            if let Some(filename) = record.data.get("filename").and_then(Value::as_str) {
                obj.insert(
                    "url".to_string(),
                    Value::String(format!("/media/{}/{filename}", record.id)),
                );
            }
        }
    }
    val
}

pub(super) async fn expand_rest_record(
    state: &AppState,
    record: &mut RestRecord,
    locale: Option<&str>,
    specs: &[ExpandSpec],
) {
    let mut visited = std::collections::HashSet::new();
    visited.insert(record.id.clone());
    expand_rest_record_depth(state, record, locale, specs, &visited, 0).await;
}

pub(super) fn expand_rest_record_depth<'a>(
    state: &'a AppState,
    record: &'a mut RestRecord,
    locale: Option<&'a str>,
    specs: &'a [ExpandSpec],
    visited: &'a std::collections::HashSet<String>,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth >= 2 || specs.is_empty() {
            return;
        }
        let Some(def) = state.content_registry.get_type(&record.record_type) else {
            return;
        };
        let mut grouped: std::collections::BTreeMap<&str, Vec<ExpandSpec>> =
            std::collections::BTreeMap::new();
        for spec in specs {
            let entry = grouped.entry(spec.field.as_str()).or_default();
            if let Some(nested) = &spec.nested {
                entry.push(ExpandSpec {
                    field: nested.clone(),
                    nested: None,
                });
            }
        }
        for (field_name, nested_specs) in grouped {
            let Some(field_def) = def.fields.get(field_name) else {
                continue;
            };
            let Some(raw_val) = record.data.get(field_name).cloned() else {
                continue;
            };
            match raw_val {
                Value::String(target_id) => {
                    if let Some((mut target, is_media)) = resolve_single_expanded_target(
                        state, field_def, &target_id, locale, visited,
                    )
                    .await
                    {
                        if !nested_specs.is_empty() && !is_media {
                            let mut next_visited = visited.clone();
                            next_visited.insert(target.id.clone());
                            expand_rest_record_depth(
                                state,
                                &mut target,
                                locale,
                                &nested_specs,
                                &next_visited,
                                depth + 1,
                            )
                            .await;
                        }
                        record.expanded.insert(
                            field_name.to_string(),
                            expanded_record_to_value(target, is_media),
                        );
                    }
                }
                Value::Array(items) => {
                    let mut resolved_items = Vec::new();
                    for item in items.iter().take(MAX_EXPAND_ITEMS_PER_FIELD) {
                        let Some(target_id) = item.as_str() else {
                            continue;
                        };
                        if let Some((mut target, is_media)) = resolve_single_expanded_target(
                            state, field_def, target_id, locale, visited,
                        )
                        .await
                        {
                            if !nested_specs.is_empty() && !is_media {
                                let mut next_visited = visited.clone();
                                next_visited.insert(target.id.clone());
                                expand_rest_record_depth(
                                    state,
                                    &mut target,
                                    locale,
                                    &nested_specs,
                                    &next_visited,
                                    depth + 1,
                                )
                                .await;
                            }
                            resolved_items.push(expanded_record_to_value(target, is_media));
                        }
                    }
                    record
                        .expanded
                        .insert(field_name.to_string(), Value::Array(resolved_items));
                }
                _ => {}
            }
        }
    })
}
