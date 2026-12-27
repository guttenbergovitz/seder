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

/// Metadata key under which the assistant settings are stored.
pub const AI_SETTINGS_METADATA_KEY: &str = "ai_assistant_config";

/// Model provider backing the editorial assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiProvider {
    /// The assistant is switched off.
    #[default]
    Disabled,
    /// An endpoint speaking the `OpenAI` chat API.
    OpenAiCompatible,
    /// The Anthropic Messages API.
    Anthropic,
    /// The Google Gemini API.
    Gemini,
}

impl AiProvider {
    /// Parses a stored or submitted provider name.
    #[must_use]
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

    /// Stable identifier used in storage and forms.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::OpenAiCompatible => "openai_compatible",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    /// Human-readable name for the settings UI.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::OpenAiCompatible => "OpenAI-compatible (OpenAI, OpenRouter, Ollama, Groq)",
            Self::Anthropic => "Anthropic (Claude)",
            Self::Gemini => "Google Gemini",
        }
    }

    /// Endpoint used when none is configured.
    #[must_use]
    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::OpenAiCompatible => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com",
        }
    }

    /// Model suggested when none is configured.
    #[must_use]
    pub fn default_model(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::OpenAiCompatible => "gpt-4o-mini",
            Self::Anthropic => "claude-3-5-sonnet-latest",
            Self::Gemini => "gemini-2.5-flash",
        }
    }
}

/// Assistant configuration as edited in Settings.
#[derive(Clone, Default)]
pub struct AiSettings {
    /// Selected provider.
    pub provider: AiProvider,
    /// Endpoint override; blank selects the provider default.
    pub endpoint: String,
    /// Model identifier sent to the provider.
    pub model: String,
    /// Secret API key.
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
    /// Returns whether a provider and a model are both configured.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.provider != AiProvider::Disabled && !self.model.trim().is_empty()
    }

    /// The configured endpoint without trailing slashes, or the provider default.
    #[must_use]
    pub fn effective_endpoint(&self) -> String {
        let trimmed = self.endpoint.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            self.provider.default_endpoint().to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// Masked key preview for Settings UI; never exposes the raw secret.
    #[must_use]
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

    /// Serialises the settings for storage, including the raw API key.
    #[must_use]
    pub fn to_json_string(&self) -> String {
        json!({
            "provider": self.provider.as_str(),
            "endpoint": self.endpoint,
            "model": self.model,
            "api_key": self.api_key,
        })
        .to_string()
    }

    /// Reads stored settings; `None` when the text is not valid JSON.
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
#[must_use]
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

/// # Errors
///
/// Returns an error if the repository fails.
pub async fn save_settings(
    repo: &dyn Repository,
    settings: &AiSettings,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    repo.set_metadata(AI_SETTINGS_METADATA_KEY, &settings.to_json_string())
        .await
        .map_err(Into::into)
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
                max_length.map_or_default(|n| format!(" (max {n} chars)"))
            ),
            Field::Textarea {
                required,
                max_length,
                ..
            } => format!(
                "- {key}: textarea{}{}",
                if *required { " (required)" } else { "" },
                max_length.map_or_default(|n| format!(" (max {n} chars)"))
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
            Field::Date { precision, .. } => format!("- {key}: date ({})", precision.format()),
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
///
/// # Errors
///
/// Returns a message if the assistant is disabled, the prompt is empty, the provider call fails or its reply cannot be used.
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
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!(
            "Prompt is longer than {MAX_PROMPT_CHARS} characters. Shorten it and try again."
        ));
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

/// Longest prompt the assistant accepts, in characters. Longer prompts are refused, not cut.
pub const MAX_PROMPT_CHARS: usize = 8_000;

/// Checks an AI base URL: https, or plain http to this machine only (for example a local
/// Ollama), with a host and no user information. Returns the host, which decides whether a
/// stored key may be sent there.
///
/// # Errors
///
/// Returns a message if the value is not an acceptable provider base URL.
pub fn checked_endpoint(raw: &str) -> Result<String, String> {
    let uri: ureq::http::Uri = raw
        .parse()
        .map_err(|_| "The AI base URL is not a valid URL.".to_string())?;
    let authority = uri
        .authority()
        .ok_or_else(|| "The AI base URL needs a host.".to_string())?;
    if authority.as_str().contains('@') {
        return Err("The AI base URL must not contain user information.".to_string());
    }
    let host = authority.host().to_ascii_lowercase();
    match uri.scheme_str() {
        Some("https") => Ok(host),
        Some("http") if matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") => Ok(host),
        _ => Err(
            "The AI base URL must start with https:// (http:// is allowed only for localhost)."
                .to_string(),
        ),
    }
}

/// Host of the endpoint a provider would use for `endpoint`, or `None` if it is not valid.
#[must_use]
pub fn endpoint_host(provider: AiProvider, endpoint: &str) -> Option<String> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        provider.default_endpoint()
    } else {
        trimmed
    };
    checked_endpoint(base).ok()
}

fn endpoint_url(settings: &AiSettings, path: &str) -> Result<String, String> {
    let base = settings.effective_endpoint();
    checked_endpoint(&base)?;
    Ok(format!("{base}{path}"))
}

fn http_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .build();
    // A redirect would send the key to a host that was never checked, so it is an error.
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(45)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

fn call_openai_compatible(
    settings: &AiSettings,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = endpoint_url(settings, "/chat/completions")?;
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
    let url = endpoint_url(settings, "/v1/messages")?;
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
    let url = endpoint_url(
        settings,
        &format!("/v1beta/models/{}:generateContent", settings.model.trim()),
    )?;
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
///
/// # Errors
///
/// Returns a message if the text does not contain a JSON object.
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
/// `richtext` responses into valid `ProseMirror` `doc` JSON.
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

/// Converts plain text into a `ProseMirror` document, splitting paragraphs on blank lines.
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
    #[test]
    fn endpoints_must_be_https_with_a_host_and_no_user_info() {
        assert_eq!(
            checked_endpoint("https://API.example.test/v1").unwrap(),
            "api.example.test"
        );
        assert!(checked_endpoint("http://api.example.test/v1").is_err());
        assert_eq!(
            checked_endpoint("http://127.0.0.1:11434/v1").unwrap(),
            "127.0.0.1"
        );
        assert!(checked_endpoint("https://user:secret@api.example.test/v1").is_err());
        assert!(checked_endpoint("not a url").is_err());
        assert!(checked_endpoint("https:///v1").is_err());
    }

    /// The shared agent does not follow a redirect, so a key is never sent on to another host.
    #[test]
    fn the_ai_agent_returns_a_redirect_instead_of_following_it() {
        use std::io::{Read, Write};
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
        let response = http_agent()
            .post(&format!("http://127.0.0.1:{port}/chat/completions"))
            .header("authorization", "Bearer test-key")
            .send("{}")
            .unwrap();
        server.join().unwrap();
        assert_eq!(response.status().as_u16(), 302);
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(
            matches!(target.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the redirect target was contacted"
        );
    }

    #[test]
    fn an_over_long_prompt_is_refused_before_any_request() {
        let reg = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap();
        let def = reg.get_type("articles").unwrap();
        let long = "x".repeat(MAX_PROMPT_CHARS + 1);
        let settings = AiSettings {
            provider: AiProvider::OpenAiCompatible,
            endpoint: "https://api.example.test/v1".into(),
            model: "m".into(),
            api_key: "k".into(),
        };
        let error = generate_draft_fields(&settings, "articles", def, &long, &[])
            .expect_err("over-long prompt must be refused");
        assert!(error.contains("longer than"), "{error}");
    }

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
