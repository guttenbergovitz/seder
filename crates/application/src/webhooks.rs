//! Outbound content lifecycle webhooks (ADR 0018, durable since 0.45).
//!
//! Each matching delivery is stored before its first attempt and retried with
//! exponential backoff (1 s, 5 s, 25 s, 125 s, 625 s) until it succeeds or is marked
//! `failed`. Deliveries survive restarts. Requests are HMAC-SHA256 signed
//! (`X-Seder-Signature`) with a 10-second per-attempt timeout.

use schema::{WebhookDefinition, WebhookEvent};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use storage::Record;

const TIMEOUT: Duration = Duration::from_secs(10);

/// Computes lowercase hex HMAC-SHA256 of `body` keyed by `secret` (ADR 0018).
#[must_use]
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
#[must_use]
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

/// Validates that every configured webhook and form `webhook_secret` resolves to a non-empty
/// value (refusing unset `${ENV_VAR}` references as a startup configuration error).
///
/// # Errors
///
/// Returns a message naming a webhook whose signing secret is missing.
pub fn validate_secrets(registry: &schema::Registry) -> Result<(), String> {
    for webhook in &registry.webhooks {
        if let Some(raw) = webhook.secret.as_deref().filter(|s| !s.trim().is_empty()) {
            if resolve_secret(Some(raw)).is_none() {
                return Err(format!(
                    "webhook '{}' secret '{}' does not resolve to a non-empty value",
                    webhook.name, raw
                ));
            }
        }
    }
    for (form_key, form) in &registry.forms {
        if let Some(raw) = form
            .webhook_secret
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            if resolve_secret(Some(raw)).is_none() {
                return Err(format!(
                    "form '{form_key}' webhook_secret '{raw}' does not resolve to a non-empty value"
                ));
            }
        }
    }
    Ok(())
}

fn generate_event_id() -> String {
    let mut bytes = [0_u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Formats the current UTC wall-clock time as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .cast_signed();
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

/// Builds the ADR 0018 JSON payload for a content lifecycle event, including a unique
/// `event_id` and the record `revision` for receiver deduplication and ordering.
#[must_use]
pub fn build_payload(event: WebhookEvent, record: &Record) -> Value {
    let mut payload = json!({
        "event_id": generate_event_id(),
        "event": event.as_str(),
        "type": record.record_type,
        "id": record.id,
        "revision": record.revision,
        "timestamp": now_rfc3339(),
        "data": record.data,
    });
    // A translation event names its locale; a record event keeps its shape.
    if matches!(
        event,
        WebhookEvent::TranslationPublished | WebhookEvent::TranslationUnpublished
    ) {
        payload["locale"] = json!(record.locale);
    }
    payload
}

/// Backoff after each failed attempt, in seconds. One delivery gets this many
/// retries after its first attempt, then it is marked `failed`.
/// How long a worker holds a delivery while sending it.
const DELIVERY_LEASE_SECS: i64 = 60;

const BACKOFF_SECS: [i64; 5] = [1, 5, 25, 125, 625];
#[expect(clippy::cast_possible_wrap, reason = "length of a five-element array")]
const MAX_ATTEMPTS: i64 = BACKOFF_SECS.len() as i64 + 1;

/// Delivered and failed deliveries are purged this long after their last update. Pending ones
/// are kept until they are sent or fail.
pub const DELIVERY_RETENTION_SECS: i64 = 30 * 24 * 60 * 60;

/// Current time as Unix seconds, the clock used by stored deliveries.
/// Event name of a queued form notification email. Its rows carry the notification
/// instead of an endpoint, so the same durable queue and retry policy apply.
pub const FORM_EMAIL_EVENT: &str = "form.email";

/// The durable row for a form notification email. Its rows carry the notification
/// instead of an endpoint, so the same queue and retry policy apply.
#[must_use]
pub fn form_email_delivery(
    form_key: &str,
    form: &schema::FormDefinition,
    submission: &crate::FormSubmission,
) -> storage::WebhookDelivery {
    let body = serde_json::json!({
        "form_key": form_key,
        "form": form,
        "submission": {
            "id": submission.id,
            "form_key": submission.form_key,
            "data": submission.data,
            "status": submission.status,
            "submitted_at": submission.submitted_at,
            "ip_hash": submission.ip_hash,
        }
    });
    let now = unix_now();
    storage::WebhookDelivery {
        subject: Some(submission.id.clone()),
        id: 0,
        webhook: format!("form-email:{form_key}"),
        url: "mailto:form-notification".to_string(),
        event: FORM_EMAIL_EVENT.to_string(),
        body: body.to_string(),
        signature: None,
        signature_v2: None,
        signed_at: None,
        status: "pending".to_string(),
        attempts: 0,
        last_error: None,
        next_attempt_at: now,
        created_at: now,
        updated_at: now,
    }
}

/// Sends one queued form email. Without SMTP there is nothing to send, so the row
/// completes instead of retrying forever.
async fn send_form_email(body: &str) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let form_key = value["form_key"].as_str().unwrap_or_default().to_string();
    let form: schema::FormDefinition =
        serde_json::from_value(value["form"].clone()).map_err(|e| e.to_string())?;
    let raw = &value["submission"];
    let submission = crate::FormSubmission {
        id: raw["id"].as_str().unwrap_or_default().to_string(),
        form_key: raw["form_key"].as_str().unwrap_or_default().to_string(),
        data: raw["data"].clone(),
        status: raw["status"].as_str().unwrap_or("unread").to_string(),
        submitted_at: raw["submitted_at"].as_str().unwrap_or_default().to_string(),
        ip_hash: raw["ip_hash"].as_str().map(str::to_string),
    };
    crate::mailer::Mailer::from_env()
        .send_form_notification(&form_key, &form, &submission)
        .await
        .map(|_| ())
}

/// The durable row for a form submission posted to an endpoint (unsigned helper).
#[must_use]
pub fn form_webhook_delivery(
    url: &str,
    form_key: &str,
    submission: &crate::FormSubmission,
) -> storage::WebhookDelivery {
    build_form_webhook_delivery(url, None, form_key, submission)
}

/// The durable row for a form submission posted to an endpoint, signed with `webhook_secret`
/// (literal or `${ENV_VAR}`) when configured.
///
/// # Errors
///
/// Returns a message if the payload cannot be built or a signing secret is missing.
pub fn form_webhook_delivery_signed(
    url: &str,
    raw_secret: Option<&str>,
    form_key: &str,
    submission: &crate::FormSubmission,
) -> Result<storage::WebhookDelivery, String> {
    let secret = match (raw_secret, resolve_secret(raw_secret)) {
        (Some(raw), None) if !raw.trim().is_empty() => {
            return Err(format!(
                "form '{form_key}' webhook_secret '{raw}' does not resolve to a non-empty value"
            ));
        }
        (_, resolved) => resolved,
    };
    Ok(build_form_webhook_delivery(
        url,
        secret.as_deref(),
        form_key,
        submission,
    ))
}

fn build_form_webhook_delivery(
    url: &str,
    secret: Option<&str>,
    form_key: &str,
    submission: &crate::FormSubmission,
) -> storage::WebhookDelivery {
    let body = serde_json::json!({
        "event_id": generate_event_id(),
        "event": "form.submitted",
        "form": form_key,
        "submission": {
            "id": submission.id,
            "submitted_at": submission.submitted_at,
            "data": submission.data,
        }
    })
    .to_string();
    let now = unix_now();
    let signature = secret.map(|key| sign_payload(key, body.as_bytes()));
    let signature_v2 = secret.map(|key| sign_payload(key, format!("{now}.{body}").as_bytes()));
    storage::WebhookDelivery {
        subject: Some(submission.id.clone()),
        id: 0,
        webhook: format!("form:{form_key}"),
        url: url.to_string(),
        event: "form.submitted".to_string(),
        body,
        signature,
        signature_v2,
        signed_at: secret.map(|_| now),
        status: "pending".to_string(),
        attempts: 0,
        last_error: None,
        next_attempt_at: now,
        created_at: now,
        updated_at: now,
    }
}

/// Every delivery a form submission queues: its endpoint (signed when `webhook_secret` is
/// configured) and its notification email (only when SMTP and recipients are configured).
/// They are stored with the submission, in one transaction.
///
/// # Errors
///
/// Returns a message if the payload cannot be built or a signing secret is missing.
pub fn form_submission_deliveries(
    form_key: &str,
    form: &schema::FormDefinition,
    submission: &crate::FormSubmission,
    email_deliverable: bool,
) -> Result<Vec<storage::WebhookDelivery>, String> {
    let mut deliveries = Vec::new();
    if let Some(url) = &form.webhook_url {
        deliveries.push(form_webhook_delivery_signed(
            url,
            form.webhook_secret.as_deref(),
            form_key,
            submission,
        )?);
    }
    if email_deliverable {
        deliveries.push(form_email_delivery(form_key, form, submission));
    }
    Ok(deliveries)
}

/// Current Unix time in seconds.
#[must_use]
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

fn deliver_once(
    url: &str,
    event: &str,
    body: &[u8],
    signature: Option<&str>,
    signature_v2: Option<(i64, &str)>,
    delivery_id: i64,
) -> Result<(), String> {
    deliver_once_to(
        url,
        event,
        body,
        signature,
        signature_v2,
        delivery_id,
        allow_private_targets(),
    )
}

/// Whether deliveries may reach loopback and private addresses. Off unless the operator
/// sets `WEBHOOK_ALLOW_PRIVATE_HOSTS=1`, for receivers on the same machine or network.
fn allow_private_targets() -> bool {
    std::env::var("WEBHOOK_ALLOW_PRIVATE_HOSTS").is_ok_and(|value| value.trim() == "1")
}

/// Whether an address is one a delivery must not reach by default: loopback, private,
/// link-local, shared (CGNAT), documentation, multicast and unspecified ranges, for IPv4
/// and IPv6, including IPv4 mapped into IPv6.
#[must_use]
pub fn is_private_target(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || (a == 100 && (b & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_target(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Resolves like the default resolver, then drops private addresses. A name whose only
/// addresses are private fails here, so the connection is never opened.
#[derive(Debug)]
struct PublicTargetResolver;

impl ureq::unversioned::resolver::Resolver for PublicTargetResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        use ureq::unversioned::resolver::DefaultResolver;
        let found = ureq::unversioned::resolver::Resolver::resolve(
            &DefaultResolver::default(),
            uri,
            config,
            timeout,
        )?;
        let mut public = found.clone();
        public.truncate(0);
        for addr in found.iter().filter(|addr| !is_private_target(addr.ip())) {
            public.push(*addr);
        }
        if public.is_empty() {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "webhook target resolves only to private addresses",
            )));
        }
        Ok(public)
    }
}

fn deliver_once_to(
    url: &str,
    event: &str,
    body: &[u8],
    signature: Option<&str>,
    signature_v2: Option<(i64, &str)>,
    delivery_id: i64,
    allow_private: bool,
) -> Result<(), String> {
    // No redirects: a 3xx would send the request to a target that was never checked.
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let agent = if allow_private {
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::new(),
            ureq::unversioned::resolver::DefaultResolver::default(),
        )
    } else {
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::new(),
            PublicTargetResolver,
        )
    };
    let mut req = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header(
            "User-Agent",
            concat!("seder-cms/", env!("CARGO_PKG_VERSION")),
        )
        .header("X-Seder-Event", event)
        // Stable across retries, so a receiver can drop a repeated delivery.
        .header("X-Seder-Delivery", delivery_id.to_string());
    if let Some(sig) = signature {
        req = req.header("X-Seder-Signature", sig);
    }
    if let Some((signed_at, sig)) = signature_v2 {
        req = req
            .header("X-Seder-Timestamp", signed_at.to_string())
            .header("X-Seder-Signature-V2", sig);
    }
    let response = req.send(body).map_err(|e| match e {
        ureq::Error::Io(ref io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            format!("target refused: {io}")
        }
        other => format!("transport error: {other}"),
    })?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("HTTP {status}"))
    }
}

/// The durable rows for one event: one per matching webhook, signed at this point so
/// the secret itself is not stored. Stored by the change that caused the event.
///
/// # Errors
///
/// Returns a message if the payload cannot be built or a signing secret is missing.
pub fn deliveries(
    webhooks: &[WebhookDefinition],
    event: WebhookEvent,
    record: &Record,
) -> Result<Vec<storage::WebhookDelivery>, Box<dyn std::error::Error + Send + Sync>> {
    let matching: Vec<&WebhookDefinition> = webhooks
        .iter()
        .filter(|wh| wh.events.contains(&event) && wh.types.matches(&record.record_type))
        .collect();
    if matching.is_empty() {
        return Ok(Vec::new());
    }
    let body = serde_json::to_string(&build_payload(event, record))?;
    let now = unix_now();
    let mut rows = Vec::with_capacity(matching.len());
    for webhook in &matching {
        // A configured secret that does not resolve (unset `${VAR}`) is a configuration
        // error and must never turn into an unsigned delivery or be silently dropped.
        let secret = match (
            webhook.secret.as_deref(),
            resolve_secret(webhook.secret.as_deref()),
        ) {
            (Some(raw), None) if !raw.trim().is_empty() => {
                return Err(format!(
                    "webhook '{}' secret '{}' does not resolve to a non-empty value",
                    webhook.name, raw
                )
                .into());
            }
            (_, resolved) => resolved,
        };
        let signature = secret
            .as_deref()
            .map(|key| sign_payload(key, body.as_bytes()));
        // Signs the time too, so a receiver can reject a copy sent later (replay).
        let signature_v2 = secret
            .as_deref()
            .map(|key| sign_payload(key, format!("{now}.{body}").as_bytes()));
        rows.push(storage::WebhookDelivery {
            subject: Some(record.id.clone()),
            id: 0,
            webhook: webhook.name.clone(),
            url: webhook.url.clone(),
            event: event.as_str().to_string(),
            body: body.clone(),
            signature,
            signature_v2,
            signed_at: secret.as_ref().map(|_| now),
            status: "pending".to_string(),
            attempts: 0,
            last_error: None,
            next_attempt_at: now,
            created_at: now,
            updated_at: now,
        });
    }
    Ok(rows)
}

/// Attempts every due delivery once and records the outcome. Returns how many
/// deliveries were attempted.
///
/// # Errors
///
/// Fails if deliveries cannot be read, claimed or updated in the repository.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn process_due(
    repository: &dyn storage::Repository,
    limit: i64,
) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
    let now = unix_now();
    let due = repository.due_webhook_deliveries(now, limit).await?;
    let mut attempted = 0usize;
    for mut delivery in due {
        // Claim before sending: `claim_webhook_delivery` atomically increments `attempts`
        // and moves `next_attempt_at` to `lease_until`. A worker that crashes mid-send
        // leaves the attempt counted and the lease to expire so retries stay bounded.
        let lease_until = now + DELIVERY_LEASE_SECS;
        if !repository
            .claim_webhook_delivery(delivery.id, delivery.next_attempt_at, lease_until)
            .await?
        {
            continue;
        }
        delivery.attempts += 1;
        delivery.next_attempt_at = lease_until;

        // If previous mid-flight crashes already exhausted all attempts, mark failed cleanly.
        if delivery.attempts > MAX_ATTEMPTS {
            delivery.status = "failed".to_string();
            delivery.attempts = MAX_ATTEMPTS;
            delivery.updated_at = unix_now();
            delivery.last_error = Some(
                delivery
                    .last_error
                    .unwrap_or_else(|| "delivery exhausted attempts across worker crashes".into()),
            );
            let _ = repository
                .complete_webhook_delivery(&delivery, lease_until)
                .await?;
            continue;
        }

        attempted += 1;
        let delivery_id = delivery.id;
        let url = delivery.url.clone();
        let event = delivery.event.clone();
        let body_text = delivery.body.clone();
        let body = delivery.body.clone().into_bytes();
        let signature = delivery.signature.clone();
        let signature_v2 = match (delivery.signed_at, delivery.signature_v2.clone()) {
            (Some(at), Some(sig)) => Some((at, sig)),
            _ => None,
        };
        let outcome = if event == FORM_EMAIL_EVENT {
            send_form_email(&body_text).await
        } else {
            tokio::task::spawn_blocking(move || {
                let v2 = signature_v2.as_ref().map(|(at, sig)| (*at, sig.as_str()));
                deliver_once(&url, &event, &body, signature.as_deref(), v2, delivery_id)
            })
            .await
            .map_err(|e| format!("webhook task join error: {e}"))?
        };
        let finished_at = unix_now();
        delivery.updated_at = finished_at;
        match outcome {
            Ok(()) => {
                delivery.status = "delivered".to_string();
                delivery.last_error = None;
                crate::observability::record_webhook_delivery(
                    crate::observability::WebhookDeliveryOutcome::Delivered,
                );
                tracing::info!(
                    delivery_id = delivery.id,
                    event = %delivery.event,
                    attempts = delivery.attempts,
                    "Webhook delivery succeeded"
                );
            }
            Err(error) => {
                if delivery.attempts >= MAX_ATTEMPTS {
                    delivery.status = "failed".to_string();
                    crate::observability::record_webhook_delivery(
                        crate::observability::WebhookDeliveryOutcome::Failed,
                    );
                    tracing::error!(
                        delivery_id = delivery.id,
                        event = %delivery.event,
                        attempts = delivery.attempts,
                        error = %error,
                        "Webhook delivery exhausted retries and failed"
                    );
                } else {
                    let wait = BACKOFF_SECS[usize::try_from(delivery.attempts - 1).unwrap_or(0)];
                    delivery.next_attempt_at = finished_at + wait;
                    crate::observability::record_webhook_delivery(
                        crate::observability::WebhookDeliveryOutcome::Retrying,
                    );
                    tracing::warn!(
                        delivery_id = delivery.id,
                        event = %delivery.event,
                        attempts = delivery.attempts,
                        retry_in_secs = wait,
                        error = %error,
                        "Webhook delivery attempt failed; scheduled retry"
                    );
                }
                delivery.last_error = Some(error);
            }
        }
        // CAS against our acquired lease so a slow worker whose lease expired cannot
        // overwrite a newer worker's delivery state.
        let _ = repository
            .complete_webhook_delivery(&delivery, lease_until)
            .await?;
    }
    Ok(attempted)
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
        assert_eq!(payload["revision"], 2);
        assert!(payload["event_id"]
            .as_str()
            .is_some_and(|id| id.len() == 32));
        assert_eq!(payload["data"]["title"], "Hello");
        assert!(payload["timestamp"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z') && ts.len() == 20));
    }

    #[test]
    fn validate_secrets_refuses_unresolved_env_vars_and_form_webhooks_sign_payloads() {
        let bad_registry = schema::Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text }
webhooks:
  - name: deploy
    url: https://hooks.example.test/deploy
    events: [record.published]
    secret: "${SEDER_TEST_UNSET_SECRET_XYZ}"
"#,
        )
        .unwrap();
        assert!(validate_secrets(&bad_registry).is_err());

        let bad_form = schema::Registry::from_yaml(
            r#"
forms:
  contact:
    name: Contact
    webhook_url: https://hooks.example.test/form
    webhook_secret: "${SEDER_TEST_UNSET_FORM_SECRET_XYZ}"
    fields:
      email: { type: email }
"#,
        )
        .unwrap();
        assert!(validate_secrets(&bad_form).is_err());

        let submission = crate::FormSubmission {
            id: "sub-42".into(),
            form_key: "contact".into(),
            data: json!({ "email": "ada@example.test" }),
            status: "unread".into(),
            submitted_at: "1700000000".into(),
            ip_hash: None,
        };
        let signed = form_webhook_delivery_signed(
            "https://hooks.example.test/form",
            Some("form-signing-secret"),
            "contact",
            &submission,
        )
        .unwrap();
        assert_eq!(
            signed.signature.as_deref(),
            Some(sign_payload("form-signing-secret", signed.body.as_bytes()).as_str())
        );
        assert!(signed.signature_v2.is_some());
        assert!(signed.signed_at.is_some());
        let parsed: Value = serde_json::from_str(&signed.body).unwrap();
        assert!(parsed["event_id"].as_str().is_some_and(|s| s.len() == 32));
    }

    #[test]
    fn webhook_type_filter_matches_wildcard_and_lists() {
        assert!(WebhookTypes::default().matches("articles"));
        assert!(WebhookTypes::List(vec!["articles".into(), "pages".into()]).matches("pages"));
        assert!(!WebhookTypes::List(vec!["articles".into()]).matches("pages"));
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};

    /// A redirect must not be followed: the redirect target never receives a connection.
    #[test]
    fn a_redirect_is_not_followed_to_its_target() {
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_port = target.local_addr().unwrap().port();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let result = deliver_once_to(
            &format!("http://127.0.0.1:{port}/hook"),
            "test",
            b"{}",
            None,
            None,
            1,
            true,
        );
        server.join().unwrap();
        assert_eq!(result, Err("HTTP 302".to_string()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        match target.accept() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            other => panic!("the redirect target was contacted: {other:?}"),
        }
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;
    use std::io::ErrorKind;
    use std::net::IpAddr;

    #[test]
    fn private_and_reserved_addresses_are_recognised() {
        for private in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "169.254.10.1",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            let ip: IpAddr = private.parse().unwrap();
            assert!(is_private_target(ip), "{private} should be private");
        }
        for public in ["8.8.8.8", "93.184.216.34", "2606:4700:4700::1111"] {
            let ip: IpAddr = public.parse().unwrap();
            assert!(!is_private_target(ip), "{public} should be public");
        }
    }

    /// A loopback receiver is refused by default: the connection is never opened.
    #[test]
    fn loopback_delivery_is_refused_without_opt_in() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let result = deliver_once_to(
            &format!("http://127.0.0.1:{port}/hook"),
            "test",
            b"{}",
            None,
            None,
            1,
            false,
        );
        let error = result.expect_err("loopback must be refused");
        assert!(error.starts_with("target refused"), "{error}");
        std::thread::sleep(std::time::Duration::from_millis(100));
        match listener.accept() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            other => panic!("a connection reached the refused target: {other:?}"),
        }
    }
}
