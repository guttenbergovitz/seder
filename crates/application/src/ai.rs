//! Optional BYOK AI editorial assistant (OpenAI-compatible / Ollama,
//! Anthropic, Google Gemini) for schema-aware prompt-to-draft generation
//! (ADR 0081 Pillar 4, `seder-aze.65`).
//!
//! Disabled by default: Seder makes zero outbound AI requests unless an
//! administrator configures a provider and model via environment variables
//! (`AI_PROVIDER`, `AI_ENDPOINT`, `AI_MODEL`, `AI_API_KEY`) or
//! **Admin → Settings → AI assistant**. Generated fields are returned to the
//! editor as an unsaved draft and never auto-published.

use schema::{Field, RecordType};
use serde_json::{json, Map, Value};
use std::{env, time::Duration};
use storage::Repository;

pub const AI_SETTINGS_METADATA_KEY: &str = "ai_assistant_config";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiProvider {
    #[default]
    Disabled,
    OpenAiCompatible,
    Anthropic,
    Gemini,
}

impl AiProvider {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "disabled" | "off" | "none" => Some(Self::Disabled),
            "openai" | "openai_compatible" | "openai-compatible" | "ollama" | "openrouter" => {
                Some(Self::OpenAiCompatible)
            }
            "anthropic" | "claude" => Some(Self::Anthropic),
            "gemini" | "google" => Some(Self::Gemini),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::OpenAiCompatible => "openai_compatible",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::OpenAiCompatible => "OpenAI-compatible (OpenAI, OpenRouter, Ollama, Groq)",
            Self::Anthropic => "Anthropic (Claude)",
            Self::Gemini => "Google Gemini",
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::OpenAiCompatible => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::OpenAiCompatible => "gpt-4o-mini",
            Self::Anthropic => "claude-3-5-sonnet-latest",
            Self::Gemini => "gemini-2.5-flash",
        }
    }
}

#[derive(Clone, Default)]
pub struct AiSettings {
    pub provider: AiProvider,
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

impl std::fmt::Debug for AiSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiSettings")
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("has_api_key", &!self.api_key.is_empty())
            .finish()
    }
}

impl AiSettings {
    pub fn is_enabled(&self) -> bool {
        self.provider != AiProvider::Disabled && !self.model.trim().is_empty()
    }

    pub fn effective_endpoint(&self) -> String {
        let trimmed = self.endpoint.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            self.provider.default_endpoint().to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// Masked key preview for Settings UI; never exposes the raw secret.
    pub fn masked_key(&self) -> Option<String> {
        let key = self.api_key.trim();
        if key.is_empty() {
            return None;
        }
        let chars: Vec<char> = key.chars().collect();
        if chars.len() <= 8 {
            Some("••••••••".to_string())
        } else {
            let head: String = chars[..4].iter().collect();
            let tail: String = chars[chars.len() - 4..].iter().collect();
            Some(format!("{head}••••{tail}"))
        }
    }

    pub fn to_json_string(&self) -> String {
        json!({
            "provider": self.provider.as_str(),
            "endpoint": self.endpoint,
            "model": self.model,
            "api_key": self.api_key,
        })
        .to_string()
    }

    pub fn from_json_str(raw: &str) -> Option<Self> {
        let val: Value = serde_json::from_str(raw).ok()?;
        let provider = val["provider"]
            .as_str()
            .and_then(AiProvider::parse)
            .unwrap_or(AiProvider::Disabled);
        Some(Self {
            provider,
            endpoint: val["endpoint"].as_str().unwrap_or_default().to_string(),
            model: val["model"].as_str().unwrap_or_default().to_string(),
            api_key: val["api_key"].as_str().unwrap_or_default().to_string(),
        })
    }
}

/// Optional infrastructure-level override from `AI_PROVIDER` (+ `AI_ENDPOINT`,
/// `AI_MODEL`, `AI_API_KEY`).
pub fn env_override() -> Option<AiSettings> {
    let raw = env::var("AI_PROVIDER").ok()?;
    let provider = AiProvider::parse(&raw)?;
    let endpoint = env::var("AI_ENDPOINT").unwrap_or_default();
    let model = env::var("AI_MODEL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| provider.default_model().to_string());
    let api_key = env::var("AI_API_KEY").unwrap_or_default();
    Some(AiSettings {
        provider,
        endpoint,
        model,
        api_key,
    })
}

/// Returns `(effective_settings, locked_by_env)`.
pub async fn current_settings(repo: &dyn Repository) -> (AiSettings, bool) {
    if let Some(settings) = env_override() {
        return (settings, true);
    }
    let stored = repo
        .get_metadata(AI_SETTINGS_METADATA_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|raw| AiSettings::from_json_str(&raw))
        .unwrap_or_default();
    (stored, false)
}

pub async fn save_settings(
    repo: &dyn Repository,
    settings: &AiSettings,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    repo.set_metadata(AI_SETTINGS_METADATA_KEY, &settings.to_json_string())
        .await
}

/// Builds a concise, schema-aware system prompt describing the editable fields
/// of `record_type` so the model returns clean JSON matching Seder's schema.
pub fn build_schema_prompt(type_key: &str, def: &RecordType, allowed_fields: &[&str]) -> String {
    let mut lines = vec![
        format!(
            "You are an editorial drafting assistant for Seder CMS. Generate structured draft fields for content type '{}' ({}).",
            type_key, def.name
        ),
        "Return ONLY a valid JSON object (no markdown commentary) whose keys are drawn strictly from the allowed fields below.".to_string(),
        "For richtext fields, return plain text paragraphs separated by blank lines (Seder converts them to ProseMirror JSON).".to_string(),
        "Allowed fields:".to_string(),
    ];
    for (key, field) in &def.fields {
        if !allowed_fields.iter().any(|allowed| allowed == key) {
            continue;
        }
        let desc = match field {
            Field::Text {
                required,
                max_length,
                ..
            } => format!(
                "- {key}: text{}{}",
                if *required { " (required)" } else { "" },
                max_length
                    .map(|n| format!(" (max {n} chars)"))
                    .unwrap_or_default()
            ),
            Field::Textarea {
                required,
                max_length,
                ..
            } => format!(
                "- {key}: textarea{}{}",
                if *required { " (required)" } else { "" },
                max_length
                    .map(|n| format!(" (max {n} chars)"))
                    .unwrap_or_default()
            ),
            Field::Slug { required, .. } => format!(
                "- {key}: slug (lowercase hyphenated ASCII){}",
                if *required { " (required)" } else { "" }
            ),
            Field::Richtext { required, .. } => format!(
                "- {key}: richtext (plain paragraphs separated by blank lines){}",
                if *required { " (required)" } else { "" }
            ),
            Field::Integer { min, max, .. } => {
                format!("- {key}: integer (min={min:?}, max={max:?})")
            }
            Field::Number { min, max, .. } => {
                format!("- {key}: number (min={min:?}, max={max:?})")
            }
            Field::Boolean { .. } => format!("- {key}: boolean (true/false)"),
            Field::Date { .. } => format!("- {key}: date (YYYY-MM-DD)"),
            Field::Datetime { .. } => format!("- {key}: datetime (RFC 3339 UTC)"),
            Field::Email { .. } => format!("- {key}: email"),
            Field::Url { .. } => format!("- {key}: https URL"),
            Field::Select {
                options, multiple, ..
            } => {
                let keys: Vec<&str> = options.keys().map(String::as_str).collect();
                format!(
                    "- {key}: select{} (one of: {})",
                    if *multiple { " (array)" } else { "" },
                    keys.join(", ")
                )
            }
            _ => continue,
        };
        lines.push(desc);
    }
    lines.join("\n")
}

/// Calls the configured BYOK AI provider and returns sanitised, schema-aligned
/// draft fields (never persisting or publishing them).
pub fn generate_draft_fields(
    settings: &AiSettings,
    type_key: &str,
    def: &RecordType,
    prompt: &str,
    allowed_fields: &[String],
) -> Result<Map<String, Value>, String> {
    if !settings.is_enabled() {
        return Err(
            "AI assistant is disabled. Configure a provider and model in Settings -> AI assistant."
                .to_string(),
        );
    }
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("Prompt must not be empty.".to_string());
    }
    let allowed_refs: Vec<&str> = allowed_fields.iter().map(String::as_str).collect();
    let system_prompt = build_schema_prompt(type_key, def, &allowed_refs);
    let raw_text = match settings.provider {
        AiProvider::Disabled => return Err("AI assistant is disabled.".to_string()),
        AiProvider::OpenAiCompatible => call_openai_compatible(settings, &system_prompt, prompt)?,
        AiProvider::Anthropic => call_anthropic(settings, &system_prompt, prompt)?,
        AiProvider::Gemini => call_gemini(settings, &system_prompt, prompt)?,
    };
    let parsed = extract_json_object(&raw_text)?;
    Ok(normalise_generated_fields(def, &allowed_refs, parsed))
}

fn http_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(45)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn call_openai_compatible(
    settings: &AiSettings,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = format!("{}/chat/completions", settings.effective_endpoint());
    let body = json!({
        "model": settings.model.trim(),
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_prompt}
        ],
        "temperature": 0.4
    });
    let agent = http_agent();
    let mut req = agent.post(&url).header("content-type", "application/json");
    if !settings.api_key.trim().is_empty() {
        req = req.header(
            "authorization",
            &format!("Bearer {}", settings.api_key.trim()),
        );
    }
    let mut resp = req
        .send_json(body)
        .map_err(|error| format!("AI provider request failed: {error}"))?;
    let status = resp.status().as_u16();
    let payload: Value = resp
        .body_mut()
        .read_json()
        .map_err(|error| format!("AI provider returned invalid JSON (HTTP {status}): {error}"))?;
    if !(200..300).contains(&status) {
        let msg = payload["error"]["message"]
            .as_str()
            .unwrap_or("request rejected by AI provider");
        return Err(format!("AI provider error (HTTP {status}): {msg}"));
    }
    payload["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "AI provider response did not contain message content.".to_string())
}

fn call_anthropic(
    settings: &AiSettings,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let api_key = settings.api_key.trim();
    if api_key.is_empty() {
        return Err("Anthropic requires an API key.".to_string());
    }
    let url = format!("{}/v1/messages", settings.effective_endpoint());
    let body = json!({
        "model": settings.model.trim(),
        "max_tokens": 2048,
        "system": system_prompt,
        "messages": [{"role": "user", "content": user_prompt}]
    });
    let agent = http_agent();
    let mut resp = agent
        .post(&url)
        .header("content-type", "application/json")
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .send_json(body)
        .map_err(|error| format!("Anthropic request failed: {error}"))?;
    let status = resp.status().as_u16();
    let payload: Value = resp
        .body_mut()
        .read_json()
        .map_err(|error| format!("Anthropic returned invalid JSON (HTTP {status}): {error}"))?;
    if !(200..300).contains(&status) {
        let msg = payload["error"]["message"]
            .as_str()
            .unwrap_or("request rejected by Anthropic");
        return Err(format!("Anthropic error (HTTP {status}): {msg}"));
    }
    payload["content"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Anthropic response did not contain text content.".to_string())
}

fn call_gemini(
    settings: &AiSettings,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let api_key = settings.api_key.trim();
    if api_key.is_empty() {
        return Err("Google Gemini requires an API key.".to_string());
    }
    let url = format!(
        "{}/v1beta/models/{}:generateContent",
        settings.effective_endpoint(),
        settings.model.trim()
    );
    let body = json!({
        "system_instruction": {"parts": [{"text": system_prompt}]},
        "contents": [{"role": "user", "parts": [{"text": user_prompt}]}],
        "generationConfig": {"responseMimeType": "application/json"}
    });
    let agent = http_agent();
    let mut resp = agent
        .post(&url)
        .header("content-type", "application/json")
        .header("x-goog-api-key", api_key)
        .send_json(body)
        .map_err(|error| format!("Gemini request failed: {error}"))?;
    let status = resp.status().as_u16();
    let payload: Value = resp
        .body_mut()
        .read_json()
        .map_err(|error| format!("Gemini returned invalid JSON (HTTP {status}): {error}"))?;
    if !(200..300).contains(&status) {
        let msg = payload["error"]["message"]
            .as_str()
            .unwrap_or("request rejected by Gemini");
        return Err(format!("Gemini error (HTTP {status}): {msg}"));
    }
    payload["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Gemini response did not contain candidate text.".to_string())
}

/// Extracts a JSON object from raw model output, tolerating fenced code blocks.
pub fn extract_json_object(raw: &str) -> Result<Map<String, Value>, String> {
    let trimmed = raw.trim();
    let candidate = if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map_or(rest, |idx| &rest[idx + 1..]);
        after_lang
            .rsplit_once("```")
            .map_or(after_lang, |(body, _)| body)
            .trim()
    } else {
        trimmed
    };
    let slice = match (candidate.find('{'), candidate.rfind('}')) {
        (Some(start), Some(end)) if start < end => &candidate[start..=end],
        _ => candidate,
    };
    let value: Value = serde_json::from_str(slice)
        .map_err(|error| format!("AI output was not valid JSON: {error}"))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| "AI output must be a JSON object.".to_string())
}

/// Filters generated fields to allowed schema keys and converts plain-text
/// `richtext` responses into valid ProseMirror `doc` JSON.
pub fn normalise_generated_fields(
    def: &RecordType,
    allowed_fields: &[&str],
    raw: Map<String, Value>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in raw {
        if !allowed_fields.iter().any(|allowed| *allowed == key) {
            continue;
        }
        let Some(field) = def.fields.get(&key) else {
            continue;
        };
        match field {
            Field::Richtext { .. } => {
                if let Some(text) = value.as_str() {
                    out.insert(key, text_to_prosemirror_doc(text));
                } else if value.get("type").and_then(Value::as_str) == Some("doc") {
                    out.insert(key, value);
                }
            }
            Field::Slug { .. } => {
                if let Some(text) = value.as_str() {
                    out.insert(key, Value::String(schema::value::slugify(text)));
                }
            }
            _ => {
                out.insert(key, value);
            }
        }
    }
    out
}

pub fn text_to_prosemirror_doc(text: &str) -> Value {
    let paragraphs: Vec<Value> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            json!({
                "type": "paragraph",
                "content": [{"type": "text", "text": p}]
            })
        })
        .collect();
    json!({
        "type": "doc",
        "content": if paragraphs.is_empty() {
            vec![json!({"type": "paragraph"})]
        } else {
            paragraphs
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::Registry;

    #[test]
    fn masks_keys_extracts_fenced_json_and_converts_richtext_to_prosemirror() {
        let settings = AiSettings {
            provider: AiProvider::OpenAiCompatible,
            endpoint: String::new(),
            model: "gpt-4o-mini".into(),
            api_key: "sk-proj-1234567890abcd".into(),
        };
        assert!(settings.is_enabled());
        assert_eq!(settings.masked_key().as_deref(), Some("sk-p••••abcd"));
        assert_eq!(settings.effective_endpoint(), "https://api.openai.com/v1");

        let fenced = "```json\n{\"title\":\"Calm Release\",\"slug\":\"Calm Release!\",\"body\":\"First paragraph.\\n\\nSecond paragraph.\",\"forbidden\":\"drop\"}\n```";
        let raw = extract_json_object(fenced).unwrap();

        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      body: {type: richtext}
      forbidden: {type: text}
"#;
        let reg = Registry::from_yaml(yaml).unwrap();
        let def = reg.get_type("articles").unwrap();
        let out = normalise_generated_fields(def, &["title", "slug", "body"], raw);
        assert_eq!(out["title"], "Calm Release");
        assert_eq!(out["slug"], "calm-release");
        assert!(!out.contains_key("forbidden"));
        assert_eq!(out["body"]["type"], "doc");
        assert_eq!(out["body"]["content"].as_array().unwrap().len(), 2);
    }
}
