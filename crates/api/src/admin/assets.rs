use axum::{
    body::Body,
    extract::Path,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};

pub(super) async fn favicon() -> Response {
    static_asset(
        include_str!("assets/favicon.svg").as_bytes(),
        "image/svg+xml",
    )
}

pub(super) async fn admin_asset(Path(path): Path<String>) -> Response {
    match path.as_str() {
        "admin.css" => static_asset(
            include_str!("assets/admin.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "admin.js" => static_asset(
            include_str!("assets/admin.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "catalogue.css" => static_asset(
            include_str!("assets/catalogue.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "components.css" => static_asset(
            include_str!("assets/components.css").as_bytes(),
            "text/css; charset=utf-8",
        ),
        "richtext.js" => static_asset(
            include_str!("assets/richtext.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "components.js" => static_asset(
            include_str!("assets/components.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "catalogue.js" => static_asset(
            include_str!("assets/catalogue.js").as_bytes(),
            "text/javascript; charset=utf-8",
        ),
        "favicon.svg" => static_asset(
            include_str!("assets/favicon.svg").as_bytes(),
            "image/svg+xml",
        ),
        "fonts/dm-sans-latin.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-sans-latin.woff2"))
        }
        "fonts/dm-sans-latin-ext.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-sans-latin-ext.woff2"))
        }
        "fonts/dm-serif-text-latin.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-serif-text-latin.woff2"))
        }
        "fonts/dm-serif-text-latin-ext.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-serif-text-latin-ext.woff2"))
        }
        "fonts/dm-mono-latin.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-mono-latin.woff2"))
        }
        "fonts/dm-mono-latin-ext.woff2" => {
            font_asset(include_bytes!("assets/fonts/dm-mono-latin-ext.woff2"))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(super) fn font_asset(bytes: &'static [u8]) -> Response {
    static_asset(bytes, "font/woff2")
}

pub(super) fn static_asset(bytes: &'static [u8], content_type: &'static str) -> Response {
    let mut response = Body::from(bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    response
}
