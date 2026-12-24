//! The opt-in SEO preset and its read-time defaults (ADR 0045).

use crate::{
    fallback::is_blank, label, rich_text, validate::FieldError, value::is_valid_web_url, Field,
    RecordType,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// YAML configuration for the opt-in `seo` preset on a record type.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Preset {
    /// Simple boolean toggle (`seo: true` or `seo: false`).
    Enabled(bool),
    /// Per-key source field or pattern mappings.
    Sources(BTreeMap<Key, String>),
}

impl Preset {
    pub(crate) fn is_enabled(&self) -> bool {
        !matches!(self, Self::Enabled(false))
    }
}

/// Supported keys within the built-in `seo` preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    /// Document `<title>` value.
    Title,
    /// Meta description value.
    Description,
    /// Canonical URL or root-relative path.
    Canonical,
    /// Robots `noindex` directive.
    Noindex,
    /// Robots `nofollow` directive.
    Nofollow,
    /// Open Graph title (`og:title`).
    OgTitle,
    /// Open Graph description (`og:description`).
    OgDescription,
}

impl Key {
    /// Every supported SEO key in resolution order.
    pub const ALL: [Self; 7] = [
        Self::Title,
        Self::Description,
        Self::Canonical,
        Self::Noindex,
        Self::Nofollow,
        Self::OgTitle,
        Self::OgDescription,
    ];

    /// Serialised JSON/YAML key name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Description => "description",
            Self::Canonical => "canonical",
            Self::Noindex => "noindex",
            Self::Nofollow => "nofollow",
            Self::OgTitle => "og_title",
            Self::OgDescription => "og_description",
        }
    }

    /// Returns whether this key holds a boolean robots directive rather than text.
    #[must_use]
    pub fn is_directive(self) -> bool {
        matches!(self, Self::Noindex | Self::Nofollow)
    }

    fn is_description(self) -> bool {
        matches!(self, Self::Description | Self::OgDescription)
    }

    fn accepts(self, value: &Value) -> bool {
        if self.is_directive() {
            return value.is_boolean();
        }
        let Some(text) = value.as_str() else {
            return false;
        };
        if self == Self::Canonical {
            if text.contains('#') {
                return false;
            }
            if text.starts_with('/') && !text.starts_with("//") {
                return is_valid_web_url(&format!("https://example.invalid{text}"));
            }
            return is_valid_web_url(text);
        }
        true
    }
}

pub(crate) fn validate_preset(path: &str, definition: &RecordType, errors: &mut Vec<FieldError>) {
    let Some(preset) = definition.seo_preset() else {
        return;
    };
    if definition.fields.contains_key("seo") {
        errors.push(FieldError {
            path: format!("{path}.seo"),
            message: "the SEO preset reserves the field name 'seo'".to_string(),
        });
    }
    let Preset::Sources(sources) = preset else {
        return;
    };
    for (&key, source) in sources {
        let path = format!("{path}.seo.{}", key.name());
        let parts = match label::parts(source) {
            Ok(parts) => parts,
            Err(error) => {
                errors.push(FieldError {
                    path,
                    message: error.to_string(),
                });
                continue;
            }
        };
        let single = matches!(&parts[..], [label::Part::Field(_)]) && !source.contains('{');
        for part in parts {
            let label::Part::Field(name) = part else {
                continue;
            };
            let field = definition.fields.get(name);
            let valid = if key.is_directive() {
                single && matches!(field, Some(Field::Boolean { .. }))
            } else {
                matches!(
                    field,
                    Some(
                        Field::Text { .. }
                            | Field::Textarea { .. }
                            | Field::Slug { .. }
                            | Field::Url { .. }
                            | Field::Email { .. }
                            | Field::Date { .. }
                            | Field::Datetime { .. }
                            | Field::Number { .. }
                            | Field::Integer { .. }
                            | Field::Select {
                                multiple: false,
                                ..
                            }
                    )
                ) || single && key.is_description() && matches!(field, Some(Field::Richtext { .. }))
            };
            if !valid {
                errors.push(FieldError {
                    path: path.clone(),
                    message: format!("invalid source field '{name}'"),
                });
            }
        }
    }
}

pub(crate) fn validate_override(data: Option<&Value>, errors: &mut Vec<FieldError>) {
    let Some(data) = data.filter(|value| !value.is_null()) else {
        return;
    };
    let Some(map) = data.as_object() else {
        errors.push(FieldError {
            path: "seo".to_string(),
            message: "expected a SEO object".to_string(),
        });
        return;
    };
    for (name, value) in map {
        let key = Key::ALL.into_iter().find(|key| key.name() == name);
        let message = match key {
            None => "unknown SEO field",
            Some(_) if is_blank(value) => continue,
            Some(key) if key.accepts(value) => continue,
            Some(Key::Canonical) => {
                "expected an HTTP or HTTPS URL or a root-relative path without a fragment"
            }
            Some(key) if key.is_directive() => "expected a boolean",
            Some(_) => "expected text",
        };
        errors.push(FieldError {
            path: format!("seo.{name}"),
            message: message.to_string(),
        });
    }
}

/// Remove cleared overrides while retaining invalid or unknown input for validation.
pub fn clean_overrides(data: &mut Map<String, Value>) {
    match data.get_mut("seo") {
        Some(Value::Object(overrides)) => {
            overrides.retain(|name, value| {
                if !Key::ALL.iter().any(|key| key.name() == name) {
                    return true;
                }
                if let Value::String(text) = value {
                    if text.trim() != text {
                        *text = text.trim().to_string();
                    }
                }
                !is_blank(value)
            });
            if overrides.is_empty() {
                data.remove("seo");
            }
        }
        Some(Value::Null) => {
            data.remove("seo");
        }
        _ => {}
    }
}

/// Effective SEO metadata computed for a record, together with which keys came from explicit overrides.
#[derive(Debug, Serialize)]
pub struct Resolved {
    /// Final SEO values keyed by [`Key::name`].
    pub values: Map<String, Value>,
    /// Keys supplied explicitly in the record's `seo` object rather than derived from defaults.
    pub overridden_fields: Vec<&'static str>,
}

/// Resolves effective SEO metadata for `data` according to `definition`'s `seo` preset.
///
/// Returns `None` when the record type does not enable the SEO preset.
#[must_use]
pub fn resolve(
    definition: &RecordType,
    data: &Value,
    public_path: Option<&str>,
) -> Option<Resolved> {
    let preset = definition.seo_preset()?;
    let overrides = data.get("seo").and_then(Value::as_object);
    let mut resolved = Resolved {
        values: Map::new(),
        overridden_fields: Vec::new(),
    };
    for key in Key::ALL {
        let name = key.name();
        if let Some(value) = overrides
            .and_then(|map| map.get(name))
            .filter(|value| !is_blank(value) && key.accepts(value))
        {
            resolved.values.insert(name.to_string(), value.clone());
            resolved.overridden_fields.push(name);
            continue;
        }
        let value = match preset {
            Preset::Sources(sources) => sources
                .get(&key)
                .and_then(|source| configured_value(definition, data, key, source))
                .filter(|value| key.accepts(value)),
            Preset::Enabled(_) => None,
        };
        let value = value.or_else(|| match key {
            Key::Title => label::record_label(definition, data).map(Value::String),
            Key::Description => data
                .get("summary")
                .and_then(description_text)
                .or_else(|| {
                    definition
                        .fields
                        .iter()
                        .filter(|(_, field)| matches!(field, Field::Richtext { .. }))
                        .find_map(|(name, _)| data.get(name).and_then(description_text))
                })
                .map(Value::String),
            Key::Canonical => public_path.map(|path| Value::String(path.to_string())),
            Key::Noindex | Key::Nofollow => Some(Value::Bool(false)),
            Key::OgTitle => resolved.values.get("title").cloned(),
            Key::OgDescription => resolved.values.get("description").cloned(),
        });
        if let Some(value) = value {
            let value = if key == Key::Description {
                value.as_str().and_then(shorten).map(Value::String)
            } else {
                trim_text(value)
            };
            if let Some(value) = value.filter(|value| key.accepts(value)) {
                resolved.values.insert(name.to_string(), value);
            }
        }
    }
    Some(resolved)
}

fn trim_text(value: Value) -> Option<Value> {
    match value {
        Value::String(text) if text.trim().is_empty() => None,
        Value::String(text) if text.trim() != text => Some(Value::String(text.trim().to_string())),
        value => Some(value),
    }
}

fn configured_value(
    definition: &RecordType,
    data: &Value,
    key: Key,
    source: &str,
) -> Option<Value> {
    let parts = label::parts(source).ok()?;
    if let [label::Part::Field(name)] = parts.as_slice() {
        let value = data.get(name).filter(|value| !is_blank(value))?;
        if key.is_directive() || key == Key::Canonical {
            return Some(value.clone());
        }
        if key.is_description() && value.is_object() {
            return description_text(value).map(Value::String);
        }
    }
    let mut text = String::new();
    for part in parts {
        match part {
            label::Part::Text(literal) => text.push_str(literal),
            label::Part::Field(name) => {
                let value = data.get(name).filter(|value| !is_blank(value))?;
                label::push_value(&mut text, definition.fields.get(name), Some(value));
            }
        }
    }
    (!text.trim().is_empty()).then_some(Value::String(text))
}

fn description_text(value: &Value) -> Option<String> {
    fn first_paragraph(node: &Value) -> Option<String> {
        let content = node.get("content")?.as_array()?;
        if node.get("type")?.as_str()? == "paragraph" {
            let text: String = content
                .iter()
                .filter_map(|inline| match inline.get("type")?.as_str()? {
                    "text" => inline.get("text")?.as_str(),
                    "hardBreak" => Some(" "),
                    _ => None,
                })
                .collect();
            shorten(&text)
        } else {
            content.iter().find_map(first_paragraph)
        }
    }

    if let Some(text) = value.as_str() {
        return shorten(text);
    }
    rich_text::validate(value, "").ok()?;
    first_paragraph(value)
}

fn shorten(text: &str) -> Option<String> {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, next)) = text.char_indices().nth(160) {
        let at_word = next.is_whitespace() || text[..end].ends_with(' ');
        let length = if at_word {
            end
        } else {
            text[..end].rfind(' ').unwrap_or(end)
        };
        text.truncate(length);
        text.truncate(text.trim_end().len());
    }
    (!text.is_empty()).then_some(text)
}

/// Encode the same two path segments used by the public record route.
#[must_use]
pub fn public_path(record_type: &str, id: &str) -> String {
    use std::fmt::Write as _;
    let mut path = String::new();
    for segment in [record_type, id] {
        path.push('/');
        for byte in segment.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~' | b'.') {
                path.push(char::from(byte));
            } else {
                let _ = write!(path, "%{byte:02X}");
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate, Registry};
    use serde_json::json;

    const YAML: &str = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    label: "{title} ({edition})"
    seo: true
    fields:
      title: {type: text}
      summary: {type: textarea}
      body: {type: richtext}
      edition: {type: select, options: {local: Local}}
      hidden: {type: boolean}
"#;

    #[test]
    fn derives_metadata_from_label_and_first_rich_text_paragraph() {
        let registry = Registry::from_yaml(YAML).unwrap();
        assert!(validate::validate_registry(&registry).is_ok());
        let definition = registry.get_type("articles").unwrap();
        let data = json!({
            "title": "Gdańsk", "edition": "local",
            "body": {"type": "doc", "content": [
                {"type": "heading", "attrs": {"level":2}, "content":[{"type":"text","text":"Heading"}]},
                {"type": "paragraph"},
                {"type": "paragraph", "content": [
                    {"type":"text","text":"First"}, {"type":"hardBreak"}, {"type":"text","text":"paragraph"}
                ]},
                {"type": "paragraph", "content":[{"type":"text","text":"Second paragraph"}]}
            ]}
        });
        let result = resolve(definition, &data, Some("/articles/123")).unwrap();
        assert_eq!(
            Value::Object(result.values),
            json!({
                "title":"Gdańsk (Local)", "description":"First paragraph", "canonical":"/articles/123",
                "og_title":"Gdańsk (Local)", "og_description":"First paragraph", "noindex":false, "nofollow":false
            })
        );
        assert_eq!(result.overridden_fields, Vec::<&str>::new());
        assert_eq!(public_path("sp acé", "x/y"), "/sp%20ac%C3%A9/x%2Fy");
    }

    #[test]
    fn validates_sources_and_reserved_fields_and_shortens_only_derived_search_descriptions() {
        let yaml = YAML.replace(
            "seo: true",
            "seo: {title: '{title} page', description: body, noindex: hidden}",
        );
        let registry = Registry::from_yaml(&yaml).unwrap();
        assert!(validate::validate_registry(&registry).is_ok());
        let definition = registry.get_type("articles").unwrap();
        let summary = "Gęślą ".repeat(40);
        let mut data = json!({"title":"Note","summary":summary,"hidden":true});
        let view = resolve(definition, &data, None).unwrap();
        assert_eq!(view.values["title"], "Note page");
        assert_eq!(view.values["noindex"], true);
        let snippet = view.values["description"].as_str().unwrap();
        assert!(snippet.chars().count() <= 160);
        assert!(snippet.ends_with("Gęślą"));
        let explicit = "Read this full description. ".repeat(20);
        data["seo"] = json!({"description":explicit,"og_title":" ","noindex":false});
        clean_overrides(data.as_object_mut().unwrap());
        let view = resolve(definition, &data, None).unwrap();
        assert_eq!(view.values["description"], explicit.trim());
        assert_eq!(view.values["og_description"], explicit.trim());
        assert_eq!(view.values["noindex"], false);
        assert_eq!(view.overridden_fields, ["description", "noindex"]);

        let conflict = yaml.replace("      hidden:", "      seo: {type: text}\n      hidden:");
        assert!(validate::validate_registry(&Registry::from_yaml(&conflict).unwrap()).is_err());
        let invalid = yaml.replace("noindex: hidden", "noindex: title");
        assert!(validate::validate_registry(&Registry::from_yaml(&invalid).unwrap()).is_err());
        let errors = validate::validate(
            "articles",
            &json!({"seo":{"canonical":"//bad.example","og_image":"unsupported"}}),
            &registry,
        )
        .unwrap_err();
        assert!(errors.iter().any(|error| error.path == "seo.canonical"));
        assert!(errors.iter().any(|error| error.path == "seo.og_image"));
    }
}
