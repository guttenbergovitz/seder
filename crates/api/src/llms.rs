//! LLM-friendly canonical delivery: `/llms.txt`, `/llms-full.txt`, and
//! deterministic Markdown + YAML frontmatter projections with provenance
//! (`revision`, `updated_at`, `locale`, `content_hash`) (ADR 0081 Pillar 1,
//! `seder-aze.62`).

use crate::admin::AppState;
use application::{ApplicationError, ContentService, RenderMode, ResolvedRecord};
use axum::{
    extract::Extension,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use schema::{rich_text::Resolver, Field, Registry, MEDIA_TYPE};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

pub fn router() -> Router {
    Router::new()
        .route("/llms.txt", get(llms_index))
        .route("/llms-full.txt", get(llms_full))
}

/// Returns `true` when the caller explicitly requests Markdown via
/// `?format=markdown|md` or an `Accept: text/markdown` header.
pub fn wants_markdown(headers: &HeaderMap, format_param: Option<&str>) -> bool {
    if let Some(fmt) = format_param.map(str::trim) {
        if fmt.eq_ignore_ascii_case("markdown") || fmt.eq_ignore_ascii_case("md") {
            return true;
        }
        if fmt.eq_ignore_ascii_case("json") {
            return false;
        }
    }
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let mut md_q: Option<f32> = None;
    let mut json_q: Option<f32> = None;
    for part in accept.split(',') {
        let mut segs = part.split(';').map(str::trim);
        let Some(media) = segs.next() else {
            continue;
        };
        let q = segs
            .find_map(|s| s.strip_prefix("q=").and_then(|v| v.parse::<f32>().ok()))
            .unwrap_or(1.0);
        if media.eq_ignore_ascii_case("text/markdown") {
            md_q = Some(md_q.map_or(q, |prev| prev.max(q)));
        } else if media.eq_ignore_ascii_case("application/json") {
            json_q = Some(json_q.map_or(q, |prev| prev.max(q)));
        }
    }
    match (md_q, json_q) {
        (Some(mq), Some(jq)) => mq >= jq && mq > 0.0,
        (Some(mq), None) => mq > 0.0,
        _ => false,
    }
}

/// SHA-256 hex digest of a canonical Markdown body for provenance verification.
pub fn content_hash(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let mut hex = String::with_capacity(7 + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Renders one resolved record as deterministic Markdown with YAML frontmatter
/// containing provenance (`id`, `type`, `slug`, `title`, `locale`, `revision`,
/// `updated_at`, `published_at`, `content_hash`) and scalar metadata.
///
/// Only published images and record cards are included, also when the record is a draft.
///
/// # Errors
///
/// Returns an error if the referenced media cannot be read.
pub async fn render_record_markdown(
    service: &ContentService,
    registry: &Registry,
    resolved: &ResolvedRecord,
) -> Result<(String, String), ApplicationError> {
    let record = &resolved.record;
    let def = registry.get_type(&record.record_type);
    let title = def
        .and_then(|d| schema::label::record_label(d, &record.data))
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| record.id.clone());
    let slug = record
        .data
        .get("slug")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());

    let assets = service
        .referenced_media_batch(
            &[(record.record_type.clone(), record.data.clone())],
            RenderMode::Published,
        )
        .await?
        .pop()
        .unwrap_or_default();
    let images = |id: &str| assets.get(id).and_then(application::media::image_source);
    let locale = resolved
        .requested_locale
        .as_deref()
        .or(resolved.resolved_locale.as_deref());
    let labels = service.card_labels(&record.data, locale).await?;
    let resolve = Resolver {
        image: &images,
        record: &|id| labels.get(id).cloned(),
    };
    let body = render_record_body(def, &title, &record.data, resolve);
    let hash = content_hash(&body);

    let mut fm = Map::new();
    fm.insert("id".into(), Value::String(record.id.clone()));
    fm.insert("type".into(), Value::String(record.record_type.clone()));
    if let Some(slug) = slug {
        fm.insert("slug".into(), Value::String(slug.to_string()));
    }
    fm.insert("title".into(), Value::String(title));
    if let Some(loc) = resolved
        .resolved_locale
        .as_deref()
        .or(resolved.requested_locale.as_deref())
        .filter(|l| !l.trim().is_empty())
    {
        fm.insert("locale".into(), Value::String(loc.to_string()));
    }
    fm.insert("revision".into(), Value::from(record.revision));
    fm.insert(
        "updated_at".into(),
        Value::String(record.updated_at.clone()),
    );
    fm.insert("content_hash".into(), Value::String(hash.clone()));

    if let (Some(def), Some(obj)) = (def, record.data.as_object()) {
        for (key, field) in &def.fields {
            if matches!(key.as_str(), "title" | "slug") {
                continue;
            }
            let Some(val) = obj.get(key) else {
                continue;
            };
            if val.is_null() {
                continue;
            }
            match field {
                Field::Richtext { .. }
                | Field::Table(_)
                | Field::Menu(_)
                | Field::Block { .. }
                | Field::Collection { .. } => {}
                _ => {
                    fm.insert(key.clone(), val.clone());
                }
            }
        }
    }

    let yaml = serde_saphyr::to_string(&Value::Object(fm)).unwrap_or_default();
    let doc = format!("---\n{yaml}---\n\n{body}\n");
    Ok((doc, hash))
}

fn render_record_body(
    def: Option<&schema::RecordType>,
    title: &str,
    data: &Value,
    resolve: Resolver<'_>,
) -> String {
    let mut sections = vec![format!("# {title}")];
    let Some(obj) = data.as_object() else {
        return sections.join("\n\n");
    };
    if let Some(summary) = obj
        .get("summary")
        .or_else(|| obj.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(summary.to_string());
    }
    let Some(def) = def else {
        return sections.join("\n\n");
    };
    for (key, field) in &def.fields {
        let Some(val) = obj.get(key) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        match field {
            Field::Richtext { .. } => {
                let md = schema::rich_text::render_markdown(val, resolve);
                if !md.is_empty() {
                    sections.push(md);
                }
            }
            Field::Table(_) => {
                let md = schema::rich_text::render_markdown(val, resolve);
                if !md.is_empty() {
                    sections.push(format!("## {}\n\n{md}", human_heading(key)));
                }
            }
            Field::Block { .. } => {
                if let Some(blocks) = val.as_array() {
                    for block in blocks {
                        let b_data = block.get("data").unwrap_or(block);
                        render_nested_block(b_data, &mut sections, resolve);
                    }
                }
            }
            Field::Collection { .. } => {
                if let Some(items) = val.as_array() {
                    if !items.is_empty() {
                        let mut lines = Vec::new();
                        for item in items {
                            if let Some(map) = item.as_object() {
                                let summary = map
                                    .iter()
                                    .filter_map(|(k, v)| match v {
                                        Value::String(s) if !s.trim().is_empty() => {
                                            Some(format!("**{k}:** {}", s.trim()))
                                        }
                                        Value::Number(n) => Some(format!("**{k}:** {n}")),
                                        Value::Bool(b) => Some(format!("**{k}:** {b}")),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                if !summary.is_empty() {
                                    lines.push(format!("- {summary}"));
                                }
                            }
                        }
                        if !lines.is_empty() {
                            sections.push(format!(
                                "## {}\n\n{}",
                                human_heading(key),
                                lines.join("\n")
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    sections.join("\n\n")
}

fn render_nested_block(value: &Value, sections: &mut Vec<String>, resolve: Resolver<'_>) {
    let Some(map) = value.as_object() else {
        return;
    };
    if let Some(heading) = map
        .get("heading")
        .or_else(|| map.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(format!("## {heading}"));
    }
    for (k, v) in map {
        if matches!(k.as_str(), "heading" | "title") {
            continue;
        }
        if v.get("type").and_then(Value::as_str) == Some("doc") {
            let md = schema::rich_text::render_markdown(v, resolve);
            if !md.is_empty() {
                sections.push(md);
            }
        } else if let Some(text) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            sections.push(text.to_string());
        }
    }
}

fn human_heading(key: &str) -> String {
    let spaced = key.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => spaced,
    }
}

/// Builds a Markdown HTTP response with provenance headers (`X-Seder-Revision`,
/// `X-Seder-Content-Hash`, `Vary: Accept`).
pub async fn markdown_record_response(
    state: &AppState,
    resolved: &ResolvedRecord,
    is_public: bool,
) -> Response {
    let rendered = render_record_markdown(&state.service, &state.content_registry, resolved).await;
    let (doc, hash) = match rendered {
        Ok(rendered) => rendered,
        Err(error) => {
            tracing::error!(record_id = %resolved.record.id, error = %error, "Markdown response failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.").into_response();
        }
    };
    let mut response = (StatusCode::OK, doc).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/markdown; charset=utf-8"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Accept"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if is_public {
            "public, max-age=60"
        } else {
            "private, no-store"
        }),
    );
    if let Ok(rev) = HeaderValue::from_str(&resolved.record.revision.to_string()) {
        headers.insert("x-seder-revision", rev);
    }
    if let Ok(h) = HeaderValue::from_str(&hash) {
        headers.insert("x-seder-content-hash", h);
    }
    response
}

/// Builds the canonical `/llms.txt` index of all published content types.
pub async fn build_llms_index(state: &AppState) -> Result<String, String> {
    let mut out = String::from(
        "# Seder CMS\n\n> Canonical published content index for AI agents and LLM consumers.\n\n",
    );
    out.push_str("## Discovery\n\n");
    out.push_str("- [Full Markdown corpus](/llms-full.txt): All published records rendered as Markdown with YAML frontmatter and SHA-256 content hashes.\n");
    out.push_str("- [REST API](/api/v1): Pass `Accept: text/markdown` or `?format=markdown` on any record endpoint for token-efficient Markdown output.\n");
    out.push_str("- [MCP endpoint](/mcp): Streamable HTTP JSON-RPC 2.0 server exposing schema, search, dry-run validation, and `seder://content/{type}/{slug}` resources.\n");

    for (key, def) in state.content_registry.all_types() {
        if key == MEDIA_TYPE {
            continue;
        }
        let records = state
            .service
            .all_published(key)
            .await
            .map_err(|error| format!("failed to read published '{key}' records: {error}"))?
            .into_iter()
            .map(|r| state.service.public_resolved_view(r))
            .collect::<Vec<_>>();
        if records.is_empty() {
            continue;
        }
        let _ = write!(out, "\n## {}\n\n", def.name);
        for resolved in &records {
            let record = &resolved.record;
            let title = schema::label::record_label(def, &record.data)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| record.id.clone());
            let path = match record
                .data
                .get("slug")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                Some(slug) => format!("/api/v1/content/{key}/by-slug/{slug}?format=markdown"),
                None => format!("/api/v1/content/{key}/{}?format=markdown", record.id),
            };
            let excerpt = record
                .data
                .get("summary")
                .or_else(|| record.data.get("description"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match excerpt {
                Some(desc) => {
                    let _ = writeln!(out, "- [{title}]({path}): {desc}");
                }
                None => {
                    let _ = writeln!(out, "- [{title}]({path})");
                }
            }
        }
    }
    Ok(out)
}

async fn llms_index(Extension(state): Extension<AppState>) -> Response {
    match build_llms_index(&state).await {
        Ok(body) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
                (header::CACHE_CONTROL, "public, max-age=300"),
            ],
            body,
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "llms.txt index generation failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.").into_response()
        }
    }
}

async fn llms_full(Extension(state): Extension<AppState>) -> Response {
    let mut docs = Vec::new();
    for (key, _) in state.content_registry.all_types() {
        if key == MEDIA_TYPE {
            continue;
        }
        let records = match state.service.all_published(key).await {
            Ok(list) => list
                .into_iter()
                .map(|r| state.service.public_resolved_view(r))
                .collect::<Vec<_>>(),
            Err(error) => {
                tracing::error!(record_type = %key, error = %error, "llms-full.txt failed to read published records");
                return (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.")
                    .into_response();
            }
        };
        for resolved in &records {
            match render_record_markdown(&state.service, &state.content_registry, resolved).await {
                Ok((doc, _)) => docs.push(doc),
                Err(error) => {
                    tracing::error!(record_type = %key, error = %error, "llms-full.txt failed to read media");
                    return (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.")
                        .into_response();
                }
            }
        }
    }
    let body = if docs.is_empty() {
        "# Seder CMS\n\nNo published records yet.\n".to_string()
    } else {
        docs.join("\n")
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{admin, auth, build_schema};
    use application::{Role, User};
    use axum::{body::Body, http::Request};
    use serde_json::json;
    use std::{path::PathBuf, sync::Arc};
    use storage::{sqlite::SqliteRepository, Repository};
    use tower::ServiceExt;

    #[test]
    fn content_negotiation_respects_format_and_accept_header() {
        let mut h = HeaderMap::new();
        assert!(!wants_markdown(&h, None));
        assert!(wants_markdown(&h, Some("markdown")));
        assert!(wants_markdown(&h, Some("md")));
        h.insert(header::ACCEPT, HeaderValue::from_static("text/markdown"));
        assert!(wants_markdown(&h, None));
        assert!(!wants_markdown(&h, Some("json")));
        h.insert(
            header::ACCEPT,
            HeaderValue::from_static("application/json, text/markdown;q=0.5"),
        );
        assert!(!wants_markdown(&h, None));
        h.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/markdown;q=0.9, application/json;q=0.5"),
        );
        assert!(wants_markdown(&h, None));
    }

    #[tokio::test]
    async fn llms_txt_markdown_negotiation_and_mcp_resources_work_end_to_end() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      summary: {type: textarea}
      body: {type: richtext}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let media_dir = std::env::temp_dir().join(format!("seder-llms-{}", std::process::id()));
        let service = Arc::new(
            ContentService::new(Arc::clone(&registry), Arc::clone(&repo))
                .with_media_store(application::media::MediaStore::new(&media_dir, 1024)),
        );
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let shown = service.upload_media("shown.png", png).await.unwrap();
        let hidden = service.upload_media("hidden.png", png).await.unwrap();
        let graphql = build_schema(Arc::clone(&registry), Arc::clone(&service));
        let state = admin::AppState::new(
            Arc::clone(&service),
            registry,
            graphql,
            None,
            None,
            PathBuf::from("themes/default/templates/record.html"),
            false,
        );
        let runtime = Arc::new(admin::settings::Runtime::new(state.clone(), None));
        let app = admin::router(state, runtime, false);

        repo.create_user(&User {
            email: None,
            id: "u-admin".into(),
            username: "admin".into(),
            password_hash: "hash".into(),
            role: Role::Admin,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-admin", "agent", None, None)
            .await
            .unwrap();

        let created = service
            .create_draft(
                "articles",
                json!({
                    "title": "Hello LLM",
                    "slug": "hello-llm",
                    "summary": "A concise guide for agents.",
                    "body": {
                        "type": "doc",
                        "content": [
                            {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Overview"}]},
                            {"type": "paragraph", "content": [
                                {"type": "text", "text": "Read the "},
                                {"type": "text", "text": "canonical", "marks": [{"type": "bold"}]},
                                {"type": "text", "text": " source."}
                            ]},
                            {"type": "image", "attrs": {"media": shown.id, "alt": "Pier"}},
                            {"type": "image", "attrs": {"media": hidden.id, "alt": "Secret"}}
                        ]
                    }
                }),
            )
            .await
            .unwrap();
        service.publish(&created.id).await.unwrap();
        // Publishing the article also publishes its images; withdraw one again.
        service.unpublish(&hidden.id).await.unwrap();

        // 1. /llms.txt lists the published article.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/llms.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "text/markdown; charset=utf-8"
        );
        let index_md = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(index_md.contains("## Articles"));
        assert!(index_md.contains("[Hello LLM](/api/v1/content/articles/by-slug/hello-llm?format=markdown): A concise guide for agents."));

        // 2. /llms-full.txt contains full Markdown + provenance frontmatter.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/llms-full.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let full_md = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(full_md.contains("content_hash: sha256:"));
        assert!(full_md.contains("## Overview"));
        assert!(full_md.contains("Read the **canonical** source."));
        // The published image keeps its delivery address; the unpublished one stays private.
        let image = format!("![Pier](/media/{}/original.png)", shown.id);
        assert!(full_md.contains(&image), "{full_md}");
        assert!(!full_md.contains("Secret"), "{full_md}");

        // 3. REST Accept: text/markdown returns Markdown with provenance headers.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/content/articles/by-slug/hello-llm")
                    .header(header::ACCEPT, "text/markdown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "text/markdown; charset=utf-8"
        );
        assert_eq!(resp.headers()[header::VARY], "Accept");
        let hash_header = resp.headers()["x-seder-content-hash"]
            .to_str()
            .unwrap()
            .to_string();
        assert!(hash_header.starts_with("sha256:"));
        let rest_md = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(rest_md.contains(&hash_header));

        // 4. MCP resources/read on seder://content/articles/hello-llm matches hash.
        let mcp_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "resources/read",
            "params": { "uri": "seder://content/articles/hello-llm" }
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(mcp_req.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let item = &body["result"]["contents"][0];
        assert_eq!(item["mimeType"], "text/markdown");
        assert_eq!(item["_meta"]["content_hash"], hash_header);
        assert!(item["text"]
            .as_str()
            .unwrap()
            .contains("Read the **canonical** source."));
        let _ = std::fs::remove_dir_all(&media_dir);
    }
}
