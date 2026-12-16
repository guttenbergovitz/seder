//! Outbound content lifecycle webhooks (ADR 0018).
//!
//! Dispatches asynchronous HTTP POST notifications with HMAC-SHA256 signatures
//! (`X-Seder-Signature`), 10-second per-attempt timeout, and 3-attempt
//! exponential backoff (1s, 5s, 25s) on `record.published`, `record.unpublished`,
//! and `record.deleted`.

use schema::{WebhookDefinition, WebhookEvent};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use storage::Record;

const TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_DELAYS_SECS: [u64; 2] = [1, 5];

/// Computes lowercase hex HMAC-SHA256 of `body` keyed by `secret` (ADR 0018).
pub fn sign_payload(secret: &str, body: &[u8]) -> String {
    const BLOCK: usize = 64;
    let key = secret.as_bytes();
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        key_block[..digest.len()].copy_from_slice(&digest);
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
    inner.update(body);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let mac = outer.finalize();
    let mut hex = String::with_capacity(64);
    for byte in mac {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Resolves a webhook `secret` field, expanding `${ENV_VAR}` syntax when present.
pub fn resolve_secret(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(var_name) = raw.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        let var_name = var_name.trim();
        if var_name.is_empty() {
            return None;
        }
        std::env::var(var_name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    } else {
        Some(raw.to_string())
    }
}

/// Formats the current UTC wall-clock time as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    // Civil date conversion (Howard Hinnant's algorithm) without extra crates.
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Builds the ADR 0018 JSON payload for a content lifecycle event.
pub fn build_payload(event: WebhookEvent, record: &Record) -> Value {
    json!({
        "event": event.as_str(),
        "type": record.record_type,
        "id": record.id,
        "timestamp": now_rfc3339(),
        "data": record.data,
    })
}

fn deliver_once(
    url: &str,
    event: WebhookEvent,
    body: &[u8],
    signature: Option<&str>,
) -> Result<(), String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .build();
    let agent: ureq::Agent = config.into();
    let mut req = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header(
            "User-Agent",
            concat!("seder-cms/", env!("CARGO_PKG_VERSION")),
        )
        .header("X-Seder-Event", event.as_str());
    if let Some(sig) = signature {
        req = req.header("X-Seder-Signature", sig);
    }
    let response = req
        .send(body)
        .map_err(|e| format!("transport error: {e}"))?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("HTTP {status}"))
    }
}

async fn deliver_with_retries(
    webhook: WebhookDefinition,
    event: WebhookEvent,
    body: Vec<u8>,
    retry_delays: &[Duration],
) -> Result<(), String> {
    let signature = resolve_secret(webhook.secret.as_deref()).map(|s| sign_payload(&s, &body));
    let mut last_error = String::new();
    let total_attempts = retry_delays.len() + 1;
    for attempt in 0..total_attempts {
        if attempt > 0 {
            tokio::time::sleep(retry_delays[attempt - 1]).await;
        }
        let url = webhook.url.clone();
        let body_clone = body.clone();
        let sig_clone = signature.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            deliver_once(&url, event, &body_clone, sig_clone.as_deref())
        })
        .await
        .map_err(|e| format!("webhook task join error: {e}"))?;
        match outcome {
            Ok(()) => return Ok(()),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// Fires all matching configured webhooks asynchronously without blocking the caller.
pub fn dispatch_async(webhooks: &[WebhookDefinition], event: WebhookEvent, record: &Record) {
    let matching: Vec<WebhookDefinition> = webhooks
        .iter()
        .filter(|wh| wh.events.contains(&event) && wh.types.matches(&record.record_type))
        .cloned()
        .collect();
    if matching.is_empty() {
        return;
    }
    let payload = build_payload(event, record);
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let delays: Vec<Duration> = RETRY_DELAYS_SECS
        .iter()
        .map(|secs| Duration::from_secs(*secs))
        .collect();
    for webhook in matching {
        let body = body.clone();
        let delays = delays.clone();
        handle.spawn(async move {
            let name = webhook.name.clone();
            if let Err(error) = deliver_with_retries(webhook, event, body, &delays).await {
                eprintln!(
                    "webhook '{name}' failed for {} after {} attempts: {error}",
                    event.as_str(),
                    delays.len() + 1
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::WebhookTypes;

    #[test]
    fn hmac_sha256_matches_rfc4231_test_vector() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let sig = sign_payload("Jefe", b"what do ya want for nothing?");
        assert_eq!(
            sig,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn resolve_secret_handles_literals_and_env_interpolation() {
        assert_eq!(resolve_secret(None), None);
        assert_eq!(resolve_secret(Some("  ")), None);
        assert_eq!(
            resolve_secret(Some("plain-secret")),
            Some("plain-secret".to_string())
        );
        assert_eq!(
            resolve_secret(Some("${SEDER_TEST_UNSET_WEBHOOK_SECRET_999}")),
            None
        );
    }

    #[test]
    fn build_payload_matches_adr_0018_shape() {
        let record = Record {
            id: "rec-1".into(),
            record_type: "articles".into(),
            revision: 2,
            data: json!({ "title": "Hello", "slug": "hello" }),
            locale: None,
            base_id: None,
            created_by: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let payload = build_payload(WebhookEvent::RecordPublished, &record);
        assert_eq!(payload["event"], "record.published");
        assert_eq!(payload["type"], "articles");
        assert_eq!(payload["id"], "rec-1");
        assert_eq!(payload["data"]["title"], "Hello");
        assert!(payload["timestamp"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z') && ts.len() == 20));
    }

    #[test]
    fn webhook_type_filter_matches_wildcard_and_lists() {
        assert!(WebhookTypes::default().matches("articles"));
        assert!(WebhookTypes::List(vec!["articles".into(), "pages".into()]).matches("pages"));
        assert!(!WebhookTypes::List(vec!["articles".into()]).matches("pages"));
    }
}
