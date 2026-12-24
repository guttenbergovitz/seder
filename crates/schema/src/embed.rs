//! Rich text embeds of videos, posts and maps (ADR 0056).
//!
//! Every value names its provider and the pasted link; whatever a page
//! loads is derived from the parsed link, never from stored markup.

use crate::{validate::FieldError, video};
use serde_json::{Map, Value};

const MAX_URL: usize = 2_048;
const MAX_AUTHOR: usize = 300;
const MAX_POST_TEXT: usize = 1_000;
const MAX_CAPTION: usize = 500;

/// A recognised link.
#[derive(Debug, Clone, PartialEq)]
pub enum Embed {
    /// A video hosted on an allowlisted provider.
    Video(video::VideoRef),
    /// A social media post from an allowlisted provider or Mastodon instance.
    Post(Post),
    /// A map link from Google Maps or OpenStreetMap.
    Map(MapLink),
}

/// Supported social post providers for rich-text embeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostProvider {
    /// X (formerly Twitter).
    X,
    /// Bluesky.
    Bluesky,
    /// A federated Mastodon instance listed in `MASTODON_INSTANCES`.
    Mastodon,
}

impl PostProvider {
    /// Stable serialisation key for this provider.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Bluesky => "bluesky",
            Self::Mastodon => "mastodon",
        }
    }

    /// Human-readable display name for this provider.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Bluesky => "Bluesky",
            Self::Mastodon => "Mastodon",
        }
    }

    /// Fixed oEmbed endpoint for non-federated providers.
    /// For federated providers (Mastodon), use [`Post::oembed_endpoint`].
    #[must_use]
    pub fn oembed_endpoint(self) -> &'static str {
        match self {
            Self::X => "https://publish.x.com/oembed",
            Self::Bluesky => "https://embed.bsky.app/oembed",
            Self::Mastodon => "",
        }
    }
}

/// A parsed social post embed reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    /// The platform hosting the post.
    pub provider: PostProvider,
    /// Canonical link to the post, sent to oEmbed.
    pub url: String,
}

impl Post {
    /// Returns the oEmbed endpoint URL for this post, including federated
    /// Mastodon instances (`https://<host>/api/oembed`, ADR 0076).
    #[must_use]
    pub fn oembed_endpoint(&self) -> String {
        match self.provider {
            PostProvider::X | PostProvider::Bluesky => self.provider.oembed_endpoint().to_owned(),
            PostProvider::Mastodon => {
                let host = url::Url::parse(&self.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default();
                format!("https://{host}/api/oembed")
            }
        }
    }
}

/// Parses a comma-separated `MASTODON_INSTANCES` allowlist into normalised hostnames (ADR 0076).
#[must_use]
pub fn parse_mastodon_instances(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .map(|item| {
            item.strip_prefix("https://")
                .or_else(|| item.strip_prefix("http://"))
                .unwrap_or(item)
                .trim_end_matches('/')
                .to_ascii_lowercase()
        })
        .filter(|host| {
            !host.is_empty()
                && host.len() <= 253
                && host.contains('.')
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
        .collect()
}

/// Reads the configured `MASTODON_INSTANCES` allowlist from the environment.
#[must_use]
pub fn configured_mastodon_instances() -> Vec<String> {
    std::env::var("MASTODON_INSTANCES")
        .map_or_else(|_| Vec::new(), |raw| parse_mastodon_instances(&raw))
}

/// Supported map providers for rich-text embeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapProvider {
    /// Google Maps.
    Google,
    /// OpenStreetMap.
    OpenStreetMap,
}

impl MapProvider {
    /// Stable serialisation key for this map provider.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::OpenStreetMap => "openstreetmap",
        }
    }

    /// Human-readable display name for this map provider.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google Maps",
            Self::OpenStreetMap => "OpenStreetMap",
        }
    }
}

/// Where a map link points.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Geographic coordinates and zoom level.
    Point {
        /// Latitude in decimal degrees (`-90.0..=90.0`).
        lat: f64,
        /// Longitude in decimal degrees (`-180.0..=180.0`).
        lng: f64,
        /// Map zoom level (`1..=20`).
        zoom: u8,
    },
    /// Free-text place search query.
    Search(String),
    /// Google's opaque embed parameter from its "Embed a map" code.
    GoogleEmbed(String),
}

/// A parsed map embed link.
#[derive(Debug, Clone, PartialEq)]
pub struct MapLink {
    /// The map service hosting the embed.
    pub provider: MapProvider,
    /// The location or query targeted by the link.
    pub place: Place,
    /// A place name from the link, if any.
    pub label: Option<String>,
}

impl MapLink {
    /// The map page loaded after a click; fixed origins only.
    #[must_use]
    pub fn embed_url(&self) -> String {
        let encode =
            |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
        match (self.provider, &self.place) {
            // `pb` was checked to hold URL-safe characters only.
            (MapProvider::Google, Place::GoogleEmbed(pb)) => {
                format!("https://www.google.com/maps/embed?pb={pb}")
            }
            (MapProvider::Google, Place::Point { lat, lng, zoom }) => {
                format!("https://www.google.com/maps?q={lat},{lng}&z={zoom}&output=embed")
            }
            (MapProvider::Google, Place::Search(query)) => {
                format!(
                    "https://www.google.com/maps?q={}&output=embed",
                    encode(query)
                )
            }
            (MapProvider::OpenStreetMap, Place::Point { lat, lng, zoom }) => {
                // Roughly the area a 600-pixel-wide map shows at this zoom.
                let width = 360.0 / f64::from(1_u32 << zoom) * 2.4;
                let height = width / 2.0;
                format!(
                    "https://www.openstreetmap.org/export/embed.html?bbox={:.5},{:.5},{:.5},{:.5}&layer=mapnik&marker={lat},{lng}",
                    lng - width / 2.0,
                    lat - height / 2.0,
                    lng + width / 2.0,
                    lat + height / 2.0
                )
            }
            // parse_url never returns other combinations.
            (MapProvider::OpenStreetMap, _) => {
                "https://www.openstreetmap.org/export/embed.html".to_string()
            }
        }
    }

    fn describe(&self) -> String {
        match (&self.label, &self.place) {
            (Some(label), _) => label.clone(),
            (None, Place::Point { lat, lng, .. }) => format!("{lat}, {lng}"),
            (None, Place::Search(query)) => query.clone(),
            (None, Place::GoogleEmbed(_)) => "Map".to_string(),
        }
    }
}

impl Embed {
    /// The stored value before any looked-up metadata.
    #[must_use]
    pub fn to_value(&self, link: &str) -> Value {
        match self {
            Self::Video(video) => video.to_value(),
            Self::Post(post) => {
                let mut value = Map::new();
                value.insert("provider".into(), post.provider.key().into());
                value.insert("url".into(), post.url.clone().into());
                Value::Object(value)
            }
            Self::Map(map) => {
                let mut value = Map::new();
                value.insert("provider".into(), map.provider.key().into());
                value.insert("url".into(), link.trim().into());
                Value::Object(value)
            }
        }
    }
}

fn coordinate(text: &str, limit: f64) -> Option<f64> {
    let value: f64 = text.trim().parse().ok()?;
    (value.is_finite() && value.abs() <= limit).then_some((value * 1e6).round() / 1e6)
}

fn point(lat: &str, lng: &str, zoom: Option<&str>) -> Option<Place> {
    let zoom = zoom.map_or(Some(15_u8), |zoom| {
        let parsed = zoom.trim_end_matches('z').parse::<f64>().ok()?;
        if !parsed.is_finite() {
            return None;
        }
        let clamped = parsed.round().clamp(1.0, 20.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to finite 1.0..=20.0 before narrowing to u8"
        )]
        Some(clamped as u8)
    })?;
    Some(Place::Point {
        lat: coordinate(lat, 90.0)?,
        lng: coordinate(lng, 180.0)?,
        zoom,
    })
}

fn decode(text: &str) -> String {
    url::form_urlencoded::parse(format!("x={text}").as_bytes())
        .next()
        .map_or_else(String::new, |(_, value)| value.into_owned())
}

fn post(host: &str, segments: &[&str], mastodon_instances: &[String]) -> Option<Post> {
    let token = |text: &str, max: usize, allowed: fn(char) -> bool| {
        (1..=max).contains(&text.len()) && text.chars().all(allowed)
    };
    match (host, segments) {
        ("x.com" | "twitter.com" | "mobile.twitter.com", [user, "status", id, ..])
            if token(user, 15, |c| c.is_ascii_alphanumeric() || c == '_')
                && token(id, 25, |c| c.is_ascii_digit()) =>
        {
            Some(Post {
                provider: PostProvider::X,
                url: format!("https://x.com/{user}/status/{id}"),
            })
        }
        ("bsky.app", ["profile", handle, "post", key])
            if token(handle, 253, |c| {
                c.is_ascii_alphanumeric() || ".-:".contains(c)
            }) && token(key, 20, |c| c.is_ascii_alphanumeric()) =>
        {
            Some(Post {
                provider: PostProvider::Bluesky,
                url: format!("https://bsky.app/profile/{handle}/post/{key}"),
            })
        }
        (host, [user, id])
            if mastodon_instances.iter().any(|allowed| allowed == host)
                && user.starts_with('@')
                && token(&user[1..], 64, |c| {
                    c.is_ascii_alphanumeric() || "_.-".contains(c)
                })
                && token(id, 30, |c| c.is_ascii_digit()) =>
        {
            Some(Post {
                provider: PostProvider::Mastodon,
                url: format!("https://{host}/{user}/{id}"),
            })
        }
        (host, ["users", user, "statuses", id])
            if mastodon_instances.iter().any(|allowed| allowed == host)
                && token(user, 64, |c| c.is_ascii_alphanumeric() || "_.-".contains(c))
                && token(id, 30, |c| c.is_ascii_digit()) =>
        {
            Some(Post {
                provider: PostProvider::Mastodon,
                url: format!("https://{host}/@{user}/{id}"),
            })
        }
        _ => None,
    }
}

fn map(input: &url::Url, host: &str, segments: &[&str]) -> Option<MapLink> {
    let query = |key: &str| {
        input
            .query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    let google = |place, label| {
        Some(MapLink {
            provider: MapProvider::Google,
            place,
            label,
        })
    };
    match (host, segments.first().copied()) {
        ("google.com" | "maps.google.com", Some("maps")) | ("maps.google.com", None) => {
            let rest = segments.get(1..).unwrap_or_default();
            if rest.first() == Some(&"embed") {
                let pb = query("pb")?;
                let allowed = pb.len() <= MAX_URL
                    && pb
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "!._-:%+".contains(c));
                return allowed
                    .then(|| google(Place::GoogleEmbed(pb), None))
                    .flatten();
            }
            let label = match rest {
                ["place" | "search", name, ..] if !name.starts_with('@') => {
                    Some(decode(name).replace('+', " ")).filter(|name| !name.trim().is_empty())
                }
                _ => None,
            };
            if let Some(at) = rest.iter().find_map(|part| part.strip_prefix('@')) {
                let parts: Vec<&str> = at.split(',').collect();
                if let [lat, lng, zoom, ..] = parts.as_slice() {
                    return google(point(lat, lng, Some(zoom))?, label);
                }
                if let [lat, lng] = parts.as_slice() {
                    return google(point(lat, lng, None)?, label);
                }
            }
            if let Some(q) = query("q").or_else(|| query("query")) {
                if let Some((lat, lng)) = q.split_once(',') {
                    if let Some(place) = point(lat, lng, query("z").as_deref()) {
                        return google(place, label);
                    }
                }
                let q: String = q.trim().chars().take(MAX_AUTHOR).collect();
                return (!q.is_empty())
                    .then(|| google(Place::Search(q), label))
                    .flatten();
            }
            let name = label.clone()?;
            google(Place::Search(name), label)
        }
        ("openstreetmap.org", _) => {
            let from_fragment = input.fragment().and_then(|fragment| {
                let view = fragment
                    .split('&')
                    .find_map(|part| part.strip_prefix("map="))?;
                let parts: Vec<&str> = view.split('/').collect();
                let [zoom, lat, lng] = parts.as_slice() else {
                    return None;
                };
                point(lat, lng, Some(zoom))
            });
            let marker = query("mlat")
                .zip(query("mlon"))
                .and_then(|(lat, lng)| point(&lat, &lng, query("zoom").as_deref()));
            let place = marker.or(from_fragment)?;
            Some(MapLink {
                provider: MapProvider::OpenStreetMap,
                place,
                label: None,
            })
        }
        _ => None,
    }
}

/// Recognises a video, post or map link. Other links return `None`.
#[must_use]
pub fn parse_url(input: &str) -> Option<Embed> {
    parse_url_with_instances(input, &configured_mastodon_instances())
}

/// Recognises a video, post or map link using an explicit Mastodon instance allowlist (ADR 0076).
#[must_use]
pub fn parse_url_with_instances(input: &str, mastodon_instances: &[String]) -> Option<Embed> {
    if let Some(video) = video::parse_url(input) {
        return Some(Embed::Video(video));
    }
    let input = input.trim();
    if input.len() > MAX_URL {
        return None;
    }
    let url = url::Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let host_no_www = host.strip_prefix("www.").unwrap_or(&host);
    let segments: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    post(&host, &segments, mastodon_instances)
        .or_else(|| post(host_no_www, &segments, mastodon_instances))
        .map(Embed::Post)
        .or_else(|| map(&url, host_no_www, &segments).map(Embed::Map))
}

fn error(path: &str, message: impl Into<String>) -> FieldError {
    FieldError {
        path: path.to_string(),
        message: message.into(),
    }
}

fn check_text(
    object: &Map<String, Value>,
    path: &str,
    key: &str,
    max: usize,
) -> Result<(), FieldError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(text)) if text.chars().count() <= max => Ok(()),
        Some(_) => Err(error(
            &format!("{path}.{key}"),
            format!("expected text of at most {max} characters"),
        )),
    }
}

/// Checks a stored embed. Videos follow [`video::validate`]; posts and maps
/// keep only their link and plain text.
///
/// # Errors
///
/// Returns a [`FieldError`] if `value` is not a valid embed object, references an
/// unsupported provider or link, contains unknown keys, uses a non-canonical post URL,
/// or exceeds text length limits.
pub fn validate(value: &Value, path: &str) -> Result<Embed, FieldError> {
    let object = value
        .as_object()
        .ok_or_else(|| error(path, "expected an embed object"))?;
    let provider = object
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if video::Provider::ALL
        .iter()
        .any(|known| known.key() == provider)
    {
        return video::validate(value, path).map(Embed::Video);
    }
    let link = object
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| error(&format!("{path}.url"), "expected a link"))?;
    let Some(embed @ (Embed::Post(_) | Embed::Map(_))) = parse_url(link) else {
        return Err(error(
            &format!("{path}.url"),
            "not a supported video, post or map link",
        ));
    };
    let (expected, keys): (&str, &[&str]) = match &embed {
        Embed::Post(post) => (
            post.provider.key(),
            &["provider", "url", "author", "text", "caption"],
        ),
        Embed::Map(map) => (map.provider.key(), &["provider", "url", "caption"]),
        Embed::Video(_) => unreachable!("videos returned above"),
    };
    if provider != expected {
        return Err(error(
            &format!("{path}.provider"),
            format!("expected {expected} for this link"),
        ));
    }
    if let Some(key) = object.keys().find(|key| !keys.contains(&key.as_str())) {
        return Err(error(&format!("{path}.{key}"), "unknown key"));
    }
    if let Embed::Post(post) = &embed {
        if link != post.url {
            return Err(error(
                &format!("{path}.url"),
                "expected the canonical post link",
            ));
        }
    }
    check_text(object, path, "author", MAX_AUTHOR)?;
    check_text(object, path, "text", MAX_POST_TEXT)?;
    check_text(object, path, "caption", MAX_CAPTION)?;
    Ok(embed)
}

/// Characters of editor-visible text an embed adds to its document.
#[must_use]
pub fn text_length(value: &Value) -> usize {
    ["title", "author", "text", "caption"]
        .iter()
        .filter_map(|key| value.get(key).and_then(Value::as_str))
        .map(|text| text.chars().count())
        .sum()
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escaped HTML for a valid embed. Videos and maps render a link that a
/// script may replace with `data-player` on click; posts render as a
/// quotation without the provider's script.
///
/// # Errors
///
/// Returns a [`FieldError`] if `value` fails [`validate`].
pub fn render_html(value: &Value, path: &str) -> Result<String, FieldError> {
    let embed = validate(value, path)?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    };
    let caption = text("caption").map_or_else(String::new, |caption| {
        format!("<figcaption>{}</figcaption>", escape(caption))
    });
    Ok(match embed {
        Embed::Video(_) => return video::render_html(value, path),
        Embed::Post(post) => {
            let body =
                text("text").map_or_else(String::new, |text| format!("<p>{}</p>", escape(text)));
            let author =
                text("author").map_or_else(String::new, |author| format!("{} · ", escape(author)));
            format!(
                "<figure class=\"seder-post\"><blockquote cite=\"{url}\">{body}<footer>{author}<a href=\"{url}\">View on {}</a></footer></blockquote>{caption}</figure>",
                post.provider.name(),
                url = escape(&post.url),
            )
        }
        Embed::Map(map) => {
            let label = map.describe();
            let link = value.get("url").and_then(Value::as_str).unwrap_or_default();
            format!(
                "<figure class=\"seder-map\"><a class=\"seder-map__link\" href=\"{}\" data-player=\"{}\" data-title=\"Map: {}\" style=\"aspect-ratio: 4 / 3\">Show map: {} ({})</a>{caption}</figure>",
                escape(link),
                escape(&map.embed_url()),
                escape(&label),
                escape(&label),
                map.provider.name(),
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map_of(link: &str) -> MapLink {
        match parse_url(link) {
            Some(Embed::Map(map)) => map,
            other => panic!("{link}: {other:?}"),
        }
    }

    #[test]
    fn recognises_posts_and_maps_and_rejects_other_links() {
        assert_eq!(
            parse_url("https://twitter.com/NASA/status/1234567890123456789?s=20"),
            Some(Embed::Post(Post {
                provider: PostProvider::X,
                url: "https://x.com/NASA/status/1234567890123456789".into()
            }))
        );
        assert_eq!(
            parse_url("https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l"),
            Some(Embed::Post(Post {
                provider: PostProvider::Bluesky,
                url: "https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l".into()
            }))
        );
        assert!(matches!(
            parse_url("https://youtu.be/dQw4w9WgXcQ"),
            Some(Embed::Video(_))
        ));

        let place = map_of(
            "https://www.google.com/maps/place/Molo+w+Sopocie/@54.4469,18.5717,15z/data=!3m1",
        );
        assert_eq!(
            place.place,
            Place::Point {
                lat: 54.4469,
                lng: 18.5717,
                zoom: 15
            }
        );
        assert_eq!(place.label.as_deref(), Some("Molo w Sopocie"));
        assert_eq!(
            place.embed_url(),
            "https://www.google.com/maps?q=54.4469,18.5717&z=15&output=embed"
        );
        let search = map_of("https://www.google.com/maps?q=Gda%C5%84sk+Główny");
        assert_eq!(search.place, Place::Search("Gdańsk Główny".into()));
        assert_eq!(
            search.embed_url(),
            "https://www.google.com/maps?q=Gda%C5%84sk+G%C5%82%C3%B3wny&output=embed"
        );
        let embedded =
            map_of("https://www.google.com/maps/embed?pb=!1m18!1m12!1m3!1d2324.5!2d18.57!3d54.44");
        assert_eq!(
            embedded.embed_url(),
            "https://www.google.com/maps/embed?pb=!1m18!1m12!1m3!1d2324.5!2d18.57!3d54.44"
        );
        let osm = map_of("https://www.openstreetmap.org/#map=16/54.44690/18.57170");
        assert_eq!(
            osm.place,
            Place::Point {
                lat: 54.4469,
                lng: 18.5717,
                zoom: 16
            }
        );
        assert!(osm
            .embed_url()
            .starts_with("https://www.openstreetmap.org/export/embed.html?bbox=18.56"));

        for link in [
            "https://x.com/NASA",
            "https://evil.example/maps/@54.4,18.5,15z",
            "https://www.google.com/maps/@95,18.5,15z",
            "https://www.google.com/maps/embed?pb=<script>",
            "https://maps.app.goo.gl/abc123",
            "https://bsky.app/profile/bsky.app",
            "javascript:alert(1)",
        ] {
            assert_eq!(parse_url(link), None, "{link}");
        }
    }

    #[test]
    fn validates_and_renders_posts_and_click_to_load_maps() {
        let post = json!({"provider": "x", "url": "https://x.com/NASA/status/123", "author": "NASA", "text": "Launch <today> & more", "caption": "From the archive"});
        assert_eq!(
            render_html(&post, "e").unwrap(),
            "<figure class=\"seder-post\"><blockquote cite=\"https://x.com/NASA/status/123\"><p>Launch &lt;today&gt; &amp; more</p><footer>NASA · <a href=\"https://x.com/NASA/status/123\">View on X</a></footer></blockquote><figcaption>From the archive</figcaption></figure>"
        );
        let map = json!({"provider": "google", "url": "https://www.google.com/maps/@54.4469,18.5717,15z"});
        assert_eq!(
            render_html(&map, "e").unwrap(),
            "<figure class=\"seder-map\"><a class=\"seder-map__link\" href=\"https://www.google.com/maps/@54.4469,18.5717,15z\" data-player=\"https://www.google.com/maps?q=54.4469,18.5717&amp;z=15&amp;output=embed\" data-title=\"Map: 54.4469, 18.5717\" style=\"aspect-ratio: 4 / 3\">Show map: 54.4469, 18.5717 (Google Maps)</a></figure>"
        );
        for (value, path) in [
            (
                json!({"provider": "bluesky", "url": "https://x.com/NASA/status/123"}),
                "e.provider",
            ),
            (
                json!({"provider": "x", "url": "https://twitter.com/NASA/status/123"}),
                "e.url",
            ),
            (
                json!({"provider": "x", "url": "https://x.com/NASA/status/123", "html": "<script>"}),
                "e.html",
            ),
            (
                json!({"provider": "google", "url": "https://www.google.com/maps/@54.4,18.5,15z", "lat": 1}),
                "e.lat",
            ),
            (
                json!({"provider": "google", "url": "https://example.com"}),
                "e.url",
            ),
            (
                json!({"provider": "x", "url": "https://x.com/NASA/status/123", "text": "x".repeat(1001)}),
                "e.text",
            ),
        ] {
            assert_eq!(validate(&value, "e").unwrap_err().path, path, "{value}");
        }
    }

    #[test]
    fn mastodon_posts_require_allowlisted_instance_and_derive_oembed_endpoint() {
        let instances =
            parse_mastodon_instances("https://Mastodon.Social/, fosstodon.org, invalid");
        assert_eq!(instances, vec!["mastodon.social", "fosstodon.org"]);

        // Allowlisted host with /@user/id and /users/user/statuses/id both work.
        let Embed::Post(post) = parse_url_with_instances(
            "https://mastodon.social/@gargron/109352431984342528",
            &instances,
        )
        .unwrap() else {
            panic!("expected Mastodon post");
        };
        assert_eq!(post.provider, PostProvider::Mastodon);
        assert_eq!(
            post.url,
            "https://mastodon.social/@gargron/109352431984342528"
        );
        assert_eq!(post.oembed_endpoint(), "https://mastodon.social/api/oembed");

        let Embed::Post(alt) = parse_url_with_instances(
            "https://fosstodon.org/users/rust/statuses/111222333",
            &instances,
        )
        .unwrap() else {
            panic!("expected Mastodon post");
        };
        assert_eq!(alt.url, "https://fosstodon.org/@rust/111222333");
        assert_eq!(alt.oembed_endpoint(), "https://fosstodon.org/api/oembed");

        // Unlisted host is rejected.
        assert!(
            parse_url_with_instances("https://unlisted.example/@user/12345", &instances).is_none()
        );
    }
}
