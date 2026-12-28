//! Typeahead, geocoding, embed and navigation lookups for editor fields.

use super::{
    csrf_valid, escape_html, header, internal_error, record_data, Action, AppState,
    ApplicationError, AuthenticatedSession, Deserialize, Extension, Form, Html, IntoResponse, Json,
    Map, MutationForm, Path, PublicationStatus, Query, RecordType, Registry, Response, StatusCode,
    Value,
};
use std::fmt::Write as _;

#[derive(Deserialize)]
pub(super) struct OptionsQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
    filter: Option<String>,
}

pub(super) const MAX_OPTION_QUERY_CHARS: usize = 200;

#[derive(Deserialize)]
pub(super) struct VideoQuery {
    url: String,
}

/// Recognises a pasted video link and fetches its oEmbed metadata for the
/// editor (ADR 0056). A provider failure still returns the parsed video.
pub(super) async fn video_lookup(
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<VideoQuery>,
) -> Response {
    if !session.role.can(Action::Read) {
        return StatusCode::FORBIDDEN.into_response();
    }
    lookup_response(query.url, |link| {
        let parsed = schema::video::parse_url(link).map(|video| video.to_value());
        (application::embed::lookup_video(link), parsed)
    })
    .await
}

/// The same for rich text embeds of videos, posts and maps.
#[derive(Default, Deserialize)]
pub(super) struct GeocodeQuery {
    q: Option<String>,
    lat: Option<f64>,
    lng: Option<f64>,
}

pub(super) async fn location_geocode(
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<GeocodeQuery>,
) -> Response {
    if !session.role.can(Action::Read) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let photon_url = std::env::var("PHOTON_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| application::geocode::DEFAULT_PHOTON_URL.to_owned());

    let result = if let Some(q) = query.q.as_deref() {
        application::geocode::forward_geocode(&photon_url, q).await
    } else if let (Some(lat), Some(lng)) = (query.lat, query.lng) {
        application::geocode::reverse_geocode(&photon_url, lat, lng).await
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Provide ?q=<query> or ?lat=<lat>&lng=<lng>." })),
        )
            .into_response();
    };

    match result {
        Ok(items) => {
            let results: Vec<Value> = items
                .iter()
                .map(application::geocode::GeocodeResult::to_json)
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "results": results })),
            )
                .into_response()
        }
        Err(message) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": message })),
        )
            .into_response(),
    }
}

pub(super) async fn embed_lookup(
    Extension(session): Extension<AuthenticatedSession>,
    Query(query): Query<VideoQuery>,
) -> Response {
    if !session.role.can(Action::Read) {
        return StatusCode::FORBIDDEN.into_response();
    }
    lookup_response(query.url, |link| {
        let parsed = schema::embed::parse_url(link).map(|embed| embed.to_value(link));
        (application::embed::lookup(link), parsed)
    })
    .await
}

pub(super) type Lookup = (
    Result<Value, application::embed::LookupError>,
    Option<Value>,
);

pub(super) async fn lookup_response(link: String, lookup: fn(&str) -> Lookup) -> Response {
    let result = tokio::task::spawn_blocking(move || lookup(&link)).await;
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    match result {
        Ok((Ok(value), _)) => (no_store, Json(value)).into_response(),
        Ok((Err(error @ application::embed::LookupError::Unsupported(_)), _)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            no_store,
            Json(serde_json::json!({"error": error.to_string()})),
        )
            .into_response(),
        Ok((Err(error), parsed)) => (
            StatusCode::BAD_GATEWAY,
            no_store,
            Json(serde_json::json!({"error": error.to_string(), "value": parsed})),
        )
            .into_response(),
        Err(error) => internal_error(error),
    }
}

#[derive(Deserialize)]
pub(super) struct NavigationQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

pub(super) async fn navigation_records(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<NavigationQuery>,
) -> Response {
    if !state.registry.collections.contains_key(&record_type) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if !policy.scope_for(Action::Read).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let limit = query.limit.unwrap_or(30).clamp(1, 50);
    let search = query.q.trim().to_lowercase();
    let records = match state.service.all_draft_records(&record_type).await {
        Ok(records) => records,
        Err(error) => return internal_error(error),
    };
    let mut matching: Vec<_> = records
        .into_iter()
        .filter(|record| {
            policy.allows_record(
                Action::Read,
                Some(&session.user_id),
                record.created_by.as_deref(),
            )
        })
        .map(|record| {
            let label = state.service.record_label(&record);
            (record, label)
        })
        .filter(|(record, label)| {
            search.is_empty()
                || label.to_lowercase().contains(&search)
                || record.id.to_lowercase().contains(&search)
        })
        .collect();
    let total = matching.len();
    matching.truncate(limit);
    let shown = matching.len();
    let ids: Vec<String> = matching
        .iter()
        .map(|(record, _)| record.id.clone())
        .collect();
    let publications = match state.service.publication(&ids).await {
        Ok(map) => map,
        Err(error) => return internal_error(error),
    };
    let mut html =
        format!("<div class='nav-record-list' data-total='{total}' data-shown='{shown}'>");
    if matching.is_empty() {
        let message = if search.is_empty() {
            "No records yet."
        } else {
            "No matching records."
        };
        let _ = write!(html, "<p class='nav-record-empty'>{message}</p>");
    } else {
        for (record, label) in matching {
            let href = format!("/admin/records/{}/edit", record.id);
            let (status_key, status_label) = match publications.get(&record.id).map(|p| p.status) {
                Some(PublicationStatus::Published) => ("published", "Published"),
                Some(PublicationStatus::Changed) => ("changed", "Changed"),
                Some(PublicationStatus::Draft) | None => ("draft", "Draft"),
            };
            let _ = write!(html, "<a class='nav-record' href='{}'><span class='nav-record__title'>{}</span><span class='nav-record__meta'><span class='nav-record__status nav-record__status--{status_key}'>{status_label}</span><small>{}</small></span></a>",
                escape_html(&href),
                escape_html(&label),
                escape_html(&record.id[..record.id.len().min(8)]),
            );
        }
        if total > shown {
            let _ = write!(html, "<p class='nav-record-more'>Showing {shown} of {total} — refine filter or open full table.</p>"
            );
        }
    }
    html.push_str("</div>");
    Html(html).into_response()
}

/// A picker option: its label, a thumbnail when the record has an image, and whether the
/// public can see it.
pub(super) fn option_json(
    option: &application::RecordOption,
    publication: Option<&application::Publication>,
) -> Value {
    let mut value = serde_json::json!({"id": option.id, "label": option.label});
    let is_image = option
        .mime
        .as_deref()
        .is_some_and(|mime| mime.starts_with("image/"));
    if let Some(media) = option.image.as_ref().or(is_image.then_some(&option.id)) {
        value["thumbnail"] = format!("/admin/media/{media}/original").into();
    }
    if publication.is_none_or(|found| found.status == application::PublicationStatus::Draft) {
        value["unpublished"] = true.into();
    }
    value
}

pub(super) async fn record_options(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Query(query): Query<OptionsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let search: String = query.q.chars().take(MAX_OPTION_QUERY_CHARS).collect();
    // `media:image` is the editor's target for image fields (ADR 0050);
    // `media:accept:<extensions>` limits a file or image field to a format list.
    let accept = record_type
        .split_once(":accept:")
        .map(|(_, list)| list.split(',').map(str::to_string).collect::<Vec<_>>());
    let target = super::picker_record_type(&record_type);
    let images_only = record_type
        .split_once(":accept:")
        .map_or(record_type.as_str(), |(base, _)| base)
        .ends_with(":image");
    // ponytail: filtering after the limit can return fewer matches than asked;
    // a kind filter in the service query is the upgrade.
    let filtered = images_only || accept.is_some();
    let scan = if filtered { 50 } else { limit };
    let filter = match query
        .filter
        .as_deref()
        .map(serde_json::from_str::<Map<String, Value>>)
        .transpose()
    {
        Ok(filter) => filter.unwrap_or_default(),
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let policy = state.service.resolve_policy(target, &session.role).await;
    if !policy.scope_for(Action::Read).allows_any() {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state
        .service
        .readable_record_options(
            target,
            &session.role,
            Some(&session.user_id),
            &search,
            scan,
            &filter,
        )
        .await
    {
        Ok(options) => {
            let ids: Vec<String> = options.iter().map(|option| option.id.clone()).collect();
            let publication = match state.service.publication(&ids).await {
                Ok(publication) => publication,
                Err(error) => return internal_error(error),
            };
            let options: Vec<Value> = options
                .into_iter()
                .filter(|option| {
                    let mime = option.mime.as_deref().unwrap_or_default();
                    (!images_only || mime.starts_with("image/"))
                        && accept.as_ref().is_none_or(|accept| {
                            application::media::MediaKind::from_mime(mime).is_some_and(|kind| {
                                accept.iter().any(|name| name == kind.extension)
                            })
                        })
                })
                .take(limit)
                .map(|option| option_json(&option, publication.get(&option.id)))
                .collect();
            ([(header::CACHE_CONTROL, "no-store")], Json(options)).into_response()
        }
        Err(ApplicationError::NotFound(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn preview_seo(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Form(form): Form<MutationForm>,
) -> Response {
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if editable_type(&state.registry, &record_type)
        .and_then(RecordType::seo_preset)
        .is_none()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let id = form
        .fields
        .get("__seo_record_id")
        .map(String::as_str)
        .filter(|id| !id.is_empty());
    // A record id only adds the record's first publication date to the preview, so the caller
    // must be allowed to read that record and it must be of this type.
    if let Some(id) = id {
        match state.service.preview(id).await {
            Ok(Some(record)) if record.record_type == record_type => {
                if !super::records::record_is_readable(&state, &session, &record).await {
                    return StatusCode::FORBIDDEN.into_response();
                }
            }
            Ok(_) => return StatusCode::NOT_FOUND.into_response(),
            Err(error) => return internal_error(error),
        }
    }
    let (data, _) = record_data(&state.registry, &record_type, &form.fields);
    match state.service.preview_seo(&record_type, id, data).await {
        Ok(Some(preview)) => ([(header::CACHE_CONTROL, "no-store")], Json(preview)).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal_error(error),
    }
}

pub(super) fn editable_taxonomy<'a>(registry: &'a Registry, key: &str) -> Option<&'a RecordType> {
    // Older schemas can reuse keys across record kinds. The editor must share
    // the registry's lookup precedence and keep the existing admin routes.
    if registry.collections.contains_key(key)
        || registry.singletons.contains_key(key)
        || matches!(key, "assets" | "dashboard" | "login" | "logout")
    {
        return None;
    }
    registry.taxonomies.get(key)
}

pub(super) fn editable_taxonomies(
    registry: &Registry,
) -> impl Iterator<Item = (&String, &RecordType)> {
    registry
        .taxonomies
        .iter()
        .filter(|(key, _)| editable_taxonomy(registry, key).is_some())
}

pub(super) fn editable_type<'a>(registry: &'a Registry, key: &str) -> Option<&'a RecordType> {
    registry
        .collections
        .get(key)
        .or_else(|| registry.components.get(key))
        .or_else(|| registry.singletons.get(key))
        .or_else(|| editable_taxonomy(registry, key))
}
