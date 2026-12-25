//! Lightweight pure-Rust S3-compatible object storage client using AWS
//! Signature Version 4 (`AWS4-HMAC-SHA256`) for Cloudflare R2, Hetzner Object
//! Storage, Backblaze B2, Tigris, `MinIO`, and AWS S3 (ADR 0081 Pillar 3,
//! `seder-aze.64`).

use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::{
    env, io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Configuration for optional S3-compatible media storage (`MEDIA_S3_*`).
#[derive(Clone)]
pub struct S3Config {
    /// Service endpoint URL.
    pub endpoint: String,
    /// Bucket name.
    pub bucket: String,
    /// Signing region.
    pub region: String,
    /// Access key identifier.
    pub access_key_id: String,
    /// Secret access key.
    pub secret_access_key: String,
    /// Key prefix applied to every object.
    pub prefix: String,
    /// Whether to address the bucket in the path rather than the host name.
    pub force_path_style: bool,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .field("force_path_style", &self.force_path_style)
            .finish_non_exhaustive()
    }
}

impl S3Config {
    /// Reads `MEDIA_S3_*` environment variables. Returns `Ok(None)` when
    /// `MEDIA_S3_BUCKET` is unset so local disk storage remains the default.
    ///
    /// # Errors
    ///
    /// Returns a message if a bucket is configured but the other S3 settings are missing or invalid.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(bucket) = env::var("MEDIA_S3_BUCKET")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };
        let endpoint = env::var("MEDIA_S3_ENDPOINT")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .ok_or("MEDIA_S3_ENDPOINT must be set when MEDIA_S3_BUCKET is configured")?;
        validate_endpoint(&endpoint)?;
        let access_key_id = env::var("MEDIA_S3_ACCESS_KEY_ID")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or("MEDIA_S3_ACCESS_KEY_ID must be set when MEDIA_S3_BUCKET is configured")?;
        let secret_access_key = env::var("MEDIA_S3_SECRET_ACCESS_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or("MEDIA_S3_SECRET_ACCESS_KEY must be set when MEDIA_S3_BUCKET is configured")?;
        let region = env::var("MEDIA_S3_REGION")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "auto".to_string());
        let prefix = env::var("MEDIA_S3_PREFIX")
            .ok()
            .map_or_default(|v| v.trim().trim_matches('/').to_string());
        let force_path_style = match env::var("MEDIA_S3_FORCE_PATH_STYLE") {
            Ok(raw) => parse_strict_bool("MEDIA_S3_FORCE_PATH_STYLE", &raw)?,
            Err(_) => true,
        };
        Ok(Some(Self {
            endpoint,
            bucket,
            region,
            access_key_id,
            secret_access_key,
            prefix,
            force_path_style,
        }))
    }

    /// # Errors
    ///
    /// Fails if the configured endpoint is not a valid URL with a host.
    pub fn object_url_and_path(&self, key: &str) -> Result<(String, String, String), io::Error> {
        let full_key = if self.prefix.is_empty() {
            key.trim_start_matches('/').to_string()
        } else {
            format!("{}/{}", self.prefix, key.trim_start_matches('/'))
        };
        let encoded_key = encode_s3_path(&full_key);
        let parsed = url::Url::parse(&self.endpoint).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid MEDIA_S3_ENDPOINT")
        })?;
        let scheme = parsed.scheme();
        let host_str = parsed.host_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid MEDIA_S3_ENDPOINT")
        })?;
        let base_host = match parsed.port() {
            Some(port) => format!("{host_str}:{port}"),
            None => host_str.to_owned(),
        };
        if self.force_path_style {
            let canonical_uri = format!("/{}/{}", encode_segment(&self.bucket), encoded_key);
            let url = format!("{scheme}://{base_host}{canonical_uri}");
            Ok((url, base_host, canonical_uri))
        } else {
            let host = format!("{}.{base_host}", self.bucket);
            let canonical_uri = format!("/{encoded_key}");
            let url = format!("{scheme}://{host}{canonical_uri}");
            Ok((url, host, canonical_uri))
        }
    }

    /// Computes AWS `SigV4` headers (`authorization`, `x-amz-date`, `x-amz-content-sha256`).
    #[must_use]
    pub fn sign_headers(
        &self,
        method: &str,
        host: &str,
        canonical_uri: &str,
        payload: &[u8],
        unix_secs: u64,
    ) -> [(String, String); 3] {
        let (date_stamp, amz_date) = format_amz_utc(unix_secs);
        let payload_hash = sha256_hex(payload);
        let canonical_headers =
            format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n");
        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_request = format!(
            "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );

        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access_key_id
        );
        [
            ("authorization".to_string(), authorization),
            ("x-amz-date".to_string(), amz_date),
            ("x-amz-content-sha256".to_string(), payload_hash),
        ]
    }

    fn agent() -> ureq::Agent {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(30)))
            // A signed request is never followed to another host: the signature is for
            // this endpoint only, and a redirect would send it elsewhere.
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into()
    }

    /// # Errors
    ///
    /// Fails if the endpoint is invalid, the request fails or S3 answers with an error status.
    pub fn put_object(&self, key: &str, bytes: &[u8], content_type: &str) -> io::Result<()> {
        let (url, host, canonical_uri) = self.object_url_and_path(key)?;
        let headers = self.sign_headers("PUT", &host, &canonical_uri, bytes, unix_now());
        let agent = Self::agent();
        let mut req = agent.put(&url).header("content-type", content_type);
        for (name, value) in headers {
            req = req.header(&name, &value);
        }
        let resp = req.send(bytes).map_err(io::Error::other)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "S3 PUT {key} failed with HTTP {status}"
            )))
        }
    }

    /// # Errors
    ///
    /// Fails if the endpoint is invalid, the request fails or S3 answers with an error status.
    pub fn get_object(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        let (url, host, canonical_uri) = self.object_url_and_path(key)?;
        let headers = self.sign_headers("GET", &host, &canonical_uri, &[], unix_now());
        let agent = Self::agent();
        let mut req = agent.get(&url);
        for (name, value) in headers {
            req = req.header(&name, &value);
        }
        let mut resp = req.call().map_err(io::Error::other)?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(io::Error::other(format!(
                "S3 GET {key} failed with HTTP {status}"
            )));
        }
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(105 * 1024 * 1024)
            .read_to_vec()
            .map_err(io::Error::other)?;
        Ok(Some(bytes))
    }

    /// # Errors
    ///
    /// Fails if the endpoint is invalid, the request fails or S3 answers with an error status.
    pub fn delete_object(&self, key: &str) -> io::Result<()> {
        let (url, host, canonical_uri) = self.object_url_and_path(key)?;
        let headers = self.sign_headers("DELETE", &host, &canonical_uri, &[], unix_now());
        let agent = Self::agent();
        let mut req = agent.delete(&url);
        for (name, value) in headers {
            req = req.header(&name, &value);
        }
        let resp = req.call().map_err(io::Error::other)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) || status == 404 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "S3 DELETE {key} failed with HTTP {status}"
            )))
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Converts Unix epoch seconds into `(YYYYMMDD, YYYYMMDDTHHMMSSZ)` in UTC.
fn format_amz_utc(secs: u64) -> (String, String) {
    let days = (secs / 86_400).cast_signed();
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    let date_stamp = format!("{year:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{min:02}{sec:02}Z");
    (date_stamp, amz_date)
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let d = Sha256::digest(key);
        key_block[..d.len()].copy_from_slice(&d);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_hash);
    out
}

fn encode_s3_path(key: &str) -> String {
    key.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_and_signs_path_style_and_virtual_hosted_requests() {
        // 2026-12-16T00:00:00Z = 1797379200
        let (date, amz) = format_amz_utc(1_797_379_200);
        assert_eq!(date, "20261216");
        assert_eq!(amz, "20261216T000000Z");

        let cfg = S3Config {
            endpoint: "https://acct.r2.cloudflarestorage.com".into(),
            bucket: "seder-media".into(),
            region: "auto".into(),
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "SECRETEXAMPLE".into(),
            prefix: "prod".into(),
            force_path_style: true,
        };
        let (url, host, uri) = cfg.object_url_and_path("originals/abc.png").unwrap();
        assert_eq!(
            url,
            "https://acct.r2.cloudflarestorage.com/seder-media/prod/originals/abc.png"
        );
        assert_eq!(host, "acct.r2.cloudflarestorage.com");
        assert_eq!(uri, "/seder-media/prod/originals/abc.png");

        let headers = cfg.sign_headers("PUT", &host, &uri, b"hello", 1_797_379_200);
        assert!(headers[0]
            .1
            .starts_with("AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20261216/auto/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="));
        assert_eq!(headers[1].1, "20261216T000000Z");
        assert_eq!(headers[2].1.len(), 64);
    }
}

fn parse_strict_bool(name: &str, raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!(
            "{name} must be a boolean (1/0, true/false, yes/no, on/off), got '{other}'"
        )),
    }
}

/// Accepts `https://host[:port][/path]`, or plain `http` only for a loopback host (a local
/// `MinIO`, including IPv6 `[::1]`). Parsed via `url::Url` so empty hosts, embedded
/// credentials, queries, and fragments are strictly refused (`seder-k9s.8`).
fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    if endpoint
        .split_once("://")
        .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with('/'))
    {
        return Err("MEDIA_S3_ENDPOINT must include a non-empty host".into());
    }
    let parsed = url::Url::parse(endpoint)
        .map_err(|_| "MEDIA_S3_ENDPOINT must be a valid https:// (or loopback http://) URL")?;
    let Some(host) = parsed.host() else {
        return Err("MEDIA_S3_ENDPOINT must include a non-empty host".into());
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("MEDIA_S3_ENDPOINT must not contain credentials, a query or a fragment".into());
    }
    let loopback = match host {
        url::Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(addr) => addr.is_loopback(),
        url::Host::Ipv6(addr) => addr.is_loopback(),
    };
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err("MEDIA_S3_ENDPOINT must use https (http is allowed for localhost only)".into()),
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::{parse_strict_bool, validate_endpoint};

    #[test]
    fn endpoints_must_be_https_unless_local() {
        assert!(validate_endpoint("https://acct.r2.cloudflarestorage.com").is_ok());
        assert!(validate_endpoint("http://localhost:9000").is_ok());
        assert!(validate_endpoint("http://127.0.0.1:9000").is_ok());
        assert!(validate_endpoint("http://[::1]:9000").is_ok());
        assert!(validate_endpoint("http://minio.internal").is_err());
        assert!(validate_endpoint("https://").is_err());
        assert!(validate_endpoint("https:///bucket").is_err());
        assert!(validate_endpoint("https://user:pw@s3.example.test").is_err());
        assert!(validate_endpoint("https://s3.example.test/?x=1").is_err());
        assert!(validate_endpoint("https://s3.example.test/#frag").is_err());
        assert!(validate_endpoint("s3.example.test").is_err());

        assert!(parse_strict_bool("FLAG", "1").unwrap());
        assert!(!parse_strict_bool("FLAG", "false").unwrap());
        assert!(parse_strict_bool("FLAG", "maybe").is_err());
    }
}
