//! Opt-in CORS middleware for headless delivery endpoints (`CORS_ALLOWED_ORIGINS`).

use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

const ALLOW_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
const ALLOW_HEADERS: &str = "Authorization, Content-Type, Accept, If-None-Match, If-Match";
const EXPOSE_HEADERS: &str = "ETag, X-Seder-Revision, X-Seder-Content-Hash";
const MAX_AGE_SECS: &str = "600";

/// Returns whether a request path belongs to a headless/public delivery surface
/// eligible for CORS headers (never `/admin`).
fn is_cors_path(path: &str) -> bool {
    path == "/api/v1"
        || path.starts_with("/api/v1/")
        || path == "/graphql"
        || path == "/llms.txt"
        || path == "/llms-full.txt"
        || path.starts_with("/media/")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CorsPolicy {
    Disabled,
    Any,
    AllowList(Vec<String>),
}

impl CorsPolicy {
    fn from_raw(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::Disabled;
        };
        let entries: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').to_string())
            .collect();
        if entries.is_empty() {
            Self::Disabled
        } else if entries.iter().any(|entry| entry == "*") {
            Self::Any
        } else {
            Self::AllowList(entries)
        }
    }

    fn from_env() -> Self {
        Self::from_raw(std::env::var("CORS_ALLOWED_ORIGINS").ok().as_deref())
    }

    fn allowed_origin(&self, origin: &str) -> Option<HeaderValue> {
        let normalised = origin.trim().trim_end_matches('/');
        if normalised.is_empty() {
            return None;
        }
        match self {
            Self::Disabled => None,
            Self::Any => Some(HeaderValue::from_static("*")),
            Self::AllowList(list) => list
                .iter()
                .find(|allowed| allowed.eq_ignore_ascii_case(normalised))
                .and_then(|_| HeaderValue::from_str(normalised).ok()),
        }
    }
}

fn append_vary_origin(headers: &mut HeaderMap) {
    match headers.get(header::VARY).and_then(|v| v.to_str().ok()) {
        Some(existing)
            if existing
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("origin")) => {}
        Some(existing) if !existing.trim().is_empty() => {
            if let Ok(merged) = HeaderValue::from_str(&format!("{existing}, Origin")) {
                headers.insert(header::VARY, merged);
            }
        }
        _ => {
            headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
}

fn apply_cors_headers(headers: &mut HeaderMap, allow_origin: HeaderValue, is_preflight: bool) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allow_origin);
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(EXPOSE_HEADERS),
    );
    if is_preflight {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static(ALLOW_METHODS),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static(ALLOW_HEADERS),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static(MAX_AGE_SECS),
        );
    }
    append_vary_origin(headers);
}

/// Axum middleware enforcing `CORS_ALLOWED_ORIGINS` on headless delivery routes.
pub async fn layer(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !is_cors_path(path) {
        return next.run(request).await;
    }
    let policy = CorsPolicy::from_env();
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let Some(allow_origin) = origin
        .as_deref()
        .and_then(|value| policy.allowed_origin(value))
    else {
        return next.run(request).await;
    };

    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(response.headers_mut(), allow_origin, true);
        return response;
    }

    let mut response = next.run(request).await;
    apply_cors_headers(response.headers_mut(), allow_origin, false);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_policy_parses_disabled_wildcard_and_allowlist() {
        assert_eq!(CorsPolicy::from_raw(None), CorsPolicy::Disabled);
        assert_eq!(CorsPolicy::from_raw(Some("  ")), CorsPolicy::Disabled);
        assert_eq!(CorsPolicy::from_raw(Some("*")), CorsPolicy::Any);

        let policy = CorsPolicy::from_raw(Some("https://site.example.com/, https://preview.test"));
        assert_eq!(
            policy.allowed_origin("https://site.example.com"),
            Some(HeaderValue::from_static("https://site.example.com"))
        );
        assert_eq!(policy.allowed_origin("https://evil.example.com"), None);
        assert_eq!(
            CorsPolicy::Any.allowed_origin("https://anything.example"),
            Some(HeaderValue::from_static("*"))
        );
    }

    #[test]
    fn cors_paths_cover_headless_surfaces_and_exclude_admin() {
        assert!(is_cors_path("/api/v1/content/articles"));
        assert!(is_cors_path("/api/v1/forms/contact/submissions"));
        assert!(is_cors_path("/graphql"));
        assert!(is_cors_path("/llms.txt"));
        assert!(is_cors_path("/llms-full.txt"));
        assert!(is_cors_path("/media/abc/thumb.webp"));
        assert!(!is_cors_path("/admin/login"));
        assert!(!is_cors_path("/admin/dashboard"));
        assert!(!is_cors_path("/health"));
    }

    #[test]
    fn append_vary_origin_preserves_existing_accept_header() {
        let mut headers = HeaderMap::new();
        headers.insert(header::VARY, HeaderValue::from_static("Accept"));
        append_vary_origin(&mut headers);
        assert_eq!(headers[header::VARY], "Accept, Origin");
        // Calling twice does not duplicate Origin.
        append_vary_origin(&mut headers);
        assert_eq!(headers[header::VARY], "Accept, Origin");
    }
}
