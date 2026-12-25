//! Optional `OpenID` Connect single sign-on (ADR 0084).
//!
//! Authorization Code flow with PKCE. The provider's discovery document and
//! signing keys are fetched on every sign-in, so key rotation needs no restart.
//! ID token signature, issuer, audience, expiry and nonce are checked by the
//! `openidconnect` crate, not by hand.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use storage::Role;

/// How long a started sign-in may take before its callback is rejected.
pub const LOGIN_TTL: Duration = Duration::from_secs(600);
/// Upper bound on sign-ins started but not completed, so an attacker cannot grow the map without limit.
const MAX_PENDING: usize = 1_000;

/// Validated `OIDC_*` settings. Built only when the required variables are present.
#[derive(Clone, PartialEq, Eq)]
pub struct OidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_url: String,
    pub auto_provision: bool,
    pub default_role: Option<Role>,
}

/// Debug output never shows the client secret.
impl std::fmt::Debug for OidcConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer_url", &self.issuer_url)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("redirect_url", &self.redirect_url)
            .field("auto_provision", &self.auto_provision)
            .field("default_role", &self.default_role)
            .finish()
    }
}

impl OidcConfig {
    /// Reads `OIDC_*` from the process environment. Returns `Ok(None)` when none are set.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Parses settings through `lookup`, so tests can supply values without touching the environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |name: &str| lookup(name).map(|value| value.trim().to_string());
        let required = [
            "OIDC_ISSUER_URL",
            "OIDC_CLIENT_ID",
            "OIDC_CLIENT_SECRET",
            "OIDC_REDIRECT_URL",
        ];
        let present = required
            .iter()
            .filter(|name| get(name).is_some_and(|v| !v.is_empty()))
            .count();
        let optional_set = ["OIDC_AUTO_PROVISION", "OIDC_DEFAULT_ROLE"]
            .iter()
            .any(|name| get(name).is_some_and(|v| !v.is_empty()));
        if present == 0 {
            if optional_set {
                return Err("OIDC_AUTO_PROVISION and OIDC_DEFAULT_ROLE need OIDC_ISSUER_URL, OIDC_CLIENT_ID, OIDC_CLIENT_SECRET and OIDC_REDIRECT_URL".into());
            }
            return Ok(None);
        }
        if present != required.len() {
            return Err(
                "OIDC_ISSUER_URL, OIDC_CLIENT_ID, OIDC_CLIENT_SECRET and OIDC_REDIRECT_URL must all be set together"
                    .into(),
            );
        }
        let issuer_url = get("OIDC_ISSUER_URL").unwrap_or_default();
        let redirect_url = get("OIDC_REDIRECT_URL").unwrap_or_default();
        require_secure_url("OIDC_ISSUER_URL", &issuer_url)?;
        require_secure_url("OIDC_REDIRECT_URL", &redirect_url)?;
        let auto_provision = match get("OIDC_AUTO_PROVISION").as_deref() {
            None | Some("" | "false") => false,
            Some("true") => true,
            Some(_) => return Err("OIDC_AUTO_PROVISION must be true or false".into()),
        };
        let default_role = match get("OIDC_DEFAULT_ROLE").filter(|v| !v.is_empty()) {
            None => None,
            Some(value) => Some(
                Role::parse(&value)
                    .filter(|role| !role.is_admin())
                    .ok_or("OIDC_DEFAULT_ROLE must name a non-administrator role")?,
            ),
        };
        if auto_provision && default_role.is_none() {
            return Err("OIDC_AUTO_PROVISION=true requires OIDC_DEFAULT_ROLE".into());
        }
        Ok(Some(Self {
            issuer_url,
            client_id: get("OIDC_CLIENT_ID").unwrap_or_default(),
            client_secret: get("OIDC_CLIENT_SECRET").unwrap_or_default(),
            redirect_url,
            auto_provision,
            default_role,
        }))
    }
}

/// Plain HTTP is allowed only for loopback hosts, so secrets and tokens never travel unencrypted.
fn require_secure_url(name: &str, value: &str) -> Result<(), String> {
    let url = openidconnect::url::Url::parse(value)
        .map_err(|error| format!("{name} is not a valid URL: {error}"))?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() == "https" || (url.scheme() == "http" && loopback) {
        Ok(())
    } else {
        Err(format!(
            "{name} must use https (http is allowed only for localhost)"
        ))
    }
}

/// A sign-in that was started and is waiting for its provider callback.
struct PendingLogin {
    nonce: Nonce,
    pkce_verifier: PkceCodeVerifier,
    started: Instant,
}

/// Identity extracted from a verified ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    /// Lower-cased address; present only when the provider marks it verified.
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OidcError {
    /// Unknown, reused or expired `state`.
    InvalidState,
    /// Provider returned an error (for example the user cancelled).
    ProviderDenied,
    /// Provider unreachable, discovery failed, or the code could not be exchanged.
    Provider(String),
    /// ID token failed signature, issuer, audience, expiry or nonce checks.
    InvalidToken(String),
}

impl std::fmt::Display for OidcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidState => write!(formatter, "sign-in expired or was already used"),
            Self::ProviderDenied => write!(formatter, "the provider did not grant access"),
            Self::Provider(message) => write!(formatter, "provider error: {message}"),
            Self::InvalidToken(message) => write!(formatter, "invalid ID token: {message}"),
        }
    }
}

pub struct OidcService {
    config: OidcConfig,
    pending: Mutex<HashMap<String, PendingLogin>>,
}

impl std::fmt::Debug for OidcService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcService")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn http_agent() -> openidconnect::ureq::Agent {
    // Redirects are refused so a provider cannot bounce discovery or token calls to an internal host.
    openidconnect::ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(10))
        .build()
}

fn discover(config: &OidcConfig) -> Result<CoreProviderMetadata, OidcError> {
    let issuer = IssuerUrl::new(config.issuer_url.clone())
        .map_err(|error| OidcError::Provider(error.to_string()))?;
    CoreProviderMetadata::discover(&issuer, &http_agent())
        .map_err(|error| OidcError::Provider(error.to_string()))
}

fn redirect(config: &OidcConfig) -> Result<RedirectUrl, OidcError> {
    RedirectUrl::new(config.redirect_url.clone())
        .map_err(|error| OidcError::Provider(error.to_string()))
}

impl OidcService {
    pub fn new(config: OidcConfig) -> Self {
        Self {
            config,
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    /// Starts a sign-in and returns the provider URL to redirect the browser to.
    pub async fn start(&self) -> Result<String, OidcError> {
        let config = self.config.clone();
        let (url, state, nonce, verifier) = tokio::task::spawn_blocking(move || {
            let metadata = discover(&config)?;
            let client = CoreClient::from_provider_metadata(
                metadata,
                ClientId::new(config.client_id.clone()),
                Some(ClientSecret::new(config.client_secret.clone())),
            )
            .set_redirect_uri(redirect(&config)?);
            let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
            let (url, state, nonce) = client
                .authorize_url(
                    CoreAuthenticationFlow::AuthorizationCode,
                    CsrfToken::new_random,
                    Nonce::new_random,
                )
                .add_scope(Scope::new("email".into()))
                .set_pkce_challenge(challenge)
                .url();
            Ok::<_, OidcError>((url.to_string(), state, nonce, verifier))
        })
        .await
        .map_err(|error| OidcError::Provider(error.to_string()))??;

        let mut pending = self.pending.lock().map_err(|_| OidcError::InvalidState)?;
        let now = Instant::now();
        pending.retain(|_, login| now.duration_since(login.started) < LOGIN_TTL);
        if pending.len() >= MAX_PENDING {
            return Err(OidcError::Provider("too many sign-ins in progress".into()));
        }
        pending.insert(
            state.secret().clone(),
            PendingLogin {
                nonce,
                pkce_verifier: verifier,
                started: now,
            },
        );
        Ok(url)
    }

    /// Completes a sign-in. `state` is single use: it is removed before any provider call.
    pub async fn finish(&self, code: String, state: String) -> Result<VerifiedIdentity, OidcError> {
        let login = {
            let mut pending = self.pending.lock().map_err(|_| OidcError::InvalidState)?;
            pending.remove(&state)
        }
        .filter(|login| login.started.elapsed() < LOGIN_TTL)
        .ok_or(OidcError::InvalidState)?;

        let config = self.config.clone();
        tokio::task::spawn_blocking(move || {
            let metadata = discover(&config)?;
            let client = CoreClient::from_provider_metadata(
                metadata,
                ClientId::new(config.client_id.clone()),
                Some(ClientSecret::new(config.client_secret.clone())),
            )
            .set_redirect_uri(redirect(&config)?);
            let token = client
                .exchange_code(AuthorizationCode::new(code))
                .map_err(|error| OidcError::Provider(error.to_string()))?
                .set_pkce_verifier(login.pkce_verifier)
                .request(&http_agent())
                .map_err(|error| OidcError::Provider(error.to_string()))?;
            let id_token = token
                .id_token()
                .ok_or_else(|| OidcError::InvalidToken("no id_token in response".into()))?;
            let verifier = client.id_token_verifier();
            let claims = id_token
                .claims(&verifier, &login.nonce)
                .map_err(|error| OidcError::InvalidToken(error.to_string()))?;
            let email_verified = claims.email_verified() == Some(true);
            let email = claims
                .email()
                .filter(|_| email_verified)
                .map(|email| email.as_str().trim().to_ascii_lowercase());
            Ok(VerifiedIdentity {
                issuer: claims.issuer().as_str().to_string(),
                subject: claims.subject().as_str().to_string(),
                email,
            })
        })
        .await
        .map_err(|error| OidcError::Provider(error.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    const FULL: [(&str, &str); 4] = [
        ("OIDC_ISSUER_URL", "https://idp.example.com"),
        ("OIDC_CLIENT_ID", "seder"),
        ("OIDC_CLIENT_SECRET", "secret"),
        (
            "OIDC_REDIRECT_URL",
            "https://cms.example.com/admin/oidc/callback",
        ),
    ];

    #[test]
    fn absent_variables_disable_sso() {
        assert_eq!(OidcConfig::from_lookup(env(&[])).unwrap(), None);
    }

    #[test]
    fn required_variables_must_be_set_together() {
        let partial = &FULL[..3];
        assert!(OidcConfig::from_lookup(env(partial)).is_err());
        let mut extra = FULL.to_vec();
        extra.push(("OIDC_AUTO_PROVISION", "true"));
        assert!(OidcConfig::from_lookup(env(&extra)).is_err());
    }

    #[test]
    fn plain_http_is_refused_except_on_loopback() {
        let mut pairs = FULL.to_vec();
        pairs[0].1 = "http://idp.example.com";
        assert!(OidcConfig::from_lookup(env(&pairs)).is_err());
        pairs[0].1 = "http://localhost:8080";
        assert!(OidcConfig::from_lookup(env(&pairs)).unwrap().is_some());
    }

    #[test]
    fn auto_provisioning_is_off_by_default_and_needs_a_safe_role() {
        let config = OidcConfig::from_lookup(env(&FULL)).unwrap().unwrap();
        assert!(!config.auto_provision);
        assert_eq!(config.default_role, None);

        let mut pairs = FULL.to_vec();
        pairs.push(("OIDC_AUTO_PROVISION", "true"));
        assert!(OidcConfig::from_lookup(env(&pairs)).is_err());
        pairs.push(("OIDC_DEFAULT_ROLE", "admin"));
        assert!(OidcConfig::from_lookup(env(&pairs)).is_err());
        pairs.pop();
        pairs.push(("OIDC_DEFAULT_ROLE", "editor"));
        let config = OidcConfig::from_lookup(env(&pairs)).unwrap().unwrap();
        assert!(config.auto_provision);
        assert_eq!(
            config.default_role.map(|r| r.as_str().to_string()),
            Some("editor".into())
        );
    }

    #[test]
    fn unknown_flag_values_are_rejected() {
        let mut pairs = FULL.to_vec();
        pairs.push(("OIDC_AUTO_PROVISION", "yes"));
        assert!(OidcConfig::from_lookup(env(&pairs)).is_err());
    }

    #[tokio::test]
    async fn unknown_or_reused_state_is_rejected_without_calling_the_provider() {
        let service = OidcService::new(OidcConfig::from_lookup(env(&FULL)).unwrap().unwrap());
        let result = service.finish("code".into(), "never-issued".into()).await;
        assert_eq!(result, Err(OidcError::InvalidState));
    }

    /// Minimal identity provider: discovery, JWKS and a token endpoint that returns a scripted ID token.
    struct MockIdp {
        issuer: String,
        id_token: std::sync::Arc<Mutex<String>>,
    }

    impl MockIdp {
        fn start() -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let issuer = format!("http://{}", listener.local_addr().unwrap());
            let id_token = std::sync::Arc::new(Mutex::new(String::new()));
            let (serve_issuer, serve_token) = (issuer.clone(), std::sync::Arc::clone(&id_token));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    serve(stream, &serve_issuer, &serve_token);
                }
            });
            Self { issuer, id_token }
        }

        fn set_token(&self, token: String) {
            *self.id_token.lock().unwrap() = token;
        }
    }

    fn serve(mut stream: std::net::TcpStream, issuer: &str, id_token: &Mutex<String>) {
        use std::io::{Read, Write};
        // Read the whole request, body included, before answering; closing with unread
        // bytes resets the connection and the client sees a transport error.
        let mut raw = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = stream.read(&mut chunk).unwrap_or(0);
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&raw).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if raw.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let request = String::from_utf8_lossy(&raw).to_string();
        let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
        let body = if path.starts_with("/.well-known/openid-configuration") {
            format!(
                r#"{{"issuer":"{issuer}","authorization_endpoint":"{issuer}/authorize","token_endpoint":"{issuer}/token","jwks_uri":"{issuer}/jwks","response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["HS256"]}}"#
            )
        } else if path.starts_with("/jwks") {
            r#"{"keys":[]}"#.to_string()
        } else if path.starts_with("/token") {
            format!(
                r#"{{"access_token":"at","token_type":"Bearer","expires_in":300,"id_token":"{}"}}"#,
                id_token.lock().unwrap()
            )
        } else {
            String::new()
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// Signs an HS256 ID token with `key`, the way an OIDC provider does for a shared client secret.
    fn sign(key: &str, claims: serde_json::Value) -> String {
        use base64::Engine as _;
        use hmac::{Hmac, KeyInit, Mac};
        let enc = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let header = enc(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = enc(claims.to_string().as_bytes());
        let signing_input = format!("{header}.{payload}");
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(signing_input.as_bytes());
        format!("{signing_input}.{}", enc(&mac.finalize().into_bytes()))
    }

    fn claims(issuer: &str, nonce: &str, overrides: serde_json::Value) -> serde_json::Value {
        let mut base = serde_json::json!({
            "iss": issuer,
            "sub": "subject-1",
            "aud": "seder",
            "exp": now() + 300,
            "iat": now(),
            "nonce": nonce,
            "email": "Editor@Example.com",
            "email_verified": true,
        });
        for (key, value) in overrides.as_object().unwrap() {
            base[key] = value.clone();
        }
        base
    }

    fn service_for(idp: &MockIdp) -> OidcService {
        OidcService::new(OidcConfig {
            issuer_url: idp.issuer.clone(),
            client_id: "seder".into(),
            client_secret: "client-secret".into(),
            redirect_url: "http://127.0.0.1:9/admin/oidc/callback".into(),
            auto_provision: false,
            default_role: None,
        })
    }

    /// Starts a sign-in and returns the `state` it issued and the `nonce` stored for it.
    async fn start_login(service: &OidcService) -> (String, String) {
        let url = service.start().await.unwrap();
        let state = url
            .split('&')
            .chain(url.split('?'))
            .find_map(|part| part.strip_prefix("state="))
            .unwrap()
            .to_string();
        let nonce = service.pending.lock().unwrap()[&state]
            .nonce
            .secret()
            .clone();
        (state, nonce)
    }

    #[tokio::test]
    async fn verified_token_yields_the_identity() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        idp.set_token(sign(
            "client-secret",
            claims(&idp.issuer, &nonce, serde_json::json!({})),
        ));

        let identity = service.finish("code".into(), state).await.unwrap();
        assert_eq!(identity.issuer, idp.issuer);
        assert_eq!(identity.subject, "subject-1");
        assert_eq!(identity.email.as_deref(), Some("editor@example.com"));
    }

    #[tokio::test]
    async fn state_is_single_use() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        idp.set_token(sign(
            "client-secret",
            claims(&idp.issuer, &nonce, serde_json::json!({})),
        ));
        service.finish("code".into(), state.clone()).await.unwrap();
        assert_eq!(
            service.finish("code".into(), state).await,
            Err(OidcError::InvalidState)
        );
    }

    #[tokio::test]
    async fn rejects_bad_signature() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        idp.set_token(sign(
            "attacker-key",
            claims(&idp.issuer, &nonce, serde_json::json!({})),
        ));
        assert!(matches!(
            service.finish("code".into(), state).await,
            Err(OidcError::InvalidToken(_))
        ));
    }

    #[tokio::test]
    async fn rejects_wrong_nonce() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, _) = start_login(&service).await;
        idp.set_token(sign(
            "client-secret",
            claims(&idp.issuer, "other-nonce", serde_json::json!({})),
        ));
        assert!(matches!(
            service.finish("code".into(), state).await,
            Err(OidcError::InvalidToken(_))
        ));
    }

    #[tokio::test]
    async fn rejects_expired_token() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        let expired = serde_json::json!({ "exp": now() - 3600, "iat": now() - 7200 });
        idp.set_token(sign("client-secret", claims(&idp.issuer, &nonce, expired)));
        assert!(matches!(
            service.finish("code".into(), state).await,
            Err(OidcError::InvalidToken(_))
        ));
    }

    #[tokio::test]
    async fn rejects_wrong_audience() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        let other = serde_json::json!({ "aud": "another-client" });
        idp.set_token(sign("client-secret", claims(&idp.issuer, &nonce, other)));
        assert!(matches!(
            service.finish("code".into(), state).await,
            Err(OidcError::InvalidToken(_))
        ));
    }

    #[tokio::test]
    async fn unverified_email_is_not_returned_for_matching() {
        let idp = MockIdp::start();
        let service = service_for(&idp);
        let (state, nonce) = start_login(&service).await;
        let unverified = serde_json::json!({ "email_verified": false });
        idp.set_token(sign(
            "client-secret",
            claims(&idp.issuer, &nonce, unverified),
        ));
        let identity = service.finish("code".into(), state).await.unwrap();
        assert_eq!(identity.email, None);
    }
}

#[cfg(test)]
mod debug_redaction_tests {
    use super::*;

    #[test]
    fn oidc_debug_output_never_shows_the_client_secret() {
        let config = OidcConfig {
            issuer_url: "https://issuer.example.test".into(),
            client_id: "seder".into(),
            client_secret: "oidc-client-secret-value".into(),
            redirect_url: "https://cms.example.test/callback".into(),
            auto_provision: false,
            default_role: None,
        };
        let shown = format!("{config:?} {:?}", OidcService::new(config.clone()));
        assert!(!shown.contains("oidc-client-secret-value"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }
}
