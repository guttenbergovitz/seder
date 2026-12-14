//! oEmbed metadata for video fields (ADR 0056).

use schema::video::{parse_url, VideoRef};
use serde_json::{Map, Value};
use std::{sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: u64 = 64 * 1024;
const MAX_TEXT: usize = 300;

/// Why a lookup produced no value.
#[derive(Debug, PartialEq, Eq)]
pub enum LookupError {
    /// The link is not from a supported provider.
    Unsupported,
    /// The provider could not be reached or answered with an error; the
    /// link itself is still valid.
    Provider(String),
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => {
                formatter.write_str("Use a YouTube, Vimeo or Dailymotion video link.")
            }
            Self::Provider(message) => write!(formatter, "The provider did not answer: {message}"),
        }
    }
}

/// Recognises `link` and adds the provider's title, author, thumbnail and
/// size. Blocking; call it off the async runtime.
pub fn lookup(link: &str) -> Result<Value, LookupError> {
    let video = parse_url(link).ok_or(LookupError::Unsupported)?;
    let endpoint = video.provider.oembed_endpoint();
    lookup_at(&video, endpoint)
}

fn lookup_at(video: &VideoRef, endpoint: &str) -> Result<Value, LookupError> {
    // ponytail: ring lacks post-quantum key exchange, which rustls now
    // flags; these requests carry public metadata only, and ring avoids
    // aws-lc's C toolchain in release builds. Switch to aws-lc-rs when the
    // build image has it.
    #[allow(deprecated)]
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
    // Only the canonical link built from the parsed ID is sent.
    let mut response = agent
        .get(endpoint)
        .query("url", video.canonical_url())
        .query("format", "json")
        .call()
        .map_err(|error| LookupError::Provider(error.to_string()))?;
    // Some providers answer an unknown video with 200 and plain text.
    let response: Value = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_json()
        .map_err(|_| LookupError::Provider("no details for this video".to_string()))?;
    Ok(metadata(video, &response))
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
        let video = parse_url("https://youtu.be/dQw4w9WgXcQ").unwrap();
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
        assert_eq!(
            lookup("https://example.com/video"),
            Err(LookupError::Unsupported)
        );
    }

    #[test]
    #[ignore = "contacts YouTube, Vimeo and Dailymotion; run with --ignored"]
    fn looks_up_live_providers() {
        for link in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://vimeo.com/76979871",
            // Any public video; replace the ID if it is removed.
            "https://www.dailymotion.com/video/xc4epni",
        ] {
            let value = lookup(link).unwrap_or_else(|error| panic!("{link}: {error}"));
            assert!(value["title"].is_string(), "{link}: {value}");
            assert!(value["thumbnail"].is_string(), "{link}: {value}");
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
        let video = parse_url("https://m.youtube.com/watch?v=dQw4w9WgXcQ&t=9").unwrap();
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
