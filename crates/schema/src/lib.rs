use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod embed;
pub mod evolution;
pub mod fallback;
pub mod label;
pub mod localisation;
pub mod location;
pub mod rich_text;
pub mod search;
pub mod seo;
pub mod validate;
pub mod value;
pub mod video;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locales: Option<localisation::LocalesConfig>,
    #[serde(default)]
    pub collections: IndexMap<String, RecordType>,
    #[serde(default)]
    pub singletons: IndexMap<String, RecordType>,
    #[serde(default)]
    pub taxonomies: IndexMap<String, RecordType>,
    #[serde(default)]
    pub components: IndexMap<String, RecordType>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub forms: IndexMap<String, FormDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<WebhookDefinition>,
}

/// Content lifecycle events that can trigger outbound webhooks (ADR 0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum WebhookEvent {
    #[serde(rename = "record.published")]
    RecordPublished,
    #[serde(rename = "record.unpublished")]
    RecordUnpublished,
    #[serde(rename = "record.deleted")]
    RecordDeleted,
    /// A draft was sent for review (ADR 0085). Emitted only for approval workflows.
    #[serde(rename = "review.requested")]
    ReviewRequested,
    /// A reviewer approved or rejected a draft (ADR 0085).
    #[serde(rename = "review.decided")]
    ReviewDecided,
    /// A translation's draft went live. Carries the locale and the translation's fields.
    #[serde(rename = "translation.published")]
    TranslationPublished,
    /// A translation's live text was withdrawn. Carries the locale and the withdrawn fields.
    #[serde(rename = "translation.unpublished")]
    TranslationUnpublished,
}

impl WebhookEvent {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecordPublished => "record.published",
            Self::RecordUnpublished => "record.unpublished",
            Self::RecordDeleted => "record.deleted",
            Self::ReviewRequested => "review.requested",
            Self::ReviewDecided => "review.decided",
            Self::TranslationPublished => "translation.published",
            Self::TranslationUnpublished => "translation.unpublished",
        }
    }
}

/// Content-type filter for a webhook (`"*"` for all types, or a list of type keys).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum WebhookTypes {
    All(String),
    List(Vec<String>),
}

impl Default for WebhookTypes {
    fn default() -> Self {
        Self::All("*".to_string())
    }
}

impl WebhookTypes {
    pub fn matches(&self, record_type: &str) -> bool {
        match self {
            Self::All(pattern) => pattern == "*",
            Self::List(types) => types.iter().any(|t| t == "*" || t == record_type),
        }
    }
}

/// A YAML-configured outbound content lifecycle webhook (ADR 0018).
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookDefinition {
    pub name: String,
    pub url: String,
    pub events: Vec<WebhookEvent>,
    #[serde(default)]
    pub types: WebhookTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

impl std::fmt::Debug for WebhookDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookDefinition")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("events", &self.events)
            .field("types", &self.types)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Email notification settings for a YAML-defined form (ADR 0010).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormNotify {
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// A YAML-defined public form reusing `schema` field definitions and validation (ADR 0010).
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormDefinition {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub honeypot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<FormNotify>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    /// Optional HMAC-SHA256 signing secret (literal or `${ENV_VAR}`) for `webhook_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
    /// Role slugs that may read and export this form's submissions in the admin inbox.
    /// Administrators always may. Absent means the built-in default: editors and
    /// administrators. Viewers never see submissions unless listed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_roles: Option<Vec<String>>,
    pub fields: FieldMap,
}

impl std::fmt::Debug for FormDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormDefinition")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("submit_label", &self.submit_label)
            .field("confirmation", &self.confirmation)
            .field("honeypot", &self.honeypot)
            .field("notify", &self.notify)
            .field("webhook_url", &self.webhook_url)
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("retention_days", &self.retention_days)
            .field("inbox_roles", &self.inbox_roles)
            .field("fields", &self.fields)
            .finish()
    }
}

/// Deserialises JSON while rejecting duplicate object keys at any nesting depth,
/// matching Seder's strict YAML parsing semantics (`seder-k9s.15`).
pub fn parse_json_strict<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    struct UniqueJson;

    impl<'de> serde::de::Deserialize<'de> for UniqueJson {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: serde::de::Deserializer<'de>,
        {
            struct UniqueVisitor;

            impl<'de> serde::de::Visitor<'de> for UniqueVisitor {
                type Value = UniqueJson;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON value without duplicate object keys")
                }

                fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_unit<E>(self) -> Result<Self::Value, E> {
                    Ok(UniqueJson)
                }
                fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
                where
                    A: serde::de::SeqAccess<'de>,
                {
                    while seq.next_element::<UniqueJson>()?.is_some() {}
                    Ok(UniqueJson)
                }
                fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
                where
                    A: serde::de::MapAccess<'de>,
                {
                    let mut seen = std::collections::HashSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !seen.insert(key.clone()) {
                            return Err(serde::de::Error::custom(format!(
                                "duplicate JSON key '{key}'"
                            )));
                        }
                        let _ = map.next_value::<UniqueJson>()?;
                    }
                    Ok(UniqueJson)
                }
            }

            deserializer.deserialize_any(UniqueVisitor)
        }
    }

    serde_json::from_str::<UniqueJson>(text).map_err(|error| error.to_string())?;
    serde_json::from_str::<T>(text).map_err(|error| error.to_string())
}

/// Key of the built-in media record type (ADR 0049).
/// Largest YAML or JSON document an import or a schema load reads, in bytes.
pub const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

/// Reads a document whole, refusing one larger than [`MAX_DOCUMENT_BYTES`]. The read is
/// bounded, so a file that grows during the read cannot exceed the limit either.
pub fn read_document(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    // Refuse from the file's size before reading a byte of it.
    if file.metadata()?.len() > MAX_DOCUMENT_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} is larger than the {} MiB limit",
                path.display(),
                MAX_DOCUMENT_BYTES / (1024 * 1024)
            ),
        ));
    }
    let mut text = String::new();
    file.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} is larger than the {} MiB limit",
                path.display(),
                MAX_DOCUMENT_BYTES / (1024 * 1024)
            ),
        ));
    }
    Ok(text)
}

/// Parses YAML into `T`, refusing a mapping that repeats a key at any depth. Typed maps
/// such as collections and fields would otherwise keep only the last of two entries with
/// the same name, silently.
pub fn parse_yaml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, serde_saphyr::Error> {
    check_expansion(text)?;
    serde_saphyr::from_str_with_options(text, yaml_options())
}

fn yaml_options() -> serde_saphyr::Options {
    let mut budget = serde_saphyr::Budget::default();
    budget.max_nodes = MAX_YAML_NODES;
    budget.max_events = MAX_YAML_NODES.saturating_mul(2);
    budget.max_total_scalar_bytes = MAX_YAML_EXPANDED_BYTES;
    budget.max_recorded_anchor_events = MAX_YAML_NODES;
    budget.max_recorded_anchor_bytes = MAX_YAML_EXPANDED_BYTES;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    options.duplicate_keys = serde_saphyr::DuplicateKeyPolicy::Error;
    options
}

/// Most nodes a document may expand to once its aliases are copied in. A fan-out, such as one
/// large anchor referenced a thousand times, is refused before any copy is built.
pub const MAX_YAML_NODES: usize = 2_000_000;

/// Most expanded bytes a YAML document may materialise once aliases are replayed.
/// Stops small-node-count amplification (a large scalar anchor referenced thousands of times)
/// before deserialisation allocates megabytes of cloned strings.
pub const MAX_YAML_EXPANDED_BYTES: usize = 32 * 1024 * 1024;

/// Walks the document as `serde_saphyr` replays it, counting both nodes and expanded bytes,
/// aliases included. Stops at [`MAX_YAML_NODES`] or [`MAX_YAML_EXPANDED_BYTES`] before
/// copies are allocated.
fn check_expansion(text: &str) -> Result<(), serde_saphyr::Error> {
    let seen = std::cell::Cell::new(0usize);
    let bytes = std::cell::Cell::new(0usize);
    serde_saphyr::with_deserializer_from_str_with_options(text, yaml_options(), |document| {
        serde::de::DeserializeSeed::deserialize(
            NodeBudget {
                seen: &seen,
                bytes: &bytes,
            },
            document,
        )
    })
}

struct NodeBudget<'a> {
    seen: &'a std::cell::Cell<usize>,
    bytes: &'a std::cell::Cell<usize>,
}

impl NodeBudget<'_> {
    fn count<E: serde::de::Error>(&self, extra_bytes: usize) -> Result<(), E> {
        let next = self.seen.get() + 1;
        self.seen.set(next);
        if next > MAX_YAML_NODES {
            return Err(E::custom(format!(
                "the document expands to more than {MAX_YAML_NODES} nodes"
            )));
        }
        let total_bytes = self.bytes.get().saturating_add(extra_bytes);
        self.bytes.set(total_bytes);
        if total_bytes > MAX_YAML_EXPANDED_BYTES {
            return Err(E::custom(format!(
                "the document expands to more than {MAX_YAML_EXPANDED_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for NodeBudget<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for NodeBudget<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a YAML node")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<(), E> {
        self.count(16)
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<(), E> {
        self.count(16)
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<(), E> {
        self.count(16)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<(), E> {
        self.count(16)
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<(), E> {
        self.count(16usize.saturating_add(value.len()))
    }

    fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<(), E> {
        self.count(16usize.saturating_add(value.len()))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.count(16)
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        self.count(16)
    }

    fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        serde::de::DeserializeSeed::deserialize(self, deserializer)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.count(16)?;
        while seq
            .next_element_seed(NodeBudget {
                seen: self.seen,
                bytes: self.bytes,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.count(16)?;
        while map
            .next_key_seed(NodeBudget {
                seen: self.seen,
                bytes: self.bytes,
            })?
            .is_some()
        {
            map.next_value_seed(NodeBudget {
                seen: self.seen,
                bytes: self.bytes,
            })?;
        }
        Ok(())
    }

    fn visit_enum<A: serde::de::EnumAccess<'de>>(self, data: A) -> Result<(), A::Error> {
        // A tagged value: the tag itself is not a node, its payload is.
        let (_, variant) = data.variant::<serde::de::IgnoredAny>()?;
        serde::de::VariantAccess::newtype_variant_seed(
            variant,
            NodeBudget {
                seen: self.seen,
                bytes: self.bytes,
            },
        )
    }
}

pub const MEDIA_TYPE: &str = "media";

/// Parent relation of a hierarchical vocabulary.
pub const TAXONOMY_PARENT: &str = "parent";

/// Media fields that only an upload may set (ADR 0049). `sha256` is the checksum of the
/// original, so an edit cannot change what a stored original is checked against.
pub const MEDIA_FILE_FIELDS: [&str; 6] = ["filename", "mime", "bytes", "width", "height", "sha256"];

/// Format names a `file` or `image` field may list in `accept` (ADR 0086), with
/// whether the format is an image. The names are the media extensions.
pub const MEDIA_FORMATS: [(&str, bool); 12] = [
    ("jpg", true),
    ("png", true),
    ("gif", true),
    ("webp", true),
    ("avif", true),
    ("svg", true),
    ("pdf", false),
    ("docx", false),
    ("xlsx", false),
    ("pptx", false),
    ("csv", false),
    ("txt", false),
];

const MEDIA_DEFINITION: &str = r#"
name: Media
singular_name: Media item
label: title
fields:
  title: {type: text, required: true, max_length: 200}
  alt: {type: textarea, max_length: 1000}
  focal_x: {type: number, min: 0, max: 1}
  focal_y: {type: number, min: 0, max: 1}
  crop_x: {type: number, min: 0, max: 1}
  crop_y: {type: number, min: 0, max: 1}
  crop_w: {type: number, min: 0, max: 1}
  crop_h: {type: number, min: 0, max: 1}
  filename: {type: text, required: true, max_length: 255}
  mime: {type: text, required: true, max_length: 100}
  bytes: {type: integer, required: true, min: 1}
  width: {type: integer, min: 1}
  height: {type: integer, min: 1}
  sha256: {type: text, max_length: 64}
  folder: {type: text, max_length: 200}
"#;

/// A logical media folder: up to three `/`-separated segments of lowercase
/// letters, digits, `-` and `_`. Folders group uploads; they are not paths.
pub fn is_valid_folder(folder: &str) -> bool {
    let segments: Vec<&str> = folder.split('/').collect();
    (1..=3).contains(&segments.len())
        && folder.len() <= 200
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment.len() <= 40
                && segment
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        })
}

impl Registry {
    /// Parses project YAML and adds the built-in media type, whose key is
    /// reserved.
    pub fn from_yaml(yaml: &str) -> Result<Self, serde_saphyr::Error> {
        let mut registry: Self = parse_yaml(yaml)?;
        if registry.get_type(MEDIA_TYPE).is_some() {
            return Err(<serde_saphyr::Error as serde::de::Error>::custom(format!(
                "record type key '{MEDIA_TYPE}' is reserved for the built-in media library"
            )));
        }
        for (key, form) in &registry.forms {
            for slug in form.inbox_roles.iter().flatten() {
                let well_formed = !slug.is_empty()
                    && slug.len() <= 40
                    && slug.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
                    });
                if !well_formed {
                    return Err(<serde_saphyr::Error as serde::de::Error>::custom(format!(
                        "form '{key}' lists inbox role '{slug}', which is not a valid role slug"
                    )));
                }
            }
        }
        for (key, definition) in &mut registry.taxonomies {
            if definition.hierarchical && !definition.fields.contains_key(TAXONOMY_PARENT) {
                definition.fields.insert(
                    TAXONOMY_PARENT.to_owned(),
                    Field::Relation {
                        required: false,
                        localized: false,
                        admin: None,
                        to: key.clone(),
                        multiple: false,
                        filter: serde_json::Map::new(),
                    },
                );
            }
        }
        let vocabulary_names: IndexMap<_, _> = registry
            .taxonomies
            .iter()
            .map(|(key, definition)| (key.clone(), definition.name.clone()))
            .collect();
        for types in [
            &mut registry.collections,
            &mut registry.singletons,
            &mut registry.components,
            &mut registry.taxonomies,
        ] {
            for definition in types.values_mut() {
                for key in &definition.taxonomies {
                    if let Some(name) = vocabulary_names.get(key) {
                        definition
                            .fields
                            .entry(key.clone())
                            .or_insert_with(|| Field::Relation {
                                required: false,
                                localized: false,
                                admin: Some(FieldAdmin {
                                    tab: Some("Classification".to_owned()),
                                    label: Some(name.clone()),
                                    ..FieldAdmin::default()
                                }),
                                to: key.clone(),
                                multiple: true,
                                filter: serde_json::Map::new(),
                            });
                    }
                }
            }
        }
        registry.collections.insert(
            MEDIA_TYPE.to_string(),
            serde_saphyr::from_str(MEDIA_DEFINITION)?,
        );
        Ok(registry)
    }

    pub fn get_type(&self, type_key: &str) -> Option<&RecordType> {
        self.collections
            .get(type_key)
            .or_else(|| self.singletons.get(type_key))
            .or_else(|| self.taxonomies.get(type_key))
            .or_else(|| self.components.get(type_key))
    }

    /// Every record type with its key, in kind and declaration order.
    pub fn all_types(&self) -> impl Iterator<Item = (&str, &RecordType)> {
        self.collections
            .iter()
            .chain(&self.singletons)
            .chain(&self.taxonomies)
            .chain(&self.components)
            .map(|(key, record_type)| (key.as_str(), record_type))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordType {
    pub name: String,
    pub singular_name: String,
    pub fields: FieldMap,
    #[serde(default)]
    pub taxonomies: Vec<String>,
    #[serde(default)]
    pub versioning: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hierarchical: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seo: Option<seo::Preset>,
    /// A field name or `{field}` pattern for record pickers (ADR 0042).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Per-content-type localisation policy (ADR 0037).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localisation: Option<localisation::LocalisationPolicy>,
    /// Optional per-content-type role overrides for editorial actions (ADR 0072).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<CollectionPermissions>,
    /// Configuration-owned read-only constants exposed in APIs and templates (ADR 0073).
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub constants: IndexMap<String, Value>,
    /// Editor presentation overrides for this content type (e.g. `layout: tabs | sections`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<RecordAdmin>,
    /// Optional consumer frontend preview URL template (ADR 0079), e.g.
    /// `https://site.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    /// Editorial workflow for this type (ADR 0085). Absent means direct publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<Workflow>,
    /// With `workflow: approval`, approving a revision also publishes it (ADR 0085).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publish_on_approve: bool,
}

/// Editorial workflows a content type can opt into (ADR 0085).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Workflow {
    /// Authors request review; a reviewer approves the exact revision before it can publish.
    Approval,
}

/// How top-level field groups (`tab`) are presented in the admin editor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorLayout {
    #[default]
    Tabs,
    Sections,
}

/// Editor presentation overrides for a content type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordAdmin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<EditorLayout>,
}

/// Optional per-content-type role overrides for editorial actions (ADR 0072).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionPermissions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish: Option<Vec<String>>,
    /// Who may approve a pending review (ADR 0085).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<Vec<String>>,
    /// Who may send a draft for review (ADR 0085).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_review: Option<Vec<String>>,
    /// Fields that anonymous readers never receive, from any public surface
    /// (REST, GraphQL, MCP, llms, search). Editors still see and edit them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_from_public: Vec<String>,
}

impl CollectionPermissions {
    /// Returns `Some(true/false)` when `action` has an explicit role list,
    /// or `None` when the global role policy applies.
    pub fn allows(&self, action: &str, role: &str) -> Option<bool> {
        let list = match action {
            "create" => self.create.as_ref(),
            "read" => self.read.as_ref(),
            "update" => self.update.as_ref(),
            "delete" => self.delete.as_ref(),
            "publish" => self.publish.as_ref(),
            "approve" => self.approve.as_ref(),
            "request_review" => self.request_review.as_ref(),
            _ => None,
        }?;
        Some(list.iter().any(|allowed| allowed == role))
    }
}

impl RecordType {
    pub fn seo_preset(&self) -> Option<&seo::Preset> {
        self.seo.as_ref().filter(|preset| preset.is_enabled())
    }

    pub fn localisation_policy(&self) -> localisation::LocalisationPolicy {
        self.localisation.unwrap_or_default()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[serde(deny_unknown_fields)]
pub enum Field {
    Text {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        max_length: Option<usize>,
        #[serde(default)]
        default: Option<String>,
    },
    Textarea {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        max_length: Option<usize>,
        #[serde(default)]
        default: Option<String>,
    },
    Richtext {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
    },
    Slug {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default)]
        max_length: Option<usize>,
        #[serde(default)]
        default: Option<String>,
        #[serde(default)]
        uses: Option<String>,
    },
    Date {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        default: Option<String>,
    },
    Datetime {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        default: Option<String>,
    },
    Email {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        default: Option<String>,
    },
    Url {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        searchable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        default: Option<String>,
    },
    Number {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        default: Option<f64>,
    },
    Select {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        options: IndexMap<String, String>,
        #[serde(default)]
        default: Option<serde_json::Value>,
        #[serde(default)]
        multiple: bool,
        #[serde(default)]
        limit: Option<usize>,
    },
    Integer {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        min: Option<i64>,
        #[serde(default)]
        max: Option<i64>,
        #[serde(default)]
        default: Option<i64>,
    },
    Boolean {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default)]
        default: Option<bool>,
    },
    Set {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        fields: IndexMap<String, Field>,
    },
    Collection {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        fields: IndexMap<String, Field>,
        #[serde(default)]
        limit: Option<usize>,
    },
    Block {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        blocks: BlockVariants,
        #[serde(default)]
        limit: Option<usize>,
    },
    Relation {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
        to: String,
        #[serde(default)]
        multiple: bool,
        #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
        filter: serde_json::Map<String, Value>,
    },
    /// A reference to any media item (ADR 0050).
    File(AssetField),
    /// A reference to a media item whose original is an image (ADR 0050).
    Image(AssetField),
    /// One table on the rich text table model (ADR 0053).
    Table(TableField),
    /// A video from an allowlisted provider with oEmbed metadata (ADR 0056).
    Video {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
    },
    /// Integration-managed bounded JSON payload with explicit write policy (ADR 0073).
    Json(JsonField),
    /// Geographic location with coordinates, optional address/label and map link (ADR 0074).
    Location {
        #[serde(default)]
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        localized: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        admin: Option<FieldAdmin>,
    },
}

/// Top-level JSON shape allowed for a `json` field (ADR 0073).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonShape {
    #[default]
    Object,
    Array,
    Any,
}

/// Write policy for a `json` field, independent of presentation visibility (ADR 0073).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonWritePolicy {
    /// API writes only; the admin editor displays a read-only preview and preserves stored values.
    #[default]
    Api,
    /// Both API clients and the admin editor may write values.
    All,
}

pub const DEFAULT_JSON_MAX_BYTES: usize = 16_384;
pub const MAX_JSON_BYTES: usize = 65_536;
pub const DEFAULT_JSON_MAX_DEPTH: usize = 6;
pub const MAX_JSON_DEPTH: usize = 8;

/// Options of a `json` integration-data field (ADR 0073).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JsonField {
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub localized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<FieldAdmin>,
    #[serde(default)]
    pub shape: JsonShape,
    #[serde(default)]
    pub write: JsonWritePolicy,
    #[serde(default = "JsonField::default_max_bytes")]
    pub max_bytes: usize,
    #[serde(default = "JsonField::default_max_depth")]
    pub max_depth: usize,
}

impl JsonField {
    fn default_max_bytes() -> usize {
        DEFAULT_JSON_MAX_BYTES
    }

    fn default_max_depth() -> usize {
        DEFAULT_JSON_MAX_DEPTH
    }
}

/// Content a `table` field cell may hold besides plain paragraphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TableCellKind {
    Text,
    Link,
    Image,
}

/// Options of a `table` field (ADR 0053).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TableField {
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub localized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<FieldAdmin>,
    #[serde(default = "TableField::default_cells")]
    pub cells: Vec<TableCellKind>,
    #[serde(default = "TableField::default_header")]
    pub header: rich_text::HeaderCells,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_columns: Option<usize>,
    #[serde(default)]
    pub caption: bool,
}

impl TableField {
    fn default_cells() -> Vec<TableCellKind> {
        vec![TableCellKind::Text, TableCellKind::Link]
    }

    fn default_header() -> rich_text::HeaderCells {
        rich_text::HeaderCells::Row
    }

    /// The validator rules these options describe.
    pub fn rules(&self) -> rich_text::TableRules {
        rich_text::TableRules {
            links: self.cells.contains(&TableCellKind::Link),
            images: self.cells.contains(&TableCellKind::Image),
            header: Some(self.header),
            max_rows: self.max_rows.unwrap_or(rich_text::MAX_TABLE_ROWS),
            max_columns: self.max_columns.unwrap_or(rich_text::MAX_TABLE_COLUMNS),
            caption: self.caption,
        }
    }
}

/// Options shared by `file` and `image` fields. Values are media record IDs,
/// or an ordered array of them with `multiple: true`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssetField {
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub localized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<FieldAdmin>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Format names from `MEDIA_FORMATS` that uploads must match. Omitted: `file`
    /// takes any format, `image` takes image formats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<Vec<String>>,
    /// Logical media folder: uploads through this field land there, and the
    /// picker only offers media from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// Editor placement overrides for a top-level field.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FieldAdmin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<FieldPlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    /// Optional visual section name grouping fields inside a tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Whether the named section renders as a collapsible disclosure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsible: bool,
    /// Whether a collapsible section starts collapsed (implies `collapsible: true`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// How a `collection` is edited; the stored value is the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<FieldDisplay>,
    /// Editor label; derived from the key when absent (ADR 0054).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Plain-text editor guidance shown below the control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// The editor does not show or submit the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The editor shows the value without a control and does not submit it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub readonly: bool,
}

impl FieldAdmin {
    /// Whether the editor leaves the stored value untouched.
    pub fn keeps_stored_value(&self) -> bool {
        self.hidden || self.readonly
    }
}

/// `table` edits a collection of single-value fields as a grid (ADR 0053).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldDisplay {
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldPlacement {
    Main,
    Sidebar,
}

pub type FieldMap = IndexMap<String, Field>;
pub type FieldOptions = IndexMap<String, String>;
pub type BlockVariants = IndexMap<String, BlockVariant>;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum BlockVariant {
    Inline { fields: FieldMap },
    Reference { component: String },
}

impl Field {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Textarea { .. } => "textarea",
            Self::Richtext { .. } => "richtext",
            Self::Slug { .. } => "slug",
            Self::Date { .. } => "date",
            Self::Datetime { .. } => "datetime",
            Self::Email { .. } => "email",
            Self::Url { .. } => "url",
            Self::Number { .. } => "number",
            Self::Select { .. } => "select",
            Self::Integer { .. } => "integer",
            Self::Boolean { .. } => "boolean",
            Self::Set { .. } => "set",
            Self::Collection { .. } => "collection",
            Self::Block { .. } => "block",
            Self::Relation { .. } => "relation",
            Self::Video { .. } => "video",
            Self::Location { .. } => "location",
            Self::File(_) => "file",
            Self::Image(_) => "image",
            Self::Table(_) => "table",
            Self::Json(_) => "json",
        }
    }

    pub fn admin(&self) -> Option<&FieldAdmin> {
        match self {
            Self::Text { admin, .. }
            | Self::Textarea { admin, .. }
            | Self::Richtext { admin, .. }
            | Self::Slug { admin, .. }
            | Self::Date { admin, .. }
            | Self::Datetime { admin, .. }
            | Self::Email { admin, .. }
            | Self::Url { admin, .. }
            | Self::Number { admin, .. }
            | Self::Select { admin, .. }
            | Self::Integer { admin, .. }
            | Self::Boolean { admin, .. }
            | Self::Set { admin, .. }
            | Self::Collection { admin, .. }
            | Self::Block { admin, .. }
            | Self::Relation { admin, .. }
            | Self::Video { admin, .. }
            | Self::Location { admin, .. } => admin.as_ref(),
            Self::File(asset) | Self::Image(asset) => asset.admin.as_ref(),
            Self::Table(table) => table.admin.as_ref(),
            Self::Json(json) => json.admin.as_ref(),
        }
    }

    pub fn fallback(&self) -> Option<&str> {
        match self {
            Self::Text { fallback, .. }
            | Self::Textarea { fallback, .. }
            | Self::Date { fallback, .. }
            | Self::Datetime { fallback, .. }
            | Self::Email { fallback, .. }
            | Self::Url { fallback, .. }
            | Self::Number { fallback, .. }
            | Self::Select { fallback, .. }
            | Self::Integer { fallback, .. }
            | Self::Boolean { fallback, .. } => fallback.as_deref(),
            _ => None,
        }
    }

    /// An explicitly configured default, before applying write or read policy.
    pub fn default_value(&self) -> Option<Value> {
        match self {
            Field::Text { default, .. }
            | Field::Slug { default, .. }
            | Field::Textarea { default, .. }
            | Field::Date { default, .. }
            | Field::Datetime { default, .. }
            | Field::Email { default, .. }
            | Field::Url { default, .. } => default.clone().map(Value::String),
            Field::Select { default, .. } => default.clone(),
            Field::Integer { default, .. } => default.map(Value::from),
            Field::Number { default, .. } => default
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number),
            Field::Boolean { default, .. } => default.map(Value::Bool),
            _ => None,
        }
    }

    /// Whether this field stores per-locale overlay values in `fields` mode (ADR 0008).
    pub fn is_localized(&self) -> bool {
        match self {
            Self::Text { localized, .. }
            | Self::Textarea { localized, .. }
            | Self::Richtext { localized, .. }
            | Self::Slug { localized, .. }
            | Self::Date { localized, .. }
            | Self::Datetime { localized, .. }
            | Self::Email { localized, .. }
            | Self::Url { localized, .. }
            | Self::Number { localized, .. }
            | Self::Select { localized, .. }
            | Self::Integer { localized, .. }
            | Self::Boolean { localized, .. }
            | Self::Set { localized, .. }
            | Self::Collection { localized, .. }
            | Self::Block { localized, .. }
            | Self::Relation { localized, .. }
            | Self::Video { localized, .. }
            | Self::Location { localized, .. } => *localized,
            Self::File(asset) | Self::Image(asset) => asset.localized,
            Self::Table(table) => table.localized,
            Self::Json(json) => json.localized,
        }
    }

    pub fn is_searchable(&self) -> bool {
        match self {
            Field::Text { searchable, .. }
            | Field::Textarea { searchable, .. }
            | Field::Richtext { searchable, .. }
            | Field::Slug { searchable, .. }
            | Field::Email { searchable, .. }
            | Field::Url { searchable, .. } => *searchable,
            _ => false,
        }
    }

    pub fn is_required(&self) -> bool {
        match self {
            Field::Text { required, .. } => *required,
            Field::Textarea { required, .. } => *required,
            Field::Richtext { required, .. } => *required,
            Field::Slug { required, .. } => *required,
            Field::Date { required, .. } => *required,
            Field::Datetime { required, .. } => *required,
            Field::Email { required, .. } | Field::Url { required, .. } => *required,
            Field::Number { required, .. } => *required,
            Field::Select { required, .. } => *required,
            Field::Integer { required, .. } => *required,
            Field::Boolean { required, .. } => *required,
            Field::Set { required, .. } => *required,
            Field::Collection { required, .. } => *required,
            Field::Block { required, .. } => *required,
            Field::Relation { required, .. } => *required,
            Field::File(asset) | Field::Image(asset) => asset.required,
            Field::Table(table) => table.required,
            Field::Video { required, .. } => *required,
            Field::Json(json) => json.required,
            Field::Location { required, .. } => *required,
        }
    }

    /// Whether the admin editor must preserve the stored value without overwriting it
    /// (ADR 0054 presentation flags or ADR 0073 `json` write policy).
    pub fn keeps_stored_value_in_editor(&self) -> bool {
        self.admin().is_some_and(FieldAdmin::keeps_stored_value)
            || matches!(
                self,
                Self::Json(JsonField {
                    write: JsonWritePolicy::Api,
                    ..
                })
            )
    }

    /// The options of a `file` or `image` field.
    pub fn asset(&self) -> Option<&AssetField> {
        match self {
            Field::File(asset) | Field::Image(asset) => Some(asset),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_minimal_schema() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
        max_length: 100
      published:
        type: boolean
        default: false
      views:
        type: integer
        min: 0
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        // The project type plus the built-in media type.
        assert_eq!(registry.collections.len(), 2);
        assert!(validate::validate_registry(&registry).is_ok());
        assert!(Registry::from_yaml(
            "collections:\n  media: {name: M, singular_name: M, fields: {}}\n"
        )
        .unwrap_err()
        .to_string()
        .contains("reserved"));

        let article = registry.collections.get("articles").unwrap();
        assert_eq!(article.name, "Articles");
        assert_eq!(article.fields.len(), 3);
    }

    #[test]
    fn accept_names_known_formats_and_image_fields_take_images_only() {
        let parse = |yaml: &str| {
            let registry = Registry::from_yaml(&format!(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n{yaml}"
            ))
            .unwrap();
            validate::validate_registry(&registry)
        };
        assert!(parse("      handout: {type: file, accept: [pdf, docx]}\n").is_ok());
        let unknown = parse("      handout: {type: file, accept: [pdf, exe]}\n");
        assert!(unknown.is_err());
        let image_with_pdf = parse("      cover: {type: image, accept: [pdf]}\n");
        assert!(image_with_pdf.is_err());
        let empty = parse("      handout: {type: file, accept: []}\n");
        assert!(empty.is_err());
    }

    #[test]
    fn media_formats_match_the_upload_kinds() {
        let names: std::collections::BTreeSet<&str> =
            MEDIA_FORMATS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names.len(), MEDIA_FORMATS.len());
        for (name, is_image) in MEDIA_FORMATS {
            assert_eq!(
                is_image,
                matches!(name, "jpg" | "png" | "gif" | "webp" | "avif" | "svg"),
                "{name}"
            );
        }
    }

    #[test]
    fn folders_are_short_lowercase_segment_paths() {
        for ok in ["covers", "pages/covers", "a-b/c_d/e1"] {
            assert!(is_valid_folder(ok), "{ok}");
        }
        for bad in [
            "", "/covers", "covers/", "a//b", "Covers", "a/b/c/d", "a b", "../etc", "a.b",
        ] {
            assert!(!is_valid_folder(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod duplicate_key_tests {
    use super::*;

    #[test]
    fn malformed_inbox_role_slugs_are_refused() {
        let form = |roles: &str| {
            format!(
                "forms:\n  contact:\n    name: Contact\n    inbox_roles: {roles}\n    fields:\n      email: {{type: text}}\n"
            )
        };
        assert!(Registry::from_yaml(&form("[reviewer, hr-team]")).is_ok());
        for bad in ["[Reviewer]", "[\"has space\"]", "[\"\"]"] {
            assert!(Registry::from_yaml(&form(bad)).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn repeated_keys_are_refused_at_every_depth() {
        let twice_collection = "collections:\n  articles:\n    name: One\n    singular_name: A\n    fields:\n      title: {type: text}\n  articles:\n    name: Two\n    singular_name: A\n    fields:\n      title: {type: text}\n";
        let err = Registry::from_yaml(twice_collection)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate"), "{err}");
        let twice_field = "collections:\n  articles:\n    name: One\n    singular_name: A\n    fields:\n      title: {type: text}\n      title: {type: number}\n";
        assert!(Registry::from_yaml(twice_field).is_err());
    }
}

#[cfg(test)]
mod document_limit_tests {
    use super::*;

    #[test]
    fn documents_over_the_limit_are_refused() {
        let dir = std::env::temp_dir().join(format!("seder-doc-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.yaml");
        std::fs::write(&small, "collections: {}\n").unwrap();
        assert!(read_document(&small).is_ok());
        let big = dir.join("big.yaml");
        std::fs::write(&big, vec![b'#'; MAX_DOCUMENT_BYTES as usize + 1]).unwrap();
        let err = read_document(&big).unwrap_err().to_string();
        assert!(err.contains("limit"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod yaml_budget_tests {
    use super::*;

    fn fan_out() -> String {
        // One 5,000-item anchor copied a thousand times: five million nodes from a small file.
        let items = vec!["1"; 5_000].join(", ");
        let copies = vec!["*big"; 1_000].join(", ");
        format!("big: &big [{items}]\nrefs: [{copies}]\n")
    }

    #[test]
    fn fan_out_is_refused_by_its_expanded_size() {
        let error = parse_yaml::<serde_json::Value>(&fan_out())
            .expect_err("a fan-out past the node budget must be refused");
        let message = error.to_string();
        assert!(
            message.contains("nodes")
                || message.contains("budget")
                || message.contains("limit exceeded"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn billion_laughs_is_refused() {
        // Each level references the previous one nine times: about 387 million nodes.
        let mut text = String::from("l0: &l0 [x, x, x, x, x, x, x, x, x]\n");
        for level in 1..=9 {
            let copies = vec![format!("*l{}", level - 1); 9].join(", ");
            text.push_str(&format!("l{level}: &l{level} [{copies}]\n"));
        }
        assert!(parse_yaml::<serde_json::Value>(&text).is_err());
    }

    #[test]
    fn large_scalar_alias_fan_out_is_refused_by_expanded_byte_budget() {
        // Only ~2,500 nodes (far below MAX_YAML_NODES), but a 16 KiB string anchor
        // referenced 2,500 times expands to ~40 MiB and must be refused.
        let big = "a".repeat(16 * 1024);
        let copies = vec!["*big"; 2_500].join(", ");
        let text = format!("big: &big \"{big}\"\nrefs: [{copies}]\n");
        let error = parse_yaml::<serde_json::Value>(&text)
            .expect_err("large-scalar alias fan-out must be refused by byte budget");
        assert!(
            error.to_string().contains("bytes") || error.to_string().contains("budget"),
            "expected byte-budget error, got: {error}"
        );
    }

    #[test]
    fn legal_aliases_and_tags_still_parse() {
        let text = "base: &b [1, 2]\nfirst: *b\nsecond: *b\nnote: !label hello\n";
        let value: serde_json::Value = parse_yaml(text).expect("ordinary aliases parse");
        assert_eq!(value["second"], value["first"]);
        assert!(parse_yaml::<serde_json::Value>(text).is_ok());
    }

    #[test]
    fn secrets_are_redacted_in_debug_and_duplicate_json_keys_are_refused() {
        let hook = WebhookDefinition {
            name: "deploy".into(),
            url: "https://hooks.example.test".into(),
            events: vec![WebhookEvent::RecordPublished],
            types: WebhookTypes::default(),
            secret: Some("super-secret-webhook-key".into()),
        };
        let dbg_hook = format!("{hook:?}");
        assert!(!dbg_hook.contains("super-secret-webhook-key"), "{dbg_hook}");
        assert!(dbg_hook.contains("[REDACTED]"), "{dbg_hook}");

        let form = FormDefinition {
            name: "Contact".into(),
            description: None,
            submit_label: None,
            confirmation: None,
            honeypot: None,
            notify: None,
            webhook_url: Some("https://hooks.example.test/form".into()),
            webhook_secret: Some("super-secret-form-key".into()),
            retention_days: None,
            inbox_roles: None,
            fields: FieldMap::new(),
        };
        let dbg_form = format!("{form:?}");
        assert!(!dbg_form.contains("super-secret-form-key"), "{dbg_form}");
        assert!(dbg_form.contains("[REDACTED]"), "{dbg_form}");

        // Duplicate JSON keys at top level and nested level are rejected (`seder-k9s.15`).
        assert!(parse_json_strict::<serde_json::Value>(r#"{"a": 1, "a": 2}"#).is_err());
        assert!(parse_json_strict::<serde_json::Value>(r#"{"outer": {"x": 1, "x": 2}}"#).is_err());
        let ok: serde_json::Value =
            parse_json_strict(r#"{"a": 1, "nested": {"b": [1, {"c": 2}]}}"#).unwrap();
        assert_eq!(ok["a"], 1);
    }
}
