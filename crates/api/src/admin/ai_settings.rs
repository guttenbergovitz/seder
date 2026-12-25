//! Settings -> AI assistant administration view and prompt-to-draft endpoint
//! (ADR 0081 Pillar 4, `seder-aze.65`).

use super::{
    csrf_valid, internal_error,
    ui::{
        action, admin_page, badge, escape_html, notice, setting_section, validation_alert,
        BadgeTone, ButtonVariant, Icon,
    },
    AppState, AuthenticatedSession,
};
use application::{
    ai::{self, AiProvider, AiSettings},
    Action, FieldAccess,
};
use axum::{
    extract::{Form, Path},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use std::fmt::Write as _;

pub(super) const AI_SETTINGS_PATH: &str = "/admin/settings/ai";

#[derive(Deserialize)]
pub(super) struct UpdateAiForm {
    csrf_token: String,
    provider: String,
    #[serde(default)]
    endpoint: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    clear_key: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct AiDraftRequest {
    csrf_token: String,
    prompt: String,
}

pub(super) async fn page(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
) -> Response {
    if !session.role.can_manage_users() {
        return (StatusCode::FORBIDDEN, "Administrator access required.").into_response();
    }
    render_page(&state, &session, None, None, StatusCode::OK).await
}

pub(super) async fn update(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Form(form): Form<UpdateAiForm>,
) -> Response {
    if !session.role.can_manage_users() {
        return (StatusCode::FORBIDDEN, "Administrator access required.").into_response();
    }
    if !csrf_valid(&form.csrf_token, &session.csrf_token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if ai::env_override().is_some() {
        return render_page(
            &state,
            &session,
            None,
            Some(&["AI assistant settings are locked by the AI_PROVIDER environment variable."]),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let Some(provider) = AiProvider::parse(&form.provider) else {
        return render_page(
            &state,
            &session,
            None,
            Some(&["Choose a supported AI provider."]),
            StatusCode::BAD_REQUEST,
        )
        .await;
    };
    let (existing, _) = state.service.ai_settings().await;
    let endpoint = form.endpoint.trim().to_string();
    if provider != AiProvider::Disabled && !endpoint.is_empty() {
        if let Err(message) = ai::checked_endpoint(&endpoint) {
            return render_page(
                &state,
                &session,
                None,
                Some(&[message.as_str()]),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
    }
    let api_key = next_api_key(
        &existing,
        provider,
        &form.api_key,
        form.clear_key.is_some(),
        &endpoint,
    );
    let model = if form.model.trim().is_empty() && provider != AiProvider::Disabled {
        provider.default_model().to_string()
    } else {
        form.model.trim().to_string()
    };
    let next = AiSettings {
        provider,
        endpoint,
        model,
        api_key,
    };
    if let Err(error) = state.service.save_ai_settings(&next).await {
        return internal_error(error);
    }
    let actor = super::actor_name(&state, &session).await;
    state
        .service
        .record_audit(
            Some(&session.user_id),
            &actor,
            "ai_settings_change",
            "settings",
            "ai",
            json!({ "provider": next.provider.as_str(), "model": next.model }),
        )
        .await;
    render_page(
        &state,
        &session,
        Some(&format!("AI assistant updated: {}.", next.provider.label())),
        None,
        StatusCode::OK,
    )
    .await
}

/// Generates schema-validated unsaved draft fields from an editor prompt.
pub(super) async fn generate_draft(
    Extension(state): Extension<AppState>,
    Extension(session): Extension<AuthenticatedSession>,
    Path(record_type): Path<String>,
    Json(payload): Json<AiDraftRequest>,
) -> Response {
    if !csrf_valid(&payload.csrf_token, &session.csrf_token) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Invalid CSRF token." })),
        )
            .into_response();
    }
    let Some(def) = state.content_registry.get_type(&record_type).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Unknown content type '{record_type}'.") })),
        )
            .into_response();
    };
    let policy = state
        .service
        .resolve_policy(&record_type, &session.role)
        .await;
    if policy.scope_for(Action::Create) == application::AccessScope::None
        && policy.scope_for(Action::Update) == application::AccessScope::None
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions to draft this content type." })),
        )
            .into_response();
    }
    let (settings, _) = state.service.ai_settings().await;
    if !settings.is_enabled() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "AI assistant is disabled." })),
        )
            .into_response();
    }
    let allowed_fields: Vec<String> = def
        .fields
        .iter()
        .filter(|(key, field)| {
            policy.field_access(key) == FieldAccess::Editable
                && !field.keeps_stored_value_in_editor()
        })
        .map(|(key, _)| key.clone())
        .collect();
    let prompt = payload.prompt;
    let type_key = record_type.clone();
    let result = tokio::task::spawn_blocking(move || {
        ai::generate_draft_fields(&settings, &type_key, &def, &prompt, &allowed_fields)
    })
    .await;
    match result {
        Ok(Ok(fields)) => (StatusCode::OK, Json(json!({ "fields": fields }))).into_response(),
        Ok(Err(error)) => {
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))).into_response()
        }
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn render_page(
    state: &AppState,
    session: &AuthenticatedSession,
    saved_notice: Option<&str>,
    errors: Option<&[&str]>,
    status: StatusCode,
) -> Response {
    let (settings, locked_by_env) = state.service.ai_settings().await;
    let mut body = String::new();
    if let Some(message) = saved_notice {
        body.push_str(&notice(message));
    }
    if let Some(list) = errors {
        body.push_str(&validation_alert(list));
    }
    if locked_by_env {
        body.push_str(&notice(
            "AI assistant configuration is controlled by environment variables (AI_PROVIDER, AI_ENDPOINT, AI_MODEL, AI_API_KEY) and cannot be edited here.",
        ));
    }

    let status_badge = if settings.is_enabled() {
        badge("Enabled", BadgeTone::Success)
    } else {
        badge("Disabled", BadgeTone::Neutral)
    };
    let key_note = match settings.masked_key() {
        Some(masked) => format!(
            "Stored key: <code>{}</code>. Leave blank to keep existing key.",
            escape_html(&masked)
        ),
        None => "No API key stored (optional for local Ollama).".to_string(),
    };

    let options = [
        AiProvider::Disabled,
        AiProvider::OpenAiCompatible,
        AiProvider::Anthropic,
        AiProvider::Gemini,
    ]
    .iter()
    .fold(String::new(), |mut out, provider| {
        let selected = if *provider == settings.provider {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            out,
            "<option value='{}'{selected}>{}</option>",
            provider.as_str(),
            escape_html(provider.label())
        );
        out
    });

    let disabled_attr = if locked_by_env { " disabled" } else { "" };
    let form_html = format!(
        "<div class='ui-cluster u-gap-small'>{status_badge}<span class='field-note'>Generated drafts are validated against your YAML schema and never auto-published.</span></div>\
        <form class='ui-stack' method='post' action='{AI_SETTINGS_PATH}'>\
          <input type='hidden' name='csrf_token' value='{}'>\
          <div class='field'>\
            <label class='field-label' for='ai-provider'>Provider</label>\
            <select id='ai-provider' name='provider'{disabled_attr}>{options}</select>\
          </div>\
          <div class='field'>\
            <label class='field-label' for='ai-model'>Model</label>\
            <input id='ai-model' name='model' type='text' value='{}' placeholder='gpt-4o-mini · claude-3-5-sonnet-latest · gemini-2.5-flash · llama3.2'{disabled_attr}>\
            <p class='field-note'>Leave blank to use the provider default when enabling.</p>\
          </div>\
          <div class='field'>\
            <label class='field-label' for='ai-endpoint'>Base URL (optional)</label>\
            <input id='ai-endpoint' name='endpoint' type='url' value='{}' placeholder='https://api.openai.com/v1 or http://127.0.0.1:11434/v1'{disabled_attr}>\
            <p class='field-note'>Override for OpenRouter, Groq, LiteLLM, self-hosted Ollama, or an enterprise gateway.</p>\
          </div>\
          <div class='field'>\
            <label class='field-label' for='ai-api-key'>API key</label>\
            <input id='ai-api-key' name='api_key' type='password' autocomplete='new-password' placeholder='Paste a new API key to update'{disabled_attr}>\
            <p class='field-note'>{key_note}</p>\
          </div>\
          <label class='ui-check'><input type='checkbox' name='clear_key' value='1'{disabled_attr}><span>Remove stored API key</span></label>\
          <div class='ui-cluster'>{}</div>\
        </form>",
        escape_html(&session.csrf_token),
        escape_html(&settings.model),
        escape_html(&settings.endpoint),
        action(
            ButtonVariant::Primary,
            "Save AI settings",
            Some(Icon::Check),
            true,
            "",
            disabled_attr,
        ),
    );

    body.push_str(&setting_section(
        "ai-assistant",
        "BYOK AI editorial assistant",
        "Optional bring-your-own-key integration that adds a Draft with AI prompt dialog to the record editor. Disabled by default with zero outbound requests.",
        &form_html,
    ));

    (
        status,
        Html(admin_page(
            &state.content_registry,
            &session.role,
            &super::ui::readable_types(&state.service, &state.content_registry, &session.role)
                .await,
            Some("/settings/ai"),
            "AI assistant",
            &body,
            &session.csrf_token,
        )),
    )
        .into_response()
}

/// The key to store after a save. A typed key replaces the stored one. A blank field keeps
/// the stored key only for the same provider and the same host: a key is never sent to
/// another provider's endpoint, nor to a different host under the same provider.
fn next_api_key(
    existing: &ai::AiSettings,
    provider: AiProvider,
    typed: &str,
    clear: bool,
    new_endpoint: &str,
) -> String {
    let stored_host = ai::endpoint_host(existing.provider, &existing.endpoint);
    let same_host =
        stored_host.is_some() && stored_host == ai::endpoint_host(provider, new_endpoint);
    if clear || provider == AiProvider::Disabled {
        String::new()
    } else if !typed.trim().is_empty() {
        typed.trim().to_string()
    } else if existing.provider == provider && same_host {
        existing.api_key.clone()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod key_carry_tests {
    use super::*;

    fn stored(provider: AiProvider) -> ai::AiSettings {
        ai::AiSettings {
            provider,
            endpoint: String::new(),
            model: String::new(),
            api_key: "stored-key".into(),
        }
    }

    #[test]
    fn a_stored_key_is_not_carried_to_another_provider() {
        let existing = stored(AiProvider::Anthropic);
        assert_eq!(
            next_api_key(&existing, AiProvider::Anthropic, "", false, ""),
            "stored-key"
        );
        assert_eq!(
            next_api_key(&existing, AiProvider::Gemini, "", false, ""),
            ""
        );
        assert_eq!(
            next_api_key(&existing, AiProvider::Gemini, "new-key", false, ""),
            "new-key"
        );
        assert_eq!(
            next_api_key(&existing, AiProvider::Anthropic, "", true, ""),
            ""
        );
    }

    #[test]
    fn a_stored_key_stays_with_its_host_and_is_cleared_when_the_host_changes() {
        let mut existing = stored(AiProvider::OpenAiCompatible);
        existing.endpoint = "https://llm.example.test/v1".into();
        assert_eq!(
            next_api_key(
                &existing,
                AiProvider::OpenAiCompatible,
                "",
                false,
                "https://llm.example.test/v1/"
            ),
            "stored-key"
        );
        assert_eq!(
            next_api_key(
                &existing,
                AiProvider::OpenAiCompatible,
                "",
                false,
                "https://attacker.example.test/v1"
            ),
            "",
            "a changed host must not receive the stored key"
        );
        assert_eq!(
            next_api_key(
                &existing,
                AiProvider::OpenAiCompatible,
                "typed",
                false,
                "https://attacker.example.test/v1"
            ),
            "typed",
            "a key typed in the same save is the operator's own choice"
        );
    }
}
