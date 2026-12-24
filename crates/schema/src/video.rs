//! Video values from allowlisted providers (ADR 0056).

use crate::validate::FieldError;
use serde_json::{Map, Value};

const MAX_TEXT: usize = 300;
const MAX_CAPTION: usize = 500;
const MAX_URL: usize = 2_048;
const MAX_DIMENSION: u64 = 10_000;
const KEYS: [&str; 10] = [
    "provider",
    "url",
    "id",
    "hash",
    "title",
    "author",
    "thumbnail",
    "width",
    "height",
    "caption",
];

/// A supported video host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// `YouTube` (privacy-enhanced `youtube-nocookie.com` player).
    YouTube,
    /// Vimeo (with `dnt=1` player).
    Vimeo,
    /// Dailymotion.
    Dailymotion,
}

impl Provider {
    /// Every supported video provider in canonical order.
    pub const ALL: [Self; 3] = [Self::YouTube, Self::Vimeo, Self::Dailymotion];

    /// Stable serialisation key for this video provider.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::YouTube => "youtube",
            Self::Vimeo => "vimeo",
            Self::Dailymotion => "dailymotion",
        }
    }

    /// Human-readable display name for this video provider.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
            Self::Vimeo => "Vimeo",
            Self::Dailymotion => "Dailymotion",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.key() == key)
    }

    /// The provider's oEmbed endpoint; the video link goes in `url`.
    #[must_use]
    pub fn oembed_endpoint(self) -> &'static str {
        match self {
            Self::YouTube => "https://www.youtube.com/oembed",
            Self::Vimeo => "https://vimeo.com/api/oembed.json",
            Self::Dailymotion => "https://www.dailymotion.com/services/oembed",
        }
    }

    /// Hosts that thumbnails may come from.
    fn thumbnail_host(self, host: &str) -> bool {
        match self {
            Self::YouTube => host == "i.ytimg.com" || host == "img.youtube.com",
            Self::Vimeo => host == "i.vimeocdn.com",
            Self::Dailymotion => host.ends_with(".dmcdn.net"),
        }
    }
}

/// A recognised video: provider, ID and, for unlisted Vimeo videos, the
/// privacy hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoRef {
    /// Hosting provider recognised from the URL.
    pub provider: Provider,
    /// Provider-specific video identifier.
    pub id: String,
    /// Optional privacy hash for unlisted Vimeo videos.
    pub hash: Option<String>,
}

impl VideoRef {
    /// The canonical public link, which is also sent to oEmbed.
    #[must_use]
    pub fn canonical_url(&self) -> String {
        match (self.provider, &self.hash) {
            (Provider::YouTube, _) => format!("https://www.youtube.com/watch?v={}", self.id),
            (Provider::Vimeo, Some(hash)) => format!("https://vimeo.com/{}/{hash}", self.id),
            (Provider::Vimeo, None) => format!("https://vimeo.com/{}", self.id),
            (Provider::Dailymotion, _) => {
                format!("https://www.dailymotion.com/video/{}", self.id)
            }
        }
    }

    /// The player loaded after a click; fixed origins only.
    #[must_use]
    pub fn player_url(&self) -> String {
        match (self.provider, &self.hash) {
            (Provider::YouTube, _) => {
                format!(
                    "https://www.youtube-nocookie.com/embed/{}?autoplay=1",
                    self.id
                )
            }
            (Provider::Vimeo, Some(hash)) => format!(
                "https://player.vimeo.com/video/{}?h={hash}&dnt=1&autoplay=1",
                self.id
            ),
            (Provider::Vimeo, None) => {
                format!(
                    "https://player.vimeo.com/video/{}?dnt=1&autoplay=1",
                    self.id
                )
            }
            (Provider::Dailymotion, _) => {
                format!(
                    "https://www.dailymotion.com/embed/video/{}?autoplay=1",
                    self.id
                )
            }
        }
    }

    /// The stored value before any oEmbed metadata is added.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut value = Map::new();
        value.insert("provider".into(), self.provider.key().into());
        value.insert("url".into(), self.canonical_url().into());
        value.insert("id".into(), self.id.clone().into());
        if let Some(hash) = &self.hash {
            value.insert("hash".into(), hash.clone().into());
        }
        Value::Object(value)
    }
}

fn token(
    text: &str,
    allowed: impl Fn(char) -> bool,
    length: std::ops::RangeInclusive<usize>,
) -> bool {
    length.contains(&text.len()) && text.chars().all(allowed)
}

fn youtube_id(id: &str) -> bool {
    token(
        id,
        |c| c.is_ascii_alphanumeric() || c == '-' || c == '_',
        11..=11,
    )
}

fn vimeo_id(id: &str) -> bool {
    token(id, |c| c.is_ascii_digit(), 1..=12)
}

fn vimeo_hash(hash: &str) -> bool {
    token(hash, |c| c.is_ascii_hexdigit(), 6..=20)
}

fn dailymotion_id(id: &str) -> bool {
    token(id, |c| c.is_ascii_alphanumeric(), 5..=12)
}

/// Recognises a pasted video link. Other hosts and forms return `None`.
#[must_use]
pub fn parse_url(input: &str) -> Option<VideoRef> {
    let input = input.trim();
    if input.len() > MAX_URL {
        return None;
    }
    let url = url::Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url
        .host_str()?
        .trim_start_matches("www.")
        .trim_start_matches("m.");
    let segments: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    let query = |key: &str| {
        url.query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    let video = |provider, id: String, hash: Option<String>| Some(VideoRef { provider, id, hash });
    match (host, segments.as_slice()) {
        ("youtube.com" | "music.youtube.com", ["watch"]) => query("v")
            .filter(|id| youtube_id(id))
            .and_then(|id| video(Provider::YouTube, id, None)),
        ("youtube.com" | "youtube-nocookie.com", ["embed" | "shorts" | "live" | "v", id])
        | ("youtu.be", [id])
            if youtube_id(id) =>
        {
            video(Provider::YouTube, (*id).to_string(), None)
        }
        ("vimeo.com", [id]) if vimeo_id(id) => video(Provider::Vimeo, (*id).to_string(), None),
        ("vimeo.com", [id, hash]) if vimeo_id(id) && vimeo_hash(hash) => video(
            Provider::Vimeo,
            (*id).to_string(),
            Some((*hash).to_string()),
        ),
        ("vimeo.com", ["channels", _, id] | ["groups", _, "videos", id]) if vimeo_id(id) => {
            video(Provider::Vimeo, (*id).to_string(), None)
        }
        ("player.vimeo.com", ["video", id]) if vimeo_id(id) => video(
            Provider::Vimeo,
            (*id).to_string(),
            query("h").filter(|hash| vimeo_hash(hash)),
        ),
        ("dailymotion.com", ["video" | "embed", id] | ["embed", "video", id])
        | ("dai.ly", [id])
            if dailymotion_id(id) =>
        {
            video(Provider::Dailymotion, (*id).to_string(), None)
        }
        _ => None,
    }
}

fn error(path: &str, message: impl Into<String>) -> FieldError {
    FieldError {
        path: path.to_string(),
        message: message.into(),
    }
}

/// Checks a stored video value. The link must name the same video as
/// `provider`, `id` and `hash`; text is plain and bounded.
///
/// # Errors
///
/// Returns a [`FieldError`] if `value` is not a valid video object, references an
/// unsupported provider or mismatched link, contains unknown keys, has an untrusted
/// thumbnail host, or violates text/dimension limits.
pub fn validate(value: &Value, path: &str) -> Result<VideoRef, FieldError> {
    let object = value
        .as_object()
        .ok_or_else(|| error(path, "expected a video link or object"))?;
    if let Some(key) = object.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(error(&format!("{path}.{key}"), "unknown key"));
    }
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let provider = text("provider")
        .and_then(Provider::from_key)
        .ok_or_else(|| {
            error(
                &format!("{path}.provider"),
                "expected youtube, vimeo or dailymotion",
            )
        })?;
    let url = text("url").ok_or_else(|| error(&format!("{path}.url"), "expected a link"))?;
    let parsed = parse_url(url)
        .ok_or_else(|| error(&format!("{path}.url"), "not a supported video link"))?;
    let expected = VideoRef {
        provider,
        id: text("id").unwrap_or_default().to_string(),
        hash: text("hash").map(str::to_string),
    };
    if parsed != expected {
        return Err(error(
            &format!("{path}.url"),
            "the link does not match provider, id and hash",
        ));
    }
    for (key, max) in [
        ("title", MAX_TEXT),
        ("author", MAX_TEXT),
        ("caption", MAX_CAPTION),
    ] {
        match object.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) if text.chars().count() <= max => {}
            Some(_) => {
                return Err(error(
                    &format!("{path}.{key}"),
                    format!("expected text of at most {max} characters"),
                ))
            }
        }
    }
    match object.get("thumbnail") {
        None | Some(Value::Null) => {}
        Some(Value::String(link)) => {
            let allowed = url::Url::parse(link).is_ok_and(|link| {
                link.scheme() == "https"
                    && link.as_str().len() <= MAX_URL
                    && link
                        .host_str()
                        .is_some_and(|host| provider.thumbnail_host(host))
            });
            if !allowed {
                return Err(error(
                    &format!("{path}.thumbnail"),
                    format!("expected an HTTPS image from {}", provider.name()),
                ));
            }
        }
        Some(_) => return Err(error(&format!("{path}.thumbnail"), "expected a link")),
    }
    for key in ["width", "height"] {
        match object.get(key) {
            None | Some(Value::Null) => {}
            Some(value)
                if value
                    .as_u64()
                    .is_some_and(|size| (1..=MAX_DIMENSION).contains(&size)) => {}
            Some(_) => {
                return Err(error(
                    &format!("{path}.{key}"),
                    format!("expected a size from 1 to {MAX_DIMENSION}"),
                ))
            }
        }
    }
    Ok(expected)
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

/// Escaped HTML for a valid video: a link to the video with its thumbnail
/// that a script may replace with `data-player` on click (ADR 0056).
///
/// # Errors
///
/// Returns a [`FieldError`] if `value` fails [`validate`].
pub fn render_html(value: &Value, path: &str) -> Result<String, FieldError> {
    let video = validate(value, path)?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    };
    let title = text("title").unwrap_or("Video");
    let size = |key: &str| value.get(key).and_then(Value::as_u64);
    let ratio = match (size("width"), size("height")) {
        (Some(width), Some(height)) => format!(" style=\"aspect-ratio: {width} / {height}\""),
        _ => " style=\"aspect-ratio: 16 / 9\"".to_string(),
    };
    let thumbnail = text("thumbnail").map_or_else(String::new, |link| {
        format!("<img src=\"{}\" alt=\"\" loading=\"lazy\">", escape(link))
    });
    let caption = text("caption").map_or_else(String::new, |caption| {
        format!("<figcaption>{}</figcaption>", escape(caption))
    });
    Ok(format!(
        "<figure class=\"seder-video\"><a class=\"seder-video__link\" href=\"{}\" data-player=\"{}\" data-title=\"{}\"{ratio}>{thumbnail}<span class=\"seder-video__play\">Play video: {} ({})</span></a>{caption}</figure>",
        escape(&video.canonical_url()),
        escape(&video.player_url()),
        escape(title),
        escape(title),
        video.provider.name(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognises_common_links_and_rejects_others() {
        let youtube = |id: &str| {
            Some(VideoRef {
                provider: Provider::YouTube,
                id: id.into(),
                hash: None,
            })
        };
        for link in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42",
            "https://m.youtube.com/watch?feature=share&v=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
            "http://youtube.com/live/dQw4w9WgXcQ",
        ] {
            assert_eq!(parse_url(link), youtube("dQw4w9WgXcQ"), "{link}");
        }
        let vimeo = |hash: Option<&str>| {
            Some(VideoRef {
                provider: Provider::Vimeo,
                id: "76979871".into(),
                hash: hash.map(Into::into),
            })
        };
        assert_eq!(parse_url("https://vimeo.com/76979871"), vimeo(None));
        assert_eq!(
            parse_url("https://vimeo.com/channels/staffpicks/76979871"),
            vimeo(None)
        );
        assert_eq!(
            parse_url("https://vimeo.com/76979871/8272103f6e"),
            vimeo(Some("8272103f6e"))
        );
        assert_eq!(
            parse_url("https://player.vimeo.com/video/76979871?h=8272103f6e"),
            vimeo(Some("8272103f6e"))
        );
        let dailymotion = Some(VideoRef {
            provider: Provider::Dailymotion,
            id: "x8abc12".into(),
            hash: None,
        });
        assert_eq!(
            parse_url("https://www.dailymotion.com/video/x8abc12"),
            dailymotion
        );
        assert_eq!(parse_url("https://dai.ly/x8abc12"), dailymotion);
        for link in [
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/playlist?list=PL123",
            "https://evil.example/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "javascript:alert(1)",
            "ftp://vimeo.com/76979871",
            "https://vimeo.com/user/76979871",
        ] {
            assert_eq!(parse_url(link), None, "{link}");
        }
    }

    #[test]
    fn validates_stored_values_and_renders_a_click_to_load_link() {
        let value = json!({
            "provider": "youtube", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "id": "dQw4w9WgXcQ",
            "title": "Harbour <tour>", "author": "Port", "thumbnail": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg",
            "width": 480, "height": 270, "caption": "Gdańsk & Sopot"
        });
        assert!(validate(&value, "video").is_ok());
        assert_eq!(
            render_html(&value, "video").unwrap(),
            "<figure class=\"seder-video\"><a class=\"seder-video__link\" href=\"https://www.youtube.com/watch?v=dQw4w9WgXcQ\" data-player=\"https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?autoplay=1\" data-title=\"Harbour &lt;tour&gt;\" style=\"aspect-ratio: 480 / 270\"><img src=\"https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg\" alt=\"\" loading=\"lazy\"><span class=\"seder-video__play\">Play video: Harbour &lt;tour&gt; (YouTube)</span></a><figcaption>Gdańsk &amp; Sopot</figcaption></figure>"
        );
        let invalid = [
            (
                json!({"provider": "youtube", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "aaaaaaaaaaa"}),
                "video.url",
            ),
            (
                json!({"provider": "vimeo", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ"}),
                "video.url",
            ),
            (
                json!({"provider": "other", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ"}),
                "video.provider",
            ),
            (
                json!({"provider": "youtube", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ", "thumbnail": "https://tracker.example/x.jpg"}),
                "video.thumbnail",
            ),
            (
                json!({"provider": "youtube", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ", "html": "<script>"}),
                "video.html",
            ),
            (
                json!({"provider": "youtube", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ", "width": 0}),
                "video.width",
            ),
            (json!("https://youtu.be/dQw4w9WgXcQ"), "video"),
        ];
        for (value, path) in invalid {
            assert_eq!(validate(&value, "video").unwrap_err().path, path, "{value}");
        }
        let unlisted = parse_url("https://vimeo.com/76979871/8272103f6e").unwrap();
        assert!(validate(&unlisted.to_value(), "video").is_ok());
        assert_eq!(
            unlisted.player_url(),
            "https://player.vimeo.com/video/76979871?h=8272103f6e&dnt=1&autoplay=1"
        );
    }
}
