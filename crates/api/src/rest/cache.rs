//! Public REST cache headers, ETags and conditional responses.

use super::*;

pub(super) const DEFAULT_PUBLIC_CACHE_MAX_AGE: u64 = 60;

pub(super) const MAX_PUBLIC_CACHE_MAX_AGE: u64 = 86_400;

pub(super) fn public_cache_max_age(state: &AppState, record_type: Option<&str>) -> u64 {
    if let Some(type_key) = record_type {
        if let Some(seconds) = state
            .content_registry
            .get_type(type_key)
            .and_then(|def| def.constants.get("cache_seconds"))
            .and_then(Value::as_u64)
        {
            return seconds.min(MAX_PUBLIC_CACHE_MAX_AGE);
        }
    }
    std::env::var("PUBLIC_CACHE_MAX_AGE")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|secs| secs.min(MAX_PUBLIC_CACHE_MAX_AGE))
        .unwrap_or(DEFAULT_PUBLIC_CACHE_MAX_AGE)
}

pub(super) fn public_cache_control(state: &AppState, record_type: Option<&str>) -> HeaderValue {
    let max_age = public_cache_max_age(state, record_type);
    if max_age == 0 {
        HeaderValue::from_static("public, no-cache")
    } else {
        let swr = max_age.saturating_mul(5).min(MAX_PUBLIC_CACHE_MAX_AGE);
        HeaderValue::from_str(&format!(
            "public, max-age={max_age}, stale-while-revalidate={swr}"
        ))
        .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60"))
    }
}

/// RFC 9110 §13.1.2 weak comparison for `If-None-Match`.
pub(super) fn strip_weak_etag(tag: &str) -> &str {
    let t = tag.trim();
    t.strip_prefix("W/")
        .or_else(|| t.strip_prefix("w/"))
        .unwrap_or(t)
}

pub(super) fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let target = strip_weak_etag(etag);
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        value.to_str().ok().is_some_and(|raw| {
            raw.split(',').any(|candidate| {
                let c = candidate.trim();
                c == "*" || strip_weak_etag(c) == target
            })
        })
    })
}

pub(super) async fn public_record_response(
    state: &AppState,
    headers: &HeaderMap,
    resolved: ResolvedRecord,
    format_param: Option<&str>,
    locale: Option<&str>,
    expand_param: Option<&str>,
) -> Response {
    let is_markdown = crate::llms::wants_markdown(headers, format_param);
    let etag = if is_markdown {
        format!("\"{}-md\"", resolved.record.revision)
    } else {
        format!("\"{}\"", resolved.record.revision)
    };
    let cache_control = public_cache_control(state, Some(&resolved.record.record_type));
    if if_none_match_matches(headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let h = response.headers_mut();
        h.insert(header::CACHE_CONTROL, cache_control);
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
        if let Ok(value) = HeaderValue::from_str(&etag) {
            h.insert(header::ETAG, value);
        }
        return response;
    }
    let mut response = if is_markdown {
        crate::llms::markdown_record_response(&state.content_registry, &resolved, true)
    } else {
        let mut rest_record = RestRecord::from(resolved);
        let expand_specs = parse_expand_param(expand_param);
        if !expand_specs.is_empty() {
            expand_rest_record(state, &mut rest_record, locale, &expand_specs).await;
        }
        (StatusCode::OK, Json(rest_record)).into_response()
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, cache_control);
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, value);
    }
    response
}
