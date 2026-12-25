//! SMTP email notifications and webhook delivery for YAML-defined forms (ADR 0010).

use lettre::{
    message::{header::ContentType, Mailbox},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use minijinja::Environment;
use schema::FormDefinition;
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::time::Duration;
use storage::FormSubmission;

/// Transport security used for SMTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTlsMode {
    /// Upgrade a plain connection with `STARTTLS`.
    StartTls,
    /// TLS from the first byte.
    Tls,
    /// No transport security.
    None,
}

/// SMTP connection settings.
#[derive(Clone)]
pub struct SmtpConfig {
    /// Server host name.
    pub host: String,
    /// Server port.
    pub port: u16,
    /// Login name, if the server requires authentication.
    pub username: Option<String>,
    /// Login password.
    pub password: Option<String>,
    /// Sender address.
    pub from: String,
    /// Recipients used when a form names none.
    pub default_to: Vec<String>,
    /// Transport security mode.
    pub tls: SmtpTlsMode,
}

/// Debug output never shows the SMTP password: logs and panics may print configs.
impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("from", &self.from)
            .field("default_to", &self.default_to)
            .field("tls", &self.tls)
            .finish()
    }
}

impl SmtpConfig {
    /// Reads `SMTP_*` variables; `None` when `SMTP_HOST` is unset or blank.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let host = std::env::var("SMTP_HOST")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())?;
        let port = std::env::var("SMTP_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(587);
        let username = std::env::var("SMTP_USERNAME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let password = std::env::var("SMTP_PASSWORD")
            .ok()
            .filter(|v| !v.is_empty());
        let from = std::env::var("SMTP_FROM")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "Seder <noreply@localhost>".to_string());
        let default_to = std::env::var("SMTP_DEFAULT_TO").ok().map_or_default(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        });
        let tls = match std::env::var("SMTP_TLS")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("none" | "plain" | "off") => SmtpTlsMode::None,
            Some("tls" | "smtps" | "implicit") => SmtpTlsMode::Tls,
            _ => SmtpTlsMode::StartTls,
        };
        Some(Self {
            host,
            port,
            username,
            password,
            from,
            default_to,
            tls,
        })
    }
}

/// Sends form notifications over SMTP when configured.
#[derive(Clone, Default)]
pub struct Mailer {
    config: Option<SmtpConfig>,
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mailer")
            .field("config", &self.config)
            .finish()
    }
}

/// A notification ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedNotification {
    /// Subject line.
    pub subject: String,
    /// Reply-To address taken from the submission.
    pub reply_to: Option<String>,
    /// Plain-text body.
    pub body: String,
}

impl Mailer {
    /// Builds a mailer from the environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            config: SmtpConfig::from_env(),
        }
    }

    /// Returns whether SMTP is configured.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.config.is_some()
    }

    /// True when SMTP is configured and the form has at least one notification recipient
    /// (either on the form definition or via `SMTP_TO`). Avoids enqueueing dead email rows.
    #[must_use]
    pub fn has_recipients_for(&self, form: &FormDefinition) -> bool {
        let Some(cfg) = &self.config else {
            return false;
        };
        form.notify.as_ref().is_some_and(|n| !n.to.is_empty()) || !cfg.default_to.is_empty()
    }

    /// `host:port` of the configured server, for diagnostics.
    #[must_use]
    pub fn host_summary(&self) -> Option<String> {
        self.config
            .as_ref()
            .map(|cfg| format!("{}:{}", cfg.host, cfg.port))
    }

    /// Renders subject, optional Reply-To, and plain-text body using `MiniJinja`.
    #[must_use]
    pub fn render_notification(
        form_key: &str,
        form: &FormDefinition,
        submission: &FormSubmission,
    ) -> RenderedNotification {
        let env = Environment::new();
        let render_inline = |template: &str| -> String {
            env.render_str(template, &submission.data)
                .unwrap_or_else(|_| template.to_string())
                .replace(['\r', '\n'], " ")
                .trim()
                .to_string()
        };
        let subject = form
            .notify
            .as_ref()
            .and_then(|n| n.subject.as_deref())
            .map(render_inline)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("New submission: {}", form.name));
        let reply_to = form
            .notify
            .as_ref()
            .and_then(|n| n.reply_to.as_deref())
            .map(render_inline)
            .filter(|s| !s.is_empty() && schema::value::is_valid_email(s));

        let mut body = format!(
            "New submission for {} ({form_key})\nSubmission ID: {}\nSubmitted at: {}\n\n",
            form.name, submission.id, submission.submitted_at
        );
        if let Some(obj) = submission.data.as_object() {
            for field_name in form.fields.keys() {
                if let Some(val) = obj.get(field_name) {
                    let _ = writeln!(body, "{field_name}: {}", format_plain_value(val));
                }
            }
        }
        RenderedNotification {
            subject,
            reply_to,
            body,
        }
    }

    /// Sends an SMTP notification when SMTP is configured and recipients exist.
    ///
    /// # Errors
    ///
    /// Returns a message if an address is invalid, the email cannot be built or delivery fails.
    pub async fn send_form_notification(
        &self,
        form_key: &str,
        form: &FormDefinition,
        submission: &FormSubmission,
    ) -> Result<bool, String> {
        let Some(cfg) = &self.config else {
            return Ok(false);
        };
        let recipients: Vec<&str> = form
            .notify
            .as_ref()
            .filter(|n| !n.to.is_empty())
            .map_or_else(
                || cfg.default_to.iter().map(String::as_str).collect(),
                |n| n.to.iter().map(String::as_str).collect(),
            );
        if recipients.is_empty() {
            return Ok(false);
        }

        let rendered = Self::render_notification(form_key, form, submission);
        let from_box: Mailbox = cfg
            .from
            .parse()
            .map_err(|e| format!("invalid SMTP_FROM address: {e}"))?;
        let message_id = form_message_id(&submission.id, &cfg.from);
        let mut builder = Message::builder()
            .from(from_box)
            .message_id(Some(message_id))
            .subject(rendered.subject)
            .header(ContentType::TEXT_PLAIN);
        for recipient in recipients {
            let to_box: Mailbox = recipient
                .parse()
                .map_err(|e| format!("invalid recipient '{recipient}': {e}"))?;
            builder = builder.to(to_box);
        }
        if let Some(reply_to) = rendered.reply_to {
            if let Ok(reply_box) = reply_to.parse::<Mailbox>() {
                builder = builder.reply_to(reply_box);
            }
        }
        let message = builder
            .body(rendered.body)
            .map_err(|e| format!("could not build email message: {e}"))?;

        Self::deliver(cfg, message).await?;
        Ok(true)
    }

    /// Sends a plain-text message to one recipient, such as a password reset link (ADR 0087).
    ///
    /// # Errors
    ///
    /// Returns a message if an address is invalid, the email cannot be built or delivery fails.
    pub async fn send_text(&self, to: &str, subject: &str, body: String) -> Result<bool, String> {
        let Some(cfg) = &self.config else {
            return Ok(false);
        };
        let from: Mailbox = cfg
            .from
            .parse()
            .map_err(|e| format!("invalid SMTP_FROM address: {e}"))?;
        let to: Mailbox = to
            .parse()
            .map_err(|e| format!("invalid recipient address: {e}"))?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|e| format!("could not build email message: {e}"))?;
        Self::deliver(cfg, message).await?;
        Ok(true)
    }

    async fn deliver(cfg: &SmtpConfig, message: Message) -> Result<(), String> {
        let mut transport_builder = match cfg.tls {
            SmtpTlsMode::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&cfg.host),
            SmtpTlsMode::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host)
                .map_err(|e| format!("SMTP relay setup failed: {e}"))?,
            SmtpTlsMode::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)
                    .map_err(|e| format!("SMTP STARTTLS setup failed: {e}"))?
            }
        }
        .port(cfg.port)
        .timeout(Some(Duration::from_secs(15)));

        if let (Some(username), Some(password)) = (&cfg.username, &cfg.password) {
            transport_builder =
                transport_builder.credentials(Credentials::new(username.clone(), password.clone()));
        }
        let transport = transport_builder.build();
        transport
            .send(message)
            .await
            .map_err(|e| format!("SMTP delivery failed: {e}"))?;
        Ok(())
    }
}

/// Posts a JSON webhook notification for a form submission.
///
/// # Errors
///
/// Returns a message if the request fails or the receiver rejects it.
pub async fn send_form_webhook(
    url: &str,
    form_key: &str,
    submission: &FormSubmission,
) -> Result<(), String> {
    let url = url.to_string();
    let payload = json!({
        "event": "form.submitted",
        "form": form_key,
        "submission": {
            "id": submission.id,
            "submitted_at": submission.submitted_at,
            "data": submission.data,
        }
    });
    tokio::task::spawn_blocking(move || {
        #[expect(deprecated, reason = "rustls ring provider constructor is deprecated upstream; no replacement in the pinned version")]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .build(),
            )
            .build();
        let agent = ureq::Agent::new_with_config(config);
        agent
            .post(&url)
            .header("User-Agent", "Seder-CMS/1.0")
            .send_json(&payload)
            .map_err(|e| format!("webhook delivery failed: {e}"))?;
        Ok(())
    })
    .await
    .map_err(|e| format!("webhook task failed: {e}"))?
}

/// Deterministic RFC 5322 `Message-ID` derived from `submission_id` and the sender domain
/// so retried SMTP deliveries carry the same identifier for downstream deduplication.
pub(crate) fn form_message_id(submission_id: &str, from_header: &str) -> String {
    let domain = from_header
        .rsplit_once('@')
        .map(|(_, d)| d.trim().trim_end_matches('>'))
        .filter(|d| {
            !d.is_empty()
                && d.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        })
        .unwrap_or("seder.local");
    let clean_id: String = submission_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let local = if clean_id.is_empty() {
        "submission"
    } else {
        clean_id.as_str()
    };
    format!("<seder-form-{local}@{domain}>")
}

fn format_plain_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items
            .iter()
            .map(format_plain_value)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        Value::Object(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::Registry;

    #[test]
    fn renders_subject_reply_to_and_body_from_submission() {
        let registry = Registry::from_yaml(
            r#"
forms:
  contact:
    name: Contact form
    notify:
      subject: "Enquiry from {{ name }}"
      reply_to: "{{ email }}"
    fields:
      name: {type: text, required: true}
      email: {type: email, required: true}
      message: {type: textarea, required: true}
"#,
        )
        .unwrap();
        let form = &registry.forms["contact"];
        let submission = FormSubmission {
            id: "sub-1".into(),
            form_key: "contact".into(),
            data: json!({"name": "Ada Lovelace", "email": "ada@example.com", "message": "Hello!"}),
            status: "unread".into(),
            submitted_at: "1734200000".into(),
            ip_hash: None,
        };
        let rendered = Mailer::render_notification("contact", form, &submission);
        assert_eq!(rendered.subject, "Enquiry from Ada Lovelace");
        assert_eq!(rendered.reply_to.as_deref(), Some("ada@example.com"));
        assert!(rendered.body.contains("name: Ada Lovelace"));
        assert!(rendered.body.contains("message: Hello!"));
        assert_eq!(
            form_message_id("sub-1", "Seder <noreply@cms.example.org>"),
            "<seder-form-sub-1@cms.example.org>"
        );
        assert_eq!(
            form_message_id("sub-1", "Seder <noreply@cms.example.org>"),
            form_message_id("sub-1", "noreply@cms.example.org")
        );
    }
}

#[cfg(test)]
mod debug_redaction_tests {
    use super::*;

    #[test]
    fn smtp_debug_output_never_shows_the_password() {
        let config = SmtpConfig {
            host: "smtp.example.test".into(),
            port: 587,
            username: Some("mailer".into()),
            password: Some("smtp-password-value".into()),
            from: "noreply@example.test".into(),
            default_to: vec![],
            tls: SmtpTlsMode::StartTls,
        };
        let shown = format!("{config:?} {:?}", Mailer::default());
        assert!(!shown.contains("smtp-password-value"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }
}
