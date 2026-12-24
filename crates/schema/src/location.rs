//! Validated geographic location field with keyless map rendering (ADR 0074).

use crate::validate::FieldError;
use serde_json::Value;
use std::fmt::Write as _;

const MAX_LABEL_CHARS: usize = 200;
const MAX_ADDRESS_CHARS: usize = 500;
const MAX_URL_CHARS: usize = 2_048;

/// Allowed map link hosts for `location.map_url`.
fn is_supported_map_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    let host = host.split('?').next().unwrap_or_default();
    let host = host.to_ascii_lowercase();
    matches!(
        host.as_str(),
        "www.openstreetmap.org"
            | "openstreetmap.org"
            | "maps.google.com"
            | "www.google.com"
            | "google.com"
            | "maps.app.goo.gl"
            | "maps.apple.com"
    )
}

/// Validates a `location` field value against ADR 0074.
///
/// # Errors
///
/// Returns a [`FieldError`] when `value` is not a valid location object, contains
/// unknown keys, has out-of-range coordinates, exceeds string limits, or uses an
/// unsupported `map_url` host.
pub fn validate(value: &Value, path: &str) -> Result<(), FieldError> {
    let Some(obj) = value.as_object() else {
        return Err(FieldError {
            path: path.to_owned(),
            message: "expected location object with 'lat' and 'lng'".to_owned(),
        });
    };

    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "lat" | "lng" | "label" | "address" | "map_url"
        ) {
            return Err(FieldError {
                path: format!("{path}.{key}"),
                message: format!("unknown location key '{key}'"),
            });
        }
    }

    let lat = obj
        .get("lat")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (-90.0..=90.0).contains(v))
        .ok_or_else(|| FieldError {
            path: format!("{path}.lat"),
            message: "latitude must be a finite number between -90 and 90".to_owned(),
        })?;
    let lng = obj
        .get("lng")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v))
        .ok_or_else(|| FieldError {
            path: format!("{path}.lng"),
            message: "longitude must be a finite number between -180 and 180".to_owned(),
        })?;
    let _ = (lat, lng);

    if let Some(label) = obj.get("label").filter(|v| !v.is_null()) {
        let Some(text) = label.as_str() else {
            return Err(FieldError {
                path: format!("{path}.label"),
                message: "expected string".to_owned(),
            });
        };
        if text.chars().count() > MAX_LABEL_CHARS {
            return Err(FieldError {
                path: format!("{path}.label"),
                message: format!("label exceeds maximum length of {MAX_LABEL_CHARS} characters"),
            });
        }
    }

    if let Some(address) = obj.get("address").filter(|v| !v.is_null()) {
        let Some(text) = address.as_str() else {
            return Err(FieldError {
                path: format!("{path}.address"),
                message: "expected string".to_owned(),
            });
        };
        if text.chars().count() > MAX_ADDRESS_CHARS {
            return Err(FieldError {
                path: format!("{path}.address"),
                message: format!(
                    "address exceeds maximum length of {MAX_ADDRESS_CHARS} characters"
                ),
            });
        }
    }

    if let Some(map_url) = obj.get("map_url").filter(|v| !v.is_null()) {
        let Some(url) = map_url.as_str() else {
            return Err(FieldError {
                path: format!("{path}.map_url"),
                message: "expected string".to_owned(),
            });
        };
        if url.chars().count() > MAX_URL_CHARS || !is_supported_map_url(url) {
            return Err(FieldError {
                path: format!("{path}.map_url"),
                message:
                    "map_url must be an https:// link to OpenStreetMap, Google Maps or Apple Maps"
                        .to_owned(),
            });
        }
    }

    Ok(())
}

/// Builds the keyless default OpenStreetMap URL for `(lat, lng)`.
#[must_use]
pub fn default_osm_url(lat: f64, lng: f64) -> String {
    format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lng:.6}#map=15/{lat:.6}/{lng:.6}")
}

/// Renders an escaped, privacy-first click-to-load location card/link for templates (ADR 0074).
///
/// # Errors
///
/// Returns a [`FieldError`] if `value` fails [`validate`].
pub fn render_html(value: &Value, path: &str) -> Result<String, FieldError> {
    validate(value, path)?;
    let lat = value["lat"].as_f64().unwrap_or(0.0);
    let lng = value["lng"].as_f64().unwrap_or(0.0);
    let label = value["label"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("View on map");
    let address = value["address"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let href = value["map_url"]
        .as_str()
        .map_or_else(|| default_osm_url(lat, lng), str::to_owned);

    let mut out = format!(
        "<figure class='location-embed' data-lat='{lat:.6}' data-lng='{lng:.6}'><a href='{}' rel='noopener noreferrer' target='_blank'>{}</a>",
        escape_html(&href),
        escape_html(label),
    );
    if let Some(addr) = address {
        let _ = write!(out, "<figcaption>{}</figcaption>", escape_html(addr));
    }
    out.push_str("</figure>");
    Ok(out)
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_coordinates_map_urls_and_renders_escaped_osm_link() {
        let valid = json!({
            "lat": 54.352,
            "lng": 18.6466,
            "label": "Gdańsk <Town Hall>",
            "address": "Długa 46"
        });
        assert!(validate(&valid, "venue").is_ok());
        let html = render_html(&valid, "venue").unwrap();
        assert!(html.contains("openstreetmap.org/?mlat=54.352000"));
        assert!(html.contains("Gdańsk &lt;Town Hall&gt;"));
        assert!(html.contains("<figcaption>Długa 46</figcaption>"));

        // Google Maps and Apple Maps links accepted; arbitrary hosts rejected.
        assert!(validate(
            &json!({"lat": 54.35, "lng": 18.64, "map_url": "https://maps.apple.com/?ll=54.35,18.64"}),
            "venue"
        )
        .is_ok());
        assert!(validate(
            &json!({"lat": 54.35, "lng": 18.64, "map_url": "https://maps.google.com/?q=54.35,18.64"}),
            "venue"
        )
        .is_ok());
        assert!(validate(
            &json!({"lat": 54.35, "lng": 18.64, "map_url": "https://evil.example/map"}),
            "venue"
        )
        .is_err());

        // Out-of-range coordinates rejected.
        assert!(validate(&json!({"lat": 91.0, "lng": 0.0}), "venue").is_err());
        assert!(validate(&json!({"lat": 0.0, "lng": -181.0}), "venue").is_err());
    }
}
