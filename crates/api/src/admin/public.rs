//! Public record routes and consumer preview.

use super::{
    header, internal_error, Action, AppState, AuthenticatedSession, EditLocaleQuery, Extension,
    HeaderValue, Html, IntoResponse, Path, Query, Redirect, RenderMode, Response, StatusCode,
    Value,
};

pub(super) async fn consumer_preview_record(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(id): Path<String>,
    Query(query): Query<EditLocaleQuery>,
) -> Response {
    let record = match state.service.preview(&id).await {
        Ok(Some(record)) => record,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let policy = state
        .service
        .resolve_policy(&record.record_type, &session.role)
        .await;
    if !policy.allows_record(
        Action::Read,
        Some(&session.user_id),
        record.created_by.as_deref(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let type_override = state
        .content_registry
        .get_type(&record.record_type)
        .and_then(|def| def.preview_url.as_deref());
    let locale = query
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (token, _) = state.preview.sign_now(
        &record.id,
        &record.record_type,
        locale,
        &session.user_id,
        (&session.role, None),
    );
    let slug = record.data.get("slug").and_then(Value::as_str);
    let Some(consumer_url) = state.preview.render_consumer_url(
        type_override,
        &token,
        &record.record_type,
        &record.id,
        slug,
        locale,
    ) else {
        return (
            StatusCode::NOT_FOUND,
            "No consumer preview URL is configured for this content type.",
        )
            .into_response();
    };
    Redirect::to(&consumer_url).into_response()
}

pub(super) async fn public_record(
    Extension(state): Extension<AppState>,
    Path((record_type, id)): Path<(String, String)>,
) -> Response {
    if !state.public_html_enabled || state.registry.components.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let record = match state
        .service
        .public_record(&id)
        .await
        .map(|found| found.map(|r| state.service.public_record_view(r)))
    {
        Ok(Some(record)) if record.record_type == record_type => record,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal_error(error),
    };
    let mut response = render_template(&state, &record, RenderMode::Published).await;
    // Signal deprecation of built-in public HTML routes (ADR 0071).
    response
        .headers_mut()
        .insert("deprecation", HeaderValue::from_static("true"));
    response.headers_mut().insert(
        header::LINK,
        HeaderValue::from_static("</api/v1>; rel=\"successor-version\""),
    );
    response
}

/// Embedded fallback for the default record template so a standalone `seder` binary
/// without a `themes/` directory on disk renders deprecated public HTML routes cleanly
/// (`seder-5lw`).
const EMBEDDED_DEFAULT_TEMPLATE: &str =
    include_str!("../../../../themes/default/templates/record.html");

fn is_default_template_path(path: &std::path::Path) -> bool {
    path == std::path::Path::new("./themes/default/templates/record.html")
        || path == std::path::Path::new("themes/default/templates/record.html")
}

pub(super) async fn render_template(
    state: &AppState,
    record: &storage::Record,
    mode: RenderMode,
) -> Response {
    let source = match tokio::fs::read_to_string(&state.template_path).await {
        Ok(source) => source,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && is_default_template_path(&state.template_path) =>
        {
            EMBEDDED_DEFAULT_TEMPLATE.to_owned()
        }
        Err(error) => {
            tracing::error!(
                template_path = %state.template_path.display(),
                error = %error,
                "Failed to read public HTML template"
            );
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    match state
        .service
        .render_composition(&source, record, mode)
        .await
    {
        Ok(html) => Html(html).into_response(),
        Err(error) => {
            tracing::error!(error = %error, "Failed to render public HTML template");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
