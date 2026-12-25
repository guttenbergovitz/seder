//! Public REST cache headers, `ETags` and conditional responses.

use super::{
    expand_rest_record, expand_specs_for, header, problem, serialize_json_vec, AppState,
    ExpandBudget, HeaderMap, HeaderValue, IntoResponse, Json, ResolvedRecord, Response, RestRecord,
    StatusCode, Value,
};
use std::fmt::Write as _;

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
        .map_or(DEFAULT_PUBLIC_CACHE_MAX_AGE, |secs| {
            secs.min(MAX_PUBLIC_CACHE_MAX_AGE)
        })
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
        value.to_str().is_ok_and(|raw| {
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
    if is_markdown && expand_param.is_some_and(|raw| !raw.trim().is_empty()) {
        return problem(
            StatusCode::BAD_REQUEST,
            "Invalid expand",
            "expand is not supported with Markdown responses.",
            None,
        );
    }
    let cache_control = public_cache_control(state, Some(&resolved.record.record_type));
    let expand_specs = if is_markdown {
        Vec::new()
    } else {
        match expand_specs_for(state, &resolved.record.record_type, expand_param) {
            Ok(specs) => specs,
            Err(detail) => return problem(StatusCode::BAD_REQUEST, "Invalid expand", detail, None),
        }
    };

    if expand_specs.is_empty() {
        // The tag is a digest of the exact body. A revision alone is not enough: a
        // translation publish, a schema change or a hidden-field change alters the body
        // while the record's revision stays the same.
        let response = if is_markdown {
            crate::llms::markdown_record_response(&state.content_registry, &resolved, true)
        } else {
            (StatusCode::OK, Json(RestRecord::from(resolved))).into_response()
        };
        let (parts, body) = response.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let etag = body_etag(&bytes);
        if if_none_match_matches(headers, &etag) {
            return not_modified_response(cache_control, &etag);
        }
        return with_cache_headers(
            Response::from_parts(parts, axum::body::Body::from(bytes)),
            cache_control,
            &etag,
        );
    }

    // Expanded output depends on other records, which can change while this record's
    // revision stays the same. The tag therefore covers the exact body that is sent.
    let mut rest_record = RestRecord::from(resolved);
    let budget = ExpandBudget::default();
    expand_rest_record(state, &mut rest_record, locale, &expand_specs, &budget).await;
    let body = match serialize_json_vec(&rest_record) {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let etag = body_etag(&body);
    if if_none_match_matches(headers, &etag) {
        return not_modified_response(cache_control, &etag);
    }
    let mut response = (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response();
    budget.mark(&mut response);
    with_cache_headers(response, cache_control, &etag)
}

pub(super) fn not_modified_response(cache_control: HeaderValue, etag: &str) -> Response {
    with_cache_headers(
        StatusCode::NOT_MODIFIED.into_response(),
        cache_control,
        etag,
    )
}

pub(super) fn with_cache_headers(
    mut response: Response,
    cache_control: HeaderValue,
    etag: &str,
) -> Response {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, cache_control);
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    if let Ok(value) = HeaderValue::from_str(etag) {
        h.insert(header::ETAG, value);
    }
    response
}

/// A strong `ETag`: SHA-256 of the exact bytes sent.
pub(super) fn body_etag(body: &[u8]) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(body);
    format!(
        "\"{}\"",
        digest.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
    )
}
