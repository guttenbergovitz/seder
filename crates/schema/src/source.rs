//! External sources whose items become ordinary records (ADR 0102).

use crate::{
    localisation::LocalisationMode,
    validate::FieldError,
    value::{is_valid_email, is_valid_web_url},
    Field, FieldMap, RecordType, Registry, Workflow, MEDIA_TYPE,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Key of `map` that names the item's identifier at the source.
pub const SOURCE_ID: &str = "id";

const MAX_EXTERNAL_ID: usize = 512;
const MINUTE: u64 = 60;

/// One declared source.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDefinition {
    /// Collection that receives the items.
    #[serde(rename = "type")]
    pub record_type: String,
    /// Address of the item list.
    pub url: String,
    /// How requests are authenticated; none when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<SourceAuth>,
    /// Whether items are copied or searched live.
    #[serde(default)]
    pub mode: SourceMode,
    /// How often the source is read.
    pub every: Interval,
    /// Path of the list in a response; the response itself when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// Path of the next page's address; a single page when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Seder field to path in an item. Must include `id`.
    pub map: IndexMap<String, String>,
    /// Addresses told about withdrawn items and failing runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notify: Vec<String>,
}

/// How a source is used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceMode {
    /// Every item is copied on each run.
    #[default]
    Sync,
}

/// Credentials sent with every request to a source.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SourceAuth {
    /// `Authorization: Bearer <token>`.
    Bearer {
        /// The token.
        token: SecretRef,
    },
    /// A named header, such as `X-API-Key`.
    Header {
        /// Header name.
        name: String,
        /// Header value.
        value: SecretRef,
    },
    /// A query parameter, for APIs that accept nothing else.
    Query {
        /// Parameter name.
        name: String,
        /// Parameter value.
        value: SecretRef,
    },
    /// HTTP Basic.
    Basic {
        /// User name.
        username: SecretRef,
        /// Password.
        password: SecretRef,
    },
    /// A token from an OAuth 2 server, by the client credentials grant, or by the
    /// password grant when a user name is given.
    OAuth2 {
        /// Address that issues the tokens. May be on another host than the source.
        token_url: String,
        /// Client identifier.
        client_id: SecretRef,
        /// Client secret.
        client_secret: SecretRef,
        /// User name, for servers that require a user.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<SecretRef>,
        /// The user's password.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        password: Option<SecretRef>,
        /// Requested scope, for servers that require one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
    },
}

/// Reference to an environment variable, written `${NAME}`. Validation refuses a literal.
/// Parsing does not, because the parser's messages quote the line and would show it.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SecretRef(String);

impl SecretRef {
    /// The variable's name, or `None` for a literal.
    #[must_use]
    pub fn variable(&self) -> Option<&str> {
        self.0
            .trim()
            .strip_prefix("${")
            .and_then(|rest| rest.strip_suffix('}'))
            .filter(|name| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
    }
}

impl std::fmt::Debug for SecretRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.variable().unwrap_or("[REDACTED]"))
    }
}

impl SourceAuth {
    /// The secrets this method needs.
    #[must_use]
    pub fn secrets(&self) -> Vec<&SecretRef> {
        match self {
            Self::Bearer { token } => vec![token],
            Self::Header { value, .. } | Self::Query { value, .. } => vec![value],
            Self::Basic { username, password } => vec![username, password],
            Self::OAuth2 {
                client_id,
                client_secret,
                username,
                password,
                ..
            } => [client_id, client_secret]
                .into_iter()
                .chain(username)
                .chain(password)
                .collect(),
        }
    }
}

/// A period of at least a minute, written `10m`, `24h` or `7d`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Interval(u64);

impl Interval {
    /// Length in seconds.
    #[must_use]
    pub const fn seconds(self) -> u64 {
        self.0
    }
}

impl TryFrom<String> for Interval {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        const MESSAGE: &str = "expected a period such as 10m, 24h or 7d, at most 365d";
        let raw = raw.trim();
        let (number, unit) = [('m', MINUTE), ('h', 60 * MINUTE), ('d', 24 * 60 * MINUTE)]
            .into_iter()
            .find_map(|(suffix, unit)| Some((raw.strip_suffix(suffix)?, unit)))
            .ok_or(MESSAGE)?;
        number
            .parse::<u64>()
            .ok()
            .and_then(|number| number.checked_mul(unit))
            .filter(|seconds| (MINUTE..=365 * 24 * 60 * MINUTE).contains(seconds))
            .map(Self)
            .ok_or(MESSAGE)
    }
}

impl From<Interval> for String {
    fn from(interval: Interval) -> Self {
        let (unit, suffix) = [(24 * 60 * MINUTE, 'd'), (60 * MINUTE, 'h')]
            .into_iter()
            .find(|(unit, _)| interval.0 >= 2 * unit && interval.0.is_multiple_of(*unit))
            .unwrap_or((MINUTE, 'm'));
        format!("{}{suffix}", interval.0 / unit)
    }
}

/// An item translated into Seder fields. `Null` clears a field.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedItem {
    /// Identifier at the source.
    pub id: String,
    /// Mapped field values.
    pub values: Map<String, Value>,
}

/// Follows a dotted path of keys and array positions, such as `images.0.src`.
#[must_use]
pub fn lookup<'a>(item: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(item, |value, key| match value {
        Value::Array(values) => values.get(key.parse::<usize>().ok()?),
        _ => value.get(key),
    })
}

impl SourceDefinition {
    /// The fields the source owns, without `id`.
    pub fn owned_fields(&self) -> impl Iterator<Item = (&str, &str)> {
        self.map
            .iter()
            .filter(|(field, _)| field.as_str() != SOURCE_ID)
            .map(|(field, path)| (field.as_str(), path.as_str()))
    }

    /// Translates one item. Values are validated later, with the rest of the record.
    ///
    /// # Errors
    ///
    /// Fails when the item has no usable identifier.
    pub fn map_item(&self, fields: &FieldMap, item: &Value) -> Result<MappedItem, String> {
        let path = self.map.get(SOURCE_ID).map_or(SOURCE_ID, String::as_str);
        let id = match lookup(item, path) {
            Some(Value::String(id)) => id.trim().to_string(),
            Some(Value::Number(id)) => id.to_string(),
            _ => String::new(),
        };
        if id.is_empty() || id.len() > MAX_EXTERNAL_ID {
            return Err(format!(
                "'{path}' holds no identifier of 1 to {MAX_EXTERNAL_ID} bytes"
            ));
        }
        let values = self
            .owned_fields()
            .map(|(name, path)| {
                let value = lookup(item, path).cloned().unwrap_or(Value::Null);
                let value = match (fields.get(name), value) {
                    (_, Value::String(text)) if text.trim().is_empty() => Value::Null,
                    // Codes such as an SKU often arrive as numbers.
                    (Some(field), value @ (Value::Number(_) | Value::Bool(_)))
                        if holds_text(field) =>
                    {
                        Value::String(value.to_string())
                    }
                    (_, value) => value,
                };
                (name.to_string(), value)
            })
            .collect();
        Ok(MappedItem { id, values })
    }
}

const fn holds_text(field: &Field) -> bool {
    matches!(
        field,
        Field::Text { .. }
            | Field::Textarea { .. }
            | Field::Slug { .. }
            | Field::Email { .. }
            | Field::Url { .. }
            | Field::Select { .. }
    )
}

const fn is_mappable(field: &Field) -> bool {
    holds_text(field)
        || matches!(
            field,
            Field::Date { .. }
                | Field::Datetime { .. }
                | Field::Number { .. }
                | Field::Integer { .. }
                | Field::Boolean { .. }
                | Field::Json(_)
        )
}

const ADDRESS_RULE: &str = "must be an http or https address without credentials or a fragment";

/// The part before the path may not carry a user name: it would bypass `auth`.
fn is_plain_address(address: &str) -> bool {
    let authority = address.split('/').nth(2).unwrap_or_default();
    is_valid_web_url(address) && !authority.contains('@') && !address.contains('#')
}

/// Reports sources that cannot work with the declared content types.
pub(crate) fn validate(registry: &Registry, errors: &mut Vec<FieldError>) {
    let mut receivers = HashSet::new();
    for (name, source) in &registry.sources {
        let mut report = |path: &str, message: String| {
            errors.push(FieldError {
                path: format!("sources.{name}{path}"),
                message,
            });
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            report("", "source names use a-z, 0-9, '-' and '_'".to_string());
        }
        if !is_plain_address(&source.url) {
            report(".url", ADDRESS_RULE.to_string());
        }
        if !source.notify.iter().all(|address| is_valid_email(address)) {
            report(".notify", "must list email addresses".to_string());
        }
        if let Some(auth) = &source.auth {
            if auth.secrets().iter().any(|s| s.variable().is_none()) {
                report(
                    ".auth",
                    "credentials must name environment variables, such as ${PIM_TOKEN}".to_string(),
                );
            }
            if let SourceAuth::OAuth2 {
                token_url,
                username,
                password,
                ..
            } = auth
            {
                if !is_plain_address(token_url) {
                    report(".auth.token_url", ADDRESS_RULE.to_string());
                }
                if username.is_some() != password.is_some() {
                    report(".auth", "username and password belong together".to_string());
                }
            }
        }
        let paths = source.items.iter().chain(&source.next);
        if paths
            .chain(source.map.values())
            .any(|path| path.split('.').any(str::is_empty))
        {
            report("", "a path must not have empty parts".to_string());
        }
        if !source.map.contains_key(SOURCE_ID) {
            report(
                ".map",
                "must say which value is the item's 'id'".to_string(),
            );
        }
        let receiver = registry
            .collections
            .get(&source.record_type)
            .filter(|_| source.record_type != MEDIA_TYPE);
        let Some(receiver) = receiver else {
            report(
                ".type",
                format!("'{}' is not a declared collection", source.record_type),
            );
            continue;
        };
        if !receivers.insert(&source.record_type) {
            report(
                ".type",
                "another source already fills this collection".to_string(),
            );
        }
        if receiver.workflow == Some(Workflow::Approval) {
            report(
                ".type",
                "items are published without review, so the collection cannot require approval"
                    .to_string(),
            );
        }
        if receiver.localisation_policy().mode == LocalisationMode::Document {
            report(
                ".type",
                "a collection with one record per language cannot receive items".to_string(),
            );
        }
        validate_map(source, receiver, &mut report);
    }
}

fn validate_map(
    source: &SourceDefinition,
    receiver: &RecordType,
    report: &mut impl FnMut(&str, String),
) {
    for (field_name, _) in source.owned_fields() {
        match receiver.fields.get(field_name) {
            None => report(
                &format!(".map.{field_name}"),
                format!("'{}' has no such field", source.record_type),
            ),
            Some(field) if !is_mappable(field) => report(
                &format!(".map.{field_name}"),
                format!("a {} field cannot be filled by a source", field.kind_name()),
            ),
            Some(_) => {}
        }
    }
    for (field_name, field) in &receiver.fields {
        let derived = matches!(field, Field::Slug { uses: Some(_), .. });
        if field.is_required()
            && !derived
            && field.default_value().is_none()
            && !source.map.contains_key(field_name)
        {
            report(
                ".map",
                format!("the required field '{field_name}' is not mapped"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TYPES: &str = "collections:\n  ships:\n    name: Ships\n    singular_name: Ship\n    fields:\n      title: { type: text, required: true }\n      slug: { type: slug, uses: title, required: true }\n      size: { type: integer }\n      note: { type: textarea }\n      crew: { type: relation, to: ships }\n";

    fn registry(source: &str) -> Result<Registry, String> {
        let registry =
            Registry::from_yaml(&format!("{TYPES}{source}")).map_err(|error| error.to_string())?;
        crate::validate::validate_registry(&registry).map_err(|errors| format!("{errors:?}"))?;
        Ok(registry)
    }

    fn source(extra: &str, map: &str) -> String {
        format!("sources:\n  fleet:\n    type: ships\n    url: https://pim.example/ships\n    every: 10m\n{extra}    map: {map}\n")
    }

    #[test]
    fn maps_nested_values_and_turns_codes_into_text() {
        let registry =
            registry(&source("", "{ id: sku, title: names.0.text, size: size }")).unwrap();
        let fields = &registry.collections["ships"].fields;
        let fleet = &registry.sources["fleet"];
        assert_eq!(fleet.every.seconds(), 600);
        for (written, shown) in [
            ("10m", "10m"),
            ("24h", "24h"),
            ("168h", "7d"),
            ("90m", "90m"),
        ] {
            let interval = Interval::try_from(written.to_string()).unwrap();
            assert_eq!(String::from(interval), shown);
        }
        let item = json!({"sku": 7, "names": [{"text": 1138}], "size": 3, "cost": 9});
        let mapped = fleet.map_item(fields, &item).unwrap();
        assert_eq!(mapped.id, "7");
        assert_eq!(
            Value::Object(mapped.values),
            json!({"title": "1138", "size": 3})
        );
        let empty = fleet
            .map_item(fields, &json!({"sku": "a", "names": [{"text": " "}]}))
            .unwrap();
        assert_eq!(
            Value::Object(empty.values),
            json!({"title": null, "size": null})
        );
        assert!(fleet.map_item(fields, &json!({"names": []})).is_err());
    }

    #[test]
    fn refuses_sources_that_cannot_work() {
        for (yaml, expected) in [
            (
                source("", "{ title: name }"),
                "which value is the item's 'id'",
            ),
            (
                source("", "{ id: sku }"),
                "required field 'title' is not mapped",
            ),
            (
                source("", "{ id: sku, title: name, nope: x }"),
                "no such field",
            ),
            (
                source("", "{ id: sku, title: name, crew: x }"),
                "cannot be filled",
            ),
            (source("", "{ id: sku, title: a..b }"), "empty parts"),
            (
                source("    notify: [nobody]\n", "{ id: sku, title: name }"),
                "email addresses",
            ),
            (
                source("    mode: live\n", "{ id: sku, title: name }"),
                "live",
            ),
            (
                source("", "{ id: sku, title: name }").replace("10m", "10s"),
                "expected a period",
            ),
            (
                source("", "{ id: sku, title: name }").replace("type: ships", "type: boats"),
                "not a declared",
            ),
            (
                source("", "{ id: sku, title: name }").replace("//pim", "//user:pw@pim"),
                "without credentials",
            ),
        ] {
            let error = registry(&yaml).unwrap_err();
            assert!(
                error.contains(expected),
                "expected '{expected}' in: {error}"
            );
        }
    }

    #[test]
    fn refuses_a_literal_secret_without_repeating_it() {
        let auth = |token: &str| {
            source(
                &format!("    auth: {{ type: bearer, token: \"{token}\" }}\n"),
                "{ id: sku, title: name }",
            )
        };
        assert!(registry(&auth("${PIM_TOKEN}")).is_ok());
        let error = registry(&auth("hunter2-literal")).unwrap_err();
        assert!(error.contains("environment variables"), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn checks_oauth2() {
        let check = |url: &str, rest: &str| {
            registry(&source(
                &format!(
                    "    auth: {{ type: oauth2, token_url: \"{url}\", client_id: \"${{ID}}\", client_secret: \"${{KEY}}\"{rest} }}\n"
                ),
                "{ id: sku, title: name }",
            ))
        };
        let url = "https://login.example.com/token";
        assert!(check(url, "").is_ok());
        assert!(check(
            url,
            ", username: \"${USER}\", password: \"${PW}\", scope: read"
        )
        .is_ok());
        for (url, rest, expected) in [
            (url, ", username: \"${USER}\"", "belong together"),
            (
                url,
                ", username: \"${USER}\", password: hunter2",
                "environment",
            ),
            ("https://id:hunter2@login.example.com", "", "auth.token_url"),
            ("login.example.com/token", "", "auth.token_url"),
        ] {
            let error = check(url, rest).unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}
