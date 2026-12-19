//! Ordered YAML schema data migrations (ADR 0016) layered on top of ADR 0055 checks.

use crate::schema_change;
use application::publication_clock;
use schema::Registry;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use storage::{AppliedMigration, Repository};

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
        let raw = fs::read_to_string(&path)?;
        let checksum = hex_sha256(raw.as_bytes());
        let spec: MigrationFile = serde_yaml::from_str(&raw)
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
            check_operation(registry, op)?;
        }
    }

    for migration in pending {
        for op in &migration.spec.operations {
            let (rec_count, trans_count) = apply_operation(repository, op, dry_run).await?;
            summary.records_updated += rec_count;
            summary.translations_updated += trans_count;
        }
        if !dry_run {
            let now = publication_clock()?.to_string();
            repository
                .record_migration(&AppliedMigration {
                    id: migration.id.clone(),
                    checksum: migration.checksum.clone(),
                    applied_at: now,
                })
                .await?;
        }
        summary.applied_ids.push(migration.id.clone());
    }

    if !dry_run {
        // Confirm the migrated store now passes ADR 0055's startup check and update checkpoint.
        schema_change::check(repository, registry, schema_yaml, true).await?;
    }

    Ok(summary)
}

async fn apply_operation(
    repository: &dyn Repository,
    op: &MigrationOp,
    dry_run: bool,
) -> Result<(usize, usize), Box<dyn Error + Send + Sync>> {
    let record_type = match op {
        MigrationOp::RenameField { record_type, .. }
        | MigrationOp::ConvertField { record_type, .. }
        | MigrationOp::ToggleLocalized { record_type, .. } => record_type.as_str(),
    };

    let mut records_updated = 0usize;
    let mut translations_updated = 0usize;
    let records = repository.list(record_type, 100_000, 0).await?;

    for record in records {
        let mut draft = record.data.clone();
        let published_record = repository.read_published(&record.id).await?;
        let mut published = published_record.map(|r| r.data);
        let translations = repository.list_translations(&record.id).await?;

        let mut record_changed = false;
        // Each translation rewrite bumps the record revision (see storage), so the record
        // rewrite below must expect the revision those rewrites left behind.
        let mut translation_bumps: i64 = 0;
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
                        if !dry_run {
                            let written = repository
                                .rewrite_translation_snapshots(
                                    &record.id,
                                    &translation.locale,
                                    translation.revision,
                                    &t_draft,
                                    t_pub.as_ref(),
                                )
                                .await?;
                            if !written {
                                return Err(changed_during_migration(&record.id).into());
                            }
                            translation_bumps += 1;
                        }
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
                        if !dry_run {
                            let written = repository
                                .rewrite_translation_snapshots(
                                    &record.id,
                                    &translation.locale,
                                    translation.revision,
                                    &t_draft,
                                    t_pub.as_ref(),
                                )
                                .await?;
                            if !written {
                                return Err(changed_during_migration(&record.id).into());
                            }
                            translation_bumps += 1;
                        }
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
                            if !dry_run {
                                let written = repository
                                    .rewrite_translation_snapshots(
                                        &record.id,
                                        &translation.locale,
                                        translation.revision,
                                        &t_draft,
                                        t_pub.as_ref(),
                                    )
                                    .await?;
                                if !written {
                                    return Err(changed_during_migration(&record.id).into());
                                }
                                translation_bumps += 1;
                            }
                        }
                    }
                }
                // Enabling `localized: true`: base document already holds the default-locale value
                // (ADR 0013), and existing overlays inherit cleanly until overridden.
            }
        }

        if record_changed {
            records_updated += 1;
            if !dry_run {
                let written = repository
                    .rewrite_record_snapshots(
                        &record.id,
                        record.revision + translation_bumps,
                        &draft,
                        published.as_ref(),
                    )
                    .await?;
                if !written {
                    return Err(changed_during_migration(&record.id).into());
                }
            }
        }
    }

    Ok((records_updated, translations_updated))
}

fn changed_during_migration(id: &str) -> String {
    format!("record '{id}' changed while the migration ran; nothing was written for it, rerun the migration")
}

/// Rejects an operation that contradicts the schema it runs against. Disabling
/// `localized` strips overlay values, which is only safe when the schema has
/// already stopped localising that field.
fn check_operation(
    registry: &Registry,
    op: &MigrationOp,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let record_type = match op {
        MigrationOp::RenameField { record_type, .. }
        | MigrationOp::ConvertField { record_type, .. }
        | MigrationOp::ToggleLocalized { record_type, .. } => record_type,
    };
    let definition = registry
        .get_type(record_type)
        .ok_or_else(|| format!("migration targets unknown content type '{record_type}'"))?;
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
            Value::Number(n) => n
                .as_f64()
                .map(|f| Value::from(f as i64))
                .ok_or_else(|| format!("number {n} is not representable as integer")),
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

        let service = ContentService::new(reg_v1, repo.clone());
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
}
