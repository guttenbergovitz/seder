//! oEmbed metadata for videos and posts (ADR 0056).

use schema::{
    embed::{Embed, Post},
    video::VideoRef,
};
use serde_json::{Map, Value};
use std::{sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: u64 = 64 * 1024;
const MAX_TEXT: usize = 300;
const MAX_POST_TEXT: usize = 1_000;

/// Why a lookup produced no value.
#[derive(Debug, PartialEq, Eq)]
pub enum LookupError {
    /// The link is not from a supported provider; the message says which
    /// links are.
    Unsupported(&'static str),
    /// The provider could not be reached or answered with an error; the
    /// link itself is still valid.
    Provider(String),
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(message) => formatter.write_str(message),
            Self::Provider(message) => write!(formatter, "The provider did not answer: {message}"),
        }
    }
}

/// Recognises a video link and adds the provider's title, author,
/// thumbnail and size. Blocking; call it off the async runtime.
///
/// # Errors
///
/// Fails if the link is not a supported provider or the provider lookup fails.
pub fn lookup_video(link: &str) -> Result<Value, LookupError> {
    let video = schema::video::parse_url(link).ok_or(LookupError::Unsupported(
        "Use a YouTube, Vimeo or Dailymotion video link.",
    ))?;
    let oembed = fetch(
        video.provider.oembed_endpoint(),
        &video.canonical_url(),
        &[],
    )?;
    Ok(metadata(&video, &oembed))
}

/// Recognises a video, post or map link for rich text. Videos and posts add
/// oEmbed metadata; maps are parsed only. Blocking.
///
/// # Errors
///
/// Fails if the link is not a supported provider or the provider lookup fails.
pub fn lookup(link: &str) -> Result<Value, LookupError> {
    let embed = schema::embed::parse_url(link).ok_or(LookupError::Unsupported(
        "Use a YouTube, Vimeo, Dailymotion, X, Bluesky, Google Maps or OpenStreetMap link.",
    ))?;
    match embed {
        Embed::Video(_) => lookup_video(link),
        Embed::Post(post) => {
            // X is asked to leave out its script and tracking.
            let options: &[(&str, &str)] = match post.provider {
                schema::embed::PostProvider::X => &[("omit_script", "1"), ("dnt", "true")],
                schema::embed::PostProvider::Bluesky | schema::embed::PostProvider::Mastodon => &[],
            };
            let endpoint = post.oembed_endpoint();
            let oembed = fetch(&endpoint, &post.url, options)?;
            Ok(post_metadata(&post, &oembed))
        }
        embed @ Embed::Map(_) => Ok(embed.to_value(link)),
    }
}

/// Requests an oEmbed endpoint for a canonical link built by Seder.
fn fetch(endpoint: &str, link: &str, options: &[(&str, &str)]) -> Result<Value, LookupError> {
    // ponytail: ring lacks post-quantum key exchange, which rustls now
    // flags; these requests carry public metadata only, and ring avoids
    // aws-lc's C toolchain in release builds. Switch to aws-lc-rs when the
    // build image has it.
    #[expect(
        deprecated,
        reason = "rustls ring provider constructor is deprecated upstream; no replacement in the pinned version"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .tls_config(tls)
        .build()
        .into();
    let mut request = agent
        .get(endpoint)
        .query("url", link)
        .query("format", "json");
    for (key, value) in options {
        request = request.query(*key, *value);
    }
    let mut response = request
        .call()
        .map_err(|error| LookupError::Provider(error.to_string()))?;
    // Some providers answer an unknown link with 200 and plain text.
    response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_json()
        .map_err(|_| LookupError::Provider("no details for this link".to_string()))
}

/// A post's author and plain text; the provider's markup is discarded.
fn post_metadata(post: &Post, oembed: &Value) -> Value {
    let mut value = Embed::Post(post.clone()).to_value(&post.url);
    if let Some(object) = value.as_object_mut() {
        if let Some(author) = oembed.get("author_name").and_then(Value::as_str) {
            let author: String = author.trim().chars().take(MAX_TEXT).collect();
            if !author.is_empty() {
                object.insert("author".into(), author.into());
            }
        }
        let text = oembed
            .get("html")
            .and_then(Value::as_str)
            .and_then(post_text);
        if let Some(text) = text {
            object.insert("text".into(), text.into());
        }
    }
    value
}

/// The text of the first paragraph in provider HTML, without tags.
fn post_text(html: &str) -> Option<String> {
    let start = html.find("<p")?;
    let start = start + html[start..].find('>')? + 1;
    let end = start + html[start..].find("</p>")?;
    let inner = html[start..end].replace("<br>", " ").replace("<br/>", " ");
    let mut text = String::new();
    let mut in_tag = false;
    for c in inner.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = decode_entities(&text);
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(MAX_POST_TEXT).collect();
    (!text.is_empty()).then_some(text)
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        if let Some(c) = decoded {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The stored value: the parsed video plus plain, bounded oEmbed fields.
/// Provider HTML is ignored; values the schema would reject are dropped.
fn metadata(video: &VideoRef, oembed: &Value) -> Value {
    let mut value = video.to_value();
    let Some(object) = value.as_object_mut() else {
        return value;
    };
    let mut extra = Map::new();
    for (key, source) in [("title", "title"), ("author", "author_name")] {
        if let Some(text) = oembed.get(source).and_then(Value::as_str) {
            let text: String = text.trim().chars().take(MAX_TEXT).collect();
            if !text.is_empty() {
                extra.insert(key.into(), text.into());
            }
        }
    }
    if let Some(link) = oembed.get("thumbnail_url").and_then(Value::as_str) {
        extra.insert("thumbnail".into(), link.into());
    }
    for key in ["width", "height"] {
        let size = oembed.get(key).and_then(|size| {
            size.as_u64()
                .or_else(|| size.as_str().and_then(|text| text.parse().ok()))
        });
        if let Some(size) = size {
            extra.insert(key.into(), size.into());
        }
    }
    for (key, field) in extra {
        let mut candidate = Value::Object(object.clone());
        candidate[&key] = field.clone();
        if schema::video::validate(&candidate, "video").is_ok() {
            object.insert(key, field);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn keeps_plain_bounded_metadata_and_drops_provider_html() {
        let video = schema::video::parse_url("https://youtu.be/dQw4w9WgXcQ").unwrap();
        let oembed = json!({
            "title": "  Harbour tour  ", "author_name": "Port of Gdańsk",
            "thumbnail_url": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg",
            "width": 200, "height": "113", "html": "<iframe src=\"https://evil.example\"></iframe>"
        });
        assert_eq!(
            metadata(&video, &oembed),
            json!({
                "provider": "youtube", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "id": "dQw4w9WgXcQ",
                "title": "Harbour tour", "author": "Port of Gdańsk",
                "thumbnail": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", "width": 200, "height": 113
            })
        );
        let foreign = json!({"thumbnail_url": "https://tracker.example/pixel.gif", "width": 0});
        assert_eq!(metadata(&video, &foreign), video.to_value());
        assert!(matches!(
            lookup_video("https://example.com/video"),
            Err(LookupError::Unsupported(_))
        ));
        assert!(matches!(
            lookup("https://example.com/video"),
            Err(LookupError::Unsupported(_))
        ));
        let map = lookup("https://www.openstreetmap.org/#map=16/54.4469/18.5717").unwrap();
        assert_eq!(
            map,
            json!({"provider": "openstreetmap", "url": "https://www.openstreetmap.org/#map=16/54.4469/18.5717"})
        );
    }

    #[test]
    fn keeps_post_text_and_author_without_markup() {
        let post = match schema::embed::parse_url("https://twitter.com/NASA/status/123?s=20") {
            Some(Embed::Post(post)) => post,
            other => panic!("{other:?}"),
        };
        let oembed = json!({
            "author_name": "NASA",
            "html": "<blockquote class=\"twitter-tweet\"><p lang=\"en\" dir=\"ltr\">Liftoff &amp; <a href=\"https://t.co/x\">orbit</a>!<br>Next: Mars &#x1F680;</p>&mdash; NASA (@NASA) <a href=\"https://x.com\">Dec 1</a></blockquote><script src=\"https://platform.twitter.com/widgets.js\"></script>"
        });
        assert_eq!(
            post_metadata(&post, &oembed),
            json!({"provider": "x", "url": "https://x.com/NASA/status/123", "author": "NASA", "text": "Liftoff & orbit! Next: Mars 🚀"})
        );
        assert!(schema::embed::validate(&post_metadata(&post, &oembed), "e").is_ok());
    }

    #[test]
    #[ignore = "contacts YouTube, Vimeo, Dailymotion, X and Bluesky; run with --ignored"]
    fn looks_up_live_providers() {
        for link in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://vimeo.com/76979871",
            // Any public video; replace the ID if it is removed.
            "https://www.dailymotion.com/video/xc4epni",
        ] {
            let value = lookup_video(link).unwrap_or_else(|error| panic!("{link}: {error}"));
            assert!(value["title"].is_string(), "{link}: {value}");
            assert!(value["thumbnail"].is_string(), "{link}: {value}");
        }
        for link in [
            "https://twitter.com/Interior/status/507185938620219395",
            // Any public post; replace it if it is removed.
            "https://bsky.app/profile/bsky.app/post/3n4dlnvtgi22g",
        ] {
            let value = lookup(link).unwrap_or_else(|error| panic!("{link}: {error}"));
            assert!(value["text"].is_string(), "{link}: {value}");
            assert!(
                schema::embed::validate(&value, "e").is_ok(),
                "{link}: {value}"
            );
        }
    }

    #[test]
    fn requests_the_canonical_link_and_reports_provider_failures() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in [
                ("200 OK", r#"{"title":"Pier","width":640,"height":360}"#),
                ("404 Not Found", "{}"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                requests.push(line);
                write!(stream, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        let video =
            schema::video::parse_url("https://m.youtube.com/watch?v=dQw4w9WgXcQ&t=9").unwrap();
        let lookup_at = |video: &VideoRef, endpoint: &str| {
            fetch(endpoint, &video.canonical_url(), &[]).map(|oembed| metadata(video, &oembed))
        };
        let endpoint = format!("http://{address}/oembed");
        let value = lookup_at(&video, &endpoint).unwrap();
        assert_eq!(value["title"], "Pier");
        assert_eq!(value["width"], 640);
        assert!(matches!(
            lookup_at(&video, &endpoint),
            Err(LookupError::Provider(_))
        ));
        let requests = server.join().unwrap();
        assert!(
            requests[0].starts_with("GET /oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ&format=json "),
            "{}",
            requests[0]
        );
    }
}
