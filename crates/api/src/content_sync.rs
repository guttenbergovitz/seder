//! Canonical Git-friendly content export/import (`seder content export|import`),
//! frugal flat-file boot (`CONTENT_DIR`), and optional one-way post-publish Git
//! mirror (`GIT_MIRROR_DIR`) (ADR 0081 Pillar 2, `seder-aze.63`).

use application::ContentService;
use schema::{localisation::LocalisationMode, Field, Registry, MEDIA_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};
use tokio::sync::mpsc;

/// Version 2 adds `published_data`: the live snapshot when it differs from the draft `data`.
/// Version 1 files hold one `data` value and still import.
const FILE_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Yaml,
    Json,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalRecordFile {
    #[serde(default = "default_version")]
    pub version: u32,
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default)]
    pub published: bool,
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_data: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, CanonicalTranslation>,
}

/// Every live record of a type, read in pages. An export must not stop at a fixed
/// count: a type past that count would otherwise be exported partially.
async fn all_of_type(
    service: &ContentService,
    record_type: &str,
) -> Result<Vec<storage::Record>, Box<dyn Error + Send + Sync>> {
    service
        .all_draft_records(record_type)
        .await
        .map_err(Into::into)
}

fn default_version() -> u32 {
    FILE_VERSION
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalTranslation {
    #[serde(default)]
    pub published: bool,
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_data: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSummary {
    pub files_written: usize,
    pub markdown_written: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportSummary {
    pub records_imported: usize,
    pub records_published: usize,
    pub translations_imported: usize,
    /// Live records absent from the bundle that `--prune` moved to the trash.
    pub records_pruned: usize,
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn run_cli(
    service: &ContentService,
    registry: &Registry,
    args: &[String],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    match args.get(2).map(String::as_str) {
        Some("export") => {
            let mut dir = PathBuf::from("./content");
            let mut format = ExportFormat::Yaml;
            let mut published_only = false;
            let mut with_markdown = false;
            let mut idx = 3;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--dir" | "-d" => {
                        idx += 1;
                        let value = args.get(idx).ok_or("missing path after --dir")?;
                        dir = PathBuf::from(value);
                    }
                    "--format" | "-f" => {
                        idx += 1;
                        let value = args
                            .get(idx)
                            .ok_or("missing value after --format (expected 'yaml' or 'json')")?;
                        format = match value.trim().to_ascii_lowercase().as_str() {
                            "yaml" | "yml" => ExportFormat::Yaml,
                            "json" => ExportFormat::Json,
                            other => {
                                return Err(format!(
                                    "unsupported format '{other}' (expected 'yaml' or 'json')"
                                )
                                .into())
                            }
                        };
                    }
                    "--published-only" => published_only = true,
                    "--with-markdown" => with_markdown = true,
                    other => {
                        return Err(
                            format!("unknown option for `seder content export`: {other}").into(),
                        );
                    }
                }
                idx += 1;
            }
            let summary =
                export_dir(service, registry, &dir, format, published_only, with_markdown).await?;
            if !published_only
                && registry.all_types().any(|(_, def)| {
                    def.permissions
                        .as_ref()
                        .is_some_and(|p| !p.hidden_from_public.is_empty())
                })
            {
                eprintln!(
                    "Note: full export includes unpublished drafts and hidden_from_public fields (written with mode 0600 on Unix); pass --published-only for public-only snapshots."
                );
            }
            println!(
                "Exported {} canonical content file(s){} into '{}'.",
                summary.files_written,
                if summary.markdown_written > 0 {
                    format!(" and {} Markdown view(s)", summary.markdown_written)
                } else {
                    String::new()
                },
                dir.display()
            );
            Ok(())
        }
        Some("import") => {
            let mut dir = PathBuf::from("./content");
            let mut dry_run = false;
            let mut prune = false;
            let mut idx = 3;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--dir" | "-d" => {
                        idx += 1;
                        let value = args.get(idx).ok_or("missing path after --dir")?;
                        dir = PathBuf::from(value);
                    }
                    "--dry-run" => dry_run = true,
                    "--prune" => prune = true,
                    other if !other.starts_with('-') => {
                        dir = PathBuf::from(other);
                    }
                    other => {
                        return Err(
                            format!("unknown option for `seder content import`: {other}").into(),
                        );
                    }
                }
                idx += 1;
            }
            let summary = import_dir_with(service, registry, &dir, dry_run, prune).await?;
            let pruned = if prune {
                format!(", {} record(s) moved to trash", summary.records_pruned)
            } else {
                String::new()
            };
            if dry_run {
                println!(
                    "Dry run OK: would import {} record(s) ({} published) and {} translation(s) from '{}'{pruned}.",
                    summary.records_imported,
                    summary.records_published,
                    summary.translations_imported,
                    dir.display()
                );
            } else {
                println!(
                    "Imported {} record(s) ({} published) and {} translation(s) from '{}'{pruned}.",
                    summary.records_imported,
                    summary.records_published,
                    summary.translations_imported,
                    dir.display()
                );
            }
            Ok(())
        }
        _ => Err(
            "usage:\n  seder content export [--dir ./content] [--format yaml|json] [--published-only] [--with-markdown]\n  seder content import [--dir ./content] [--dry-run] [--prune]"
                .into(),
        ),
    }
}

/// Recursively sorts every JSON object key so YAML/JSON exports are
/// byte-for-byte deterministic for clean Git diffs.
pub fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted: Vec<(&String, &Value)> = map.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k.clone(), canonicalize_json(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

fn safe_stem(record_id: &str, data: &Value) -> String {
    if let Some(slug) = data
        .get("slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clean: String = slug
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(80)
            .collect();
        if !clean.is_empty() {
            return clean;
        }
    }
    record_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

fn atomic_write(
    path: &Path,
    content: &str,
    restrict_owner_only: bool,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes)
        .map_err(|error| format!("failed to generate temporary filename: {error}"))?;
    let mut suffix = String::with_capacity(16);
    for byte in rand_bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut suffix, "{byte:02x}");
    }
    let tmp = parent.join(format!(".content-sync-{}-{suffix}.tmp", std::process::id()));
    let res = (|| -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        if restrict_owner_only {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(not(unix))]
        let _ = restrict_owner_only;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Returns `true` only when `path` is a canonical Seder export or rendered Markdown view for
/// `record_type`, so stale cleanup never deletes unrelated operator files (such as `README.md`).
fn is_seder_export_file(path: &Path, record_type: &str) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    match ext.to_ascii_lowercase().as_str() {
        "yaml" | "yml" => schema::parse_yaml::<CanonicalRecordFile>(&text)
            .is_ok_and(|parsed| parsed.record_type == record_type),
        "json" => serde_json::from_str::<CanonicalRecordFile>(&text)
            .is_ok_and(|parsed| parsed.record_type == record_type),
        "md" => {
            let Some(rest) = text.strip_prefix("---\n") else {
                return false;
            };
            let Some((frontmatter, _)) = rest.split_once("\n---\n") else {
                return false;
            };
            frontmatter
                .lines()
                .any(|line| line.trim() == format!("type: {record_type}"))
                && frontmatter
                    .lines()
                    .any(|line| line.trim_start().starts_with("id:"))
        }
        _ => false,
    }
}

/// Refuses any symlink that resolves outside `root_canon` (ADR 0093 / `seder-9nx.9`).
fn ensure_no_escaping_symlink(
    root_canon: &Path,
    candidate: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let Ok(meta) = fs::symlink_metadata(candidate) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        let resolved = fs::canonicalize(candidate).map_err(|error| {
            format!(
                "refused broken or escaping symlink '{}': {error}",
                candidate.display()
            )
        })?;
        if !resolved.starts_with(root_canon) {
            return Err(format!(
                "refused symlink '{}' escaping root '{}'",
                candidate.display(),
                root_canon.display()
            )
            .into());
        }
    }
    Ok(())
}

/// Exports all non-media content types into deterministic files under `dir`.
/// Prevents filename collisions across locales/records, removes stale files from
/// previous exports, and refuses symlinks escaping `dir`.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn export_dir(
    service: &ContentService,
    registry: &Registry,
    dir: &Path,
    format: ExportFormat,
    published_only: bool,
    with_markdown: bool,
) -> Result<ExportSummary, Box<dyn Error + Send + Sync>> {
    fs::create_dir_all(dir)?;
    let root_canon = fs::canonicalize(dir)?;
    ensure_no_escaping_symlink(&root_canon, dir)?;

    let mut files_written = 0;
    let mut markdown_written = 0;
    let mut written_paths: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();

    let mut types: Vec<&str> = registry
        .all_types()
        .map(|(k, _)| k)
        .filter(|k| *k != MEDIA_TYPE)
        .collect();
    types.sort_unstable();

    for record_type in &types {
        let type_dir = dir.join(record_type);
        ensure_no_escaping_symlink(&root_canon, &type_dir)?;

        let mut records = all_of_type(service, record_type).await?;
        records.sort_by(|a, b| a.id.cmp(&b.id));

        // First collect exportable items for this type so we can detect stem collisions upfront.
        #[expect(
            clippy::items_after_statements,
            reason = "declared next to its only use"
        )]
        struct PreparedExport {
            id: String,
            locale: Option<String>,
            base_stem: String,
            file: CanonicalRecordFile,
            public_view: Option<application::ResolvedRecord>,
        }
        let mut prepared: Vec<PreparedExport> = Vec::new();
        let mut stem_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();

        for record in records {
            let public_view = service
                .public_record_view_localized(&record.id, None)
                .await?;
            let is_published = public_view.is_some();
            if published_only && !is_published {
                continue;
            }
            // Operator exports keep the draft and the live snapshot apart; a published-only
            // export is public output and carries only the snapshot.
            let snapshot = if published_only {
                None
            } else {
                service.public_record(&record.id).await?
            };
            let effective_data = if published_only {
                public_view
                    .as_ref()
                    .map_or(&record.data, |view| &view.record.data)
            } else {
                &record.data
            };

            let mut translations = BTreeMap::new();
            for tr in service.list_translations(&record.id).await? {
                let tr_published = tr.published_data.is_some();
                if published_only && !tr_published {
                    continue;
                }
                let tr_data = if published_only {
                    tr.published_data.as_ref().unwrap_or(&tr.data)
                } else {
                    &tr.data
                };
                // A published-only export is public output: drop the fields the type keeps
                // from anonymous readers, as the public API does.
                let mut tr_data = tr_data.clone();
                if published_only {
                    let hidden = registry
                        .get_type(&record.record_type)
                        .and_then(|definition| definition.permissions.as_ref())
                        .map_or(&[][..], |permissions| {
                            permissions.hidden_from_public.as_slice()
                        });
                    if let Value::Object(map) = &mut tr_data {
                        for field in hidden {
                            map.remove(field);
                        }
                    }
                }
                let published_data = if published_only {
                    None
                } else {
                    tr.published_data
                        .as_ref()
                        .map(canonicalize_json)
                        .filter(|snapshot| *snapshot != canonicalize_json(&tr.data))
                };
                translations.insert(
                    tr.locale,
                    CanonicalTranslation {
                        published: tr_published,
                        data: canonicalize_json(&tr_data),
                        published_data,
                    },
                );
            }

            let published_data = snapshot
                .as_ref()
                .filter(|_| is_published)
                .map(|record| canonicalize_json(&record.data))
                .filter(|snapshot| *snapshot != canonicalize_json(&record.data));
            let base_stem = safe_stem(&record.id, effective_data);
            *stem_counts.entry(base_stem.clone()).or_default() += 1;
            let file = CanonicalRecordFile {
                version: FILE_VERSION,
                id: record.id.clone(),
                record_type: record.record_type.clone(),
                locale: record.locale.clone(),
                published: is_published,
                data: canonicalize_json(effective_data),
                published_data,
                translations,
            };
            prepared.push(PreparedExport {
                id: record.id,
                locale: record.locale,
                base_stem,
                file,
                public_view,
            });
        }

        let ext = match format {
            ExportFormat::Yaml => "yaml",
            ExportFormat::Json => "json",
        };
        let mut used_stems: std::collections::HashSet<String> = std::collections::HashSet::new();
        for item in prepared {
            let collides = stem_counts.get(&item.base_stem).copied().unwrap_or(0) > 1;
            let stem = if !collides && used_stems.insert(item.base_stem.clone()) {
                item.base_stem
            } else {
                let with_locale = item.locale.as_deref().and_then(|loc| {
                    let clean: String = loc
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        .collect();
                    (!clean.is_empty()).then(|| format!("{}--{clean}", item.base_stem))
                });
                match with_locale {
                    Some(candidate) if used_stems.insert(candidate.clone()) => candidate,
                    _ => {
                        let clean_id: String = item
                            .id
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                            .collect();
                        let fallback = format!("{}--{clean_id}", item.base_stem);
                        used_stems.insert(fallback.clone());
                        fallback
                    }
                }
            };

            let dest = type_dir.join(format!("{stem}.{ext}"));
            ensure_no_escaping_symlink(&root_canon, &dest)?;
            let rendered = match format {
                ExportFormat::Yaml => serde_saphyr::to_string(&item.file)?,
                ExportFormat::Json => {
                    let mut out = serde_json::to_string_pretty(&item.file)?;
                    out.push('\n');
                    out
                }
            };
            atomic_write(&dest, &rendered, !published_only)?;
            written_paths.insert(dest);
            files_written += 1;

            if with_markdown {
                if let Some(view) = item.public_view.as_ref() {
                    let (md, _) =
                        crate::llms::render_record_markdown(service, registry, view).await?;
                    let md_dest = type_dir.join(format!("{stem}.md"));
                    ensure_no_escaping_symlink(&root_canon, &md_dest)?;
                    atomic_write(&md_dest, &md, false)?;
                    written_paths.insert(md_dest);
                    markdown_written += 1;
                }
            }
        }

        // Remove stale Seder-exported files (e.g. unpublished or deleted records) from this type
        // directory while preserving unrelated operator files (such as `README.md`).
        if type_dir.is_dir() {
            for entry in fs::read_dir(&type_dir)? {
                let path = entry?.path();
                ensure_no_escaping_symlink(&root_canon, &path)?;
                if path.is_file()
                    && !written_paths.contains(&path)
                    && is_seder_export_file(&path, record_type)
                {
                    fs::remove_file(&path)?;
                }
            }
        }
    }

    Ok(ExportSummary {
        files_written,
        markdown_written,
    })
}

/// Imports canonical YAML/JSON content files from `dir` in deterministic order
/// (taxonomies and components first, then collections and singletons) and
/// refreshes the full-text search index.
pub async fn import_dir(
    service: &ContentService,
    registry: &Registry,
    dir: &Path,
    dry_run: bool,
) -> Result<ImportSummary, Box<dyn Error + Send + Sync>> {
    import_dir_with(service, registry, dir, dry_run, false).await
}

/// `prune` moves every live record that the bundle does not name to the trash. It is an
/// explicit operator choice; the startup import never prunes.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn import_dir_with(
    service: &ContentService,
    registry: &Registry,
    dir: &Path,
    dry_run: bool,
    prune: bool,
) -> Result<ImportSummary, Box<dyn Error + Send + Sync>> {
    if !dir.exists() {
        return Err(format!("content directory '{}' does not exist", dir.display()).into());
    }
    let root_canon = fs::canonicalize(dir)?;
    ensure_no_escaping_symlink(&root_canon, dir)?;

    // Load taxonomies and components first so relation targets exist before collections.
    let mut ordered_types: Vec<&str> = registry
        .taxonomies
        .keys()
        .chain(registry.components.keys())
        .chain(registry.collections.keys())
        .chain(registry.singletons.keys())
        .map(String::as_str)
        .filter(|k| *k != MEDIA_TYPE)
        .collect();
    ordered_types.dedup();
    let known_types: std::collections::HashSet<&str> = ordered_types.iter().copied().collect();

    // Refuse unknown subdirectories (e.g. a typo in a record type folder) and escaping symlinks.
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        ensure_no_escaping_symlink(&root_canon, &path)?;
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if !known_types.contains(name) {
                return Err(format!(
                    "unknown content type directory '{}' (type '{name}' is not defined in schema)",
                    path.display()
                )
                .into());
            }
        } else {
            let allowed_root_file = matches!(
                name.to_ascii_lowercase().as_str(),
                "contenttypes.yaml" | "contenttypes.yml" | "readme.md"
            );
            if !allowed_root_file {
                return Err(format!(
                    "unexpected file '{}' in content root directory",
                    path.display()
                )
                .into());
            }
        }
    }

    let mut parsed_files: Vec<(PathBuf, CanonicalRecordFile)> = Vec::new();
    for record_type in ordered_types {
        let type_dir = dir.join(record_type);
        if !type_dir.exists() {
            continue;
        }
        ensure_no_escaping_symlink(&root_canon, &type_dir)?;
        if !type_dir.is_dir() {
            continue;
        }
        let mut paths: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&type_dir)? {
            let path = entry?.path();
            ensure_no_escaping_symlink(&root_canon, &path)?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                return Err(format!(
                    "unexpected subdirectory '{}' inside content type directory '{record_type}'",
                    path.display()
                )
                .into());
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            match ext.as_deref() {
                Some("yaml" | "yml" | "json") => paths.push(path),
                Some("md") => {
                    // Markdown views written by `--with-markdown` live beside canonical files.
                }
                _ => {
                    return Err(format!(
                        "unexpected file '{}' in content type directory '{record_type}'",
                        path.display()
                    )
                    .into());
                }
            }
        }
        paths.sort();

        for path in paths {
            let raw = schema::read_document(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let is_json = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            let item: CanonicalRecordFile = if is_json {
                schema::parse_json_strict(&raw)
                    .map_err(|error| format!("{}: {error}", path.display()))?
            } else {
                schema::parse_yaml(&raw).map_err(|error| format!("{}: {error}", path.display()))?
            };
            if !(1..=FILE_VERSION).contains(&item.version) {
                return Err(format!(
                    "unsupported content file version {} in '{}'",
                    item.version,
                    path.display()
                )
                .into());
            }
            if item.record_type != record_type {
                return Err(format!(
                    "record type '{}' in '{}' does not match directory '{}'",
                    item.record_type,
                    path.display(),
                    record_type
                )
                .into());
            }
            parsed_files.push((path, item));
        }
    }

    let mut records_imported = 0;
    let mut records_published = 0;
    let mut translations_imported = 0;

    // Checked before the dry run, so a dry run reports what a real import would reject.
    let mut seen_ids = std::collections::HashSet::new();
    for (path, item) in &parsed_files {
        if !seen_ids.insert(item.id.clone()) {
            return Err(format!(
                "{}: import contains record id '{}' more than once",
                path.display(),
                item.id
            )
            .into());
        }
    }

    let mut pending = Pending::new();
    for (_, item) in &parsed_files {
        if service.preview(&item.id).await?.is_none() {
            pending.insert(item.id.clone(), item.record_type.clone());
        }
    }

    // Every base record and translation is validated before anything is written, so one bad
    // item cannot leave earlier items in the store. Identity is checked here too, because a
    // refusal found during the write would leave earlier items behind. Relations to records
    // this import writes later are left out of validation, as the write leaves them out.
    let mut keep = std::collections::BTreeSet::new();
    #[expect(
        clippy::items_after_statements,
        reason = "declared next to its only use"
    )]
    struct ValidatedItem {
        item: CanonicalRecordFile,
        target: Option<String>,
        prepared_draft: Value,
        prepared_published: Option<Value>,
    }
    let mut validated_items: Vec<ValidatedItem> = Vec::with_capacity(parsed_files.len());
    for (path, item) in parsed_files {
        // The write updates `target` when there is one; validation must ignore that record's
        // own slugs, not the bundle ID's.
        let target = check_import_identity(service, registry, &item)
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
        keep.insert(target.clone().unwrap_or_else(|| item.id.clone()));
        let exclude = target.as_deref();
        let draft_stripped = strip_pending(registry, &item.record_type, &item.data, &pending)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut prepared_draft = service
            .validate_draft_dry_run(
                &item.record_type,
                draft_stripped,
                item.locale.as_deref(),
                exclude,
            )
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
        restore_pending_fields(&item.data, &mut prepared_draft);

        // The live snapshot is what publishing makes public, so it is validated too.
        let snapshot = item.published_data.as_ref().filter(|_| item.published);
        let prepared_published = if let Some(snapshot) = snapshot {
            let snap_stripped = strip_pending(registry, &item.record_type, snapshot, &pending)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let mut prepared_snap = service
                .validate_draft_dry_run(
                    &item.record_type,
                    snap_stripped,
                    item.locale.as_deref(),
                    exclude,
                )
                .await
                .map_err(|error| format!("{}: {error}", path.display()))?;
            restore_pending_fields(snapshot, &mut prepared_snap);
            Some(prepared_snap)
        } else {
            None
        };
        for (locale, translation) in &item.translations {
            check_translation_overlay(
                service,
                registry,
                &item,
                &item.data,
                locale,
                &translation.data,
                &Landing {
                    target: exclude,
                    pending: &pending,
                },
            )
            .await
            .map_err(|error| format!("{}: {error}", path.display()))?;
            if let Some(snapshot) = translation
                .published_data
                .as_ref()
                .filter(|_| translation.published)
            {
                check_translation_overlay(
                    service,
                    registry,
                    &item,
                    snapshot_base(&item),
                    locale,
                    snapshot,
                    &Landing {
                        target: exclude,
                        pending: &pending,
                    },
                )
                .await
                .map_err(|error| format!("{}: {error}", path.display()))?;
            }
        }
        validated_items.push(ValidatedItem {
            item,
            target,
            prepared_draft,
            prepared_published,
        });
    }

    let doomed = if prune {
        prune_candidates(service, registry, &keep).await?
    } else {
        Vec::new()
    };
    let doomed_map: HashMap<&str, &str> = doomed
        .iter()
        .map(|(id, record_type)| (id.as_str(), record_type.as_str()))
        .collect();

    // Verify bundle-wide invariants identically in both `--dry-run` and real `apply`:
    // 1. At most one record per singleton type in the bundle.
    // 2. Zero intra-bundle slug collisions across records and translations.
    // 3. Every relation target (base draft, base published, and translations) exists, is not
    //    pruned, has the expected type, and satisfies any target filter (including forward refs).
    // 4. Touched hierarchical taxonomies remain acyclic after overlaying bundle changes.
    let mut seen_singletons: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    let mut bundle_targets: HashMap<&str, (&str, &Value)> =
        HashMap::with_capacity(validated_items.len());
    let mut bundle_slugs: HashMap<(String, storage::ClaimScope, String, String, String), String> =
        HashMap::new();
    let mut touched_hierarchies: std::collections::BTreeSet<&str> =
        std::collections::BTreeSet::new();

    for entry in &validated_items {
        let item = &entry.item;
        let owner_id = entry.target.as_deref().unwrap_or(item.id.as_str());
        if registry.singletons.contains_key(&item.record_type)
            && !seen_singletons.insert(item.record_type.as_str())
        {
            return Err(format!(
                "bundle contains multiple records for singleton type '{}'",
                item.record_type
            )
            .into());
        }
        if registry
            .taxonomies
            .get(&item.record_type)
            .is_some_and(|def| def.hierarchical)
        {
            touched_hierarchies.insert(item.record_type.as_str());
        }
        bundle_targets.insert(owner_id, (item.record_type.as_str(), &entry.prepared_draft));

        let effective_pub = entry
            .prepared_published
            .as_ref()
            .unwrap_or(&entry.prepared_draft);
        let mut claims_to_check = application::extract_slug_claims(
            registry,
            &item.record_type,
            &entry.prepared_draft,
            storage::ClaimScope::Record,
            storage::ClaimSource::Draft,
            item.locale.as_deref(),
        );
        if item.published {
            claims_to_check.extend(application::extract_slug_claims(
                registry,
                &item.record_type,
                effective_pub,
                storage::ClaimScope::Record,
                storage::ClaimSource::Published,
                item.locale.as_deref(),
            ));
        }
        for (locale, tr) in &item.translations {
            claims_to_check.extend(application::extract_slug_claims(
                registry,
                &item.record_type,
                &tr.data,
                storage::ClaimScope::Translation,
                storage::ClaimSource::Draft,
                Some(locale),
            ));
            if tr.published {
                let tr_pub = tr.published_data.as_ref().unwrap_or(&tr.data);
                claims_to_check.extend(application::extract_slug_claims(
                    registry,
                    &item.record_type,
                    tr_pub,
                    storage::ClaimScope::Translation,
                    storage::ClaimSource::Published,
                    Some(locale),
                ));
            }
        }
        for claim in claims_to_check {
            let key = (
                item.record_type.clone(),
                claim.scope,
                claim.locale,
                claim.field.clone(),
                claim.value.clone(),
            );
            if let Some(prev_owner) = bundle_slugs.get(&key) {
                if prev_owner != owner_id {
                    return Err(format!(
                        "duplicate slug '{}' for field '{}' in bundle between '{}' and '{}'",
                        claim.value, claim.field, prev_owner, owner_id
                    )
                    .into());
                }
            } else {
                bundle_slugs.insert(key, owner_id.to_owned());
            }
        }
    }

    for entry in &validated_items {
        let item = &entry.item;
        let mut refs_to_check =
            application::record_references(registry, &item.record_type, &entry.prepared_draft);
        if item.published {
            let effective_pub = entry
                .prepared_published
                .as_ref()
                .unwrap_or(&entry.prepared_draft);
            refs_to_check.extend(application::record_references(
                registry,
                &item.record_type,
                effective_pub,
            ));
        }
        for tr in item.translations.values() {
            refs_to_check.extend(application::record_references(
                registry,
                &item.record_type,
                &tr.data,
            ));
            if tr.published {
                let tr_pub = tr.published_data.as_ref().unwrap_or(&tr.data);
                refs_to_check.extend(application::record_references(
                    registry,
                    &item.record_type,
                    tr_pub,
                ));
            }
        }
        for reference in refs_to_check {
            if let Some(doomed_type) = doomed_map.get(reference.target_id.as_str()) {
                return Err(format!(
                    "--prune would remove '{}' ('{doomed_type}'), which record '{}' still points at",
                    reference.target_id, item.id
                )
                .into());
            }
            if let Some((target_type, target_data)) =
                bundle_targets.get(reference.target_id.as_str())
            {
                if *target_type != reference.target_type
                    || (!reference.filter.is_empty() && !reference.matches_filter(target_data))
                {
                    return Err(format!(
                        "record '{}' {}",
                        item.id,
                        storage::InvalidReference(reference)
                    )
                    .into());
                }
            } else {
                let existing = service.preview(&reference.target_id).await?;
                let Some(existing) =
                    existing.filter(|rec| rec.record_type == reference.target_type)
                else {
                    return Err(format!(
                        "record '{}' {}",
                        item.id,
                        storage::InvalidReference(reference)
                    )
                    .into());
                };
                if !reference.filter.is_empty() && !reference.matches_filter(&existing.data) {
                    return Err(format!(
                        "record '{}' {}",
                        item.id,
                        storage::InvalidReference(reference)
                    )
                    .into());
                }
            }
        }
    }

    for vocab in touched_hierarchies {
        let mut graph: HashMap<String, Vec<String>> = HashMap::new();
        for existing in service.all_draft_records(vocab).await? {
            if doomed_map.contains_key(existing.id.as_str())
                || bundle_targets.contains_key(existing.id.as_str())
            {
                continue;
            }
            let mut parents = Vec::new();
            if let Some(p) = existing
                .data
                .get(schema::TAXONOMY_PARENT)
                .and_then(Value::as_str)
            {
                parents.push(p.to_owned());
            }
            if let Some(pub_rec) = service.public_record(&existing.id).await? {
                if let Some(p) = pub_rec
                    .data
                    .get(schema::TAXONOMY_PARENT)
                    .and_then(Value::as_str)
                {
                    parents.push(p.to_owned());
                }
            }
            graph.insert(existing.id, parents);
        }
        for entry in validated_items
            .iter()
            .filter(|e| e.item.record_type == vocab)
        {
            let id = entry
                .target
                .clone()
                .unwrap_or_else(|| entry.item.id.clone());
            let mut parents = Vec::new();
            for snap in [
                Some(&entry.prepared_draft),
                entry
                    .prepared_published
                    .as_ref()
                    .filter(|_| entry.item.published),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(p) = snap.get(schema::TAXONOMY_PARENT).and_then(Value::as_str) {
                    parents.push(p.to_owned());
                }
            }
            graph.insert(id, parents);
        }
        if has_hierarchy_cycle(&graph) {
            return Err(format!(
                "bundle would introduce a parent cycle in hierarchical taxonomy '{vocab}'"
            )
            .into());
        }
    }

    if dry_run {
        for entry in &validated_items {
            records_imported += 1;
            if entry.item.published {
                records_published += 1;
            }
            translations_imported += entry.item.translations.len();
        }
        return Ok(ImportSummary {
            records_imported,
            records_published,
            translations_imported,
            records_pruned: doomed.len(),
        });
    }

    // Build one transactional bundle: unchanged records are skipped so re-importing leaves no
    // extra revisions or webhook deliveries; every changed record, translation, relation check,
    // prune and slug claim commits in one database transaction.
    let mut bundle_records: Vec<storage::ImportBundleRecord> = Vec::new();
    for entry in validated_items {
        let item = entry.item;
        if let Some(id) = &entry.target {
            if already_current(service, id, &item).await? {
                records_imported += 1;
                if item.published {
                    records_published += 1;
                }
                translations_imported += item.translations.len();
                continue;
            }
        }
        let target_id = entry.target.unwrap_or_else(|| item.id.clone());
        let draft_data = entry.prepared_draft;
        let published_data = entry.prepared_published;
        let effective_pub = published_data.as_ref().unwrap_or(&draft_data);

        let draft_references =
            application::record_references(registry, &item.record_type, &draft_data);
        let published_references = if item.published {
            application::record_references(registry, &item.record_type, effective_pub)
        } else {
            Vec::new()
        };
        let draft_claims = application::extract_slug_claims(
            registry,
            &item.record_type,
            &draft_data,
            storage::ClaimScope::Record,
            storage::ClaimSource::Draft,
            item.locale.as_deref(),
        );
        let published_claims = if item.published {
            application::extract_slug_claims(
                registry,
                &item.record_type,
                effective_pub,
                storage::ClaimScope::Record,
                storage::ClaimSource::Published,
                item.locale.as_deref(),
            )
        } else {
            Vec::new()
        };

        let mut translations = Vec::with_capacity(item.translations.len());
        for (locale, tr) in item.translations {
            let tr_pub_effective = tr.published_data.as_ref().unwrap_or(&tr.data);
            let tr_draft_claims = application::extract_slug_claims(
                registry,
                &item.record_type,
                &tr.data,
                storage::ClaimScope::Translation,
                storage::ClaimSource::Draft,
                Some(&locale),
            );
            let tr_pub_claims = if tr.published {
                application::extract_slug_claims(
                    registry,
                    &item.record_type,
                    tr_pub_effective,
                    storage::ClaimScope::Translation,
                    storage::ClaimSource::Published,
                    Some(&locale),
                )
            } else {
                Vec::new()
            };
            translations.push(storage::ImportBundleTranslation {
                locale,
                draft_data: tr.data,
                draft_claims: tr_draft_claims,
                published: tr.published,
                published_data: tr.published_data,
                published_claims: tr_pub_claims,
            });
        }

        let singleton = registry.singletons.contains_key(&item.record_type);
        let hierarchy_field = registry
            .taxonomies
            .get(&item.record_type)
            .filter(|def| def.hierarchical)
            .map(|_| schema::TAXONOMY_PARENT.to_string());
        bundle_records.push(storage::ImportBundleRecord {
            id: target_id,
            record_type: item.record_type,
            locale: item.locale,
            draft_data,
            draft_references,
            draft_claims,
            published: item.published,
            published_data,
            published_references,
            published_claims,
            translations,
            singleton,
            hierarchy_field,
        });
    }

    let prune_ids: Vec<String> = doomed.iter().map(|(id, _)| id.clone()).collect();
    let outcome = service
        .apply_content_bundle(&bundle_records, &prune_ids)
        .await?;
    records_imported += outcome.records_written;
    records_published += outcome.records_published;
    translations_imported += outcome.translations_written;
    let records_pruned = outcome.records_pruned;

    for pruned_id in &prune_ids {
        service
            .delete_search_document(pruned_id, None, None)
            .await?;
    }
    service.reindex_search().await?;
    Ok(ImportSummary {
        records_imported,
        records_published,
        translations_imported,
        records_pruned,
    })
}

/// Returns `true` if `graph` (`node -> [parents]`) contains any directed cycle.
fn has_hierarchy_cycle(graph: &HashMap<String, Vec<String>>) -> bool {
    let mut incoming: HashMap<&str, usize> = HashMap::new();
    for (term, parents) in graph {
        incoming.entry(term.as_str()).or_default();
        for parent in parents {
            *incoming.entry(parent.as_str()).or_default() += 1;
        }
    }
    let mut pending: Vec<&str> = incoming
        .iter()
        .filter_map(|(&term, &count)| (count == 0).then_some(term))
        .collect();
    let mut visited = 0usize;
    while let Some(term) = pending.pop() {
        visited += 1;
        if let Some(parents) = graph.get(term) {
            for parent in parents {
                if let Some(count) = incoming.get_mut(parent.as_str()) {
                    *count -= 1;
                    if *count == 0 {
                        pending.push(parent.as_str());
                    }
                }
            }
        }
    }
    visited != incoming.len()
}

/// Re-inserts top-level relation keys that were temporarily stripped for dry-run validation
/// of forward references, preserving the prepared/derived scalar and slug fields.
fn restore_pending_fields(original: &Value, prepared: &mut Value) {
    if let (Some(orig_obj), Some(prep_obj)) = (original.as_object(), prepared.as_object_mut()) {
        for (key, value) in orig_obj {
            if !prep_obj.contains_key(key) {
                prep_obj.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Live records of every type that the import does not keep, with their types.
async fn prune_candidates(
    service: &ContentService,
    registry: &Registry,
    keep: &std::collections::BTreeSet<String>,
) -> Result<Vec<(String, String)>, Box<dyn Error + Send + Sync>> {
    let mut doomed = Vec::new();
    for (record_type, _) in registry.all_types() {
        if record_type == MEDIA_TYPE {
            continue;
        }
        for record in all_of_type(service, record_type).await? {
            if !keep.contains(&record.id) {
                doomed.push((record.id, record_type.to_string()));
            }
        }
    }
    Ok(doomed)
}

/// True when the store already holds this item's draft, live snapshot and translations.
/// Writing it again would only add revisions and webhook deliveries, so the import skips it.
async fn already_current(
    service: &ContentService,
    id: &str,
    item: &CanonicalRecordFile,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let Some(stored) = service.preview(id).await? else {
        return Ok(false);
    };
    if canonicalize_json(&stored.data) != canonicalize_json(&item.data) {
        return Ok(false);
    }
    match (item.published, service.public_record(id).await?) {
        (true, Some(live))
            if canonicalize_json(&live.data) == canonicalize_json(snapshot_base(item)) => {}
        (false, None) => {}
        _ => return Ok(false),
    }
    let stored_translations = service.list_translations(id).await?;
    for (locale, tr) in &item.translations {
        let Some(stored) = stored_translations.iter().find(|t| &t.locale == locale) else {
            return Ok(false);
        };
        if canonicalize_json(&stored.data) != canonicalize_json(&tr.data) {
            return Ok(false);
        }
        let same_live = match (tr.published, stored.published_data.as_ref()) {
            (true, Some(live)) => {
                canonicalize_json(live)
                    == canonicalize_json(tr.published_data.as_ref().unwrap_or(&tr.data))
            }
            (false, None) => true,
            _ => false,
        };
        if !same_live {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Bundle records not yet in the store, by ID and type. A relation to one of them cannot
/// validate until that record is written, so the import writes such relations last.
type Pending = BTreeMap<String, String>;

/// Removes the top-level relation fields that point at records of this bundle not yet written.
/// Nested relations and required relations cannot be left out of a create, so they are refused.
fn strip_pending(
    registry: &Registry,
    record_type: &str,
    data: &Value,
    pending: &Pending,
) -> Result<Value, Box<dyn Error + Send + Sync>> {
    let Some(definition) = registry.get_type(record_type) else {
        return Ok(data.clone());
    };
    let mut stripped = data.clone();
    for reference in application::record_references(registry, record_type, data) {
        let Some(target_type) = pending.get(&reference.target_id) else {
            continue;
        };
        if *target_type != reference.target_type {
            return Err(format!(
                "relation '{}' points at '{}', which is a '{target_type}' in this import",
                reference.path, reference.target_id
            )
            .into());
        }
        let top = reference
            .path
            .split(['.', '['])
            .next()
            .unwrap_or_default()
            .to_string();
        match definition.fields.get(&top) {
            Some(field @ Field::Relation { .. }) if !field.is_required() => {
                if let Some(object) = stripped.as_object_mut() {
                    object.remove(&top);
                }
            }
            Some(Field::Relation { .. }) => {
                return Err(format!(
                    "required relation '{top}' points at '{}', which this import writes later; make it optional or import the records separately",
                    reference.target_id
                )
                .into())
            }
            _ => {
                return Err(format!(
                    "'{}' has a relation to '{}' inside a nested value, which this import cannot order",
                    record_type, reference.target_id
                )
                .into())
            }
        }
    }
    Ok(stripped)
}

/// The record as publishing makes it live: the snapshot when the bundle has one.
fn snapshot_base(item: &CanonicalRecordFile) -> &Value {
    item.published_data.as_ref().unwrap_or(&item.data)
}

/// Mirrors `save_translation` for one locale of a bundle item, so the dry run refuses what the
/// real write refuses. A fields-mode overlay holds only localised fields and is validated merged
/// over the base record; a document-mode translation is a whole record; shared mode has none.
/// Where a bundle item lands: the record it updates, if any, and the records not yet written.
struct Landing<'a> {
    target: Option<&'a str>,
    pending: &'a Pending,
}

async fn check_translation_overlay(
    service: &ContentService,
    registry: &Registry,
    item: &CanonicalRecordFile,
    base: &Value,
    locale: &str,
    data: &Value,
    landing: &Landing<'_>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (target, pending) = (landing.target, landing.pending);
    let refuse = |message: String| -> Box<dyn Error + Send + Sync> {
        format!("record '{}' locale '{locale}': {message}", item.id).into()
    };
    let locales = registry
        .locales
        .as_ref()
        .ok_or_else(|| refuse("localisation is not configured in the schema".to_string()))?;
    if !locales.is_supported(locale) || locale == locales.default {
        return Err(refuse(format!(
            "'{locale}' is not a translation locale of this schema"
        )));
    }
    let definition = registry
        .get_type(&item.record_type)
        .ok_or_else(|| refuse(format!("unknown type '{}'", item.record_type)))?;
    match definition.localisation_policy().mode {
        LocalisationMode::Shared => Err(refuse(format!(
            "'{}' uses shared values and does not support translations",
            item.record_type
        ))),
        LocalisationMode::Document => {
            let whole = strip_pending(registry, &item.record_type, data, pending)?;
            service
                .validate_draft_dry_run(&item.record_type, whole, Some(locale), target)
                .await?;
            Ok(())
        }
        LocalisationMode::Fields => {
            let incoming = data
                .as_object()
                .ok_or_else(|| refuse("translation must be a JSON object".to_string()))?;
            let mut merged = base.as_object().cloned().unwrap_or_default();
            for (key, value) in incoming {
                match definition.fields.get(key) {
                    // Null clears an override, so it adds nothing to the merged record.
                    Some(field) if field.is_localized() => {
                        if !value.is_null() {
                            merged.insert(key.clone(), value.clone());
                        }
                    }
                    Some(_) => {
                        return Err(refuse(format!(
                            "field '{key}' is shared and cannot be set in a locale overlay"
                        )))
                    }
                    None => return Err(refuse(format!("unknown field '{key}'"))),
                }
            }
            let merged =
                strip_pending(registry, &item.record_type, &Value::Object(merged), pending)?;
            service
                .validate_draft_dry_run(&item.record_type, merged, Some(locale), target)
                .await?;
            Ok(())
        }
    }
}

/// Mirrors the write: refuses what the write would refuse, and returns the ID the write
/// updates, or `None` when it creates a record. A singleton's record is updated whatever
/// the bundle calls it. Publishing needs an approval the import cannot give, so an
/// approval-workflow type is refused here rather than after its draft is written.
async fn check_import_identity(
    service: &ContentService,
    registry: &Registry,
    item: &CanonicalRecordFile,
) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
    let publishes = item.published || item.translations.values().any(|t| t.published);
    if publishes && service.requires_review(&item.record_type) {
        return Err(format!(
            "record '{}' is published in the bundle, but '{}' needs approval; import it as a draft",
            item.id, item.record_type
        )
        .into());
    }
    if !application::is_portable_record_id(&item.id) {
        return Err(format!(
            "import record id '{}' is not portable: use 1 to 64 ASCII letters, digits, '-' or '_'",
            item.id
        )
        .into());
    }
    if let Some(existing) = service.preview(&item.id).await? {
        if existing.record_type != item.record_type {
            return Err(format!(
                "record '{}' is a '{}' here but the import declares '{}'",
                item.id, existing.record_type, item.record_type
            )
            .into());
        }
        return Ok(Some(item.id.clone()));
    }
    if service.read_trashed(&item.id).await?.is_some() {
        return Err(format!(
            "import record id '{}' is held by a trashed record; restore or purge it first",
            item.id
        )
        .into());
    }
    if registry.singletons.contains_key(&item.record_type) {
        return Ok(service
            .draft_records(&item.record_type, 1, 0)
            .await?
            .into_iter()
            .next()
            .map(|record| record.id));
    }
    Ok(None)
}

/// Runtime configuration for the optional one-way post-publish Git mirror
/// (`GIT_MIRROR_DIR`, `GIT_AUTO_COMMIT`, `GIT_AUTO_PUSH`, `GIT_BRANCH`,
/// `GIT_MIRROR_MARKDOWN`).
#[derive(Debug, Clone)]
pub struct GitMirrorConfig {
    pub dir: PathBuf,
    pub auto_commit: bool,
    pub auto_push: bool,
    pub branch: Option<String>,
    pub with_markdown: bool,
}

impl GitMirrorConfig {
    pub fn from_env() -> Option<Self> {
        let dir = env::var("GIT_MIRROR_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())?;
        let flag =
            |key: &str| env::var(key).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"));
        let branch = env::var("GIT_BRANCH")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Some(Self {
            dir: PathBuf::from(dir),
            auto_commit: flag("GIT_AUTO_COMMIT"),
            auto_push: flag("GIT_AUTO_PUSH"),
            branch,
            with_markdown: flag("GIT_MIRROR_MARKDOWN"),
        })
    }
}

/// Handle to a single serialised background worker that mirrors published
/// content changes to disk and optionally commits/pushes to Git.
#[derive(Clone)]
pub struct GitMirror {
    tx: mpsc::UnboundedSender<String>,
    /// The service and registry the next export reads. A schema reload replaces both, so the
    /// mirror follows the live schema rather than the one it started with.
    current: Arc<std::sync::RwLock<(Arc<ContentService>, Arc<Registry>)>>,
}

impl GitMirror {
    /// A listener for `ContentService::set_change_notifier` that feeds this mirror.
    pub fn notifier(&self) -> impl Fn(String) + Send + Sync + 'static {
        let tx = self.tx.clone();
        move |reason| {
            let _ = tx.send(reason);
        }
    }

    /// Points the mirror at the service and registry after a schema reload.
    pub fn follow_schema(&self, service: Arc<ContentService>, registry: Arc<Registry>) {
        if let Ok(mut current) = self.current.write() {
            *current = (service, registry);
        }
        let _ = self.tx.send("schema: reloaded".to_string());
    }

    /// The registry the next export uses.
    #[cfg(test)]
    pub fn current_registry(&self) -> Arc<Registry> {
        self.current
            .read()
            .map(|current| Arc::clone(&current.1))
            .unwrap_or_else(|poisoned| Arc::clone(&poisoned.into_inner().1))
    }

    pub fn spawn(
        config: GitMirrorConfig,
        service: Arc<ContentService>,
        registry: Arc<Registry>,
    ) -> Self {
        let current = Arc::new(std::sync::RwLock::new((service, registry)));
        let worker_current = Arc::clone(&current);
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        // Initial sync: export the whole store once at startup, so content that was
        // never published through a notifying path (imported, or before the mirror
        // was enabled) reaches the mirror too.
        let _ = tx.send("content: initial sync".to_string());
        tokio::spawn(async move {
            while let Some(reason) = rx.recv().await {
                // Coalesce bursty events into one clean snapshot commit.
                while rx.try_recv().is_ok() {}
                let (service, registry) = match worker_current.read() {
                    Ok(current) => (Arc::clone(&current.0), Arc::clone(&current.1)),
                    Err(poisoned) => {
                        let current = poisoned.into_inner();
                        (Arc::clone(&current.0), Arc::clone(&current.1))
                    }
                };
                if let Err(error) = export_dir(
                    &service,
                    &registry,
                    &config.dir,
                    ExportFormat::Yaml,
                    true,
                    config.with_markdown,
                )
                .await
                {
                    tracing::error!(error = %error, "Git mirror export failed");
                    continue;
                }
                if config.auto_commit {
                    let dir = config.dir.clone();
                    let branch = config.branch.clone();
                    let auto_push = config.auto_push;
                    let _ = tokio::task::spawn_blocking(move || {
                        run_git_commit(&dir, &reason, auto_push, branch.as_deref());
                    })
                    .await;
                }
            }
        });
        Self { tx, current }
    }
}

/// How long one git command may run before it is killed. A push that hangs on the network must
/// not hold the worker, or no later change would be exported.
const GIT_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs `command` to completion or until `timeout`. A child still running at the deadline is
/// killed. Prompts are disabled, so a credential request fails instead of waiting for input.
fn run_git_with_timeout(
    command: &mut Command,
    timeout: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    let mut child = command.env("GIT_TERMINAL_PROMPT", "0").spawn().ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn run_git_commit(dir: &Path, message: &str, auto_push: bool, branch: Option<&str>) {
    // Pathspec `.` keeps staging and the commit inside the mirror directory, even when
    // it sits in a larger repository with unrelated changes or secrets.
    let add = run_git_with_timeout(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["add", "-A", "--", "."]),
        GIT_COMMAND_TIMEOUT,
    );
    if !matches!(add, Some(s) if s.success()) {
        tracing::error!(dir = %dir.display(), "Git mirror `git add -A` failed");
        return;
    }
    let has_diff = run_git_with_timeout(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["diff", "--cached", "--quiet", "--", "."]),
        GIT_COMMAND_TIMEOUT,
    );
    if matches!(has_diff, Some(s) if s.success()) {
        return;
    }
    // Hooks run inside the commit, so the commit has the same deadline as the push.
    let commit = run_git_with_timeout(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-m", message, "--", "."]),
        GIT_COMMAND_TIMEOUT,
    );
    if !matches!(commit, Some(s) if s.success()) {
        tracing::error!(dir = %dir.display(), "Git mirror `git commit` failed");
        return;
    }
    if auto_push {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir).arg("push").arg("origin");
        if let Some(b) = branch {
            cmd.arg(b);
        }
        // Transient network failures are retried; the commit is already local, so a
        // push that finally succeeds carries every earlier commit too.
        let attempts = 4;
        for attempt in 1..=attempts {
            let pushed = matches!(
                run_git_with_timeout(&mut cmd, GIT_COMMAND_TIMEOUT),
                Some(status) if status.success()
            );
            if pushed {
                break;
            }
            if attempt == attempts {
                tracing::error!(
                    dir = %dir.display(),
                    attempts,
                    "Git mirror `git push` failed after all retries"
                );
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(2u64.pow(attempt)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use storage::prelude::*;
    use storage::{sqlite::SqliteRepository, Repository};

    #[test]
    fn a_git_command_that_hangs_is_killed_at_the_deadline() {
        let started = std::time::Instant::now();
        let mut hanging = Command::new("sleep");
        hanging.arg("30");
        let status = run_git_with_timeout(&mut hanging, std::time::Duration::from_millis(300));
        assert!(status.is_none(), "a hung command reported a status");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the deadline did not stop the command: {:?}",
            started.elapsed()
        );
    }

    /// After a schema reload the mirror exports with the new registry, not the one it started
    /// with.
    #[tokio::test]
    async fn the_mirror_follows_a_schema_reload() {
        let before = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
            )
            .unwrap(),
        );
        let after = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n      summary: {type: text}\n",
            )
            .unwrap(),
        );
        let repository: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(ContentService::new(
            Arc::clone(&before),
            Arc::clone(&repository),
        ));
        let (tx, _rx) = mpsc::unbounded_channel::<String>();
        let mirror = GitMirror {
            tx,
            current: Arc::new(std::sync::RwLock::new((service, Arc::clone(&before)))),
        };
        assert!(Arc::ptr_eq(&mirror.current_registry(), &before));
        let reloaded = Arc::new(ContentService::new(Arc::clone(&after), repository));
        mirror.follow_schema(reloaded, Arc::clone(&after));
        assert!(
            Arc::ptr_eq(&mirror.current_registry(), &after),
            "the mirror kept the schema it started with"
        );
    }

    #[tokio::test]
    async fn import_keeps_record_ids_from_the_export() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        let original = source_service
            .create_draft("articles", json!({"title": "Kept"}))
            .await
            .unwrap();
        let tmp = std::env::temp_dir().join(format!("seder-import-ids-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        export_dir(
            &source_service,
            &registry,
            &tmp,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let target_service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        import_dir(&target_service, &registry, &tmp, false)
            .await
            .unwrap();
        let _ = fs::remove_dir_all(&tmp);
        let restored = target.read(&original.id).await.unwrap();
        assert!(
            restored.is_some(),
            "the exported id must survive the import"
        );
    }

    #[tokio::test]
    async fn import_refuses_a_bad_translation_before_writing_any_item() {
        let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true, max_length: 8}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let dir = std::env::temp_dir().join(format!("seder-import-tr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("articles")).unwrap();
        for (name, body) in [
            ("a.yaml", "id: aaa1\ntype: articles\ndata:\n  title: Good\n"),
            (
                "b.yaml",
                "id: bbb2\ntype: articles\ndata:\n  title: Fine\ntranslations:\n  pl:\n    data:\n      title: Zbyt długi tytuł\n",
            ),
        ] {
            fs::write(dir.join("articles").join(name), body).unwrap();
        }
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        let result = import_dir(&service, &registry, &dir, false).await;
        let _ = fs::remove_dir_all(&dir);
        assert!(result.is_err(), "a bad translation must refuse the import");
        assert!(
            target.list("articles", 10, 0).await.unwrap().is_empty(),
            "an earlier item was written before the bad translation was refused"
        );
    }

    /// One exported article in a fresh bundle directory; returns the directory and the record ID.
    async fn exported_article(registry: &Arc<Registry>, tag: &str) -> (PathBuf, String) {
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(registry), source);
        let record = service
            .create_draft("articles", json!({"title": "Kept"}))
            .await
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "seder-import-identity-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        export_dir(&service, registry, &dir, ExportFormat::Yaml, false, false)
            .await
            .unwrap();
        (dir, record.id)
    }

    #[tokio::test]
    async fn import_without_a_slug_keeps_the_stored_one_in_dry_run_and_for_real() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      slug: {type: slug, uses: title}
"#,
            )
            .unwrap(),
        );
        // The bundle renames the record to a title another record already generates a slug from.
        // The write keeps the stored slug, so the dry run must accept it too.
        let (dir, id) = exported_article(&registry, "preserved-slug").await;
        let file = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let edited: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("slug:"))
            .map(|line| {
                if line.contains("Kept") {
                    line.replace("Kept", "Other")
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&file, edited).unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        service
            .create_draft_with_id(&id, "articles", json!({"title": "Hello", "slug": "hello"}))
            .await
            .unwrap();
        service
            .create_draft("articles", json!({"title": "Other"}))
            .await
            .unwrap();
        import_dir(&service, &registry, &dir, true)
            .await
            .expect("a dry run must accept what the write accepts");
        import_dir(&service, &registry, &dir, false).await.unwrap();
        let record = target.read(&id).await.unwrap().unwrap();
        assert_eq!(record.data["title"], "Other");
        assert_eq!(record.data["slug"], "hello", "the stored slug is kept");
        let _ = fs::remove_dir_all(&dir);

        // A new record without a slug takes a generated one: the write disambiguates it, so the
        // dry run must not refuse the title that another record already generated.
        let (dir, id) = exported_article(&registry, "generated-slug").await;
        let file = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let edited: String = fs::read_to_string(&file)
            .unwrap()
            .lines()
            .filter(|line| !line.trim_start().starts_with("slug:"))
            .map(|line| {
                if line.contains("Kept") {
                    line.replace("Kept", "Other")
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&file, edited).unwrap();
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        service
            .create_draft("articles", json!({"title": "Other"}))
            .await
            .unwrap();
        import_dir(&service, &registry, &dir, true)
            .await
            .expect("a dry run must accept a generated slug the write disambiguates");
        import_dir(&service, &registry, &dir, false).await.unwrap();
        let record = target.read(&id).await.unwrap().unwrap();
        assert_eq!(record.data["slug"], "other-2");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_refuses_identity_clashes_in_dry_run_and_for_real() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
  notes:
    name: Notes
    singular_name: Note
    fields:
      title: {type: text}
"#,
            )
            .unwrap(),
        );

        // A live record of another type holds the same ID.
        let (dir, id) = exported_article(&registry, "type").await;
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        service
            .create_draft_with_id(&id, "notes", json!({"title": "Other"}))
            .await
            .unwrap();
        assert!(import_dir(&service, &registry, &dir, true).await.is_err());
        assert!(import_dir(&service, &registry, &dir, false).await.is_err());
        assert!(target.list("articles", 10, 0).await.unwrap().is_empty());
        assert_eq!(target.list("notes", 10, 0).await.unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);

        // A trashed record holds the ID: the insert would collide, so refuse up front.
        let (dir, id) = exported_article(&registry, "trashed").await;
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        service
            .create_draft_with_id(&id, "articles", json!({"title": "Old"}))
            .await
            .unwrap();
        service.delete_draft(&id).await.unwrap();
        assert!(import_dir(&service, &registry, &dir, true).await.is_err());
        assert!(import_dir(&service, &registry, &dir, false).await.is_err());
        assert!(target.list("articles", 10, 0).await.unwrap().is_empty());
        assert!(target.read_trashed(&id).await.unwrap().is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_refuses_unportable_ids_in_dry_run_and_for_real() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
"#,
            )
            .unwrap(),
        );
        let (dir, id) = exported_article(&registry, "portable").await;
        let file = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace(&id, "has space")).unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        assert!(import_dir(&service, &registry, &dir, true).await.is_err());
        assert!(import_dir(&service, &registry, &dir, false).await.is_err());
        assert!(target.list("articles", 10, 0).await.unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_matches_the_write_for_singletons_and_approval_types() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  reviewed_notes:
    name: Reviewed notes
    singular_name: Reviewed note
    workflow: approval
    fields:
      title: {type: text}
singletons:
  home:
    name: Home
    singular_name: Home
    fields:
      title: {type: text}
      slug: {type: slug, uses: title}
"#,
            )
            .unwrap(),
        );

        // Singleton: the write updates the existing home record, whatever the bundle ID is.
        // The bundle's slug equals the stored one, so validation must ignore the stored record.
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        source_service
            .create_draft("home", json!({"title": "Home", "slug": "home"}))
            .await
            .unwrap();
        let dir =
            std::env::temp_dir().join(format!("seder-import-singleton-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        export_dir(
            &source_service,
            &registry,
            &dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        let stored = service
            .create_draft("home", json!({"title": "Old", "slug": "home"}))
            .await
            .unwrap();
        let file = fs::read_dir(dir.join("home"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("Home", "Updated")).unwrap();
        import_dir(&service, &registry, &dir, true)
            .await
            .expect("a dry run must accept what the write accepts");
        import_dir(&service, &registry, &dir, false).await.unwrap();
        let homes = target.list("home", 10, 0).await.unwrap();
        assert_eq!(homes.len(), 1);
        assert_eq!(homes[0].id, stored.id, "the stored singleton is updated");
        assert_eq!(homes[0].data["title"], "Updated");
        let _ = fs::remove_dir_all(&dir);

        // Approval type: publishing in the bundle cannot succeed, so refuse before any write.
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        source_service
            .create_draft("reviewed_notes", json!({"title": "Note"}))
            .await
            .unwrap();
        let dir =
            std::env::temp_dir().join(format!("seder-import-approval-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        export_dir(
            &source_service,
            &registry,
            &dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        let file = fs::read_dir(dir.join("reviewed_notes"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("published: false"), "{text}");
        fs::write(&file, text.replace("published: false", "published: true")).unwrap();
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        assert!(import_dir(&service, &registry, &dir, true).await.is_err());
        assert!(import_dir(&service, &registry, &dir, false).await.is_err());
        assert!(
            target
                .list("reviewed_notes", 10, 0)
                .await
                .unwrap()
                .is_empty(),
            "no draft may be written for an item that cannot publish"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_checks_translation_overlays_like_the_write() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true, required: true}
      code: {type: text, required: true}
  shared_notes:
    name: Shared notes
    singular_name: Shared note
    localisation:
      mode: shared
    fields:
      title: {type: text}
"#,
            )
            .unwrap(),
        );
        let cases: [(&str, &str, bool); 4] = [
            // A fields overlay carries only localised fields; the required shared code comes from the base.
            (
                "round-trip",
                "id: aaa1\ntype: articles\ndata:\n  title: Hello\n  code: X\ntranslations:\n  pl:\n    data:\n      title: Cze\u{15b}\u{107}\n",
                true,
            ),
            (
                "shared field in overlay",
                "id: aaa1\ntype: articles\ndata:\n  title: Hello\n  code: X\ntranslations:\n  pl:\n    data:\n      code: Y\n",
                false,
            ),
            (
                "unsupported locale",
                "id: aaa1\ntype: articles\ndata:\n  title: Hello\n  code: X\ntranslations:\n  de:\n    data:\n      title: Hallo\n",
                false,
            ),
            (
                "translation of a shared-mode type",
                "id: nnn1\ntype: shared_notes\ndata:\n  title: Note\ntranslations:\n  pl:\n    data:\n      title: Notatka\n",
                false,
            ),
        ];
        for (tag, body, accepted) in cases {
            let dir = std::env::temp_dir().join(format!(
                "seder-import-overlay-{}-{}",
                tag.replace(' ', "-"),
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            let type_dir = if body.contains("shared_notes") {
                "shared_notes"
            } else {
                "articles"
            };
            fs::create_dir_all(dir.join(type_dir)).unwrap();
            fs::write(dir.join(type_dir).join("item.yaml"), body).unwrap();
            let target: Arc<dyn Repository> =
                Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
            let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
            let dry = import_dir(&service, &registry, &dir, true).await;
            let real = import_dir(&service, &registry, &dir, false).await;
            assert_eq!(dry.is_ok(), accepted, "dry run for {tag}: {dry:?}");
            assert_eq!(real.is_ok(), accepted, "real import for {tag}: {real:?}");
            if !accepted {
                assert!(
                    target.list("articles", 10, 0).await.unwrap().is_empty()
                        && target.list("shared_notes", 10, 0).await.unwrap().is_empty(),
                    "a refused overlay must leave the store empty ({tag})"
                );
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn export_import_import_keeps_drafts_and_published_snapshots_apart() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true}
"#,
            )
            .unwrap(),
        );

        // A record whose draft has moved on past its live snapshot, with a translation that
        // does the same.
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), Arc::clone(&source));
        let record = source_service
            .create_draft("articles", json!({"title": "A"}))
            .await
            .unwrap();
        source_service.publish(&record.id).await.unwrap();
        source_service
            .update_draft(&record.id, json!({"title": "B"}))
            .await
            .unwrap();
        source_service
            .save_translation(&record.id, "pl", json!({"title": "Ai"}))
            .await
            .unwrap();
        source_service
            .publish_translation(&record.id, "pl")
            .await
            .unwrap();
        source_service
            .save_translation(&record.id, "pl", json!({"title": "Ai2"}))
            .await
            .unwrap();

        let first = std::env::temp_dir().join(format!("seder-roundtrip-1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&first);
        export_dir(
            &source_service,
            &registry,
            &first,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        import_dir(&service, &registry, &first, false)
            .await
            .unwrap();
        // Importing the same bundle again must land in the same state.
        import_dir(&service, &registry, &first, false)
            .await
            .unwrap();

        let draft = target.read(&record.id).await.unwrap().unwrap();
        assert_eq!(
            draft.data["title"], "B",
            "the draft survives the round trip"
        );
        let live = target.read_published(&record.id).await.unwrap().unwrap();
        assert_eq!(
            live.data["title"], "A",
            "the live snapshot survives the round trip"
        );
        let translations = target.list_translations(&record.id).await.unwrap();
        let pl = translations.iter().find(|t| t.locale == "pl").unwrap();
        assert_eq!(pl.data["title"], "Ai2");
        assert_eq!(pl.published_data.as_ref().unwrap()["title"], "Ai");

        let second = std::env::temp_dir().join(format!("seder-roundtrip-2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&second);
        export_dir(
            &service,
            &registry,
            &second,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        let name = format!("{}.yaml", record.id);
        assert_eq!(
            fs::read_to_string(first.join("articles").join(&name)).unwrap(),
            fs::read_to_string(second.join("articles").join(&name)).unwrap(),
            "export, import, import must not drift"
        );
        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
    }

    const RELATION_SCHEMA: &str = r#"
collections:
  reviews:
    name: Reviews
    singular_name: Review
    fields:
      article: {type: relation, to: articles}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      related: {type: relation, to: articles, multiple: true}
      about_home: {type: relation, to: home}
singletons:
  home:
    name: Home
    singular_name: Home
    fields:
      title: {type: text}
      featured: {type: relation, to: articles}
"#;

    #[tokio::test]
    async fn import_writes_forward_self_and_singleton_relations_into_an_empty_store() {
        let registry = Arc::new(Registry::from_yaml(RELATION_SCHEMA).unwrap());
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        let a = source_service
            .create_draft("articles", json!({"title": "A"}))
            .await
            .unwrap();
        let home = source_service
            .create_draft("home", json!({"title": "Home", "featured": a.id}))
            .await
            .unwrap();
        let b = source_service
            .create_draft(
                "articles",
                json!({"title": "B", "related": [a.id], "about_home": home.id}),
            )
            .await
            .unwrap();
        // A points back at B: a cycle, and A already points at itself after this update.
        source_service
            .update_draft(&a.id, json!({"title": "A", "related": [a.id, b.id]}))
            .await
            .unwrap();
        let review = source_service
            .create_draft("reviews", json!({"article": b.id}))
            .await
            .unwrap();

        let dir = std::env::temp_dir().join(format!("seder-import-rel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        export_dir(
            &source_service,
            &registry,
            &dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        import_dir(&service, &registry, &dir, true)
            .await
            .expect("the dry run must accept relations between bundle records");
        import_dir(&service, &registry, &dir, false).await.unwrap();

        let restored_a = target.read(&a.id).await.unwrap().unwrap();
        let mut related: Vec<String> = restored_a.data["related"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        related.sort();
        let mut expected = vec![a.id.clone(), b.id.clone()];
        expected.sort();
        assert_eq!(related, expected, "the self and cyclic relations survive");
        let restored_home = target.read(&home.id).await.unwrap().unwrap();
        assert_eq!(restored_home.data["featured"], a.id);
        let restored_b = target.read(&b.id).await.unwrap().unwrap();
        assert_eq!(restored_b.data["about_home"], home.id);
        let restored_review = target.read(&review.id).await.unwrap().unwrap();
        assert_eq!(restored_review.data["article"], b.id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_refuses_a_required_relation_to_a_later_record_before_writing() {
        let schema = RELATION_SCHEMA.replace(
            "article: {type: relation, to: articles}",
            "article: {type: relation, to: articles, required: true}",
        );
        let registry = Arc::new(Registry::from_yaml(&schema).unwrap());
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        let article = source_service
            .create_draft("articles", json!({"title": "A"}))
            .await
            .unwrap();
        source_service
            .create_draft("reviews", json!({"article": article.id}))
            .await
            .unwrap();
        let dir = std::env::temp_dir().join(format!("seder-import-req-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        export_dir(
            &source_service,
            &registry,
            &dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        assert!(import_dir(&service, &registry, &dir, true).await.is_err());
        assert!(import_dir(&service, &registry, &dir, false).await.is_err());
        assert!(target.list("reviews", 10, 0).await.unwrap().is_empty());
        assert!(target.list("articles", 10, 0).await.unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_bundle(tag: &str, files: &[(&str, &str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seder-import-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (record_type, name, body) in files {
            fs::create_dir_all(dir.join(record_type)).unwrap();
            fs::write(dir.join(record_type).join(name), body).unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn import_withdraws_what_the_bundle_does_not_publish() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true}
"#,
            )
            .unwrap(),
        );
        let live = "id: aaa1\ntype: articles\npublished: true\ndata:\n  title: Hello\ntranslations:\n  pl:\n    published: true\n    data:\n      title: Cze\u{15b}\u{107}\n";
        let withdrawn = "id: aaa1\ntype: articles\npublished: false\ndata:\n  title: Hello\ntranslations:\n  pl:\n    published: false\n    data:\n      title: Cze\u{15b}\u{107}\n";
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        let dir = write_bundle("withdraw-live", &[("articles", "a.yaml", live)]);
        import_dir(&service, &registry, &dir, false).await.unwrap();
        assert!(target.read_published("aaa1").await.unwrap().is_some());
        let _ = fs::remove_dir_all(&dir);

        let dir = write_bundle("withdraw-draft", &[("articles", "a.yaml", withdrawn)]);
        let summary = import_dir(&service, &registry, &dir, false).await.unwrap();
        assert_eq!(summary.records_published, 0);
        assert!(
            target.read_published("aaa1").await.unwrap().is_none(),
            "published:false must withdraw the live record"
        );
        assert!(
            target.read("aaa1").await.unwrap().is_some(),
            "the draft stays"
        );
        let pl = target
            .list_translations("aaa1")
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.locale == "pl")
            .unwrap();
        assert!(
            pl.published_data.is_none(),
            "the translation is withdrawn too"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn prune_moves_absent_records_to_trash_and_refuses_dangling_pointers() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      related: {type: relation, to: articles, multiple: true}
"#,
            )
            .unwrap(),
        );
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        let old = service
            .create_draft("articles", json!({"title": "Old"}))
            .await
            .unwrap();

        // Without --prune the old record stays.
        let kept = write_bundle(
            "prune-off",
            &[(
                "articles",
                "a.yaml",
                "id: aaa1\ntype: articles\ndata:\n  title: New\n",
            )],
        );
        let summary = import_dir_with(&service, &registry, &kept, false, false)
            .await
            .unwrap();
        assert_eq!(summary.records_pruned, 0);
        assert!(target.read(&old.id).await.unwrap().is_some());
        let _ = fs::remove_dir_all(&kept);

        // With --prune the record the bundle does not name goes to the trash, after a dry run
        // that reports it and changes nothing.
        let bundle = write_bundle(
            "prune-on",
            &[(
                "articles",
                "a.yaml",
                "id: aaa2\ntype: articles\ndata:\n  title: Only\n",
            )],
        );
        let dry = import_dir_with(&service, &registry, &bundle, true, true)
            .await
            .unwrap();
        assert_eq!(dry.records_pruned, 2);
        assert!(target.read(&old.id).await.unwrap().is_some());
        let real = import_dir_with(&service, &registry, &bundle, false, true)
            .await
            .unwrap();
        assert_eq!(real.records_pruned, 2);
        assert!(target.read(&old.id).await.unwrap().is_none());
        assert!(target.read_trashed(&old.id).await.unwrap().is_some());
        assert!(target.read("aaa2").await.unwrap().is_some());
        let _ = fs::remove_dir_all(&bundle);

        // A bundle record that still points at a record --prune would remove is refused, and
        // nothing is written or removed.
        let victim = service
            .create_draft("articles", json!({"title": "Victim"}))
            .await
            .unwrap();
        let pointing = write_bundle(
            "prune-dangling",
            &[(
                "articles",
                "a.yaml",
                &format!(
                    "id: aaa3\ntype: articles\ndata:\n  title: Keeps\n  related: [{}]\n",
                    victim.id
                ),
            )],
        );
        // The victim is in the store, so the bundle can name it only by including it.
        let refused_dry = import_dir_with(&service, &registry, &pointing, true, true).await;
        assert!(refused_dry.is_err());
        let refused = import_dir_with(&service, &registry, &pointing, false, true).await;
        assert!(refused.is_err());
        assert!(target.read(&victim.id).await.unwrap().is_some());
        assert!(target.read("aaa3").await.unwrap().is_none());
        let _ = fs::remove_dir_all(&pointing);
    }

    #[tokio::test]
    async fn importing_unchanged_content_again_writes_no_revisions() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true}
"#,
            )
            .unwrap(),
        );
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        let record = source_service
            .create_draft("articles", json!({"title": "A"}))
            .await
            .unwrap();
        source_service.publish(&record.id).await.unwrap();
        source_service
            .update_draft(&record.id, json!({"title": "B"}))
            .await
            .unwrap();
        source_service
            .save_translation(&record.id, "pl", json!({"title": "Ai"}))
            .await
            .unwrap();
        source_service
            .publish_translation(&record.id, "pl")
            .await
            .unwrap();
        let dir = std::env::temp_dir().join(format!("seder-boot-twice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        export_dir(
            &source_service,
            &registry,
            &dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        import_dir(&service, &registry, &dir, false).await.unwrap();
        let revisions = |repo: Arc<dyn Repository>| {
            let id = record.id.clone();
            async move {
                let draft = repo.read(&id).await.unwrap().unwrap().revision;
                let live = repo.read_published(&id).await.unwrap().unwrap().revision;
                let translation = repo
                    .list_translations(&id)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|t| (t.revision, t.published_revision))
                    .collect::<Vec<_>>();
                (draft, live, translation)
            }
        };
        let first = revisions(Arc::clone(&target)).await;
        import_dir(&service, &registry, &dir, false).await.unwrap();
        assert_eq!(
            revisions(Arc::clone(&target)).await,
            first,
            "importing unchanged content must not add revisions"
        );

        // A changed bundle is still written.
        let file = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .next()
            .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("title: B", "title: C")).unwrap();
        import_dir(&service, &registry, &dir, false).await.unwrap();
        let after = revisions(Arc::clone(&target)).await;
        assert!(after.0 > first.0, "a changed draft must be written");
        assert_eq!(
            target.read(&record.id).await.unwrap().unwrap().data["title"],
            "C"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_refuses_ids_that_are_not_portable() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
"#,
            )
            .unwrap(),
        );
        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(registry, Arc::clone(&target));
        for bad in ["../escape", "has space", ""] {
            let result = service
                .create_draft_with_id(bad, "articles", json!({"title": "x"}))
                .await;
            assert!(result.is_err(), "id {bad:?} must be refused");
        }
        assert!(target.list("articles", 10, 0).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn import_refuses_a_bad_item_before_writing_any_item() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, max_length: 8}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let source: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let source_service = ContentService::new(Arc::clone(&registry), source);
        source_service
            .create_draft("articles", json!({"title": "Good"}))
            .await
            .unwrap();
        source_service
            .create_draft("articles", json!({"title": "Bad"}))
            .await
            .unwrap();
        let tmp = std::env::temp_dir().join(format!("seder-import-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        export_dir(
            &source_service,
            &registry,
            &tmp,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        // Make one file hold a title the schema refuses.
        for entry in fs::read_dir(tmp.join("articles")).unwrap() {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            if text.contains("Bad") {
                fs::write(&path, text.replace("Bad", "Far too long for the schema")).unwrap();
            }
        }

        let target: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let target_service = ContentService::new(Arc::clone(&registry), Arc::clone(&target));
        let result = import_dir(&target_service, &registry, &tmp, false).await;
        let _ = fs::remove_dir_all(&tmp);
        assert!(result.is_err(), "a bad item must refuse the import");
        assert!(
            target.list("articles", 10, 0).await.unwrap().is_empty(),
            "the good item was written before the bad one was refused"
        );
    }

    #[tokio::test]
    async fn published_only_export_drops_hidden_fields_from_translations() {
        let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    permissions:
      hidden_from_public: [internal_notes]
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
      internal_notes: {type: text, localized: true}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), repo);
        let created = service
            .create_draft(
                "articles",
                json!({"title": "Public", "slug": "public", "internal_notes": "base-secret"}),
            )
            .await
            .unwrap();
        service.publish(&created.id).await.unwrap();
        service
            .save_translation(
                &created.id,
                "pl",
                json!({"title": "Publiczny", "slug": "publiczny", "internal_notes": "pl-secret"}),
            )
            .await
            .unwrap();
        service
            .publish_translation(&created.id, "pl")
            .await
            .unwrap();

        let tmp = std::env::temp_dir().join(format!("seder-export-hidden-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        export_dir(&service, &registry, &tmp, ExportFormat::Yaml, true, true)
            .await
            .unwrap();
        let text = fs::read_to_string(tmp.join("articles").join("public.yaml")).unwrap();
        let _ = fs::remove_dir_all(&tmp);
        assert!(!text.contains("pl-secret"), "{text}");
        assert!(!text.contains("base-secret"), "{text}");
        assert!(text.contains("Publiczny"), "{text}");
    }

    #[tokio::test]
    async fn canonical_export_is_deterministic_and_boots_ephemeral_sqlite_with_search() {
        let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      summary: {type: textarea, localized: true, searchable: true}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let src_repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let src_service = ContentService::new(Arc::clone(&registry), src_repo);

        let created = src_service
            .create_draft(
                "articles",
                json!({
                    "title": "Frugal Cloud Guide",
                    "slug": "frugal-cloud-guide",
                    "summary": "Run Seder from Git files."
                }),
            )
            .await
            .unwrap();
        src_service.publish(&created.id).await.unwrap();
        src_service
            .save_translation(
                &created.id,
                "pl",
                json!({
                    "title": "Oszczędna chmura",
                    "slug": "oszczedna-chmura",
                    "summary": "Uruchom Sedera z plików Git."
                }),
            )
            .await
            .unwrap();
        src_service
            .publish_translation(&created.id, "pl")
            .await
            .unwrap();

        let tmp = std::env::temp_dir().join(format!("seder-content-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        // First export (YAML + Markdown).
        let first = export_dir(
            &src_service,
            &registry,
            &tmp,
            ExportFormat::Yaml,
            false,
            true,
        )
        .await
        .unwrap();
        assert_eq!(first.files_written, 1);
        assert_eq!(first.markdown_written, 1);
        let yaml_path = tmp.join("articles").join("frugal-cloud-guide.yaml");
        let md_path = tmp.join("articles").join("frugal-cloud-guide.md");
        assert!(yaml_path.exists());
        assert!(md_path.exists());
        let snapshot_one = fs::read_to_string(&yaml_path).unwrap();

        // Second export produces byte-for-byte identical YAML.
        export_dir(
            &src_service,
            &registry,
            &tmp,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();
        let snapshot_two = fs::read_to_string(&yaml_path).unwrap();
        assert_eq!(snapshot_one, snapshot_two);

        // Boot a brand-new ephemeral :memory: SQLite database from the exported directory!
        let dst_repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let dst_service = ContentService::new(Arc::clone(&registry), dst_repo);

        let dry = import_dir(&dst_service, &registry, &tmp, true)
            .await
            .unwrap();
        assert_eq!(dry.records_imported, 1);
        assert_eq!(dry.records_published, 1);
        assert_eq!(dry.translations_imported, 1);
        assert!(dst_service
            .public_record_by_slug("articles", "frugal-cloud-guide", None)
            .await
            .unwrap()
            .is_none());

        let applied = import_dir(&dst_service, &registry, &tmp, false)
            .await
            .unwrap();
        assert_eq!(applied.records_imported, 1);
        assert_eq!(applied.records_published, 1);
        assert_eq!(applied.translations_imported, 1);

        let en = dst_service
            .public_record_by_slug("articles", "frugal-cloud-guide", None)
            .await
            .unwrap()
            .expect("English record imported and published");
        assert_eq!(en.record.data["title"], "Frugal Cloud Guide");

        let pl = dst_service
            .public_record_by_slug("articles", "oszczedna-chmura", Some("pl"))
            .await
            .unwrap()
            .expect("Polish translation imported and published");
        assert_eq!(pl.record.data["title"], "Oszczędna chmura");

        let _ = fs::remove_dir_all(&tmp);
    }

    /// An export reads every record of a type, not the first 10,000 of it.
    #[tokio::test]
    async fn export_reads_past_ten_thousand_records() {
        let repo = storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap();
        for n in 0..10_003 {
            repo.create(&storage::CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": format!("Item {n}")}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        }
        let repo: Arc<dyn Repository> = Arc::new(repo);
        let registry = Arc::new(Registry::from_yaml("collections: {}").unwrap());
        let service = ContentService::new(registry, repo);
        let all = all_of_type(&service, "articles").await.unwrap();
        assert_eq!(all.len(), 10_003);
    }

    #[tokio::test]
    async fn import_refuses_unknown_type_dir_and_names_broken_yaml_file() {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), repo);

        // Typo in record type directory (`articels` instead of `articles`) is refused with path.
        let typo_dir = std::env::temp_dir().join(format!(
            "seder-import-typo-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(typo_dir.join("articels")).unwrap();
        let err = import_dir(&service, &registry, &typo_dir, true)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("articels"), "{err}");
        let _ = fs::remove_dir_all(&typo_dir);

        // Broken YAML names the exact offending file.
        let broken_dir = std::env::temp_dir().join(format!(
            "seder-import-broken-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(broken_dir.join("articles")).unwrap();
        let bad_file = broken_dir.join("articles/bad-article.yaml");
        fs::write(&bad_file, "version: 2\nid: [not: valid: yaml").unwrap();
        let err = import_dir(&service, &registry, &broken_dir, true)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("bad-article.yaml"), "{err}");
        let _ = fs::remove_dir_all(&broken_dir);
    }

    #[tokio::test]
    async fn export_avoids_locale_slug_collisions_removes_stale_files_and_refuses_escaping_symlinks(
    ) {
        let registry = Arc::new(
            Registry::from_yaml(
                r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation: {mode: document}
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#,
            )
            .unwrap(),
        );
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&repo));

        // Two records in different locales with the exact same slug must export as two files.
        let en = service
            .create_draft_localized(
                "articles",
                json!({"title": "About", "slug": "about"}),
                Some("en".into()),
                None,
            )
            .await
            .unwrap();
        let pl = service
            .create_draft_localized(
                "articles",
                json!({"title": "O nas", "slug": "about"}),
                Some("pl".into()),
                None,
            )
            .await
            .unwrap();
        assert!(service.publish(&en.id).await.unwrap());
        assert!(service.publish(&pl.id).await.unwrap());

        let dir = std::env::temp_dir().join(format!(
            "seder-export-snap-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let summary = export_dir(&service, &registry, &dir, ExportFormat::Yaml, true, false)
            .await
            .unwrap();
        assert_eq!(summary.files_written, 2);
        let files_before: Vec<_> = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(files_before.len(), 2, "same slug in en and pl = two files");

        // Unpublishing `pl` and re-exporting removes its stale file.
        assert!(service.unpublish(&pl.id).await.unwrap());
        let after = export_dir(&service, &registry, &dir, ExportFormat::Yaml, true, false)
            .await
            .unwrap();
        assert_eq!(after.files_written, 1);
        let files_after: Vec<_> = fs::read_dir(dir.join("articles"))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(
            files_after.len(),
            1,
            "unpublished record's file must be removed"
        );

        // Symlink pointing outside the export root is refused on export and import.
        #[cfg(unix)]
        {
            let outside = std::env::temp_dir().join(format!(
                "seder-outside-target-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::write(&outside, "secret").unwrap();
            let escape_link = dir.join("articles/escape.yaml");
            std::os::unix::fs::symlink(&outside, &escape_link).unwrap();
            let export_err = export_dir(&service, &registry, &dir, ExportFormat::Yaml, true, false)
                .await
                .unwrap_err();
            assert!(export_err.to_string().contains("escaping"), "{export_err}");
            let import_err = import_dir(&service, &registry, &dir, true)
                .await
                .unwrap_err();
            assert!(import_err.to_string().contains("escaping"), "{import_err}");
            let _ = fs::remove_file(&escape_link);
            let _ = fs::remove_file(&outside);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn end_to_end_promotion_transfers_schema_roles_and_content_and_passes_verify() {
        let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true, searchable: true}
  articles:
    name: Articles
    singular_name: Article
    localisation: {mode: fields}
    fields:
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      author: {type: relation, to: authors}
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());

        // Source environment (staging): custom role + published author + article + translation.
        let staging_repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let staging_svc = ContentService::new(Arc::clone(&registry), Arc::clone(&staging_repo));
        staging_repo
            .upsert_role(storage::RoleDefinition {
                slug: "copyeditor".into(),
                name: "Copy editor".into(),
                description: "Edits articles".into(),
                is_system: false,
                is_admin: false,
                created_at: "1".into(),
                updated_at: "1".into(),
            })
            .await
            .unwrap();
        staging_repo
            .upsert_role_permission(storage::RolePermission {
                role_slug: "copyeditor".into(),
                record_type: "articles".into(),
                create_scope: storage::AccessScope::All,
                read_scope: storage::AccessScope::All,
                update_scope: storage::AccessScope::All,
                delete_scope: storage::AccessScope::None,
                publish_scope: storage::AccessScope::None,
                approve_scope: storage::AccessScope::None,
                request_review_scope: storage::AccessScope::All,
                field_rules: BTreeMap::new(),
            })
            .await
            .unwrap();
        let author = staging_svc
            .create_draft("authors", json!({"name": "Ada"}))
            .await
            .unwrap();
        assert!(staging_svc.publish(&author.id).await.unwrap());
        let article = staging_svc
            .create_draft(
                "articles",
                json!({"title": "Launch notes", "slug": "launch-notes", "author": author.id}),
            )
            .await
            .unwrap();
        assert!(staging_svc.publish(&article.id).await.unwrap());
        staging_svc
            .save_translation(
                &article.id,
                "pl",
                json!({"title": "Notatki startowe", "slug": "notatki-startowe"}),
            )
            .await
            .unwrap();
        assert!(staging_svc
            .publish_translation(&article.id, "pl")
            .await
            .unwrap());

        // Export roles and content bundles from staging.
        let bundle_dir = std::env::temp_dir().join(format!(
            "seder-promote-e2e-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let roles_path = bundle_dir.join("roles.yaml");
        let content_dir = bundle_dir.join("content");
        let roles_bundle = crate::roles_cli::export_roles(staging_repo.as_ref(), false)
            .await
            .unwrap();
        let roles_yaml =
            crate::roles_cli::serialize_bundle(&roles_bundle, crate::roles_cli::OutputFormat::Yaml)
                .unwrap();
        crate::roles_cli::write_atomic(&roles_path, roles_yaml.as_bytes()).unwrap();
        export_dir(
            &staging_svc,
            &registry,
            &content_dir,
            ExportFormat::Yaml,
            false,
            false,
        )
        .await
        .unwrap();

        // Target environment (production): dry-run gates, atomic apply, then `verify_store`.
        let prod_repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let prod_svc = ContentService::new(Arc::clone(&registry), Arc::clone(&prod_repo));

        let parsed_roles =
            crate::roles_cli::parse_bundle(&fs::read_to_string(&roles_path).unwrap(), &roles_path)
                .unwrap();
        crate::roles_cli::import_roles(
            prod_repo.as_ref(),
            &registry,
            &parsed_roles,
            crate::roles_cli::ImportOptions {
                dry_run: true,
                prune: true,
            },
        )
        .await
        .unwrap();
        crate::roles_cli::import_roles(
            prod_repo.as_ref(),
            &registry,
            &parsed_roles,
            crate::roles_cli::ImportOptions {
                dry_run: false,
                prune: true,
            },
        )
        .await
        .unwrap();

        import_dir_with(&prod_svc, &registry, &content_dir, true, true)
            .await
            .unwrap();
        import_dir_with(&prod_svc, &registry, &content_dir, false, true)
            .await
            .unwrap();

        assert!(prod_repo.get_role("copyeditor").await.unwrap().is_some());
        let report = prod_svc.verify_store().await.unwrap();
        assert!(
            report.is_ok(),
            "promoted production store must pass verify_store cleanly: {:?}",
            report.issues
        );
        assert_eq!(report.summary.records_checked, 2);
        assert_eq!(report.summary.published_checked, 2);
        assert_eq!(report.summary.translations_checked, 1);

        let _ = fs::remove_dir_all(&bundle_dir);
    }

    #[tokio::test]
    async fn dry_run_catches_bundle_slug_clashes_singleton_dups_filtered_refs_cycles_and_export_preserves_readme(
    ) {
        let yaml = r#"
locales:
  default: en
  supported: [en, pl]
taxonomies:
  categories:
    name: Categories
    singular_name: Category
    hierarchical: true
    fields:
      title: { type: text, required: true }
singletons:
  site:
    name: Site
    singular_name: Site
    fields:
      title: { type: text, required: true }
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
      active: { type: boolean }
  articles:
    name: Articles
    singular_name: Article
    localisation: { mode: fields }
    permissions:
      hidden_from_public: [secret_note]
    fields:
      title: { type: text, required: true, localized: true }
      slug: { type: slug, required: true, localized: true }
      secret_note: { type: text }
      author:
        type: relation
        to: authors
        filter:
          active: true
      related_author:
        type: relation
        to: authors
        localized: true
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo: Arc<dyn Repository> =
            Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let svc = ContentService::new(Arc::clone(&registry), Arc::clone(&repo));

        let dir = std::env::temp_dir().join(format!(
            "seder-sync-faithful-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        // 1. Export preserves unrelated operator files (README.md) and sets mode 0600 on full exports.
        let author = svc
            .create_draft("authors", json!({ "name": "Ada", "active": true }))
            .await
            .unwrap();
        svc.publish(&author.id).await.unwrap();
        let art = svc
            .create_draft(
                "articles",
                json!({ "title": "Draft", "slug": "draft-1", "secret_note": "private", "author": author.id }),
            )
            .await
            .unwrap();
        let articles_dir = dir.join("articles");
        fs::create_dir_all(&articles_dir).unwrap();
        let readme = articles_dir.join("README.md");
        fs::write(&readme, "# Operator notes\nKeep me.\n").unwrap();
        export_dir(&svc, &registry, &dir, ExportFormat::Yaml, false, false)
            .await
            .unwrap();
        assert!(
            readme.is_file(),
            "stale export cleanup must never delete unrelated operator README.md"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let exported_yaml = articles_dir.join("draft-1.yaml");
            let mode = fs::metadata(&exported_yaml).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "full export containing drafts/hidden fields must use mode 0600 on Unix"
            );
        }

        // 2. Dry-run catches duplicate slugs inside the same bundle.
        let dup_slug_dir = dir.join("dup-slug");
        fs::create_dir_all(dup_slug_dir.join("articles")).unwrap();
        fs::write(
            dup_slug_dir.join("articles/a.yaml"),
            "version: 1\nid: a1\ntype: articles\npublished: true\ndata:\n  title: A\n  slug: same-slug\n",
        )
        .unwrap();
        fs::write(
            dup_slug_dir.join("articles/b.yaml"),
            "version: 1\nid: a2\ntype: articles\npublished: true\ndata:\n  title: B\n  slug: same-slug\n",
        )
        .unwrap();
        let err = import_dir_with(&svc, &registry, &dup_slug_dir, true, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("duplicate slug"), "{err}");

        // 3. Dry-run catches duplicate singleton records in one bundle.
        let dup_sing_dir = dir.join("dup-singleton");
        fs::create_dir_all(dup_sing_dir.join("site")).unwrap();
        fs::write(
            dup_sing_dir.join("site/s1.yaml"),
            "version: 1\nid: s1\ntype: site\npublished: true\ndata:\n  title: One\n",
        )
        .unwrap();
        fs::write(
            dup_sing_dir.join("site/s2.yaml"),
            "version: 1\nid: s2\ntype: site\npublished: true\ndata:\n  title: Two\n",
        )
        .unwrap();
        let err = import_dir_with(&svc, &registry, &dup_sing_dir, true, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("singleton"), "{err}");

        // 4. Dry-run catches filtered relation target mismatch on a forward reference inside bundle.
        let bad_filter_dir = dir.join("bad-filter");
        fs::create_dir_all(bad_filter_dir.join("authors")).unwrap();
        fs::create_dir_all(bad_filter_dir.join("articles")).unwrap();
        fs::write(
            bad_filter_dir.join("authors/inactive.yaml"),
            "version: 1\nid: auth-inactive\ntype: authors\npublished: true\ndata:\n  name: Inactive\n  active: false\n",
        )
        .unwrap();
        fs::write(
            bad_filter_dir.join("articles/post.yaml"),
            "version: 1\nid: art-filter\ntype: articles\npublished: true\ndata:\n  title: Post\n  slug: post-filter\n  author: auth-inactive\n",
        )
        .unwrap();
        let err = import_dir_with(&svc, &registry, &bad_filter_dir, true, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("target filter"), "{err}");

        // 5. Dry-run catches hierarchical taxonomy cycle.
        let cycle_dir = dir.join("cycle");
        fs::create_dir_all(cycle_dir.join("categories")).unwrap();
        fs::write(
            cycle_dir.join("categories/c1.yaml"),
            "version: 1\nid: c1\ntype: categories\npublished: true\ndata:\n  title: C1\n  parent: c2\n",
        )
        .unwrap();
        fs::write(
            cycle_dir.join("categories/c2.yaml"),
            "version: 1\nid: c2\ntype: categories\npublished: true\ndata:\n  title: C2\n  parent: c1\n",
        )
        .unwrap();
        let err = import_dir_with(&svc, &registry, &cycle_dir, true, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cycle"), "{err}");

        // 6. Dry-run catches --prune dangling relation inside a translation overlay.
        let prune_tr_dir = dir.join("prune-tr");
        fs::create_dir_all(prune_tr_dir.join("articles")).unwrap();
        fs::write(
            prune_tr_dir.join("articles/post.yaml"),
            format!(
                "version: 1\nid: {}\ntype: articles\npublished: false\ndata:\n  title: Post\n  slug: draft-1\ntranslations:\n  pl:\n    published: false\n    data:\n      title: Wpis\n      slug: wpis-1\n      related_author: {}\n",
                art.id, author.id
            ),
        )
        .unwrap();
        let err = import_dir_with(&svc, &registry, &prune_tr_dir, true, true)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("--prune would remove"), "{err}");

        let _ = fs::remove_dir_all(&dir);
    }
}
