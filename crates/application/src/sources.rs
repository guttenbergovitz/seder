//! Reads the items of external sources over HTTP (ADR 0102).

use crate::webhooks::is_private_target;
use base64::Engine as _;
use schema::source::{lookup, MappedItem, SecretRef, SourceAuth, SourceDefinition};
use schema::FieldMap;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    net::ToSocketAddrs,
    sync::Arc,
    time::Duration,
};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE: u64 = 10 * 1024 * 1024;
const MAX_PAGES: usize = 10_000;

/// Why a source could not be read. No variant repeats an address or a secret: a page
/// address may carry the API key.
#[derive(Debug, PartialEq, Eq)]
pub enum SourceError {
    /// The declaration cannot be used, for example because a variable is unset.
    Configuration(String),
    /// The source answered `401` or `403`.
    Credentials(u16),
    /// The source answered with another unsuccessful status.
    Status(u16),
    /// The source could not be reached.
    Unreachable(String),
    /// The answer does not have the declared shape.
    Shape(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(message) | Self::Shape(message) => formatter.write_str(message),
            Self::Credentials(status) => {
                write!(formatter, "the source refused the credentials ({status})")
            }
            Self::Status(status) => write!(formatter, "the source answered with status {status}"),
            Self::Unreachable(message) => {
                write!(formatter, "the source could not be reached: {message}")
            }
        }
    }
}

/// Every item of a source.
#[derive(Debug, Default)]
pub struct Fetched {
    /// Mapped values by external identifier.
    pub items: BTreeMap<String, serde_json::Map<String, Value>>,
    /// Items without a usable identifier, described.
    pub unusable: Vec<String>,
}

/// Sends authenticated requests to one source.
pub struct SourceClient<'a> {
    source: &'a SourceDefinition,
    agent: ureq::Agent,
    base: Url,
    header: Option<(String, String)>,
    query: Option<(String, String)>,
}

fn secret(reference: &SecretRef) -> Result<String, SourceError> {
    let name = reference.variable().unwrap_or_default();
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SourceError::Configuration(format!("{name} is not set")))
}

/// Checks at start-up that every source has its credentials.
///
/// # Errors
///
/// Names the first source with an unset variable, or with `notify` but no mail server.
pub fn validate_secrets(registry: &schema::Registry) -> Result<(), String> {
    for (name, source) in &registry.sources {
        for reference in source.auth.iter().flat_map(SourceAuth::secrets) {
            secret(reference).map_err(|error| format!("source '{name}': {error}"))?;
        }
        if !source.notify.is_empty() && !crate::mailer::Mailer::from_env().is_configured() {
            return Err(format!("source '{name}': notify needs SMTP_HOST"));
        }
    }
    Ok(())
}

impl<'a> SourceClient<'a> {
    /// Prepares a client. Blocking: it may resolve the host name.
    ///
    /// # Errors
    ///
    /// Fails when a secret is unset or credentials would cross a public network unencrypted.
    pub fn new(source: &'a SourceDefinition) -> Result<Self, SourceError> {
        let base = Url::parse(&source.url)
            .map_err(|error| SourceError::Configuration(format!("invalid address: {error}")))?;
        if source.auth.is_some() && base.scheme() != "https" && !is_local(&base) {
            return Err(SourceError::Configuration(
                "credentials over plain http are allowed only on a private network".to_string(),
            ));
        }
        let (mut header, mut query) = (None, None);
        match &source.auth {
            None => {}
            Some(SourceAuth::Bearer { token }) => {
                header = Some(("Authorization".into(), format!("Bearer {}", secret(token)?)));
            }
            Some(SourceAuth::Header { name, value }) => {
                header = Some((name.clone(), secret(value)?));
            }
            Some(SourceAuth::Query { name, value }) => query = Some((name.clone(), secret(value)?)),
            Some(SourceAuth::Basic { username, password }) => {
                let pair = format!("{}:{}", secret(username)?, secret(password)?);
                let pair = base64::engine::general_purpose::STANDARD.encode(pair);
                header = Some(("Authorization".into(), format!("Basic {pair}")));
            }
        }
        // See `embed::fetch` for why ring is used.
        #[expect(
            deprecated,
            reason = "rustls ring provider constructor is deprecated upstream; no replacement in the pinned version"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent("Seder")
            .tls_config(tls)
            .build()
            .into();
        Ok(Self {
            source,
            agent,
            base,
            header,
            query,
        })
    }

    fn get(&self, address: &Url) -> Result<Value, SourceError> {
        // A page address comes from the response. Another origin would receive the credentials.
        if address.origin() != self.base.origin() {
            return Err(SourceError::Shape(
                "the next page has a different scheme, host or port than the source".to_string(),
            ));
        }
        let mut address = address.clone();
        if let Some((name, value)) = &self.query {
            if !address.query_pairs().any(|(key, _)| key == name.as_str()) {
                address.query_pairs_mut().append_pair(name, value);
            }
        }
        let mut request = self
            .agent
            .get(address.as_str())
            .header("Accept", "application/json");
        if let Some((name, value)) = &self.header {
            request = request.header(name, value);
        }
        let mut response = request.call().map_err(|error| {
            SourceError::Unreachable(match error {
                ureq::Error::Timeout(_) => "it did not answer in time".to_string(),
                ureq::Error::HostNotFound => "the host name is unknown".to_string(),
                ureq::Error::Io(error) => error.kind().to_string(),
                ureq::Error::Rustls(error) => format!("TLS failed: {error}"),
                _ => "the request failed".to_string(),
            })
        })?;
        match response.status().as_u16() {
            200..=299 => {}
            status @ (401 | 403) => return Err(SourceError::Credentials(status)),
            status => return Err(SourceError::Status(status)),
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE)
            .read_json()
            .map_err(|_| {
                SourceError::Shape(format!(
                    "the answer is not JSON of at most {} MiB",
                    MAX_RESPONSE / 1024 / 1024
                ))
            })
    }

    /// Reads one page: its items and the address of the next page.
    fn page(&self, address: &Url) -> Result<(Vec<Value>, Option<Url>), SourceError> {
        let mut body = self.get(address)?;
        let next = self
            .source
            .next
            .as_deref()
            .and_then(|path| lookup(&body, path))
            .and_then(Value::as_str)
            .filter(|next| !next.is_empty())
            .map(|next| address.join(next))
            .transpose()
            .map_err(|_| {
                SourceError::Shape("the next page's address is not an address".to_string())
            })?;
        let list = match self.source.items.as_deref() {
            None => Some(body.take()),
            Some(path) => lookup(&body, path).cloned(),
        };
        let Some(Value::Array(items)) = list else {
            return Err(SourceError::Shape(match &self.source.items {
                Some(path) => format!("'{path}' is not a list"),
                None => "the answer is not a list; name its place in 'items'".to_string(),
            }));
        };
        Ok((items, next))
    }

    /// Reads the first page only, unmapped.
    ///
    /// # Errors
    ///
    /// Fails if the page cannot be read.
    pub fn first_page(&self) -> Result<Vec<Value>, SourceError> {
        self.page(&self.base).map(|(items, _)| items)
    }

    /// Reads every page and maps the items. Fails rather than return part of the list.
    ///
    /// # Errors
    ///
    /// Fails if a page cannot be read or no item has one of the mapped values, which
    /// usually means the source renamed it.
    pub fn fetch_all(&self, fields: &FieldMap) -> Result<Fetched, SourceError> {
        let mut fetched = Fetched::default();
        let mut unseen: Vec<(&str, &str)> = self.source.owned_fields().collect();
        let mut visited = HashSet::new();
        let mut next = Some(self.base.clone());
        while let Some(address) = next.take() {
            if visited.len() == MAX_PAGES {
                return Err(SourceError::Shape(format!("more than {MAX_PAGES} pages")));
            }
            let (items, following) = self.page(&address)?;
            if !visited.insert(address) {
                return Err(SourceError::Shape("the pages repeat".to_string()));
            }
            for item in items {
                unseen.retain(|(_, path)| lookup(&item, path).is_none());
                match self.source.map_item(fields, &item) {
                    Ok(MappedItem { id, values }) => {
                        fetched.items.insert(id, values);
                    }
                    Err(message) => fetched.unusable.push(message),
                }
            }
            next = following;
        }
        if let (false, Some((field, path))) = (fetched.items.is_empty(), unseen.first()) {
            return Err(SourceError::Shape(format!(
                "no item has '{path}', mapped to '{field}'"
            )));
        }
        Ok(fetched)
    }
}

fn is_local(address: &Url) -> bool {
    let port = address.port_or_known_default().unwrap_or(80);
    let host = address.host_str().unwrap_or_default();
    (host.trim_matches(['[', ']']), port)
        .to_socket_addrs()
        .is_ok_and(|mut found| {
            let mut any = false;
            found.all(|address| {
                any = true;
                is_private_target(address.ip())
            }) && any
        })
}
