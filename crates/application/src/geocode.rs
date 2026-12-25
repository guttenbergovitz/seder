//! Keyless forward and reverse geocoding via Photon with bounded TTL caching (ADR 0074).

use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Public Photon instance used when no other endpoint is configured.
pub const DEFAULT_PHOTON_URL: &str = "https://photon.komoot.io";
const CACHE_TTL: Duration = Duration::from_mins(15);
const MAX_CACHE_ENTRIES: usize = 500;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One place returned by a geocoding search.
#[derive(Debug, Clone, PartialEq)]
pub struct GeocodeResult {
    /// Latitude in decimal degrees.
    pub lat: f64,
    /// Longitude in decimal degrees.
    pub lng: f64,
    /// Short name of the place.
    pub label: String,
    /// Formatted postal address.
    pub address: String,
}

impl GeocodeResult {
    /// JSON representation of the place.
    #[must_use]
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "lat": self.lat,
            "lng": self.lng,
            "label": self.label,
            "address": self.address,
            "map_url": schema::location::default_osm_url(self.lat, self.lng),
        })
    }
}

struct CacheEntry {
    expires_at: Instant,
    results: Vec<GeocodeResult>,
}

static GEOCODE_CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    GEOCODE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(key: &str) -> Option<Vec<GeocodeResult>> {
    let now = Instant::now();
    let guard = cache().lock().ok()?;
    guard
        .get(key)
        .filter(|entry| entry.expires_at > now)
        .map(|entry| entry.results.clone())
}

fn cache_put(key: String, results: Vec<GeocodeResult>) {
    if let Ok(mut guard) = cache().lock() {
        let now = Instant::now();
        guard.retain(|_, entry| entry.expires_at > now);
        if guard.len() >= MAX_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(
            key,
            CacheEntry {
                expires_at: now + CACHE_TTL,
                results,
            },
        );
    }
}

/// Forward-geocodes a free-text query via Photon (`PHOTON_URL` or `photon.komoot.io`).
///
/// # Errors
///
/// Returns a message if the input is out of range or the geocoding service fails or returns an unusable reply.
pub async fn forward_geocode(base_url: &str, query: &str) -> Result<Vec<GeocodeResult>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err("query must be between 1 and 200 characters".to_owned());
    }
    let cache_key = format!("fwd:{base_url}:{}", trimmed.to_ascii_lowercase());
    if let Some(cached) = cache_get(&cache_key) {
        return Ok(cached);
    }

    let url = format!(
        "{}/api?q={}&limit=5",
        base_url.trim_end_matches('/'),
        percent_encode(trimmed),
    );
    let results = fetch_photon(url).await?;
    cache_put(cache_key, results.clone());
    Ok(results)
}

/// Reverse-geocodes `(lat, lng)` via Photon (`PHOTON_URL` or `photon.komoot.io`).
///
/// # Errors
///
/// Returns a message if the input is out of range or the geocoding service fails or returns an unusable reply.
pub async fn reverse_geocode(
    base_url: &str,
    lat: f64,
    lng: f64,
) -> Result<Vec<GeocodeResult>, String> {
    if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
        return Err("latitude must be between -90 and 90".to_owned());
    }
    if !lng.is_finite() || !(-180.0..=180.0).contains(&lng) {
        return Err("longitude must be between -180 and 180".to_owned());
    }
    let cache_key = format!("rev:{base_url}:{lat:.5}:{lng:.5}");
    if let Some(cached) = cache_get(&cache_key) {
        return Ok(cached);
    }

    let url = format!(
        "{}/reverse?lat={lat:.6}&lon={lng:.6}&limit=5",
        base_url.trim_end_matches('/'),
    );
    let results = fetch_photon(url).await?;
    cache_put(cache_key, results.clone());
    Ok(results)
}

async fn fetch_photon(url: String) -> Result<Vec<GeocodeResult>, String> {
    tokio::task::spawn_blocking(move || {
        #[expect(deprecated, reason = "rustls ring provider constructor is deprecated upstream; no replacement in the pinned version")]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(std::sync::Arc::new(provider))
            .build();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .tls_config(tls)
            .user_agent(concat!("SederCMS/", env!("CARGO_PKG_VERSION")))
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let mut response = agent
            .get(&url)
            .call()
            .map_err(|error| format!("geocoder request failed: {error}"))?;
        let body: Value = response
            .body_mut()
            .read_json()
            .map_err(|error| format!("invalid geocoder JSON: {error}"))?;
        Ok(parse_photon_features(&body))
    })
    .await
    .map_err(|error| format!("geocoder task failed: {error}"))?
}

/// Parses a Photon `GeoJSON` `FeatureCollection` into bounded `GeocodeResult` items.
pub fn parse_photon_features(body: &Value) -> Vec<GeocodeResult> {
    let Some(features) = body.get("features").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for feature in features.iter().take(5) {
        let Some(coords) = feature
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        if coords.len() < 2 {
            continue;
        }
        let (Some(lng), Some(lat)) = (coords[0].as_f64(), coords[1].as_f64()) else {
            continue;
        };
        if !lat.is_finite()
            || !lng.is_finite()
            || !(-90.0..=90.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lng)
        {
            continue;
        }
        let props = feature.get("properties").and_then(Value::as_object);
        let name = props
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let parts: Vec<&str> = ["street", "housenumber", "postcode", "city", "country"]
            .into_iter()
            .filter_map(|key| props.and_then(|p| p.get(key)).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let address = parts.join(", ");
        let label = if !name.is_empty() {
            name.to_owned()
        } else if !address.is_empty() {
            address.clone()
        } else {
            format!("{lat:.5}, {lng:.5}")
        };
        results.push(GeocodeResult {
            lat,
            lng,
            label,
            address,
        });
    }
    results
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push_str("%20"),
            other => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{other:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_photon_geojson_and_encodes_queries() {
        let sample = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "geometry": {"type": "Point", "coordinates": [18.6466, 54.352]},
                    "properties": {
                        "name": "Gdańsk Main Town Hall",
                        "street": "Długa",
                        "housenumber": "46",
                        "city": "Gdańsk",
                        "country": "Poland"
                    }
                }
            ]
        });
        let parsed = parse_photon_features(&sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].lat, 54.352);
        assert_eq!(parsed[0].lng, 18.6466);
        assert_eq!(parsed[0].label, "Gdańsk Main Town Hall");
        assert_eq!(parsed[0].address, "Długa, 46, Gdańsk, Poland");
        assert_eq!(percent_encode("Długa 46"), "D%C5%82uga%2046");
    }
}
