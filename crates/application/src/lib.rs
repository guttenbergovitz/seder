//! Application use cases for Seder: content workflows, media, delivery and integrations.

// Production code only: ADR 0092 excludes `cfg(test)` code from the ratchet.
#![cfg_attr(not(test), deny(missing_docs, clippy::pedantic))]

/// AI editorial assistant settings and provider calls.
pub mod ai;
pub mod embed;
pub mod geocode;
/// Document and field localisation, with locale fallback.
pub mod localisation;
pub mod mailer;
pub mod media;
pub mod observability;
pub mod policy;
/// Published-content query types and value comparison.
pub mod query;
pub mod s3;
pub mod sources;
pub mod webhooks;

pub use localisation::{LocaleAlternate, LocaleCompleteness};
pub use policy::TypePolicy;
pub use service::{
    expected_search_entries_for_record, extract_slug_claims, reindex_migrated_record, ApiActor,
    SourceReport, VerificationCategory, VerificationIssue, VerificationReport, VerificationSummary,
    WithdrawnItem,
};

use media::{MediaKind, MediaStore};
use minijinja::Environment;
use query::{Direction, PublishedQuery};
use schema::{
    fallback, seo,
    validate::{FieldError, MAX_COLLECTION_ITEMS},
    value::{is_valid_web_url, normalise_datetime, slugify},
    BlockVariant, Field, FieldMap, Registry, MEDIA_FILE_FIELDS, MEDIA_TYPE, TAXONOMY_PARENT,
};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    fmt,
    sync::Arc,
};
pub use storage::{
    AccessScope, Action, ApiToken, AuditEvent, AuthError, FieldAccess, FormSubmission, Publication,
    PublicationStatus, RecordRevision, RecordTranslation, RevisionConflict, Role, RoleDefinition,
    RolePermission, Schedule, ScheduleChange, SearchHit, SearchScope, Session, User,
};

/// Deepest offset a search page may start at. Bounds the rows one page can make the store scan.
pub const MAX_SEARCH_OFFSET: usize = 1000;

/// One page of search results and whether another page follows.
#[derive(Debug, Clone)]
pub struct SearchPage {
    /// Hits on this page, best match first.
    pub results: Vec<SearchResult>,
    /// Whether another page follows.
    pub has_next: bool,
}

/// Enriched full-text search hit returned by `ContentService::search` (ADR 0019).
#[derive(Debug, Clone)]
pub struct SearchResult {
    /// Record identifier.
    pub id: String,
    /// Content type key.
    pub record_type: String,
    /// Locale of the matched edition, if localised.
    pub locale: Option<String>,
    /// Display title of the record.
    pub title: String,
    /// Public slug, if the type has one.
    pub slug: Option<String>,
    /// Relevance score reported by the search backend.
    pub rank: f64,
    /// Highlighted excerpt around the match.
    pub snippet: Option<String>,
}
use storage::{
    CreateRecord, CreateRecordCommand, HierarchyParent, InboundReference, PublishRecordCommand,
    Record, RelationReference, Repository, StorageError, UpdateRecord, UpdateRecordCommand,
};

/// Failure of a content use case.
#[derive(Debug)]
pub enum ApplicationError {
    /// The record data failed schema validation.
    Validation(Vec<FieldError>),
    /// The draft changed before it could be published.
    PublicationConflict,
    /// Another editor saved the record since it was loaded.
    RevisionConflict {
        /// Revision the caller expected.
        expected: i64,
        /// Revision currently stored.
        actual: i64,
    },
    /// The draft or its schedule changed concurrently.
    ScheduleConflict,
    /// The requested schedule is not allowed.
    InvalidSchedule(&'static str),
    /// The review action is not allowed.
    InvalidReview(&'static str),
    /// An approved review is required before publication.
    ReviewRequired,
    /// A relation points at a missing or unsuitable record.
    InvalidRelation(String),
    /// The record cannot be removed while others reference it.
    RecordReferenced(InboundReference),
    /// The published query is malformed.
    InvalidQuery(String),
    /// The requested item does not exist.
    NotFound(String),
    /// The idempotency claim expired or was taken over.
    IdempotencyFenced,
    /// The persistence layer failed.
    Storage(StorageError),
}

impl fmt::Display for ApplicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(errors) => write!(formatter, "record validation failed: {errors:?}"),
            Self::PublicationConflict => formatter.write_str("The draft changed before it could be published. Review the current draft and try again."),
            Self::RevisionConflict { .. } => formatter.write_str("This record was modified by another editor while you were working. Reload and review the latest version before saving again."),
            Self::ScheduleConflict => formatter.write_str("The draft or its schedule changed. Review the current state and try again."),
            Self::ReviewRequired => formatter.write_str("This record needs an approved review before it can be published."),
            Self::RecordReferenced(reference) => reference.fmt(formatter),
            Self::InvalidSchedule(message) | Self::InvalidReview(message) => {
                formatter.write_str(message)
            }
            Self::InvalidRelation(message)
            | Self::InvalidQuery(message)
            | Self::NotFound(message) => formatter.write_str(message),
            Self::IdempotencyFenced => formatter.write_str("The idempotency claim expired or was superseded by another request."),
            Self::Storage(error) => write!(formatter, "storage operation failed: {error}"),
        }
    }
}

impl Error for ApplicationError {}

/// # Errors
///
/// Fails if the system clock is before the Unix epoch or the value does not fit in `i64`.
pub fn publication_clock() -> Result<i64, Box<dyn Error + Send + Sync>> {
    Ok(i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
    )?)
}

/// Listener for publication changes, set once at startup.
pub type ChangeNotifier = Arc<std::sync::OnceLock<Arc<dyn Fn(String) + Send + Sync>>>;

/// Application service implementing the content use cases over a repository.
pub struct ContentService {
    registry: Arc<Registry>,
    repository: Arc<dyn Repository>,
    media: Option<MediaStore>,
    /// Told about every publication change, whichever surface made it (git mirror).
    change_notifier: ChangeNotifier,
}

/// A media original ready for delivery.
pub struct MediaOriginal {
    /// File contents.
    pub bytes: Vec<u8>,
    /// Media type of the original.
    pub kind: MediaKind,
    /// Download file name.
    pub filename: String,
}

/// Metadata and local path for streaming a media original without reading the
/// whole file into memory.
#[derive(Debug, Clone)]
pub struct MediaOriginalHandle {
    /// Location of the original on disk.
    pub path: std::path::PathBuf,
    /// Size in bytes.
    pub size: u64,
    /// Entity tag for conditional requests.
    pub etag: String,
    /// Media type of the original.
    pub kind: MediaKind,
    /// Download file name.
    pub filename: String,
}

/// A stored snapshot with effective scalar values and their provenance.
#[derive(Debug, Clone)]
pub struct ResolvedRecord {
    /// The stored record, with effective values applied.
    pub record: Record,
    /// Fields whose values were derived by fallback rules.
    pub derived_fields: Vec<String>,
    /// SEO fields that carry an explicit override.
    pub seo_overridden_fields: Vec<&'static str>,
    /// Locale the caller asked for.
    pub requested_locale: Option<String>,
    /// Locale actually served.
    pub resolved_locale: Option<String>,
    /// Locale each field value came from.
    pub field_locales: BTreeMap<String, String>,
    /// Other locale editions of the record.
    pub alternates: Vec<LocaleAlternate>,
    /// Schema constants of the content type.
    pub constants: BTreeMap<String, Value>,
}

/// A former slug and the slug its public record has now (ADR 0105).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SlugRedirect {
    /// Content type key of the record.
    pub record_type: String,
    /// Language the pair holds for, if the site or the record has languages.
    pub locale: Option<String>,
    /// The former slug.
    pub from: String,
    /// Record identifier.
    pub id: String,
    /// The present slug.
    pub to: String,
}

/// A record offered to an editor who is choosing a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOption {
    /// Record identifier.
    pub id: String,
    /// Human-readable label.
    pub label: String,
    /// The original's MIME type, for media records.
    pub mime: Option<String>,
    /// Media ID of the record's first `image` field, when it has one.
    pub image: Option<String>,
}

/// Which snapshot of a record is being rendered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// The editor's working draft.
    Draft,
    /// The publicly visible snapshot.
    Published,
}

mod service;
pub use service::{is_portable_record_id, ReviewDecision};

fn field_default(field: &Field, top_level: bool) -> Option<Value> {
    match field {
        Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. }
        | Field::Number { .. }
        | Field::Select { multiple: true, .. } => field.default_value(),
        // The earlier field kinds only apply defaults at the record root.
        _ if !top_level => None,
        Field::Collection { .. } => Some(Value::Array(Vec::new())),
        _ => field.default_value(),
    }
}

fn prepare_fields(fields: &FieldMap, object: &mut Map<String, Value>, top_level: bool) {
    for (name, field) in fields {
        if field.fallback().is_some() {
            if object.get(name).is_some_and(fallback::is_blank) {
                object.remove(name);
            }
        } else if !object.contains_key(name) {
            if let Some(default) = field_default(field, top_level) {
                object.insert(name.clone(), default);
            }
        }
        let Some(value) = object.get_mut(name) else {
            continue;
        };
        match field {
            Field::Slug { .. } => {
                if let Some(text) = value.as_str() {
                    let slug = slugify(text);
                    if !slug.is_empty() {
                        *value = Value::String(slug);
                    }
                }
            }
            Field::Datetime { .. } => {
                if let Some(normalised) = value.as_str().and_then(normalise_datetime) {
                    *value = Value::String(normalised);
                }
            }
            // A bare link becomes provider, ID and link; metadata comes
            // from the editor's oEmbed lookup (ADR 0056).
            Field::Video { .. } => {
                if let Some(video) = value.as_str().and_then(schema::video::parse_url) {
                    *value = video.to_value();
                }
            }
            Field::Set { fields, .. } => {
                if let Some(nested) = value.as_object_mut() {
                    prepare_fields(fields, nested, false);
                }
            }
            Field::Collection { fields, .. } => {
                if let Some(items) = value.as_array_mut() {
                    for item in items.iter_mut().filter_map(Value::as_object_mut) {
                        prepare_fields(fields, item, false);
                    }
                }
            }
            Field::Block { blocks, .. } => {
                if let Some(items) = value.as_array_mut() {
                    for item in items {
                        let variant = item
                            .get("type")
                            .and_then(Value::as_str)
                            .and_then(|key| blocks.get(key));
                        if let Some((BlockVariant::Inline { fields }, data)) =
                            variant.zip(item.get_mut("data").and_then(Value::as_object_mut))
                        {
                            prepare_fields(fields, data, false);
                        }
                    }
                }
            }
            Field::Text { .. }
            | Field::Textarea { .. }
            | Field::Richtext { .. }
            | Field::Date { .. }
            | Field::Email { .. }
            | Field::Url { .. }
            | Field::Number { .. }
            | Field::Select { .. }
            | Field::Integer { .. }
            | Field::Boolean { .. }
            | Field::Relation { .. }
            | Field::File(_)
            | Field::Image(_)
            | Field::Table(_)
            | Field::Json(_)
            | Field::Menu(_)
            | Field::Location { .. } => {}
        }
    }
}

fn upload_error(message: String) -> ApplicationError {
    ApplicationError::Validation(vec![FieldError {
        path: "file".to_string(),
        message,
    }])
}

fn record_write_error(error: StorageError) -> ApplicationError {
    match error {
        StorageError::HierarchyCycle(error) => ApplicationError::Validation(vec![FieldError {
            path: TAXONOMY_PARENT.to_owned(),
            message: error.to_string(),
        }]),
        StorageError::SingletonExists(error) => ApplicationError::Validation(vec![FieldError {
            path: String::new(),
            message: error.to_string(),
        }]),
        StorageError::SlugConflict(error) => ApplicationError::Validation(vec![FieldError {
            path: error.field.clone(),
            message: error.to_string(),
        }]),
        StorageError::RevisionConflict(error) => ApplicationError::RevisionConflict {
            expected: error.expected,
            actual: error.actual,
        },
        StorageError::InvalidReference(error) => {
            ApplicationError::InvalidRelation(error.to_string())
        }
        StorageError::InboundReference(reference) => ApplicationError::RecordReferenced(*reference),
        StorageError::IdempotencyFenced => ApplicationError::IdempotencyFenced,
        other => ApplicationError::Storage(other),
    }
}

/// Collects the relation references held by `data` according to the schema.
#[must_use]
pub fn record_references(
    registry: &Registry,
    record_type: &str,
    data: &Value,
) -> Vec<RelationReference> {
    let mut references = Vec::new();
    if let Some(definition) = registry.get_type(record_type) {
        for (name, field) in &definition.fields {
            if let Some(value) = data.get(name) {
                collect_relation_references(name, field, value, &mut references);
            }
        }
    }
    references
}

/// References held by `image` fields in `data`.
/// What a media reference must be, from the field that holds it (ADR 0086).
#[derive(Clone)]
pub(crate) struct MediaRule {
    /// Only images are allowed (`image` fields and rich text).
    pub images_only: bool,
    /// Format extensions allowed, when the field lists them in `accept`.
    pub accept: Option<Vec<String>>,
}

fn media_references(
    registry: &Registry,
    record_type: &str,
    data: &Value,
) -> Vec<(RelationReference, MediaRule)> {
    let mut media = Vec::new();
    if let Some(definition) = registry.get_type(record_type) {
        for (name, field) in &definition.fields {
            if let Some(value) = data.get(name) {
                collect_references(name, field, value, &mut |reference, rule| {
                    if let Some(rule) = rule {
                        media.push((reference, rule));
                    }
                });
            }
        }
    }
    media
}

fn collect_object_relation_references(
    path: &str,
    fields: &FieldMap,
    value: &Value,
    references: &mut dyn FnMut(RelationReference, Option<MediaRule>),
) {
    for (name, field) in fields {
        if let Some(value) = value.get(name) {
            collect_references(&format!("{path}.{name}"), field, value, references);
        }
    }
}

fn collect_relation_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut Vec<RelationReference>,
) {
    collect_references(field_path, field, value, &mut |reference, _| {
        references.push(reference);
    });
}

fn card_reference(card: schema::rich_text::RecordCard) -> RelationReference {
    RelationReference {
        path: card.path,
        target_type: card.record_type,
        target_id: card.id,
        filter: Map::new(),
    }
}

/// Visits every reference in `value`. Media references carry the rule of the
/// field that holds them; relations carry `None`.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
fn collect_references(
    field_path: &str,
    field: &Field,
    value: &Value,
    references: &mut dyn FnMut(RelationReference, Option<MediaRule>),
) {
    let (target, multiple, media, filter) = match field {
        Field::Relation {
            to,
            multiple,
            filter,
            ..
        } => (to.as_str(), *multiple, None, Some(filter)),
        Field::File(asset) => (
            MEDIA_TYPE,
            asset.multiple,
            Some(MediaRule {
                images_only: false,
                accept: asset.accept.clone(),
            }),
            None,
        ),
        Field::Image(asset) => (
            MEDIA_TYPE,
            asset.multiple,
            Some(MediaRule {
                images_only: true,
                accept: asset.accept.clone(),
            }),
            None,
        ),
        _ => ("", false, None, None),
    };
    match field {
        Field::Richtext { .. } | Field::Table(_) => {
            for (path, id) in schema::rich_text::media_references(value, field_path) {
                references(
                    RelationReference {
                        path,
                        target_type: MEDIA_TYPE.to_string(),
                        target_id: id,
                        filter: Map::new(),
                    },
                    Some(MediaRule {
                        images_only: true,
                        accept: None,
                    }),
                );
            }
            for card in schema::rich_text::record_cards(value, field_path) {
                references(card_reference(card), None);
            }
        }
        Field::Menu(_) => {
            for link in schema::menu::references(value, field_path) {
                references(card_reference(link), None);
            }
        }
        Field::Relation { .. } | Field::File(_) | Field::Image(_) => {
            let ids: Vec<(String, &str)> = if multiple {
                value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, value)| {
                        Some((format!("{field_path}[{index}]"), value.as_str()?))
                    })
                    .collect()
            } else {
                value
                    .as_str()
                    .map(|id| (field_path.to_string(), id))
                    .into_iter()
                    .collect()
            };
            for (path, id) in ids {
                references(
                    RelationReference {
                        path,
                        target_type: target.to_string(),
                        target_id: id.to_string(),
                        filter: filter.cloned().unwrap_or_default(),
                    },
                    media.clone(),
                );
            }
        }
        Field::Set { fields, .. } => {
            collect_object_relation_references(field_path, fields, value, references);
        }
        Field::Collection { fields, .. } => {
            if let Some(items) = value.as_array() {
                for (index, item) in items.iter().enumerate() {
                    collect_object_relation_references(
                        &format!("{field_path}[{index}]"),
                        fields,
                        item,
                        references,
                    );
                }
            }
        }
        Field::Block { blocks, .. } => {
            if let Some(items) = value.as_array() {
                for (index, item) in items.iter().enumerate() {
                    let variant = item
                        .get("type")
                        .and_then(Value::as_str)
                        .and_then(|key| blocks.get(key));
                    match variant {
                        Some(BlockVariant::Inline { fields }) => {
                            if let Some(data) = item.get("data") {
                                collect_object_relation_references(
                                    &format!("{field_path}[{index}].data"),
                                    fields,
                                    data,
                                    references,
                                );
                            }
                        }
                        Some(BlockVariant::Reference { component }) => {
                            if let Some(id) = item.get("ref").and_then(Value::as_str) {
                                references(
                                    RelationReference {
                                        path: format!("{field_path}[{index}].ref"),
                                        target_type: component.clone(),
                                        target_id: id.to_string(),
                                        filter: Map::new(),
                                    },
                                    None,
                                );
                            }
                        }
                        None => {}
                    }
                }
            }
        }
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. }
        | Field::Number { .. }
        | Field::Select { .. }
        | Field::Integer { .. }
        | Field::Boolean { .. }
        | Field::Video { .. }
        | Field::Json(_)
        | Field::Location { .. } => {}
    }
}

fn compare_json_values(
    left: Option<&Value>,
    right: Option<&Value>,
    integer: bool,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // Treat explicit JSON `null` identically to a missing field, matching SQLite and PostgreSQL.
    let left = left.filter(|value| !value.is_null());
    let right = right.filter(|value| !value.is_null());
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(Value::Number(left)), Some(Value::Number(right)))
            if integer && let Some((left, right)) = left.as_i64().zip(right.as_i64()) =>
        {
            left.cmp(&right)
        }
        (Some(Value::Number(left)), Some(Value::Number(right))) => left
            .as_f64()
            .zip(right.as_f64())
            .and_then(|(left, right)| left.partial_cmp(&right))
            .unwrap_or(Ordering::Equal),
        (Some(Value::String(left)), Some(Value::String(right))) => left.cmp(right),
        (Some(Value::Bool(left)), Some(Value::Bool(right))) => left.cmp(right),
        (Some(left), Some(right)) => left.to_string().cmp(&right.to_string()),
    }
}

/// # Errors
///
/// Fails if the record cannot be rendered with the theme templates.
pub fn render_record(
    template_source: &str,
    record: &Record,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    render_with_components(
        template_source,
        record,
        &BTreeMap::new(),
        &[],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

fn render_with_components(
    template_source: &str,
    record: &Record,
    block_components: &BTreeMap<&str, Vec<Option<Value>>>,
    unresolved_components: &[String],
    assets: &BTreeMap<String, Value>,
    card_labels: &BTreeMap<String, String>,
    constants: &BTreeMap<String, Value>,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let mut environment = Environment::new();
    environment.add_filter("web_url", |value: Option<String>| {
        value.filter(|value| is_valid_web_url(value))
    });
    // Filters must own their data; the asset map is small per page.
    let images = Arc::new(assets.clone());
    let labels = card_labels.clone();
    environment.add_filter(
        "rich_text",
        move |document: minijinja::value::ViaDeserialize<Value>| {
            let resolve = |id: &str| images.get(id).and_then(media::image_source);
            // A `table` field value is a bare table node (ADR 0053); its
            // stricter rules were enforced on write.
            if document.0.get("type").and_then(Value::as_str) == Some("table") {
                schema::rich_text::render_table_with(
                    &document.0,
                    "table",
                    schema::rich_text::TableRules::RICH_TEXT,
                    &resolve,
                )
            } else {
                schema::rich_text::render_html_with(
                    &document.0,
                    "rich text",
                    schema::rich_text::Resolver {
                        image: &resolve,
                        record: &|id| labels.get(id).cloned(),
                    },
                )
            }
            .map(minijinja::value::Value::from_safe_string)
            .map_err(|error| {
                minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    format!("{}: {}", error.path, error.message),
                )
            })
        },
    );
    // Click-to-load video markup for `video` field values (ADR 0056).
    environment.add_filter("video", |value: minijinja::value::ViaDeserialize<Value>| {
        schema::video::render_html(&value.0, "video")
            .map(minijinja::value::Value::from_safe_string)
            .map_err(|error| {
                minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    format!("{}: {}", error.path, error.message),
                )
            })
    });
    // Keyless click-to-load map link for `location` field values (ADR 0074).
    environment.add_filter(
        "location",
        |value: minijinja::value::ViaDeserialize<Value>| {
            schema::location::render_html(&value.0, "location")
                .map(minijinja::value::Value::from_safe_string)
                .map_err(|error| {
                    minijinja::Error::new(
                        minijinja::ErrorKind::InvalidOperation,
                        format!("{}: {}", error.path, error.message),
                    )
                })
        },
    );
    environment.add_template("record.html", template_source)?;
    let template = environment.get_template("record.html")?;
    let context = minijinja::context! {
        record => minijinja::value::Value::from_serialize(record),
        block_components => minijinja::value::Value::from_serialize(block_components),
        unresolved_components => minijinja::value::Value::from_serialize(unresolved_components),
        assets => minijinja::value::Value::from_serialize(assets),
        constants => minijinja::value::Value::from_serialize(constants),
    };
    Ok(template.render(context)?)
}

#[cfg(test)]
mod tests;
