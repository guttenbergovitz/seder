//! Bounded relation and media expansion for `?expand=`.

use super::{AppState, HeaderValue, ResolvedRecord, Response, RestRecord, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) const MAX_EXPAND_SPECS: usize = 16;

pub(super) const MAX_EXPAND_ITEMS_PER_FIELD: usize = 50;

/// Target resolves one request may perform, shared by every record the request returns.
pub(super) const MAX_EXPAND_RESOLVES: usize = 200;

#[derive(Debug, Clone)]
pub(super) struct ExpandSpec {
    pub(super) field: String,
    pub(super) nested: Option<String>,
}

/// Parses `?expand=`. A segment with more than two parts, or an empty part, is an error
/// (ADR 0082: depth at most 2).
pub(super) fn parse_expand_param(raw: Option<&str>) -> Result<Vec<ExpandSpec>, String> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut specs = Vec::new();
    for segment in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = segment.split('.').map(str::trim).collect();
        if parts.len() > 2 || parts.iter().any(|part| part.is_empty()) {
            return Err(format!(
                "expand '{segment}' must name a field or a field.nested pair (depth at most 2)."
            ));
        }
        specs.push(ExpandSpec {
            field: parts[0].to_string(),
            nested: parts.get(1).map(std::string::ToString::to_string),
        });
    }
    if specs.len() > MAX_EXPAND_SPECS {
        return Err(format!("expand accepts at most {MAX_EXPAND_SPECS} fields."));
    }
    Ok(specs)
}

/// Parses `?expand=` and checks each field against the schema, so an unknown or
/// non-expandable field is refused instead of being skipped silently.
pub(super) fn expand_specs_for(
    state: &AppState,
    record_type: &str,
    raw: Option<&str>,
) -> Result<Vec<ExpandSpec>, String> {
    let specs = parse_expand_param(raw)?;
    let Some(def) = state.content_registry.get_type(record_type) else {
        // Taxonomies and other non-collection routes have no relation fields to expand.
        return Ok(specs);
    };
    for spec in &specs {
        let field = def
            .fields
            .get(&spec.field)
            .ok_or_else(|| format!("unknown expand field '{}'.", spec.field))?;
        match (&spec.nested, field) {
            (
                None,
                schema::Field::Relation { .. }
                | schema::Field::Image(_)
                | schema::Field::File(_)
                | schema::Field::Richtext { .. }
                | schema::Field::Menu(_),
            ) => {}
            (None, _) => return Err(format!("field '{}' cannot be expanded.", spec.field)),
            (Some(nested), schema::Field::Relation { to, .. }) => {
                let target = state
                    .content_registry
                    .get_type(to)
                    .ok_or_else(|| format!("expand target type '{to}' is not declared."))?;
                if !target.fields.contains_key(nested) {
                    return Err(format!("unknown expand field '{}.{nested}'.", spec.field));
                }
            }
            (Some(_), _) => {
                return Err(format!(
                    "field '{}' cannot be expanded further.",
                    spec.field
                ));
            }
        }
    }
    Ok(specs)
}

/// Resolves that one request may perform. Shared by every record the request returns, so a
/// list cannot multiply the work by its page size.
pub(super) struct ExpandBudget {
    remaining: AtomicUsize,
    truncated: AtomicBool,
}

impl Default for ExpandBudget {
    fn default() -> Self {
        Self {
            remaining: AtomicUsize::new(MAX_EXPAND_RESOLVES),
            truncated: AtomicBool::new(false),
        }
    }
}

impl ExpandBudget {
    /// Takes one resolve. A refused take records that the response is incomplete.
    fn take(&self) -> bool {
        let mut left = self.remaining.load(Ordering::Relaxed);
        loop {
            if left == 0 {
                self.truncated.store(true, Ordering::Relaxed);
                return false;
            }
            match self.remaining.compare_exchange_weak(
                left,
                left - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => left = actual,
            }
        }
    }

    /// Adds `x-expand-truncated: true` when some expansions were skipped for the budget.
    pub(super) fn mark(&self, response: &mut Response) {
        if self.truncated.load(Ordering::Relaxed) {
            response.headers_mut().insert(
                axum::http::HeaderName::from_static("x-expand-truncated"),
                HeaderValue::from_static("true"),
            );
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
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
    budget: &ExpandBudget,
) {
    expand_rest_records_batch(state, std::slice::from_mut(record), locale, specs, budget).await;
}

/// Expands `?expand=` across a whole page of REST records in a constant number of storage
/// queries (at most one batch per expansion depth, `seder-4os.5`), preserving `ExpandBudget`
/// truncation and cycle protection.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn expand_rest_records_batch(
    state: &AppState,
    records: &mut [RestRecord],
    locale: Option<&str>,
    specs: &[ExpandSpec],
    budget: &ExpandBudget,
) {
    if records.is_empty() || specs.is_empty() {
        return;
    }

    let mut grouped: std::collections::BTreeMap<&str, Vec<String>> =
        std::collections::BTreeMap::new();
    for spec in specs {
        let entry = grouped.entry(spec.field.as_str()).or_default();
        if let Some(nested) = &spec.nested {
            if !entry.contains(nested) {
                entry.push(nested.clone());
            }
        }
    }

    // 1. Collect every depth-1 relation and media target ID across the entire page.
    let mut rel_ids_d1: Vec<String> = Vec::new();
    let mut media_ids_d1: Vec<String> = Vec::new();
    for record in records.iter() {
        let Some(def) = state.content_registry.get_type(&record.record_type) else {
            continue;
        };
        for field_name in grouped.keys() {
            let Some(field_def) = def.fields.get(*field_name) else {
                continue;
            };
            let Some(raw_val) = record.data.get(*field_name) else {
                continue;
            };
            let bucket = match field_def {
                schema::Field::Relation { .. } => &mut rel_ids_d1,
                schema::Field::Richtext { .. } => {
                    collect_target_ids(&card_ids(raw_val), &mut rel_ids_d1);
                    continue;
                }
                schema::Field::Menu(_) => {
                    let links = schema::menu::references(raw_val, "");
                    rel_ids_d1.extend(links.into_iter().map(|link| link.id));
                    continue;
                }
                schema::Field::Image(_) | schema::Field::File(_) => &mut media_ids_d1,
                _ => continue,
            };
            collect_target_ids(raw_val, bucket);
        }
    }
    let resolved_rel_d1 = state
        .service
        .public_record_views_localized_batch(&rel_ids_d1, locale)
        .await
        .unwrap_or_default();
    let resolved_media_d1 = state
        .service
        .public_record_views_localized_batch(&media_ids_d1, None)
        .await
        .unwrap_or_default();

    // 2. Collect every depth-2 target ID referenced by the resolved depth-1 relation targets.
    let has_nested = grouped.values().any(|nested| !nested.is_empty());
    let (resolved_rel_d2, resolved_media_d2) = if has_nested {
        let mut rel_ids_d2: Vec<String> = Vec::new();
        let mut media_ids_d2: Vec<String> = Vec::new();
        for record in records.iter() {
            let Some(def) = state.content_registry.get_type(&record.record_type) else {
                continue;
            };
            for (field_name, nested_fields) in &grouped {
                if nested_fields.is_empty() {
                    continue;
                }
                let Some(schema::Field::Relation { to, .. }) = def.fields.get(*field_name) else {
                    continue;
                };
                let Some(target_def) = state.content_registry.get_type(to) else {
                    continue;
                };
                let Some(raw_val) = record.data.get(*field_name) else {
                    continue;
                };
                let mut ids = Vec::new();
                collect_target_ids(raw_val, &mut ids);
                for target_id in ids {
                    let Some(resolved) = resolved_rel_d1.get(&target_id) else {
                        continue;
                    };
                    if resolved.record.record_type != *to {
                        continue;
                    }
                    for nested_field in nested_fields {
                        let Some(nested_def) = target_def.fields.get(nested_field) else {
                            continue;
                        };
                        let Some(nested_val) = resolved.record.data.get(nested_field) else {
                            continue;
                        };
                        let bucket = match nested_def {
                            schema::Field::Relation { .. } => &mut rel_ids_d2,
                            schema::Field::Image(_) | schema::Field::File(_) => &mut media_ids_d2,
                            _ => continue,
                        };
                        collect_target_ids(nested_val, bucket);
                    }
                }
            }
        }
        let r2 = state
            .service
            .public_record_views_localized_batch(&rel_ids_d2, locale)
            .await
            .unwrap_or_default();
        let m2 = state
            .service
            .public_record_views_localized_batch(&media_ids_d2, None)
            .await
            .unwrap_or_default();
        (r2, m2)
    } else {
        (HashMap::new(), HashMap::new())
    };

    // 3. Assemble `_expanded` purely in memory, enforcing cycle protection and `ExpandBudget`.
    for record in records.iter_mut() {
        let Some(def) = state.content_registry.get_type(&record.record_type) else {
            continue;
        };
        let mut visited = std::collections::HashSet::new();
        visited.insert(record.id.clone());

        for (field_name, nested_fields) in &grouped {
            let Some(field_def) = def.fields.get(*field_name) else {
                continue;
            };
            let Some(raw_val) = record.data.get(*field_name) else {
                continue;
            };
            if matches!(field_def, schema::Field::Menu(_)) {
                let find = |record_type: &str, id: &str| {
                    let found = budget.take().then(|| resolved_rel_d1.get(id)).flatten()?;
                    (found.record.record_type == record_type)
                        .then(|| state.service.menu_target(&found.record))
                };
                let locales = state.content_registry.locales.as_ref();
                let menu = schema::menu::resolve(raw_val, locale, locales, &find);
                record
                    .expanded
                    .insert((*field_name).to_string(), Value::Array(menu));
                continue;
            }
            let raw_val = if matches!(field_def, schema::Field::Richtext { .. }) {
                card_ids(raw_val)
            } else {
                raw_val.clone()
            };
            match raw_val {
                Value::String(target_id) => {
                    if let Some((mut target, is_media)) = lookup_expanded_target(
                        field_def,
                        &target_id,
                        &visited,
                        budget,
                        &resolved_rel_d1,
                        &resolved_media_d1,
                    ) {
                        if !nested_fields.is_empty() && !is_media {
                            let mut next_visited = visited.clone();
                            next_visited.insert(target.id.clone());
                            hydrate_nested(
                                state,
                                &mut target,
                                nested_fields,
                                &next_visited,
                                budget,
                                &resolved_rel_d2,
                                &resolved_media_d2,
                            );
                        }
                        record.expanded.insert(
                            (*field_name).to_string(),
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
                        if let Some((mut target, is_media)) = lookup_expanded_target(
                            field_def,
                            target_id,
                            &visited,
                            budget,
                            &resolved_rel_d1,
                            &resolved_media_d1,
                        ) {
                            if !nested_fields.is_empty() && !is_media {
                                let mut next_visited = visited.clone();
                                next_visited.insert(target.id.clone());
                                hydrate_nested(
                                    state,
                                    &mut target,
                                    nested_fields,
                                    &next_visited,
                                    budget,
                                    &resolved_rel_d2,
                                    &resolved_media_d2,
                                );
                            }
                            resolved_items.push(expanded_record_to_value(target, is_media));
                        }
                    }
                    record
                        .expanded
                        .insert((*field_name).to_string(), Value::Array(resolved_items));
                }
                _ => {}
            }
        }
    }
}

/// IDs of the records placed as cards in a rich text document, each once (ADR 0103).
fn card_ids(document: &Value) -> Value {
    let mut seen = std::collections::HashSet::new();
    schema::rich_text::record_cards(document, "")
        .into_iter()
        .filter(|card| seen.insert(card.id.clone()))
        .map(|card| Value::String(card.id))
        .collect()
}

fn collect_target_ids(raw_val: &Value, out: &mut Vec<String>) {
    match raw_val {
        Value::String(id) => out.push(id.clone()),
        Value::Array(items) => {
            for item in items.iter().take(MAX_EXPAND_ITEMS_PER_FIELD) {
                if let Some(id) = item.as_str() {
                    out.push(id.to_owned());
                }
            }
        }
        _ => {}
    }
}

fn lookup_expanded_target(
    field_def: &schema::Field,
    target_id: &str,
    visited: &std::collections::HashSet<String>,
    budget: &ExpandBudget,
    relations: &HashMap<String, ResolvedRecord>,
    media: &HashMap<String, ResolvedRecord>,
) -> Option<(RestRecord, bool)> {
    if visited.contains(target_id) || !budget.take() {
        return None;
    }
    match field_def {
        schema::Field::Relation { to, .. } => {
            let resolved = relations.get(target_id)?;
            if resolved.record.record_type != *to {
                return None;
            }
            Some((RestRecord::from(resolved.clone()), false))
        }
        schema::Field::Richtext { records, .. } => {
            let resolved = relations.get(target_id)?;
            records
                .contains(&resolved.record.record_type)
                .then(|| (RestRecord::from(resolved.clone()), false))
        }
        schema::Field::Image(_) | schema::Field::File(_) => {
            let resolved = media.get(target_id)?;
            if resolved.record.record_type != schema::MEDIA_TYPE {
                return None;
            }
            Some((RestRecord::from(resolved.clone()), true))
        }
        _ => None,
    }
}

fn hydrate_nested(
    state: &AppState,
    target: &mut RestRecord,
    nested_fields: &[String],
    visited: &std::collections::HashSet<String>,
    budget: &ExpandBudget,
    relations_d2: &HashMap<String, ResolvedRecord>,
    media_d2: &HashMap<String, ResolvedRecord>,
) {
    let Some(def) = state.content_registry.get_type(&target.record_type) else {
        return;
    };
    for nested_field in nested_fields {
        let Some(field_def) = def.fields.get(nested_field) else {
            continue;
        };
        let Some(raw_val) = target.data.get(nested_field).cloned() else {
            continue;
        };
        match raw_val {
            Value::String(id) => {
                if let Some((nested_target, is_media)) =
                    lookup_expanded_target(field_def, &id, visited, budget, relations_d2, media_d2)
                {
                    target.expanded.insert(
                        nested_field.clone(),
                        expanded_record_to_value(nested_target, is_media),
                    );
                }
            }
            Value::Array(items) => {
                let mut resolved_items = Vec::new();
                for item in items.iter().take(MAX_EXPAND_ITEMS_PER_FIELD) {
                    let Some(id) = item.as_str() else {
                        continue;
                    };
                    if let Some((nested_target, is_media)) = lookup_expanded_target(
                        field_def,
                        id,
                        visited,
                        budget,
                        relations_d2,
                        media_d2,
                    ) {
                        resolved_items.push(expanded_record_to_value(nested_target, is_media));
                    }
                }
                target
                    .expanded
                    .insert(nested_field.clone(), Value::Array(resolved_items));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse};

    #[test]
    fn expand_grammar_refuses_depth_three_and_empty_parts() {
        assert!(parse_expand_param(Some("author.books")).is_ok());
        assert!(parse_expand_param(Some("author.books.cover")).is_err());
        assert!(parse_expand_param(Some("author..books")).is_err());
        assert!(parse_expand_param(Some("author.")).is_err());
        assert_eq!(parse_expand_param(None).unwrap().len(), 0);
    }

    #[test]
    fn budget_caps_resolves_and_reports_truncation() {
        let budget = ExpandBudget::default();
        for _ in 0..MAX_EXPAND_RESOLVES {
            assert!(budget.take());
        }
        assert!(!budget.truncated.load(Ordering::Relaxed));
        assert!(!budget.take());
        assert!(budget.truncated.load(Ordering::Relaxed));
        let mut response = StatusCode::OK.into_response();
        budget.mark(&mut response);
        assert_eq!(response.headers()["x-expand-truncated"], "true");
    }
}
