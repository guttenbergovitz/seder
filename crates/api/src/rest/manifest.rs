//! Standalone JSON Schema 2020-12 (`/api/v1/schema.json`) and incremental SSG
//! content manifest (`/api/v1/manifest`) endpoints (ADR 0095).

use super::*;
use std::collections::BTreeSet;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestQuery {
    #[serde(rename = "type")]
    pub(super) record_type: Option<String>,
    pub(super) locale: Option<String>,
}

#[derive(Serialize)]
struct ManifestReference {
    #[serde(rename = "type")]
    record_type: String,
    id: String,
}

#[derive(Serialize)]
struct ManifestItem {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_locale: Option<String>,
    revision: i64,
    updated_at: String,
    content_hash: String,
    references: Vec<ManifestReference>,
}

/// Serves a standalone JSON Schema Draft 2020-12 document for the active content model
/// and forms with public cache headers and a strong body-hash `ETag` (`304 Not Modified`).
pub(super) async fn get_json_schema(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
) -> Response {
    let schema_doc = crate::codegen::generate_json_schema(&state.content_registry);
    let cache_control = public_cache_control(&state, None);
    let body = serde_json::to_vec(&schema_doc).unwrap_or_default();
    let etag = body_etag(&body);
    if if_none_match_matches(&headers, &etag) {
        return not_modified_response(cache_control, &etag);
    }
    let response = (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/schema+json"),
        )],
        body,
    )
        .into_response();
    with_cache_headers(response, cache_control, &etag)
}

/// Serves a deterministic manifest of all published records with `schema_version`,
/// per-record `content_hash`, `revision`, and outbound public `references` for
/// incremental static site builds (Hugo, Zola, Astro) (ADR 0095).
pub(super) async fn get_manifest(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Query(query): Query<ManifestQuery>,
) -> Response {
    let mut type_keys: Vec<String> = if let Some(ref requested) = query.record_type {
        if state.content_registry.get_type(requested).is_none() {
            return problem(
                StatusCode::NOT_FOUND,
                "Not found",
                format!("Unknown content type '{requested}'."),
                None,
            );
        }
        vec![requested.clone()]
    } else {
        state
            .content_registry
            .all_types()
            .map(|(key, _)| key.to_owned())
            .collect()
    };
    type_keys.sort();

    let schema_json = serde_json::to_vec(state.content_registry.as_ref()).unwrap_or_default();
    let schema_version = sha256_prefixed(&schema_json);

    let mut items: Vec<ManifestItem> = Vec::new();
    for type_key in &type_keys {
        let mut offset = 0usize;
        const PAGE: usize = 100;
        loop {
            let page = match state
                .service
                .query_published(
                    type_key,
                    PublishedQuery {
                        legacy_filter: None,
                        predicates: &[],
                        locale: query.locale.as_deref(),
                        references_id: None,
                        sort: None,
                        limit: PAGE,
                        offset,
                    },
                )
                .await
            {
                Ok(rows) => rows,
                Err(error) => return map_app_error(error),
            };
            let count = page.len();
            for resolved in page {
                let public = state.service.public_resolved_view(resolved);
                let record = &public.record;
                let slug = state
                    .content_registry
                    .get_type(&record.record_type)
                    .and_then(application::localisation::primary_slug_field)
                    .and_then(|field| record.data.get(field))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);

                // Deduplicated, sorted outbound public references (relations + media).
                let mut ref_set: BTreeSet<(String, String)> = BTreeSet::new();
                for reference in application::record_references(
                    &state.content_registry,
                    &record.record_type,
                    &record.data,
                ) {
                    ref_set.insert((reference.target_type, reference.target_id));
                }
                let references = ref_set
                    .into_iter()
                    .map(|(record_type, id)| ManifestReference { record_type, id })
                    .collect();

                let canonical = serde_json::to_vec(&json!({
                    "id": record.id,
                    "type": record.record_type,
                    "revision": record.revision,
                    "locale": record.locale,
                    "resolved_locale": public.resolved_locale,
                    "data": record.data,
                    "derived_fields": public.derived_fields,
                    "seo_overridden_fields": public.seo_overridden_fields,
                    "constants": public.constants,
                }))
                .unwrap_or_default();
                let content_hash = sha256_prefixed(&canonical);

                items.push(ManifestItem {
                    id: record.id.clone(),
                    record_type: record.record_type.clone(),
                    slug,
                    locale: record.locale.clone(),
                    resolved_locale: public.resolved_locale,
                    revision: record.revision,
                    updated_at: record.updated_at.clone(),
                    content_hash,
                    references,
                });
            }
            if count < PAGE {
                break;
            }
            offset += PAGE;
        }
    }

    items.sort_by(|a, b| {
        a.record_type
            .cmp(&b.record_type)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.resolved_locale.cmp(&b.resolved_locale))
    });

    let cache_control = public_cache_control(&state, query.record_type.as_deref());
    let body = serde_json::to_vec(&json!({
        "schema_version": schema_version,
        "items": items,
    }))
    .unwrap_or_default();
    let etag = body_etag(&body);
    if if_none_match_matches(&headers, &etag) {
        return not_modified_response(cache_control, &etag);
    }
    let response = (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response();
    with_cache_headers(response, cache_control, &etag)
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
    let mut out = String::with_capacity(7 + digest.len() * 2);
    out.push_str("sha256:");
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
