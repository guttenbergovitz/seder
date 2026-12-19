//! Public form definitions and submissions.

use super::*;

pub(super) async fn get_form_definition(
    Extension(state): Extension<AppState>,
    Path(form_key): Path<String>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key) else {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown form '{form_key}'."),
            None,
        );
    };
    Json(serde_json::json!({
        "key": form_key,
        "name": form.name,
        "description": form.description,
        "submit_label": form.submit_label.as_deref().unwrap_or("Submit"),
        "confirmation": form.confirmation.as_deref().unwrap_or("Thank you for your submission."),
        "honeypot": form.honeypot,
        "fields": form.fields,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(super) struct FormSubmitRequest {
    pub(super) data: Value,
}

pub(super) fn check_form_rate_limit(bucket_key: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static BUCKETS: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    let map = BUCKETS.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    let window = Duration::from_secs(60);
    let Ok(mut guard) = map.lock() else {
        return true;
    };
    let entries = guard.entry(bucket_key.to_string()).or_default();
    entries.retain(|ts| now.duration_since(*ts) < window);
    if entries.len() >= 10 {
        return false;
    }
    entries.push(now);
    true
}

pub(super) async fn submit_form(
    Extension(state): Extension<AppState>,
    Path(form_key): Path<String>,
    peer: crate::client_ip::Peer,
    headers: HeaderMap,
    Json(payload): Json<FormSubmitRequest>,
) -> Response {
    let Some(form) = state.registry.forms.get(&form_key).cloned() else {
        return problem(
            StatusCode::NOT_FOUND,
            "Not found",
            format!("Unknown form '{form_key}'."),
            None,
        );
    };
    let client_ip = crate::client_ip::client_ip(&headers, peer.0);
    let ip_hash = auth::hash_token(&client_ip);
    let bucket_key = format!("{form_key}:{ip_hash}");
    if !check_form_rate_limit(&bucket_key) {
        return problem(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests",
            "Please wait a moment before submitting this form again.",
            None,
        );
    }

    let confirmation = form
        .confirmation
        .as_deref()
        .unwrap_or("Thank you for your submission.");

    // Honeypot check: silently accept without persisting or notifying if a bot filled the trap.
    if let Some(honeypot) = &form.honeypot {
        let trapped = payload
            .data
            .as_object()
            .and_then(|obj| obj.get(honeypot))
            .and_then(Value::as_str)
            .is_some_and(|val| !val.trim().is_empty());
        if trapped {
            return (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "accepted": true,
                    "message": confirmation,
                })),
            )
                .into_response();
        }
    }

    if let Err(errors) = schema::validate::validate_form_submission(&form, &payload.data) {
        let invalid: Vec<Value> = errors
            .into_iter()
            .map(|e| serde_json::json!({ "path": e.path, "message": e.message }))
            .collect();
        return problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Validation failed",
            "One or more form fields are invalid.",
            Some(Value::Array(invalid)),
        );
    }

    let mut clean_data = payload.data;
    if let (Some(honeypot), Some(obj)) = (&form.honeypot, clean_data.as_object_mut()) {
        obj.remove(honeypot);
    }
    let id = match auth::random_hex(16) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("form submission id error: {error}");
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error",
                "Could not store form submission.",
                None,
            );
        }
    };
    let submission = application::FormSubmission {
        id: id.clone(),
        form_key: form_key.clone(),
        data: clean_data,
        status: "unread".to_string(),
        submitted_at: auth::now_timestamp(),
        ip_hash: Some(ip_hash),
    };
    if let Err(error) = state.service.create_form_submission(&submission).await {
        return map_app_error(error);
    }

    // The webhook is queued in the durable delivery table before the response, so a
    // restart after the submission is stored does not lose it.
    if let Some(webhook_url) = &form.webhook_url {
        if let Err(error) = application::webhooks::enqueue_form_webhook(
            state.service.repository().as_ref(),
            webhook_url,
            &form_key,
            &submission,
        )
        .await
        {
            eprintln!("form webhook could not be queued for '{form_key}': {error}");
        }
    }

    // Email stays a best-effort detached task.
    let form_clone = form.clone();
    let form_key_clone = form_key.clone();
    let submission_clone = submission.clone();
    tokio::spawn(async move {
        let mailer = application::mailer::Mailer::from_env();
        if let Err(error) = mailer
            .send_form_notification(&form_key_clone, &form_clone, &submission_clone)
            .await
        {
            eprintln!("form email notification failed for '{form_key_clone}': {error}");
        }
    });

    (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "id": id,
            "form": form_key,
            "message": confirmation,
        })),
    )
        .into_response()
}
