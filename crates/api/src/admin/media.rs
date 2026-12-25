//! Media library upload and original delivery (ADR 0049).

use super::{
    actor_name, csrf_valid, editor_error_messages, editor_response, internal_error,
    ui::{button, escape_html, icon, ButtonVariant, Icon},
    AppState, AuthenticatedSession,
};
use application::{ApplicationError, MediaOriginalHandle};
use axum::{
    body::Body,
    extract::{Multipart, Path},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Json, Redirect, Response},
    Extension,
};
use serde_json::Value;
use std::fmt::Write as _;
use std::io::SeekFrom;
use storage::Record;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

/// Chunk size used when streaming media originals from disk.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Request body ceiling: the largest accepted file plus form overhead.
/// The configured media limit is checked again in the service.
pub(super) const MAX_REQUEST_BYTES: usize = 100 * 1024 * 1024 + 64 * 1024;

pub(super) fn upload_form(csrf: &str) -> String {
    format!(
        "<form class='media-upload' method='post' action='/admin/media/upload' enctype='multipart/form-data'><input type='hidden' name='csrf_token' value='{}'><label class='button button-primary'>{}<span>Upload file</span><input class='sr-only' type='file' name='file' required accept='image/jpeg,image/png,image/gif,image/webp,image/avif,image/svg+xml,application/pdf' data-media-file></label><noscript>{}</noscript></form>",
        escape_html(csrf),
        icon(Icon::Plus),
        button(ButtonVariant::Secondary, "Send", None, true, false),
    )
}

pub(super) fn dropzone_form(csrf: &str) -> String {
    format!(
        "<form class='media-upload' method='post' action='/admin/media/upload' enctype='multipart/form-data'><input type='hidden' name='csrf_token' value='{}'><label class='ui-dropzone' data-dropzone><strong>Drop a file here or click to upload</strong><small>JPEG, PNG, GIF, WebP, AVIF, SVG or PDF — uploaded files start as drafts.</small><input class='sr-only' type='file' name='file' required accept='image/jpeg,image/png,image/gif,image/webp,image/avif,image/svg+xml,application/pdf' data-dropzone-file></label><noscript>{}</noscript></form>",
        escape_html(csrf),
        button(ButtonVariant::Secondary, "Upload file", None, true, false),
    )
}

pub(super) fn card_meta(record: &Record) -> String {
    let mime = record.data["mime"].as_str().unwrap_or("file");
    let short_mime = mime
        .strip_prefix("image/")
        .or_else(|| mime.strip_prefix("application/"))
        .unwrap_or(mime)
        .to_uppercase();
    match record.data["bytes"].as_u64() {
        Some(bytes) => format!("{short_mime} · {}", human_bytes(bytes)),
        None => short_mime,
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) async fn upload(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let wants_json = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.contains("application/json"));
    // The media type's own create scope decides, so a custom role with that grant may upload.
    if !state
        .service
        .can_perform(
            schema::MEDIA_TYPE,
            &session.role,
            application::Action::Create,
        )
        .await
    {
        if wants_json {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Insufficient permissions to upload media." })),
            )
                .into_response();
        }
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut csrf = None;
    let mut kind = None;
    let mut folder: Option<String> = None;
    let mut file = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => {
                if wants_json {
                    return (
                        error.status(),
                        Json(serde_json::json!({ "error": error.body_text() })),
                    )
                        .into_response();
                }
                return (error.status(), error.body_text()).into_response();
            }
        };
        match field.name() {
            Some("csrf_token") => match field.text().await {
                Ok(text) => csrf = Some(text),
                Err(error) => return (error.status(), error.body_text()).into_response(),
            },
            Some("kind") => match field.text().await {
                Ok(text) => kind = Some(text),
                Err(error) => return (error.status(), error.body_text()).into_response(),
            },
            Some("folder") => match field.text().await {
                Ok(text) => folder = Some(text.trim().to_string()).filter(|text| !text.is_empty()),
                Err(error) => return (error.status(), error.body_text()).into_response(),
            },
            Some("file") => {
                let name = field.file_name().unwrap_or("upload").to_string();
                match field.bytes().await {
                    Ok(bytes) => file = Some((name, bytes)),
                    Err(error) => return (error.status(), error.body_text()).into_response(),
                }
            }
            _ => {}
        }
    }
    if !csrf.is_some_and(|csrf| csrf_valid(&csrf, &session.csrf_token)) {
        if wants_json {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Invalid CSRF token." })),
            )
                .into_response();
        }
        return StatusCode::FORBIDDEN.into_response();
    }
    let (name, bytes) = file.unwrap_or_default();
    match state
        .service
        .upload_media_checked(
            folder.as_deref(),
            &name,
            &bytes,
            kind.as_deref() == Some("image"),
        )
        .await
    {
        Ok(record) => {
            let mime = record
                .data
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if wants_json {
                let has_thumb = state
                    .service
                    .media_store()
                    .is_some_and(|store| store.preset_names().iter().any(|name| name == "thumb"));
                let thumb = if mime.starts_with("image/") {
                    if has_thumb && mime != "image/svg+xml" {
                        Some(format!("/admin/media/{}/thumb.webp", record.id))
                    } else {
                        Some(format!("/admin/media/{}/original", record.id))
                    }
                } else {
                    None
                };
                return (
                    StatusCode::CREATED,
                    Json(serde_json::json!({
                        "id": record.id,
                        "label": state.service.record_label(&record),
                        "mime_type": mime,
                        "thumbnail": thumb,
                        "preview_url": format!("/admin/media/{}/original", record.id),
                        "status": "draft",
                    })),
                )
                    .into_response();
            }
            Redirect::to(&format!(
                "/admin/records/{}/edit?notice=uploaded",
                record.id
            ))
            .into_response()
        }
        Err(error) => {
            let Some(messages) = editor_error_messages(&error) else {
                return internal_error(error);
            };
            let message = messages
                .iter()
                .map(|message| message.strip_prefix("file: ").unwrap_or(message))
                .collect::<Vec<_>>()
                .join(" ");
            if wants_json {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": message })),
                )
                    .into_response();
            }
            Redirect::to(&format!(
                "/admin/media?upload_error={}",
                percent_encode(&message)
            ))
            .into_response()
        }
    }
}

/// `/media/{id}/original.{ext}` or `/media/{id}/{preset}.{ext}` while the
/// record is published (ADR 0049, ADR 0052).
pub(super) async fn public_file(
    Extension(state): Extension<AppState>,
    Path((id, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    file_response(&state, &id, &file, true, &headers).await
}

/// The same files for editors, including drafts; `original` alone serves
/// the original in its stored format.
pub(super) async fn admin_file(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path((id, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    // Trashed media stay viewable here so the trash list can show thumbnails.
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => Some(record),
        Ok(None) => match state.service.read_trashed(&id).await {
            Ok(trashed) => trashed.map(|trashed| trashed.record),
            Err(error) => return internal_error(error),
        },
        Err(error) => return internal_error(error),
    };
    let Some(record) = record else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !super::records::record_is_readable(&state, &session, &record).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = file_response(&state, &id, &file, false, &headers).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

/// Replaces the file of a media item with one of the same type (ADR 0098).
pub(super) async fn replace(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> Response {
    let policy = state
        .service
        .resolve_policy(schema::MEDIA_TYPE, &session.role)
        .await;
    // Refused before the lookup, so a role without the grant cannot probe for records.
    if policy.scope_for(application::Action::Update) == application::AccessScope::None {
        return StatusCode::FORBIDDEN.into_response();
    }
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) if record.record_type == schema::MEDIA_TYPE => record,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    if !policy.allows_record(
        application::Action::Update,
        Some(&session.user_id),
        record.created_by.as_deref(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (mut csrf, mut revision, mut file) = (None, None, None);
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => return (error.status(), error.body_text()).into_response(),
        };
        let name = field.name().unwrap_or_default().to_string();
        let filename = field.file_name().unwrap_or("upload").to_string();
        let bytes = match field.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => return (error.status(), error.body_text()).into_response(),
        };
        let text = || String::from_utf8_lossy(&bytes).into_owned();
        match name.as_str() {
            "csrf_token" => csrf = Some(text()),
            "__expected_revision" => revision = text().parse().ok(),
            "file" => file = Some((filename, bytes)),
            _ => {}
        }
    }
    if !csrf.is_some_and(|csrf| csrf_valid(&csrf, &session.csrf_token)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (filename, bytes) = file.unwrap_or_default();
    let actor = actor_name(&state, &session).await;
    let audit = match state.service.build_audit_event(
        Some(&session.user_id),
        &actor,
        "update",
        schema::MEDIA_TYPE,
        &id,
        serde_json::json!({ "file": filename }),
    ) {
        Ok(event) => event,
        Err(error) => return internal_error(error),
    };
    match state
        .service
        .replace_media_file(&id, &filename, &bytes, revision, &audit)
        .await
    {
        Ok(_) => Redirect::to(&format!("/admin/records/{id}/edit?notice=saved")).into_response(),
        Err(error) => {
            let Some(messages) = editor_error_messages(&error) else {
                return internal_error(error);
            };
            editor_response(
                &state,
                schema::MEDIA_TYPE,
                Some(&record.data),
                Some(&id),
                &session.role,
                &session.csrf_token,
                &messages,
                Some(&session.user_id),
            )
            .await
        }
    }
}

async fn file_response(
    state: &AppState,
    id: &str,
    file: &str,
    published_only: bool,
    headers: &HeaderMap,
) -> Response {
    let (name, extension) = file.split_once('.').unwrap_or((file, ""));
    if name == "original" {
        // Editors may omit the extension; public paths must name the stored format.
        let file = (published_only || !extension.is_empty()).then_some(file);
        return original_response(state, id, file, published_only, headers).await;
    }
    match state
        .service
        .media_variant(id, name, extension, published_only, headers)
        .await
    {
        Ok(Some(response)) => response,
        Ok(None) | Err(ApplicationError::NotFound(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

async fn original_response(
    state: &AppState,
    id: &str,
    file: Option<&str>,
    published_only: bool,
    request_headers: &HeaderMap,
) -> Response {
    let original = match state
        .service
        .media_original_handle(id, published_only)
        .await
    {
        Ok(Some(original)) => original,
        Ok(None) | Err(ApplicationError::NotFound(_)) => {
            return StatusCode::NOT_FOUND.into_response()
        }
        Err(error) => return internal_error(error),
    };
    // The public path names the format, so a stale or guessed extension is not served.
    if file.is_some_and(|file| file != format!("original.{}", original.kind.extension)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    deliver(original, published_only, request_headers).await
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn deliver(
    original: MediaOriginalHandle,
    public: bool,
    request_headers: &HeaderMap,
) -> Response {
    let MediaOriginalHandle {
        path,
        size,
        etag,
        kind,
        filename,
    } = original;

    let cache_control = HeaderValue::from_static(if public {
        "public, max-age=3600"
    } else {
        "private, no-store"
    });
    let etag_header = HeaderValue::from_str(&etag).ok();

    // Check `If-None-Match` before opening or reading the file on disk.
    if if_none_match_matches(request_headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, cache_control);
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Some(value) = etag_header {
            headers.insert(header::ETAG, value);
        }
        return response;
    }

    let range_decision = request_headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(|spec| parse_byte_range(spec, size));

    let (status, range_slice) = match range_decision {
        Some(RangeDecision::Satisfiable { start, end }) => {
            (StatusCode::PARTIAL_CONTENT, Some((start, end)))
        }
        Some(RangeDecision::Unsatisfiable) => {
            let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            let headers = response.headers_mut();
            headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                headers.insert(header::CONTENT_RANGE, value);
            }
            if let Some(value) = etag_header {
                headers.insert(header::ETAG, value);
            }
            return response;
        }
        Some(RangeDecision::Ignore) | None => (StatusCode::OK, None),
    };

    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(error) => return internal_error(ApplicationError::Storage(error.into())),
    };

    let (body, content_length) = if let Some((start, end)) = range_slice {
        if let Err(error) = file.seek(SeekFrom::Start(start)).await {
            return internal_error(ApplicationError::Storage(error.into()));
        }
        let len = end - start + 1;
        let stream = ReaderStream::with_capacity(file.take(len), STREAM_CHUNK_BYTES);
        (Body::from_stream(stream), len)
    } else {
        let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_BYTES);
        (Body::from_stream(stream), size)
    };

    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind.mime));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(value) = HeaderValue::from_str(&content_length.to_string()) {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    if let Some((start, end)) = range_slice {
        if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
            headers.insert(header::CONTENT_RANGE, value);
        }
    }
    if let Some(value) = etag_header {
        headers.insert(header::ETAG, value);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // SVG can carry script, and documents can carry active content; sandboxing
    // keeps either from running in Seder's origin (ADR 0086).
    if kind.mime == "image/svg+xml" || !kind.mime.starts_with("image/") {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
        );
    }
    // ponytail: an hour of caching means unpublishing can take that long to
    // reach clients and CDNs; versioned URLs or purges are the upgrade.
    headers.insert(header::CACHE_CONTROL, cache_control);
    let ascii: String = filename
        .chars()
        .map(|character| {
            if character.is_ascii_graphic() && !matches!(character, '"' | '\\') || character == ' '
            {
                character
            } else {
                '_'
            }
        })
        .collect();
    // Images show in place; documents download, so a PDF or an Office file
    // never renders inside Seder's origin (ADR 0086).
    let disposition = if kind.mime.starts_with("image/") {
        "inline"
    } else {
        "attachment"
    };
    if let Ok(value) = HeaderValue::from_str(&format!(
        "{disposition}; filename=\"{ascii}\"; filename*=UTF-8''{}",
        percent_encode(&filename)
    )) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

#[derive(Debug, PartialEq, Eq)]
enum RangeDecision {
    Satisfiable { start: u64, end: u64 },
    Unsatisfiable,
    Ignore,
}

/// Parses a single HTTP `Range: bytes=...` header (RFC 9110 §14.1.2).
/// Multi-range specifications and unknown units fall back to serving `200 OK`.
fn parse_byte_range(header_value: &str, total_size: u64) -> RangeDecision {
    let trimmed = header_value.trim();
    let Some(unit_and_spec) = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
    else {
        return RangeDecision::Ignore;
    };
    // Multi-range requests are ignored per RFC 9110 §14.2 (return full 200).
    if unit_and_spec.contains(',') {
        return RangeDecision::Ignore;
    }
    let Some((start_str, end_str)) = unit_and_spec.trim().split_once('-') else {
        return RangeDecision::Unsatisfiable;
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();
    if total_size == 0 {
        return RangeDecision::Unsatisfiable;
    }
    if start_str.is_empty() {
        // Suffix byte range: `-<length>`
        let Ok(suffix) = end_str.parse::<u64>() else {
            return RangeDecision::Unsatisfiable;
        };
        if suffix == 0 {
            return RangeDecision::Unsatisfiable;
        }
        let start = total_size.saturating_sub(suffix);
        return RangeDecision::Satisfiable {
            start,
            end: total_size - 1,
        };
    }
    let Ok(start) = start_str.parse::<u64>() else {
        return RangeDecision::Unsatisfiable;
    };
    if start >= total_size {
        return RangeDecision::Unsatisfiable;
    }
    if end_str.is_empty() {
        return RangeDecision::Satisfiable {
            start,
            end: total_size - 1,
        };
    }
    let Ok(end) = end_str.parse::<u64>() else {
        return RangeDecision::Unsatisfiable;
    };
    if end < start {
        return RangeDecision::Unsatisfiable;
    }
    RangeDecision::Satisfiable {
        start,
        end: end.min(total_size - 1),
    }
}

/// Evaluates `If-None-Match` using RFC 9110 weak comparison.
fn if_none_match_matches(headers: &HeaderMap, current_etag: &str) -> bool {
    let current = current_etag.strip_prefix("W/").unwrap_or(current_etag);
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        let Ok(raw) = value.to_str() else {
            return false;
        };
        raw.split(',').any(|candidate| {
            let trimmed = candidate.trim();
            if trimmed == "*" {
                return true;
            }
            let normalized = trimmed.strip_prefix("W/").unwrap_or(trimmed);
            normalized == current
        })
    })
}

/// Path to a published original, as API clients and themes link to it.
pub(super) fn public_path(id: &str, data: &Value, public_base: Option<&str>) -> Option<String> {
    let kind = data["mime"]
        .as_str()
        .and_then(application::media::MediaKind::from_mime)?;
    // Documents use the public origin when one is configured (ADR 0086).
    let origin = public_base
        .filter(|_| !kind.mime.starts_with("image/"))
        .unwrap_or("");
    Some(format!("{origin}/media/{id}/original.{}", kind.extension))
}

/// List thumbnail; uses the `thumb` preset when it exists.
pub(super) fn thumbnail(record: &Record, has_thumb_preset: bool) -> String {
    let is_image = record.data["mime"]
        .as_str()
        .is_some_and(|mime| mime.starts_with("image/"));
    if is_image {
        format!(
            "<img class='media-thumb' src='/admin/media/{}/{}' alt='' loading='lazy'>",
            escape_html(&record.id),
            if has_thumb_preset && record.data["mime"] != "image/svg+xml" {
                "thumb.webp"
            } else {
                "original"
            }
        )
    } else {
        icon(Icon::File)
    }
}

/// The file panel of a media item. `replace` is the CSRF token and draft revision when the
/// viewer may replace the file.
pub(super) fn preview(
    id: &str,
    data: &Value,
    public_base: Option<&str>,
    replace: Option<(&str, Option<i64>)>,
) -> String {
    let id_html = escape_html(id);
    let text = |key: &str| data[key].as_str().map_or_default(escape_html);
    let is_image = data["mime"]
        .as_str()
        .is_some_and(|mime| mime.starts_with("image/"));
    let mut html = String::from("<section class='media-preview' aria-label='File'>");
    if is_image {
        let x = data["focal_x"].as_f64().unwrap_or(0.5);
        let y = data["focal_y"].as_f64().unwrap_or(0.5);
        let crop_rect = match (
            data["crop_x"].as_f64(),
            data["crop_y"].as_f64(),
            data["crop_w"].as_f64(),
            data["crop_h"].as_f64(),
        ) {
            (Some(cx), Some(cy), Some(cw), Some(ch)) if cw >= 0.01 && ch >= 0.01 => format!(
                "<span class='media-crop__rect' data-crop-rect style='left:{:.2}%;top:{:.2}%;width:{:.2}%;height:{:.2}%' aria-hidden='true'></span>",
                cx * 100.0,
                cy * 100.0,
                cw * 100.0,
                ch * 100.0
            ),
            _ => String::from("<span class='media-crop__rect' data-crop-rect hidden aria-hidden='true'></span>"),
        };
        let _ = write!(html, "<div class='media-preview__tools' role='group' aria-label='Image framing mode'><button class='button button-secondary' type='button' data-media-mode='focal' aria-pressed='true'>Focal point</button><button class='button button-secondary' type='button' data-media-mode='crop' aria-pressed='false'>Crop box</button><button class='button button-secondary' type='button' data-crop-reset>Reset crop</button></div><div class='media-preview__frame'><button class='media-focal' type='button' data-focal-picker data-mode='focal' aria-label='Set the focal point or drag a crop box'><img src='/admin/media/{id_html}/original' alt='{}' draggable='false'>{crop_rect}<span class='media-focal__marker' data-focal-marker style='left:{:.1}%;top:{:.1}%' aria-hidden='true'></span></button></div><p class='field-note' data-media-mode-hint>Click the image to set the focal point, or switch to Crop box to drag a non-destructive master crop.</p>",
            text("alt"),
            x * 100.0,
            y * 100.0
        );
    }
    let size = data["bytes"].as_u64().map_or_default(human_bytes);
    let dimensions = match (data["width"].as_u64(), data["height"].as_u64()) {
        (Some(width), Some(height)) => format!("<dt>Dimensions</dt><dd>{width} × {height} px</dd>"),
        _ => String::new(),
    };
    let link = public_path(id, data, public_base)
        .map_or_default(|path| format!("<dt>Public URL</dt><dd><a href='{0}' target='_blank' rel='noopener'><code>{0}</code></a></dd>", escape_html(&path)));
    let _ = write!(html, "<dl class='media-facts'><dt>File</dt><dd>{}</dd><dt>Type</dt><dd>{}</dd><dt>Size</dt><dd>{size}</dd>{dimensions}{link}</dl><p class='field-note'>The public URL works while this item is published.</p>",
        text("filename"),
        text("mime"),
    );
    if let Some((csrf, revision)) = replace {
        let revision = revision.map_or_else(String::new, |revision| {
            format!("<input type='hidden' name='__expected_revision' value='{revision}'>")
        });
        let _ = write!(html, "<form class='ui-stack media-preview__replace' method='post' action='/admin/media/{id_html}/replace' enctype='multipart/form-data'><input type='hidden' name='csrf_token' value='{}'>{revision}<label class='ui-stack'>Replacement file<input type='file' name='file' required accept='{}'></label><p class='field-note'>Same file type only. The public file changes when you publish; then check the focal point and crop. Save other edits first.</p><div><button class='button button-secondary' type='submit'>Replace file</button></div></form>",
            escape_html(csrf),
            text("mime"),
        );
    }
    html.push_str("</section>");
    html
}

fn human_bytes(bytes: u64) -> String {
    // Display only; precision loss above 2^53 bytes is irrelevant here.
    #[expect(clippy::cast_precision_loss, reason = "approximate value for display")]
    let value = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", value / 1024.0)
    } else {
        format!("{:.1} MiB", value / (1024.0 * 1024.0))
    }
}

pub(super) fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod public_path_tests {
    use serde_json::json;

    use super::public_path;

    #[test]
    fn documents_link_to_the_public_origin_and_images_stay_local() {
        let pdf = json!({"mime": "application/pdf"});
        let png = json!({"mime": "image/png"});
        let origin = Some("https://files.example.org");
        assert_eq!(
            public_path("abc", &pdf, origin).unwrap(),
            "https://files.example.org/media/abc/original.pdf"
        );
        assert_eq!(
            public_path("abc", &png, origin).unwrap(),
            "/media/abc/original.png"
        );
        assert_eq!(
            public_path("abc", &pdf, None).unwrap(),
            "/media/abc/original.pdf"
        );
    }

    #[test]
    fn byte_range_parser_handles_standard_suffix_and_invalid_ranges() {
        use super::{parse_byte_range, RangeDecision};

        assert_eq!(
            parse_byte_range("bytes=0-3", 10),
            RangeDecision::Satisfiable { start: 0, end: 3 }
        );
        assert_eq!(
            parse_byte_range("bytes=5-999", 10),
            RangeDecision::Satisfiable { start: 5, end: 9 }
        );
        assert_eq!(
            parse_byte_range("bytes=6-", 10),
            RangeDecision::Satisfiable { start: 6, end: 9 }
        );
        assert_eq!(
            parse_byte_range("bytes=-4", 10),
            RangeDecision::Satisfiable { start: 6, end: 9 }
        );
        assert_eq!(
            parse_byte_range("bytes=-40", 10),
            RangeDecision::Satisfiable { start: 0, end: 9 }
        );
        assert_eq!(
            parse_byte_range("bytes=10-12", 10),
            RangeDecision::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range("bytes=5-3", 10),
            RangeDecision::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range("bytes=-0", 10),
            RangeDecision::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range("bytes=0-0", 0),
            RangeDecision::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range("bytes=0-1, 2-3", 10),
            RangeDecision::Ignore
        );
        assert_eq!(parse_byte_range("items=0-5", 10), RangeDecision::Ignore);
    }

    #[tokio::test]
    async fn deliver_streams_ranges_and_short_circuits_not_modified() {
        use application::{media::MediaKind, MediaOriginalHandle};
        use axum::body::to_bytes;
        use axum::http::{header, HeaderMap, HeaderValue, StatusCode};

        let dir = std::env::temp_dir().join(format!("seder-media-range-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("sample.txt");
        let payload = b"0123456789abcdef";
        std::fs::write(&file_path, payload).unwrap();

        let make_handle = || MediaOriginalHandle {
            path: file_path.clone(),
            size: payload.len() as u64,
            etag: "\"abc123\"".to_string(),
            kind: MediaKind::from_mime("text/plain").unwrap(),
            filename: "sample.txt".to_string(),
        };

        // 200 OK streams the whole file with ETag and Accept-Ranges.
        let response = super::deliver(make_handle(), true, &HeaderMap::new()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        assert_eq!(response.headers().get(header::ETAG).unwrap(), "\"abc123\"");
        assert_eq!(
            response.headers().get(header::CONTENT_LENGTH).unwrap(),
            "16"
        );
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], payload);

        // 304 Not Modified matches strong or weak ETag without opening the file.
        let mut inm = HeaderMap::new();
        inm.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("W/\"abc123\""),
        );
        let mut non_existent_handle = make_handle();
        non_existent_handle.path = dir.join("never-opened.txt");
        let not_modified = super::deliver(non_existent_handle, true, &inm).await;
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            not_modified.headers().get(header::ETAG).unwrap(),
            "\"abc123\""
        );
        let empty = to_bytes(not_modified.into_body(), 1024).await.unwrap();
        assert!(empty.is_empty());

        // 206 Partial Content serves the exact requested byte slice.
        let mut range_headers = HeaderMap::new();
        range_headers.insert(header::RANGE, HeaderValue::from_static("bytes=2-6"));
        let partial = super::deliver(make_handle(), true, &range_headers).await;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 2-6/16"
        );
        assert_eq!(partial.headers().get(header::CONTENT_LENGTH).unwrap(), "5");
        let slice = to_bytes(partial.into_body(), 1024).await.unwrap();
        assert_eq!(&slice[..], b"23456");

        // Suffix range serves the final 4 bytes.
        let mut suffix_headers = HeaderMap::new();
        suffix_headers.insert(header::RANGE, HeaderValue::from_static("bytes=-4"));
        let suffix = super::deliver(make_handle(), true, &suffix_headers).await;
        assert_eq!(suffix.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            suffix.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 12-15/16"
        );
        let tail = to_bytes(suffix.into_body(), 1024).await.unwrap();
        assert_eq!(&tail[..], b"cdef");

        // Unsatisfiable range returns 416 with total size in Content-Range.
        let mut bad_range = HeaderMap::new();
        bad_range.insert(header::RANGE, HeaderValue::from_static("bytes=100-200"));
        let unsatisfiable = super::deliver(make_handle(), true, &bad_range).await;
        assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            unsatisfiable.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */16"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
