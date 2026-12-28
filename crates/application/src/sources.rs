//! Reads the items of external sources over HTTP (ADR 0102).

use crate::webhooks::is_private_target;
use base64::Engine as _;
use schema::source::{lookup, MappedItem, SecretRef, SourceAuth, SourceDefinition};
use schema::FieldMap;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    fmt,
    net::ToSocketAddrs,
    sync::Arc,
    time::{Duration, Instant},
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
    /// The OAuth server issued no token: its status, and its error code if it is a known one.
    Token(u16, Option<&'static str>),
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
            Self::Token(status, code) => write!(
                formatter,
                "the token address issued no token ({status}{}{})",
                if code.is_some() { ", " } else { "" },
                code.unwrap_or_default()
            ),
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
    oauth: Option<OAuth>,
}

/// Obtains access tokens and keeps the current one in memory for the length of a run.
struct OAuth {
    address: Url,
    client: (String, String),
    form: Vec<(&'static str, String)>,
    /// The token and when to renew it, if the server said how long it lasts.
    token: RefCell<Option<(String, Option<Instant>)>>,
}

impl OAuth {
    fn token(&self, agent: &ureq::Agent) -> Result<String, SourceError> {
        if let Some((token, renew)) = &*self.token.borrow() {
            if renew.is_none_or(|renew| Instant::now() < renew) {
                return Ok(token.clone());
            }
        }
        // Servers must accept the client in a header (RFC 6749, 2.3.1), but some read only
        // the form. A refusal of anything but the client is final, so that a wrong password
        // is not sent twice.
        let answer = match self.request(agent, false) {
            Err(SourceError::Token(
                400 | 401,
                None | Some("invalid_client" | "invalid_request"),
            )) => self.request(agent, true),
            answer => answer,
        }?;
        let Some(token) = answer["access_token"].as_str().filter(|t| !t.is_empty()) else {
            return Err(SourceError::Shape(
                "the token address answered without an 'access_token'".to_string(),
            ));
        };
        let lifetime = &answer["expires_in"];
        let renew = lifetime
            .as_u64()
            .or_else(|| lifetime.as_str()?.parse().ok())
            .and_then(|life| Instant::now().checked_add(Duration::from_secs(life - life / 10)));
        *self.token.borrow_mut() = Some((token.to_string(), renew));
        Ok(token.to_string())
    }

    fn request(&self, agent: &ureq::Agent, client_in_form: bool) -> Result<Value, SourceError> {
        const CODES: [&str; 6] = [
            "invalid_request",
            "invalid_client",
            "invalid_grant",
            "unauthorized_client",
            "unsupported_grant_type",
            "invalid_scope",
        ];
        let (id, key) = &self.client;
        let mut form: Vec<(&str, &str)> = self.form.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut request = agent
            .post(self.address.as_str())
            .header("Accept", "application/json");
        if client_in_form {
            form.extend([("client_id", id.as_str()), ("client_secret", key.as_str())]);
        } else {
            let encode = |part: &str| {
                url::form_urlencoded::byte_serialize(part.as_bytes()).collect::<String>()
            };
            request = request.header("Authorization", basic(&encode(id), &encode(key)));
        }
        let mut response = request.send_form(form).map_err(|error| {
            SourceError::Unreachable(format!("token address: {}", describe(&error)))
        })?;
        let status = response.status().as_u16();
        let answer = read_json(&mut response);
        if !(200..=299).contains(&status) {
            let code = answer.ok().and_then(|answer| {
                let code = answer["error"].as_str()?;
                CODES.into_iter().find(|known| *known == code)
            });
            return Err(SourceError::Token(status, code));
        }
        answer
    }
}

fn basic(username: &str, password: &str) -> String {
    let pair = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    format!("Basic {pair}")
}

/// Describes a failed request without its address, which may carry the API key.
fn describe(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "it did not answer in time".to_string(),
        ureq::Error::HostNotFound => "the host name is unknown".to_string(),
        ureq::Error::Io(error) => error.kind().to_string(),
        ureq::Error::Rustls(error) => format!("TLS failed: {error}"),
        _ => "the request failed".to_string(),
    }
}

fn read_json(response: &mut ureq::http::Response<ureq::Body>) -> Result<Value, SourceError> {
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
        if source.auth.is_some() {
            refuse_exposed(&base)?;
        }
        let (mut header, mut query, mut oauth) = (None, None, None);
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
                let value = basic(&secret(username)?, &secret(password)?);
                header = Some(("Authorization".into(), value));
            }
            Some(SourceAuth::OAuth2 {
                token_url,
                client_id,
                client_secret,
                username,
                password,
                scope,
            }) => {
                let address = Url::parse(token_url).map_err(|error| {
                    SourceError::Configuration(format!("invalid token address: {error}"))
                })?;
                refuse_exposed(&address)?;
                let mut form = match (username, password) {
                    (Some(username), Some(password)) => vec![
                        ("grant_type", "password".to_string()),
                        ("username", secret(username)?),
                        ("password", secret(password)?),
                    ],
                    _ => vec![("grant_type", "client_credentials".to_string())],
                };
                form.extend(scope.clone().map(|scope| ("scope", scope)));
                oauth = Some(OAuth {
                    address,
                    client: (secret(client_id)?, secret(client_secret)?),
                    form,
                    token: RefCell::default(),
                });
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
            oauth,
        })
    }

    fn send(&self, address: &Url) -> Result<ureq::http::Response<ureq::Body>, SourceError> {
        let mut request = self
            .agent
            .get(address.as_str())
            .header("Accept", "application/json");
        if let Some((name, value)) = &self.header {
            request = request.header(name, value);
        }
        if let Some(oauth) = &self.oauth {
            let token = oauth.token(&self.agent)?;
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        request
            .call()
            .map_err(|error| SourceError::Unreachable(describe(&error)))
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
        let mut response = self.send(&address)?;
        // The server may end a token early, so one refusal earns a new token.
        if let (401, Some(oauth)) = (response.status().as_u16(), &self.oauth) {
            oauth.token.take();
            response = self.send(&address)?;
        }
        match response.status().as_u16() {
            200..=299 => {}
            status @ (401 | 403) => return Err(SourceError::Credentials(status)),
            status => return Err(SourceError::Status(status)),
        }
        read_json(&mut response)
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

fn refuse_exposed(address: &Url) -> Result<(), SourceError> {
    if address.scheme() == "https" || is_local(address) {
        return Ok(());
    }
    Err(SourceError::Configuration(
        "credentials over plain http are allowed only on a private network".to_string(),
    ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::TcpListener,
        sync::Mutex,
    };

    /// A pretend OAuth server on one port and a two-page source on another.
    #[derive(Default)]
    struct Server {
        /// Reads the client from the form only.
        form_only: bool,
        /// Refuses every token request with this error code.
        refuse: Option<&'static str>,
        expires_in: Value,
        /// Ends the current token once, before the second page.
        revoke: bool,
        issued: usize,
        logins: Vec<String>,
    }

    type Shared = Arc<Mutex<Server>>;

    fn answer(server: &Shared, head: &str, body: &str) -> (u16, Value) {
        let mut server = server.lock().unwrap();
        if head.starts_with("POST /token ") {
            server.logins.push(body.to_string());
            // `id:k/y`, form-encoded before Base64.
            let client = if server.form_only {
                body.contains("client_id=id&client_secret=k%2Fy")
            } else {
                head.contains("Basic aWQ6ayUyRnk=")
            };
            if let Some(code) = server.refuse {
                return (400, json!({ "error": code }));
            }
            if !client {
                return (401, json!({"error": "invalid_client"}));
            }
            server.issued += 1;
            let token = format!("t{}", server.issued);
            return (
                200,
                json!({"access_token": token, "expires_in": server.expires_in}),
            );
        }
        let second = head.starts_with("GET /ships?page=2 ");
        if second && std::mem::take(&mut server.revoke) {
            return (401, Value::Null);
        }
        if !head.contains(&format!("Bearer t{}\r\n", server.issued)) {
            return (401, Value::Null);
        }
        let next = (!second).then_some("/ships?page=2");
        (
            200,
            json!({"list": [{"id": usize::from(second), "name": "x"}], "next": next}),
        )
    }

    fn listen(server: &Shared) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = Arc::clone(server);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut head).unwrap(), 0);
                }
                let length = head
                    .to_lowercase()
                    .split_once("content-length: ")
                    .and_then(|(_, rest)| rest.lines().next()?.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let (status, body) = answer(&server, &head, &String::from_utf8(body).unwrap());
                let body = body.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        address
    }

    /// Reads the whole source. Returns the number of items and the forms sent to log in.
    fn fetch(server: Server, extra: &str) -> (Result<usize, String>, Vec<String>) {
        for (name, value) in [("ID", "id"), ("KEY", "k/y"), ("USER", "ann"), ("PW", "p&w")] {
            std::env::set_var(format!("SEDER_TEST_OAUTH_{name}"), value);
        }
        let server = Arc::new(Mutex::new(server));
        let (source, login) = (listen(&server), listen(&server));
        let source: SourceDefinition = serde_json::from_value(json!({
            "type": "ships", "url": format!("http://{source}/ships"), "every": "10m",
            "items": "list", "next": "next", "map": {"id": "id", "title": "name"},
            "auth": serde_json::from_str::<Value>(&format!(
                r#"{{"type": "oauth2", "token_url": "http://{login}/token",
                "client_id": "${{SEDER_TEST_OAUTH_ID}}",
                "client_secret": "${{SEDER_TEST_OAUTH_KEY}}"{extra}}}"#
            )).unwrap(),
        }))
        .unwrap();
        let fetched = SourceClient::new(&source)
            .unwrap()
            .fetch_all(&FieldMap::default())
            .map(|fetched| fetched.items.len())
            .map_err(|error| error.to_string());
        let logins = server.lock().unwrap().logins.clone();
        (fetched, logins)
    }

    const USER: &str =
        r#", "username": "${SEDER_TEST_OAUTH_USER}", "password": "${SEDER_TEST_OAUTH_PW}""#;

    #[test]
    fn one_token_serves_every_page() {
        let server = Server {
            expires_in: json!(3600),
            ..Server::default()
        };
        let (fetched, logins) = fetch(server, r#", "scope": "read all""#);
        assert_eq!(fetched, Ok(2));
        assert_eq!(logins, ["grant_type=client_credentials&scope=read+all"]);

        let (fetched, logins) = fetch(Server::default(), USER);
        assert_eq!(fetched, Ok(2));
        assert_eq!(logins, ["grant_type=password&username=ann&password=p%26w"]);
    }

    #[test]
    fn renews_a_token_that_expired_or_was_refused() {
        let expired = Server {
            expires_in: json!("0"),
            ..Server::default()
        };
        let refused = Server {
            revoke: true,
            ..Server::default()
        };
        for server in [expired, refused] {
            let (fetched, logins) = fetch(server, "");
            assert_eq!((fetched, logins.len()), (Ok(2), 2));
        }
    }

    #[test]
    fn sends_the_client_in_the_form_when_the_header_is_refused() {
        let server = Server {
            form_only: true,
            ..Server::default()
        };
        let (fetched, logins) = fetch(server, "");
        assert_eq!((fetched, logins.len()), (Ok(2), 2));
    }

    #[test]
    fn a_refused_password_is_sent_once_and_an_unknown_code_is_not_repeated() {
        let refuse = |code| Server {
            refuse: Some(code),
            ..Server::default()
        };
        let (fetched, logins) = fetch(refuse("invalid_grant"), USER);
        let error = fetched.unwrap_err();
        assert!(error.contains("no token (400, invalid_grant)"), "{error}");
        assert_eq!(logins.len(), 1);

        let error = fetch(refuse("k/y"), "").0.unwrap_err();
        assert!(error.ends_with("no token (400)"), "{error}");
    }
}
