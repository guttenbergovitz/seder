//! Media library upload and original delivery (ADR 0049).

use super::{
    csrf_valid, editor_error_messages, internal_error,
    ui::{button, escape_html, icon, ButtonVariant, Icon},
    AppState, AuthenticatedSession,
};
use application::{ApplicationError, MediaOriginal};
use axum::{
    body::Body,
    extract::{Multipart, Path},
    http::HeaderMap,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Json, Redirect, Response},
    Extension,
};
use serde_json::Value;
use storage::Record;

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
    if !session.role.can(application::Action::Create) {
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
        .upload_media_in(folder.as_deref(), &name, &bytes)
        .await
    {
        Ok(record) => {
            let mime = record
                .data
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if kind.as_deref() == Some("image") && !mime.starts_with("image/") {
                let _ = state.service.delete_draft(&record.id).await;
                let message = "Choose an image file (JPEG, PNG, GIF, WebP, AVIF or SVG).";
                if wants_json {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({ "error": message })),
                    )
                        .into_response();
                }
                return Redirect::to(&format!(
                    "/admin/media?upload_error={}",
                    percent_encode(message)
                ))
                .into_response();
            }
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
        return original_response(state, id, file, published_only).await;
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
) -> Response {
    let original = match state.service.media_original(id, published_only).await {
        Ok(Some(original)) => original,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(ApplicationError::NotFound(_)) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    // The public path names the format, so a stale or guessed extension is not served.
    if file.is_some_and(|file| file != format!("original.{}", original.kind.extension)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    deliver(original, published_only)
}

fn deliver(original: MediaOriginal, public: bool) -> Response {
    let MediaOriginal {
        bytes,
        kind,
        filename,
    } = original;
    let mut response = Body::from(bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind.mime));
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
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if public {
            "public, max-age=3600"
        } else {
            "private, no-store"
        }),
    );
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

pub(super) fn preview(id: &str, data: &Value, public_base: Option<&str>) -> String {
    let id_html = escape_html(id);
    let text = |key: &str| data[key].as_str().map(escape_html).unwrap_or_default();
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
        html.push_str(&format!(
            "<div class='media-preview__tools' role='group' aria-label='Image framing mode'><button class='button button-secondary' type='button' data-media-mode='focal' aria-pressed='true'>Focal point</button><button class='button button-secondary' type='button' data-media-mode='crop' aria-pressed='false'>Crop box</button><button class='button button-secondary' type='button' data-crop-reset>Reset crop</button></div><div class='media-preview__frame'><button class='media-focal' type='button' data-focal-picker data-mode='focal' aria-label='Set the focal point or drag a crop box'><img src='/admin/media/{id_html}/original' alt='{}' draggable='false'>{crop_rect}<span class='media-focal__marker' data-focal-marker style='left:{:.1}%;top:{:.1}%' aria-hidden='true'></span></button></div><p class='field-note' data-media-mode-hint>Click the image to set the focal point, or switch to Crop box to drag a non-destructive master crop.</p>",
            text("alt"),
            x * 100.0,
            y * 100.0
        ));
    }
    let size = data["bytes"].as_u64().map(human_bytes).unwrap_or_default();
    let dimensions = match (data["width"].as_u64(), data["height"].as_u64()) {
        (Some(width), Some(height)) => format!("<dt>Dimensions</dt><dd>{width} × {height} px</dd>"),
        _ => String::new(),
    };
    let link = public_path(id, data, public_base)
        .map(|path| format!("<dt>Public URL</dt><dd><a href='{0}' target='_blank' rel='noopener'><code>{0}</code></a></dd>", escape_html(&path)))
        .unwrap_or_default();
    html.push_str(&format!(
        "<dl class='media-facts'><dt>File</dt><dd>{}</dd><dt>Type</dt><dd>{}</dd><dt>Size</dt><dd>{size}</dd>{dimensions}{link}</dl><p class='field-note'>The public URL works while this item is published.</p></section>",
        text("filename"),
        text("mime"),
    ));
    html
}

fn human_bytes(bytes: u64) -> String {
    // Display only; precision loss above 2^53 bytes is irrelevant here.
    #[allow(clippy::cast_precision_loss)]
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
}
