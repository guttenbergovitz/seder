//! Ordered YAML schema data migrations (ADR 0016) layered on top of ADR 0055 checks.

use crate::schema_change;
use application::publication_clock;
use schema::Registry;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use storage::{AppliedMigration, MigrationRewrite, Record, Repository};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationFile {
    #[serde(default)]
    pub description: String,
    pub operations: Vec<MigrationOp>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MigrationOp {
    /// Moves values from `from` to `to` across drafts, published snapshots and translations.
    RenameField {
        record_type: String,
        from: String,
        to: String,
    },
    /// Converts stored values of `field` to a target scalar/list shape.
    ConvertField {
        record_type: String,
        field: String,
        to: ConvertTarget,
    },
    /// Updates overlays when toggling `localized` on a field (ADR 0013, ADR 0016).
    ToggleLocalized {
        record_type: String,
        field: String,
        localized: bool,
        /// When disabling localisation, optional locale to copy into base if base is empty.
        #[serde(default)]
        prefer_locale: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConvertTarget {
    Text,
    Integer,
    Number,
    Boolean,
    StringList,
    SingleString,
}

#[derive(Debug, Clone)]
pub struct LoadedMigration {
    pub id: String,
    pub checksum: String,
    pub spec: MigrationFile,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MigrationSummary {
    pub applied_ids: Vec<String>,
    pub skipped_ids: Vec<String>,
    pub records_updated: usize,
    pub translations_updated: usize,
    pub dry_run: bool,
}

/// Loads all `*.yaml` / `*.yml` migration files in `dir`, ordered lexicographically by filename.
pub fn load_migrations(dir: &Path) -> Result<Vec<LoadedMigration>, Box<dyn Error + Send + Sync>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") {
                    entries.push(path);
                }
            }
        }
    }
    entries.sort();

    let mut loaded = Vec::with_capacity(entries.len());
    for path in entries {
        let id = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid migration filename")?
            .to_owned();
        let raw = schema::read_document(&path)?;
        let checksum = hex_sha256(raw.as_bytes());
        let spec: MigrationFile = schema::parse_yaml(&raw)
            .map_err(|error| format!("failed to parse migration '{id}': {error}"))?;
        loaded.push(LoadedMigration { id, checksum, spec });
    }
    Ok(loaded)
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Runs pending migrations from `dir` against `repository`.
/// When `dry_run` is true, simulates every transformation without mutating storage.
/// When `dry_run` is false, applies migrations, records them in `schema_migrations`,
/// and verifies that the resulting data passes `schema_change::check` against `registry`.
pub async fn run_migrations(
    repository: &dyn Repository,
    migrations: &[LoadedMigration],
    registry: &Registry,
    schema_yaml: &str,
    dry_run: bool,
) -> Result<MigrationSummary, Box<dyn Error + Send + Sync>> {
    let applied = repository.list_applied_migrations().await?;
    let applied_map: HashMap<&str, &AppliedMigration> =
        applied.iter().map(|m| (m.id.as_str(), m)).collect();

    let mut pending = Vec::new();
    let mut summary = MigrationSummary {
        dry_run,
        ..MigrationSummary::default()
    };

    for migration in migrations {
        if let Some(existing) = applied_map.get(migration.id.as_str()) {
            if existing.checksum != migration.checksum {
                return Err(format!(
                    "migration '{}' was modified after being applied (expected checksum {}, found {})",
                    migration.id, existing.checksum, migration.checksum
                )
                .into());
            }
            summary.skipped_ids.push(migration.id.clone());
        } else {
            pending.push(migration);
        }
    }

    // Check every pending operation against the schema before writing anything, so a
    // refused operation does not leave earlier migrations half applied.
    for migration in &pending {
        for op in &migration.spec.operations {
            check_operation_in(registry, op, &migration.spec.operations)?;
        }
    }

    for migration in pending {
        // Every operation of one migration works on the same staged state, and the whole
        // migration is committed at once: it is applied in full or not at all.
        let types: BTreeSet<&str> = migration
            .spec
            .operations
            .iter()
            .map(MigrationOp::record_type)
            .collect();
        let mut staged = Staged::load(repository, &types).await?;
        for op in &migration.spec.operations {
            let (rec_count, trans_count) = apply_operation(&mut staged, op)?;
            summary.records_updated += rec_count;
            summary.translations_updated += trans_count;
        }
        // The schema did not change, so the startup check does not look at the stored data.
        // Refuse the migration here if a rewritten record or translation no longer validates.
        validate_staged(registry, &staged).map_err(|errors| {
            format!(
                "migration '{}' would leave invalid data, nothing was written: {}",
                migration.id,
                errors.join("; ")
            )
        })?;
        if !dry_run {
            let applied = AppliedMigration {
                id: migration.id.clone(),
                checksum: migration.checksum.clone(),
                applied_at: publication_clock()?.to_string(),
            };
            if !repository
                .apply_migration(&applied, &staged.rewrites(registry))
                .await?
            {
                return Err(changed_during_migration(&migration.id).into());
            }
        }
        summary.applied_ids.push(migration.id.clone());
    }

    if !dry_run {
        // Confirm the migrated store now passes ADR 0055's startup check and update checkpoint.
        schema_change::check(repository, registry, schema_yaml, true).await?;
    }

    Ok(summary)
}

/// Checks every changed record and translation as the write path would see it: a translation
/// is validated merged over its base record, as the localisation service does.
fn validate_staged(registry: &Registry, staged: &Staged) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for record in &staged.records {
        if !record.changed {
            continue;
        }
        if let Err(found) = schema::validate::validate(&record.record_type, &record.draft, registry)
        {
            errors.extend(
                found
                    .iter()
                    .map(|e| format!("{} {}: {}", record.id, e.path, e.message)),
            );
        }
        if let Some(published) = &record.published {
            if let Err(found) = schema::validate::validate(&record.record_type, published, registry)
            {
                errors.extend(
                    found
                        .iter()
                        .map(|e| format!("{} published {}: {}", record.id, e.path, e.message)),
                );
            }
        }
    }
    for translation in staged.translations.iter().filter(|t| t.changed) {
        let Some(record) = staged
            .records
            .iter()
            .find(|r| r.id == translation.record_id)
        else {
            continue;
        };
        let mut merged = record.draft.as_object().cloned().unwrap_or_default();
        if let Some(overlay) = translation.data.as_object() {
            merged.extend(overlay.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Err(found) =
            schema::validate::validate(&record.record_type, &Value::Object(merged), registry)
        {
            errors.extend(found.iter().map(|e| {
                format!(
                    "{} {} {}: {}",
                    record.id, translation.locale, e.path, e.message
                )
            }));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn apply_operation(
    staged: &mut Staged,
    op: &MigrationOp,
) -> Result<(usize, usize), Box<dyn Error + Send + Sync>> {
    let record_type = op.record_type();

    let mut records_updated = 0usize;
    let mut translations_updated = 0usize;

    for ri in staged.record_indices(record_type) {
        let record_id = staged.records[ri].id.clone();
        let mut draft = staged.records[ri].draft.clone();
        let mut published = staged.records[ri].published.clone();
        let translations = staged.translations_of(&record_id);

        let mut record_changed = false;
        match op {
            MigrationOp::RenameField { from, to, .. } => {
                if rename_in_object(&mut draft, from, to)? {
                    record_changed = true;
                }
                if let Some(pub_val) = published.as_mut() {
                    if rename_in_object(pub_val, from, to)? {
                        record_changed = true;
                    }
                }
                for translation in translations {
                    let mut t_draft = translation.data.clone();
                    let mut t_pub = translation.published_data.clone();
                    let mut t_changed = rename_in_object(&mut t_draft, from, to)?;
                    if let Some(pub_val) = t_pub.as_mut() {
                        if rename_in_object(pub_val, from, to)? {
                            t_changed = true;
                        }
                    }
                    if t_changed {
                        translations_updated += 1;
                        staged.set_translation(translation.idx, t_draft, t_pub);
                    }
                }
            }
            MigrationOp::ConvertField { field, to, .. } => {
                if convert_in_object(&mut draft, field, *to)? {
                    record_changed = true;
                }
                if let Some(pub_val) = published.as_mut() {
                    if convert_in_object(pub_val, field, *to)? {
                        record_changed = true;
                    }
                }
                for translation in translations {
                    let mut t_draft = translation.data.clone();
                    let mut t_pub = translation.published_data.clone();
                    let mut t_changed = convert_in_object(&mut t_draft, field, *to)?;
                    if let Some(pub_val) = t_pub.as_mut() {
                        if convert_in_object(pub_val, field, *to)? {
                            t_changed = true;
                        }
                    }
                    if t_changed {
                        translations_updated += 1;
                        staged.set_translation(translation.idx, t_draft, t_pub);
                    }
                }
            }
            MigrationOp::ToggleLocalized {
                field,
                localized,
                prefer_locale,
                ..
            } => {
                if !*localized {
                    // Disabling localisation: merge preferred locale back to base if base is empty,
                    // then remove the field from all locale overlays.
                    if let Some(pref) = prefer_locale.as_deref() {
                        if let Some(pref_t) = translations.iter().find(|t| t.locale == pref) {
                            if let Some(val) = pref_t.data.get(field) {
                                if draft.get(field).is_none_or(Value::is_null) {
                                    if let Some(obj) = draft.as_object_mut() {
                                        obj.insert(field.clone(), val.clone());
                                        record_changed = true;
                                    }
                                }
                            }
                            if let (Some(pub_val), Some(t_pub)) =
                                (published.as_mut(), pref_t.published_data.as_ref())
                            {
                                if let Some(val) = t_pub.get(field) {
                                    if pub_val.get(field).is_none_or(Value::is_null) {
                                        if let Some(obj) = pub_val.as_object_mut() {
                                            obj.insert(field.clone(), val.clone());
                                            record_changed = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    for translation in translations {
                        let mut t_draft = translation.data.clone();
                        let mut t_pub = translation.published_data.clone();
                        let mut t_changed = t_draft
                            .as_object_mut()
                            .is_some_and(|obj| obj.remove(field).is_some());
                        if let Some(pub_val) = t_pub.as_mut() {
                            if pub_val
                                .as_object_mut()
                                .is_some_and(|obj| obj.remove(field).is_some())
                            {
                                t_changed = true;
                            }
                        }
                        if t_changed {
                            translations_updated += 1;
                            staged.set_translation(translation.idx, t_draft, t_pub);
                        }
                    }
                }
                // Enabling `localized: true`: base document already holds the default-locale value
                // (ADR 0013), and existing overlays inherit cleanly until overridden.
            }
        }

        if record_changed {
            records_updated += 1;
            staged.set_record(ri, draft, published);
        }
    }

    Ok((records_updated, translations_updated))
}

fn changed_during_migration(migration_id: &str) -> String {
    format!(
        "migration '{migration_id}' stopped because a record changed while it ran; nothing was written, rerun the migration"
    )
}

/// The records and translations of the types a migration touches, held in memory while the
/// migration runs. Operations read and change this state; `rewrites` lists what changed.
struct Staged {
    records: Vec<StagedRecord>,
    translations: Vec<StagedTranslation>,
    translations_by_record: HashMap<String, Vec<usize>>,
    /// Every record type the migration reads; each keeps its record count checked at apply.
    types: Vec<String>,
}

struct StagedRecord {
    id: String,
    record_type: String,
    /// Revision as read when the migration started.
    revision: i64,
    draft: Value,
    published: Option<Value>,
    /// Published revision as read; apply refuses if a publish or withdrawal happened since.
    published_revision: Option<i64>,
    changed: bool,
}

struct StagedTranslation {
    record_id: String,
    locale: String,
    /// Revision as read when the migration started; translation rewrites keep it.
    revision: i64,
    data: Value,
    published_data: Option<Value>,
    published_revision: Option<i64>,
    changed: bool,
}

/// A translation as an operation sees it, with its position in `Staged`.
struct TranslationView {
    idx: usize,
    locale: String,
    data: Value,
    published_data: Option<Value>,
}

impl MigrationOp {
    fn record_type(&self) -> &str {
        match self {
            MigrationOp::RenameField { record_type, .. }
            | MigrationOp::ConvertField { record_type, .. }
            | MigrationOp::ToggleLocalized { record_type, .. } => record_type.as_str(),
        }
    }
}

/// Adds one record and its translations to the staged state.
async fn stage_record(
    staged: &mut Staged,
    repository: &dyn Repository,
    record: Record,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let live = repository.read_published(&record.id).await?;
    let published_revision = live.as_ref().map(|r| r.revision);
    let published = live.map(|r| r.data);
    let translations = repository.list_translations(&record.id).await?;
    staged.records.push(StagedRecord {
        id: record.id.clone(),
        record_type: record.record_type.clone(),
        revision: record.revision,
        draft: record.data,
        published,
        published_revision,
        changed: false,
    });
    for translation in translations {
        let idx = staged.translations.len();
        staged
            .translations_by_record
            .entry(record.id.clone())
            .or_default()
            .push(idx);
        staged.translations.push(StagedTranslation {
            record_id: translation.record_id,
            locale: translation.locale,
            revision: translation.revision,
            data: translation.data,
            published_data: translation.published_data,
            published_revision: translation.published_revision,
            changed: false,
        });
    }
    Ok(())
}

/// Records read per page while staging a migration.
const STAGE_PAGE: usize = 1000;

impl Staged {
    async fn load(
        repository: &dyn Repository,
        types: &BTreeSet<&str>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let mut staged = Staged {
            records: Vec::new(),
            translations: Vec::new(),
            translations_by_record: HashMap::new(),
            types: types
                .iter()
                .map(|record_type| record_type.to_string())
                .collect(),
        };
        for record_type in types {
            // Page through the whole type: a single capped read would leave every record past the
            // cap unmigrated while the migration is still recorded as applied. Trashed records
            // are migrated too, so a restore brings back data in the new shape.
            let mut offset = 0;
            loop {
                let page = repository.list(record_type, STAGE_PAGE, offset).await?;
                let fetched = page.len();
                offset += fetched;
                for record in page {
                    stage_record(&mut staged, repository, record).await?;
                }
                if fetched < STAGE_PAGE {
                    break;
                }
            }
            let mut offset = 0;
            loop {
                let page = repository
                    .list_trashed(Some(record_type), STAGE_PAGE, offset)
                    .await?;
                let fetched = page.len();
                offset += fetched;
                for trashed in page {
                    stage_record(&mut staged, repository, trashed.record).await?;
                }
                if fetched < STAGE_PAGE {
                    break;
                }
            }
        }
        Ok(staged)
    }

    fn record_indices(&self, record_type: &str) -> Vec<usize> {
        self.records
            .iter()
            .enumerate()
            .filter(|(_, record)| record.record_type == record_type)
            .map(|(index, _)| index)
            .collect()
    }

    fn translations_of(&self, record_id: &str) -> Vec<TranslationView> {
        self.translations_by_record
            .get(record_id)
            .into_iter()
            .flatten()
            .map(|&idx| TranslationView {
                idx,
                locale: self.translations[idx].locale.clone(),
                data: self.translations[idx].data.clone(),
                published_data: self.translations[idx].published_data.clone(),
            })
            .collect()
    }

    fn set_translation(&mut self, idx: usize, data: Value, published_data: Option<Value>) {
        let translation = &mut self.translations[idx];
        translation.data = data;
        translation.published_data = published_data;
        translation.changed = true;
    }

    fn set_record(&mut self, idx: usize, draft: Value, published: Option<Value>) {
        let record = &mut self.records[idx];
        record.draft = draft;
        record.published = published;
        record.changed = true;
    }

    /// The writes that make the staged state real. Each translation rewrite bumps its record's
    /// revision, so a record rewrite expects the revision its translations leave behind.
    fn rewrites(&self, registry: &Registry) -> Vec<MigrationRewrite> {
        let mut rewrites = Vec::new();
        let mut bumps: HashMap<&str, i64> = HashMap::new();
        for translation in self.translations.iter().filter(|t| t.changed) {
            *bumps.entry(translation.record_id.as_str()).or_default() += 1;
            rewrites.push(MigrationRewrite::Translation {
                record_id: translation.record_id.clone(),
                locale: translation.locale.clone(),
                expected_revision: translation.revision,
                expected_published: translation.published_revision,
                draft: translation.data.clone(),
                published: translation.published_data.clone(),
            });
        }
        for record in self.records.iter().filter(|r| r.changed) {
            // The reference index follows the rewritten data, so each revision's references are
            // read from the values being written.
            rewrites.push(MigrationRewrite::Record {
                id: record.id.clone(),
                expected_revision: record.revision
                    + bumps.get(record.id.as_str()).copied().unwrap_or(0),
                expected_published: record.published_revision,
                draft: record.draft.clone(),
                published: record.published.clone(),
                draft_references: application::record_references(
                    registry,
                    &record.record_type,
                    &record.draft,
                ),
                published_references: record
                    .published
                    .as_ref()
                    .map(|published| {
                        application::record_references(registry, &record.record_type, published)
                    })
                    .unwrap_or_default(),
            });
        }
        // A record created or removed since the migration read the store would be missed, so
        // the count of each type is part of the commit.
        for record_type in &self.types {
            let expected = self
                .records
                .iter()
                .filter(|r| &r.record_type == record_type)
                .count();
            rewrites.push(MigrationRewrite::TypeCount {
                record_type: record_type.clone(),
                expected: i64::try_from(expected).unwrap_or(i64::MAX),
            });
        }
        rewrites
    }
}

/// Rejects an operation that contradicts the schema it runs against. Disabling
/// `localized` strips overlay values, which is only safe when the schema has
/// already stopped localising that field.
#[cfg(test)]
fn check_operation(
    registry: &Registry,
    op: &MigrationOp,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    check_operation_in(registry, op, &[])
}

/// `siblings` are the other operations of the same migration. A rename may target a name that
/// a later operation of the migration renames on, as in `summary -> blurb -> excerpt`.
fn check_operation_in(
    registry: &Registry,
    op: &MigrationOp,
    siblings: &[MigrationOp],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let record_type = match op {
        MigrationOp::RenameField { record_type, .. }
        | MigrationOp::ConvertField { record_type, .. }
        | MigrationOp::ToggleLocalized { record_type, .. } => record_type,
    };
    let definition = registry
        .get_type(record_type)
        .ok_or_else(|| format!("migration targets unknown content type '{record_type}'"))?;
    // A migration runs against the schema as it is now, so the field it writes to or converts
    // must exist there. A misspelt name would otherwise match nothing and still be recorded.
    match op {
        MigrationOp::RenameField { from, to, .. } => {
            if from == to {
                return Err(
                    format!("rename of '{record_type}.{from}' to itself does nothing").into(),
                );
            }
            let renamed_on = siblings.iter().any(|other| {
                matches!(other, MigrationOp::RenameField { from: next, record_type: rt, .. }
                    if next == to && rt == record_type)
            });
            if !definition.fields.contains_key(to) && !renamed_on {
                return Err(format!(
                    "rename targets '{record_type}.{to}', which the schema does not define"
                )
                .into());
            }
            if definition.fields.contains_key(from) {
                return Err(format!(
                    "rename moves '{record_type}.{from}' away, but the schema still defines it; remove the field from the schema first"
                )
                .into());
            }
        }
        MigrationOp::ConvertField { field, .. } => {
            if !definition.fields.contains_key(field) {
                return Err(format!(
                    "convert targets '{record_type}.{field}', which the schema does not define"
                )
                .into());
            }
        }
        MigrationOp::ToggleLocalized { .. } => {}
    }
    if let MigrationOp::ToggleLocalized {
        prefer_locale: Some(locale),
        ..
    } = op
    {
        let known = registry
            .locales
            .as_ref()
            .is_some_and(|config| config.is_supported(locale));
        if !known {
            return Err(format!(
                "prefer_locale '{locale}' is not a supported locale; nothing was written"
            )
            .into());
        }
    }
    if let MigrationOp::ToggleLocalized {
        field, localized, ..
    } = op
    {
        let current = definition
            .fields
            .get(field)
            .ok_or_else(|| format!("'{record_type}' has no field '{field}' to toggle"))?;
        if current.is_localized() != *localized {
            return Err(format!(
                "toggle_localized {localized} for '{record_type}.{field}' refused: the schema says localized = {}; update the schema first",
                current.is_localized()
            )
            .into());
        }
    }
    Ok(())
}

/// Renames `from` to `to` inside one stored object. A record that already holds
/// `to` is refused: keeping one of the two values would silently drop the other.
fn rename_in_object(
    value: &mut Value,
    from: &str,
    to: &str,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let Some(obj) = value.as_object_mut() else {
        return Ok(false);
    };
    if !obj.contains_key(from) {
        return Ok(false);
    }
    if obj.contains_key(to) {
        return Err(format!(
            "rename_field '{from}' -> '{to}' refused: the target field already holds a value"
        )
        .into());
    }
    if let Some(moved) = obj.remove(from) {
        obj.insert(to.to_owned(), moved);
        return Ok(true);
    }
    Ok(false)
}

fn convert_in_object(
    value: &mut Value,
    field: &str,
    target: ConvertTarget,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let Some(obj) = value.as_object_mut() else {
        return Ok(false);
    };
    let Some(current) = obj.get(field) else {
        return Ok(false);
    };
    if current.is_null() {
        return Ok(false);
    }
    let converted = convert_value(current, target)
        .map_err(|msg| format!("cannot convert field '{field}': {msg}"))?;
    if converted == *current {
        return Ok(false);
    }
    obj.insert(field.to_owned(), converted);
    Ok(true)
}

fn convert_value(value: &Value, target: ConvertTarget) -> Result<Value, String> {
    match target {
        ConvertTarget::Text => match value {
            Value::String(_) => Ok(value.clone()),
            Value::Number(n) => Ok(Value::String(n.to_string())),
            Value::Bool(b) => Ok(Value::String(b.to_string())),
            other => Err(format!("unsupported value {other} for text conversion")),
        },
        ConvertTarget::Integer => match value {
            Value::Number(n) if n.is_i64() => Ok(value.clone()),
            // A fraction would be cut off, and a value past i64 would saturate: both are refused.
            Value::Number(n) => n
                .as_f64()
                .filter(|f| {
                    f.fract() == 0.0
                        && *f >= -9_223_372_036_854_775_808.0
                        && *f < 9_223_372_036_854_775_808.0
                })
                .map(|f| Value::from(f as i64))
                .ok_or_else(|| {
                    format!("number {n} is not a whole number within the integer range")
                }),
            Value::String(s) => s
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .map_err(|_| format!("'{s}' is not a valid integer")),
            other => Err(format!("unsupported value {other} for integer conversion")),
        },
        ConvertTarget::Number => match value {
            Value::Number(_) => Ok(value.clone()),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| format!("'{s}' is not a valid number")),
            other => Err(format!("unsupported value {other} for number conversion")),
        },
        ConvertTarget::Boolean => match value {
            Value::Bool(_) => Ok(value.clone()),
            Value::Number(n) if n.as_i64() == Some(1) => Ok(Value::Bool(true)),
            Value::Number(n) if n.as_i64() == Some(0) => Ok(Value::Bool(false)),
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Ok(Value::Bool(true)),
                "false" | "0" | "no" => Ok(Value::Bool(false)),
                _ => Err(format!("'{s}' is not a valid boolean")),
            },
            other => Err(format!("unsupported value {other} for boolean conversion")),
        },
        ConvertTarget::StringList => match value {
            Value::Array(_) => Ok(value.clone()),
            Value::String(s) => Ok(Value::Array(vec![Value::String(s.clone())])),
            other => Err(format!(
                "unsupported value {other} for string_list conversion"
            )),
        },
        ConvertTarget::SingleString => match value {
            Value::String(_) => Ok(value.clone()),
            Value::Array(items) if items.len() == 1 => items[0]
                .as_str()
                .map(|s| Value::String(s.to_owned()))
                .ok_or_else(|| "array item is not a string".to_owned()),
            other => Err(format!(
                "unsupported value {other} for single_string conversion"
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use application::ContentService;
    use serde_json::json;
    use std::sync::Arc;
    use storage::sqlite::SqliteRepository;

    /// Two operations in one migration: the second renames the field the first produced. Both
    /// run against one staged state and commit together, and a rerun skips the migration.
    #[test]
    fn integer_conversion_refuses_fractions_and_values_past_i64() {
        assert!(convert_value(&json!(1.5), ConvertTarget::Integer).is_err());
        assert!(convert_value(&json!(1e30), ConvertTarget::Integer).is_err());
        assert!(convert_value(&json!(u64::MAX), ConvertTarget::Integer).is_err());
        assert_eq!(
            convert_value(&json!(3.0), ConvertTarget::Integer).unwrap(),
            json!(3)
        );
        assert_eq!(
            convert_value(&json!(-7), ConvertTarget::Integer).unwrap(),
            json!(-7)
        );
    }

    #[tokio::test]
    async fn chained_operations_in_one_migration_see_each_other_and_commit_together() {
        let v1_yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
      summary: {type: text, localized: true}
"#;
        let v2_yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
      excerpt: {type: text, localized: true}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let reg_v1 = Arc::new(Registry::from_yaml(v1_yaml).unwrap());
        schema_change::check(repo.as_ref(), &reg_v1, v1_yaml, false)
            .await
            .unwrap();
        let service = ContentService::new(reg_v1, Arc::clone(&repo));
        let record = service
            .create_draft(
                "articles",
                json!({"title": "Hello", "summary": "Old summary"}),
            )
            .await
            .unwrap();
        assert!(service.publish(&record.id).await.unwrap());
        service
            .save_translation(
                &record.id,
                "pl",
                json!({"title": "Cześć", "summary": "Stary"}),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&record.id, "pl").await.unwrap());

        let dir =
            std::env::temp_dir().join(format!("seder-migrate-chain-rerun-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_chain.yaml"),
            r#"
description: summary -> blurb -> excerpt in one migration
operations:
  - op: rename_field
    record_type: articles
    from: summary
    to: blurb
  - op: rename_field
    record_type: articles
    from: blurb
    to: excerpt
"#,
        )
        .unwrap();
        let reg_v2 = Registry::from_yaml(v2_yaml).unwrap();
        let loaded = load_migrations(&dir).unwrap();
        let first = run_migrations(repo.as_ref(), &loaded, &reg_v2, v2_yaml, false)
            .await
            .unwrap();
        let second = run_migrations(repo.as_ref(), &loaded, &reg_v2, v2_yaml, false)
            .await
            .unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(first.applied_ids, vec!["0001_chain.yaml".to_string()]);
        assert!(
            second.applied_ids.is_empty(),
            "a rerun must skip the applied migration"
        );

        let stored = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(stored.data["excerpt"], "Old summary");
        assert!(stored.data.get("summary").is_none());
        assert!(stored.data.get("blurb").is_none());
        let published = repo.read_published(&record.id).await.unwrap().unwrap();
        assert_eq!(published.data["excerpt"], "Old summary");
        let translation = repo
            .list_translations(&record.id)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.locale == "pl")
            .unwrap();
        assert_eq!(translation.data["excerpt"], "Stary");
        assert!(translation.data.get("summary").is_none());
    }

    /// A dry run applies the same chain as a real run, so a conflict that appears only in a later
    /// operation of the migration is reported by the dry run too.
    #[tokio::test]
    async fn dry_run_reports_a_conflict_that_appears_later_in_the_chain() {
        let v1_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      headline: {type: text}
"#;
        let v2_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      subtitle: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let reg_v1 = Arc::new(Registry::from_yaml(v1_yaml).unwrap());
        schema_change::check(repo.as_ref(), &reg_v1, v1_yaml, false)
            .await
            .unwrap();
        let service = ContentService::new(reg_v1, Arc::clone(&repo));
        service
            .create_draft("articles", json!({"title": "Hello", "headline": "Lead"}))
            .await
            .unwrap();

        let dir = std::env::temp_dir().join(format!("seder-migrate-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_chain.yaml"),
            "description: headline to subtitle, then subtitle onto title\noperations:\n  - op: rename_field\n    record_type: articles\n    from: headline\n    to: subtitle\n  - op: rename_field\n    record_type: articles\n    from: subtitle\n    to: title\n",
        )
        .unwrap();
        let migrations = load_migrations(&dir).unwrap();
        let registry_v2 = Registry::from_yaml(v2_yaml).unwrap();

        assert!(
            run_migrations(repo.as_ref(), &migrations, &registry_v2, v2_yaml, true)
                .await
                .is_err(),
            "the dry run missed the conflict"
        );
        assert!(
            run_migrations(repo.as_ref(), &migrations, &registry_v2, v2_yaml, false)
                .await
                .is_err(),
            "the real run must refuse the same chain"
        );
    }

    /// Staging reads every record of the type, not just the first page of it.
    #[tokio::test]
    async fn migration_commit_refuses_a_publish_or_a_create_since_the_read() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let service = ContentService::new(registry, Arc::clone(&repo));
        let record = service
            .create_draft("articles", json!({"title": "Old"}))
            .await
            .unwrap();
        assert!(service.publish(&record.id).await.unwrap());
        let draft = repo.read(&record.id).await.unwrap().unwrap();
        let live = repo.read_published(&record.id).await.unwrap().unwrap();
        let count = repo.list("articles", 100, 0).await.unwrap().len() as i64;
        let applied = |id: &str| AppliedMigration {
            id: id.to_string(),
            checksum: "checksum".to_string(),
            applied_at: "0".to_string(),
        };
        let rewrite = |expected_published| MigrationRewrite::Record {
            id: record.id.clone(),
            expected_revision: draft.revision,
            expected_published,
            draft: json!({"title": "New"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
        };

        // Unpublished between the read and the commit: refused, nothing recorded.
        service.unpublish(&record.id).await.unwrap();
        let refused = repo
            .apply_migration(&applied("0001_a.yaml"), &[rewrite(Some(live.revision))])
            .await
            .unwrap();
        assert!(
            !refused,
            "an unpublish since the read must refuse the migration"
        );
        assert!(repo.list_applied_migrations().await.unwrap().is_empty());
        assert_eq!(
            repo.read(&record.id).await.unwrap().unwrap().data["title"],
            "Old"
        );

        // A record created since the read: the type count no longer matches.
        service
            .create_draft("articles", json!({"title": "Late"}))
            .await
            .unwrap();
        let refused = repo
            .apply_migration(
                &applied("0002_b.yaml"),
                &[MigrationRewrite::TypeCount {
                    record_type: "articles".to_string(),
                    expected: count,
                }],
            )
            .await
            .unwrap();
        assert!(
            !refused,
            "a create since the read must refuse the migration"
        );

        // With the state as read, the same commit goes through.
        let current = repo.list("articles", 100, 0).await.unwrap().len() as i64;
        let now = repo.read(&record.id).await.unwrap().unwrap();
        let accepted = repo
            .apply_migration(
                &applied("0003_c.yaml"),
                &[
                    MigrationRewrite::TypeCount {
                        record_type: "articles".to_string(),
                        expected: current,
                    },
                    MigrationRewrite::Record {
                        id: record.id.clone(),
                        expected_revision: now.revision,
                        expected_published: None,
                        draft: json!({"title": "New"}),
                        published: None,
                        draft_references: Vec::new(),
                        published_references: Vec::new(),
                    },
                ],
            )
            .await
            .unwrap();
        assert!(accepted);
    }

    #[tokio::test]
    async fn migration_reaches_trashed_and_scheduled_records() {
        let v1_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      summary: {type: text}
"#;
        let v2_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      excerpt: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let reg_v1 = Arc::new(Registry::from_yaml(v1_yaml).unwrap());
        schema_change::check(repo.as_ref(), &reg_v1, v1_yaml, false)
            .await
            .unwrap();
        let service_v1 = ContentService::new(reg_v1, Arc::clone(&repo));

        let scheduled = service_v1
            .create_draft("articles", json!({"title": "Later", "summary": "Old"}))
            .await
            .unwrap();
        let now = application::publication_clock().unwrap();
        service_v1
            .change_schedule(
                &scheduled.id,
                application::ScheduleChange {
                    version: 0,
                    revision: scheduled.revision,
                    publish_at: Some(now + 3600),
                    unpublish_at: None,
                },
                now,
            )
            .await
            .unwrap();
        let trashed = service_v1
            .create_draft("articles", json!({"title": "Gone", "summary": "Kept"}))
            .await
            .unwrap();
        service_v1.delete_draft(&trashed.id).await.unwrap();

        let dir = std::env::temp_dir().join(format!("seder-migrate-scope-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_rename.yaml"),
            "description: summary -> excerpt\noperations:\n  - op: rename_field\n    record_type: articles\n    from: summary\n    to: excerpt\n",
        )
        .unwrap();
        let reg_v2 = Arc::new(Registry::from_yaml(v2_yaml).unwrap());
        let migrations = load_migrations(&dir).unwrap();
        run_migrations(repo.as_ref(), &migrations, &reg_v2, v2_yaml, false)
            .await
            .unwrap();
        let _ = fs::remove_dir_all(&dir);

        let service = ContentService::new(reg_v2, Arc::clone(&repo));
        let trashed_now = repo.read_trashed(&trashed.id).await.unwrap().unwrap();
        assert_eq!(
            trashed_now.record.data["excerpt"], "Kept",
            "the trashed record is migrated"
        );
        service.restore_record(&trashed.id).await.unwrap();
        let restored = repo.read(&trashed.id).await.unwrap().unwrap();
        assert_eq!(
            restored.data["excerpt"], "Kept",
            "restore brings back the migrated data"
        );
        assert!(restored.data.get("summary").is_none());

        service.apply_due_schedules(now + 7200).await.unwrap();
        let live = repo.read_published(&scheduled.id).await.unwrap().unwrap();
        assert_eq!(
            live.data["excerpt"], "Old",
            "the due publish publishes the migrated draft, not the old one"
        );
    }

    #[tokio::test]
    async fn migration_rewrites_every_record_past_the_first_page() {
        let v1_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      headline: {type: text}
"#;
        let v2_yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      subtitle: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let reg_v1 = Arc::new(Registry::from_yaml(v1_yaml).unwrap());
        schema_change::check(repo.as_ref(), &reg_v1, v1_yaml, false)
            .await
            .unwrap();
        let service = ContentService::new(reg_v1, Arc::clone(&repo));
        let total = STAGE_PAGE + 200;
        for index in 0..total {
            service
                .create_draft(
                    "articles",
                    json!({"title": format!("Article {index}"), "headline": format!("H{index}")}),
                )
                .await
                .unwrap();
        }

        let dir = std::env::temp_dir().join(format!("seder-migrate-pages-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_headline_to_subtitle.yaml"),
            "description: Rename headline to subtitle\noperations:\n  - op: rename_field\n    record_type: articles\n    from: headline\n    to: subtitle\n",
        )
        .unwrap();
        let migrations = load_migrations(&dir).unwrap();
        let registry_v2 = Registry::from_yaml(v2_yaml).unwrap();
        let summary = run_migrations(repo.as_ref(), &migrations, &registry_v2, v2_yaml, false)
            .await
            .unwrap();
        assert_eq!(
            summary.records_updated, total,
            "records past the first page were skipped"
        );
        assert!(
            schema_change::check(repo.as_ref(), &Arc::new(registry_v2), v2_yaml, true)
                .await
                .is_ok()
        );
    }

    /// A migration whose result does not match the unchanged schema is refused before anything is
    /// recorded as applied. The startup check does not read the stored data, so only this does.
    #[tokio::test]
    async fn migration_that_leaves_invalid_data_is_refused_and_not_recorded() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      views: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        schema_change::check(repo.as_ref(), &registry, yaml, false)
            .await
            .unwrap();
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&repo));
        let record = service
            .create_draft("articles", json!({"title": "Hello", "views": "42"}))
            .await
            .unwrap();

        let dir =
            std::env::temp_dir().join(format!("seder-migrate-invalid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_views_to_integer.yaml"),
            "description: Convert views to integer\noperations:\n  - op: convert_field\n    record_type: articles\n    field: views\n    to: integer\n",
        )
        .unwrap();
        let migrations = load_migrations(&dir).unwrap();

        let error = run_migrations(repo.as_ref(), &migrations, &registry, yaml, false)
            .await
            .expect_err("a text field converted to integer must be refused");
        assert!(
            error.to_string().contains("would leave invalid data"),
            "{error}"
        );
        assert!(
            repo.list_applied_migrations().await.unwrap().is_empty(),
            "a refused migration was recorded as applied"
        );
        let stored = service.preview(&record.id).await.unwrap().unwrap();
        assert_eq!(
            stored.data["views"],
            json!("42"),
            "data changed by a refused migration"
        );
    }

    #[tokio::test]
    async fn migrations_rename_convert_toggle_localized_and_pass_startup_check() {
        let v1_yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
      summary: {type: text, localized: true}
      views: {type: text}
      subtitle: {type: text, localized: true}
"#;
        let v2_yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
      excerpt: {type: text, localized: true}
      views: {type: integer}
      subtitle: {type: text}
"#;
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let reg_v1 = Arc::new(Registry::from_yaml(v1_yaml).unwrap());
        schema_change::check(repo.as_ref(), &reg_v1, v1_yaml, false)
            .await
            .unwrap();

        let service = ContentService::new(reg_v1, Arc::clone(&repo));
        let record = service
            .create_draft(
                "articles",
                json!({"title": "Hello", "summary": "Old summary", "views": "42", "subtitle": "Sub EN"}),
            )
            .await
            .unwrap();
        assert!(service.publish(&record.id).await.unwrap());
        service
            .save_translation(
                &record.id,
                "pl",
                json!({"title": "Cześć", "summary": "Stary skrót", "subtitle": "Sub PL"}),
            )
            .await
            .unwrap();
        assert!(service.publish_translation(&record.id, "pl").await.unwrap());

        let reg_v2 = Registry::from_yaml(v2_yaml).unwrap();
        // Before migration, startup check refuses because `views` is string `"42"` instead of integer.
        assert!(schema_change::check(repo.as_ref(), &reg_v2, v2_yaml, true)
            .await
            .is_err());

        let dir = std::env::temp_dir().join(format!("seder-migrate-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("0001_evolve_articles.yaml"),
            r#"
description: Rename summary -> excerpt, convert views -> integer, unlocalise subtitle
operations:
  - op: rename_field
    record_type: articles
    from: summary
    to: excerpt
  - op: convert_field
    record_type: articles
    field: views
    to: integer
  - op: toggle_localized
    record_type: articles
    field: subtitle
    localized: false
"#,
        )
        .unwrap();

        let migrations = load_migrations(&dir).unwrap();
        // Dry run reports changes without mutating storage.
        let dry = run_migrations(repo.as_ref(), &migrations, &reg_v2, v2_yaml, true)
            .await
            .unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.applied_ids, vec!["0001_evolve_articles.yaml"]);
        assert!(repo.list_applied_migrations().await.unwrap().is_empty());

        // Real run applies migration, records it, and passes ADR 0055 startup check.
        let applied = run_migrations(repo.as_ref(), &migrations, &reg_v2, v2_yaml, false)
            .await
            .unwrap();
        assert_eq!(applied.applied_ids, vec!["0001_evolve_articles.yaml"]);
        assert_eq!(repo.list_applied_migrations().await.unwrap().len(), 1);

        // Verify migrated draft, published snapshot, and translation overlay.
        let draft = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(draft.data["excerpt"], "Old summary");
        assert!(draft.data.get("summary").is_none());
        assert_eq!(draft.data["views"], 42);
        let published = repo.read_published(&record.id).await.unwrap().unwrap();
        assert_eq!(published.data["excerpt"], "Old summary");
        assert_eq!(published.data["views"], 42);

        let pl = repo
            .get_translation(&record.id, "pl")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pl.data["excerpt"], "Stary skrót");
        assert!(pl.data.get("summary").is_none());
        assert!(pl.data.get("subtitle").is_none());
        assert!(pl
            .published_data
            .as_ref()
            .unwrap()
            .get("subtitle")
            .is_none());

        // Startup check with `accept_change = false` now passes cleanly (unchanged checkpoint)!
        assert!(schema_change::check(repo.as_ref(), &reg_v2, v2_yaml, false)
            .await
            .is_ok());

        // Re-running skips already-applied migration.
        let rerun = run_migrations(repo.as_ref(), &migrations, &reg_v2, v2_yaml, false)
            .await
            .unwrap();
        assert!(rerun.applied_ids.is_empty());
        assert_eq!(rerun.skipped_ids, vec!["0001_evolve_articles.yaml"]);

        // Editing an already-applied migration file fails loudly on checksum mismatch.
        fs::write(
            dir.join("0001_evolve_articles.yaml"),
            "description: tampered\noperations: []\n",
        )
        .unwrap();
        let tampered = load_migrations(&dir).unwrap();
        assert!(
            run_migrations(repo.as_ref(), &tampered, &reg_v2, v2_yaml, false)
                .await
                .is_err()
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod rename_guard_tests {
    use super::rename_in_object;
    use serde_json::json;

    #[test]
    fn rename_onto_existing_field_is_refused_and_keeps_both_values() {
        let mut value = json!({"old": "a", "new": "b"});
        assert!(rename_in_object(&mut value, "old", "new").is_err());
        assert_eq!(value, json!({"old": "a", "new": "b"}));
    }

    #[test]
    fn rename_moves_a_value_when_the_target_is_free() {
        let mut value = json!({"old": "a"});
        assert!(rename_in_object(&mut value, "old", "new").unwrap());
        assert_eq!(value, json!({"new": "a"}));
    }
}

#[cfg(test)]
mod toggle_guard_tests {
    use super::{check_operation, MigrationOp};
    use schema::Registry;

    #[test]
    fn disabling_localisation_is_refused_while_the_schema_still_localises() {
        let registry = Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, localized: true}
"#,
        )
        .unwrap();
        let disable = MigrationOp::ToggleLocalized {
            record_type: "articles".into(),
            field: "title".into(),
            localized: false,
            prefer_locale: None,
        };
        assert!(check_operation(&registry, &disable).is_err());
        let enable = MigrationOp::ToggleLocalized {
            record_type: "articles".into(),
            field: "title".into(),
            localized: true,
            prefer_locale: None,
        };
        assert!(check_operation(&registry, &enable).is_ok());
    }

    #[test]
    fn operations_naming_unknown_fields_or_locales_are_refused() {
        let registry = Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      headline: {type: text}
      price: {type: text}
"#,
        )
        .unwrap();
        let rename = |from: &str, to: &str| MigrationOp::RenameField {
            record_type: "articles".into(),
            from: from.into(),
            to: to.into(),
        };
        // The schema already has `headline`; a rename from `title` to it is valid.
        assert!(check_operation(&registry, &rename("title", "headline")).is_ok());
        // A misspelt target matches nothing and must not be recorded as applied.
        assert!(check_operation(&registry, &rename("title", "headlnie")).is_err());
        // The source still defined by the schema would lose its data.
        assert!(check_operation(&registry, &rename("price", "headline")).is_err());
        assert!(check_operation(&registry, &rename("title", "title")).is_err());

        let convert = |field: &str| MigrationOp::ConvertField {
            record_type: "articles".into(),
            field: field.into(),
            to: super::ConvertTarget::Integer,
        };
        assert!(check_operation(&registry, &convert("price")).is_ok());
        assert!(check_operation(&registry, &convert("pirce")).is_err());

        let locale = |prefer: &str| MigrationOp::ToggleLocalized {
            record_type: "articles".into(),
            field: "headline".into(),
            localized: false,
            prefer_locale: Some(prefer.into()),
        };
        assert!(check_operation(&registry, &locale("pl")).is_ok());
        assert!(check_operation(&registry, &locale("de")).is_err());
    }
}
