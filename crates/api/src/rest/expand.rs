//! Bounded relation and media expansion for `?expand=`.

use super::*;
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
            nested: parts.get(1).map(|part| part.to_string()),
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
                schema::Field::Relation { .. } | schema::Field::Image(_) | schema::Field::File(_),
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

pub(super) async fn resolve_single_expanded_target(
    state: &AppState,
    field_def: &schema::Field,
    target_id: &str,
    locale: Option<&str>,
    visited: &std::collections::HashSet<String>,
    budget: &ExpandBudget,
) -> Option<(RestRecord, bool)> {
    if visited.contains(target_id) || !budget.take() {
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
    budget: &ExpandBudget,
) {
    let mut visited = std::collections::HashSet::new();
    visited.insert(record.id.clone());
    expand_rest_record_depth(state, record, locale, specs, &visited, 0, budget).await;
}

pub(super) fn expand_rest_record_depth<'a>(
    state: &'a AppState,
    record: &'a mut RestRecord,
    locale: Option<&'a str>,
    specs: &'a [ExpandSpec],
    visited: &'a std::collections::HashSet<String>,
    depth: usize,
    budget: &'a ExpandBudget,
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
                        state, field_def, &target_id, locale, visited, budget,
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
                                budget,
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
                            state, field_def, target_id, locale, visited, budget,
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
                                    budget,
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

#[cfg(test)]
mod tests {
    use super::*;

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
