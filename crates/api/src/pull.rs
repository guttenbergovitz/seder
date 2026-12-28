//! HTTP-only incremental SSG sync (`seder pull --target zola|hugo`) (ADR 0097).
//!
//! Consumes `GET /api/v1/manifest` with `If-None-Match` (`304 Not Modified`),
//! diffs `content_hash` and outbound `references` against a local sync state
//! file, fetches only new or invalidated records via `GET /api/v1/content/...`,
//! writes atomic Zola (TOML `+++`) or Hugo (YAML `---`) Markdown files, and
//! deletes only previously tracked files that were unpublished.

use schema::rich_text::Resolver;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

type BoxError = Box<dyn Error + Send + Sync>;

/// Static site generator output format supported by `seder pull`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullTarget {
    Zola,
    Hugo,
}

impl PullTarget {
    fn as_str(self) -> &'static str {
        match self {
            Self::Zola => "zola",
            Self::Hugo => "hugo",
        }
    }

    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "zola" => Ok(Self::Zola),
            "hugo" => Ok(Self::Hugo),
            other => Err(format!(
                "unsupported --target {other:?}; expected 'zola' or 'hugo'"
            )),
        }
    }
}

/// Parsed CLI options for `seder pull`.
#[derive(Debug, Clone)]
pub struct PullConfig {
    pub base_url: String,
    pub target: PullTarget,
    pub out_dir: PathBuf,
    pub state_path: PathBuf,
    pub record_type: Option<String>,
    pub locale: Option<String>,
    pub expand: Option<String>,
    pub token: Option<String>,
    pub dry_run: bool,
    pub json: bool,
}

/// Machine-readable report produced by [`run_pull`].
#[derive(Debug, Clone, Serialize)]
pub struct PullSummary {
    pub target: String,
    pub dry_run: bool,
    pub not_modified: bool,
    pub schema_version: Option<String>,
    pub total_items: usize,
    pub fetched: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub written_files: Vec<String>,
    pub removed_files: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SyncState {
    version: u32,
    target: String,
    #[serde(default)]
    record_type: Option<String>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    manifest_etag: Option<String>,
    #[serde(default)]
    schema_version: Option<String>,
    #[serde(default)]
    entries: BTreeMap<String, SyncedEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncedEntry {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    #[serde(default)]
    locale: Option<String>,
    content_hash: String,
    revision: i64,
    file: String,
    #[serde(default)]
    references: Vec<ManifestReference>,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestDocument {
    schema_version: String,
    items: Vec<ManifestItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestItem {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    resolved_locale: Option<String>,
    revision: i64,
    #[serde(default)]
    updated_at: String,
    content_hash: String,
    #[serde(default)]
    references: Vec<ManifestReference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManifestReference {
    #[serde(rename = "type")]
    record_type: String,
    id: String,
}

/// Entry point invoked by `seder pull ...`.
pub async fn run_cli(args: &[String]) -> Result<(), BoxError> {
    let config = parse_pull_args(&args[2..])?;
    let summary = run_pull(&config).await?;
    if config.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else if summary.not_modified {
        println!(
            "Seder pull ({}): manifest unchanged (304 Not Modified; {} tracked item(s), 0 fetched).",
            summary.target, summary.unchanged
        );
    } else {
        let mode = if summary.dry_run { " [dry-run]" } else { "" };
        println!(
            "Seder pull ({}){mode}: {} fetched, {} unchanged, {} removed ({} total).",
            summary.target,
            summary.fetched,
            summary.unchanged,
            summary.removed,
            summary.total_items
        );
    }
    Ok(())
}

/// Parses CLI arguments for `seder pull`, rejecting unknown flags before any
/// network or filesystem activity occurs.
pub fn parse_pull_args(args: &[String]) -> Result<PullConfig, String> {
    let mut base_url: Option<String> = None;
    let mut target: Option<PullTarget> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut state_path: Option<PathBuf> = None;
    let mut record_type: Option<String> = None;
    let mut locale: Option<String> = None;
    let mut expand: Option<String> = None;
    let mut token: Option<String> = env::var("SEDER_TOKEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let mut dry_run = false;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--url" => {
                let value = next_arg(args, &mut i, "--url")?;
                base_url = Some(validate_base_url(&value)?);
            }
            "--target" => {
                let value = next_arg(args, &mut i, "--target")?;
                target = Some(PullTarget::parse(&value)?);
            }
            "--out" => {
                let value = next_arg(args, &mut i, "--out")?;
                if value.trim().is_empty() {
                    return Err("--out must not be empty".to_string());
                }
                out_dir = Some(PathBuf::from(value));
            }
            "--state" => {
                let value = next_arg(args, &mut i, "--state")?;
                if value.trim().is_empty() {
                    return Err("--state must not be empty".to_string());
                }
                state_path = Some(PathBuf::from(value));
            }
            "--type" => {
                let value = next_arg(args, &mut i, "--type")?;
                if !is_safe_segment(&value) {
                    return Err(format!("invalid --type value {value:?}"));
                }
                record_type = Some(value);
            }
            "--locale" => {
                let value = next_arg(args, &mut i, "--locale")?;
                if !is_safe_segment(&value) {
                    return Err(format!("invalid --locale value {value:?}"));
                }
                locale = Some(value);
            }
            "--expand" => {
                let value = next_arg(args, &mut i, "--expand")?;
                if !value.trim().is_empty() {
                    expand = Some(value.trim().to_string());
                }
            }
            "--token" => {
                let value = next_arg(args, &mut i, "--token")?;
                if value.trim().is_empty() {
                    return Err("--token must not be empty".to_string());
                }
                token = Some(value.trim().to_string());
            }
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            other => {
                return Err(format!(
                    "unknown argument for `seder pull`: {other}. Usage: seder pull --url <url> --target zola|hugo --out <dir> [--state <file>] [--type <key>] [--locale <code>] [--expand <fields>] [--token <bearer>] [--dry-run] [--json]"
                ));
            }
        }
        i += 1;
    }

    let base_url = base_url.ok_or("`seder pull` requires --url <https://...>")?;
    let target = target.ok_or("`seder pull` requires --target zola|hugo")?;
    let out_dir = out_dir.ok_or("`seder pull` requires --out <dir>")?;
    if expand.is_some() && record_type.is_none() {
        return Err(
            "--expand requires --type <record_type> so expand field names match that type"
                .to_string(),
        );
    }
    let state_path = state_path.unwrap_or_else(|| out_dir.join(".seder-sync.json"));

    Ok(PullConfig {
        base_url,
        target,
        out_dir,
        state_path,
        record_type,
        locale,
        expand,
        token,
        dry_run,
        json,
    })
}

fn next_arg(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

/// Accepts `https://...`, or plain `http://` only for loopback hosts
/// (`localhost`, `127.0.0.1`, `[::1]`). Refuses credentials, queries, and
/// fragments so request URLs are built deterministically.
pub fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed
        .split_once("://")
        .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with('/'))
    {
        return Err("--url must include a non-empty host".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| "--url must be a valid https:// (or loopback http://) URL".to_string())?;
    let Some(host) = parsed.host_str() else {
        return Err("--url must include a non-empty host".to_string());
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("--url must not contain credentials, a query, or a fragment".to_string());
    }
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = bare_host.eq_ignore_ascii_case("localhost")
        || bare_host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match parsed.scheme() {
        "https" => Ok(trimmed.to_string()),
        "http" if loopback => Ok(trimmed.to_string()),
        _ => Err("--url must use https:// (plain http:// is allowed for localhost only)".into()),
    }
}

/// Runs an incremental pull against `config.base_url` using `/api/v1/manifest`.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn run_pull(config: &PullConfig) -> Result<PullSummary, BoxError> {
    install_ring_crypto_provider();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let existing_state = load_sync_state(&config.state_path)?;
    let reusable_state = existing_state.filter(|state| {
        state.version == 1
            && state.target == config.target.as_str()
            && state.record_type == config.record_type
            && state.locale == config.locale
    });

    // Fetch the full manifest (filtered by locale only) even when `--type` is set
    // so changes to referenced components or taxonomies still cascade into the
    // selected type during incremental pulls.
    let mut manifest_url = format!("{}/api/v1/manifest", config.base_url);
    if let Some(locale) = &config.locale {
        manifest_url.push_str("?locale=");
        manifest_url.push_str(&encode_query_value(locale));
    }

    let mut manifest_req = client.get(&manifest_url);
    if let Some(token) = &config.token {
        manifest_req =
            manifest_req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(state) = &reusable_state {
        if let Some(etag) = &state.manifest_etag {
            // Only send `If-None-Match` if every previously written file still exists on disk.
            let all_files_present = state
                .entries
                .values()
                .filter(|entry| !entry.file.is_empty())
                .all(|entry| config.out_dir.join(&entry.file).is_file());
            if all_files_present {
                manifest_req = manifest_req.header(reqwest::header::IF_NONE_MATCH, etag);
            }
        }
    }

    let manifest_resp = manifest_req
        .send()
        .await
        .map_err(|error| format!("failed to fetch manifest from {manifest_url}: {error}"))?;

    if manifest_resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        let count = reusable_state.as_ref().map_or(0, |state| {
            state
                .entries
                .values()
                .filter(|entry| !entry.file.is_empty())
                .count()
        });
        return Ok(PullSummary {
            target: config.target.as_str().to_string(),
            dry_run: config.dry_run,
            not_modified: true,
            schema_version: reusable_state.and_then(|state| state.schema_version),
            total_items: count,
            fetched: 0,
            unchanged: count,
            removed: 0,
            written_files: Vec::new(),
            removed_files: Vec::new(),
        });
    }

    if !manifest_resp.status().is_success() {
        let status = manifest_resp.status();
        let body = manifest_resp.text().await.unwrap_or_default();
        return Err(format!("manifest request returned HTTP {status}: {body}").into());
    }

    let new_etag = manifest_resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let manifest_bytes = manifest_resp.bytes().await?;
    let manifest: ManifestDocument = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("invalid manifest JSON from {manifest_url}: {error}"))?;

    let prev_entries = reusable_state.map_or_default(|state| state.entries);

    let matches_target = |item_type: &str| {
        config
            .record_type
            .as_deref()
            .is_none_or(|selected| selected == item_type)
    };

    // 1. Identify manifest keys, directly changed items, and removed items.
    let mut current_keys: BTreeSet<String> = BTreeSet::new();
    let mut changed_targets: BTreeSet<(String, String)> = BTreeSet::new();
    let mut directly_dirty: BTreeSet<String> = BTreeSet::new();

    for item in &manifest.items {
        let key = entry_key(item);
        current_keys.insert(key.clone());
        let is_selected = matches_target(&item.record_type);
        let expected_rel_path = if is_selected {
            target_relative_path(item)?
        } else {
            String::new()
        };
        match prev_entries.get(&key) {
            Some(prev)
                if prev.content_hash == item.content_hash
                    && (!is_selected
                        || (prev.file == expected_rel_path
                            && config.out_dir.join(&prev.file).is_file())) => {}
            _ => {
                directly_dirty.insert(key);
                changed_targets.insert((item.record_type.clone(), item.id.clone()));
            }
        }
    }

    let mut removed_files: Vec<String> = Vec::new();
    for (key, prev) in &prev_entries {
        if !current_keys.contains(key) {
            changed_targets.insert((prev.record_type.clone(), prev.id.clone()));
            if !prev.file.is_empty() {
                removed_files.push(prev.file.clone());
            }
        }
    }

    // 2. Cascade invalidation to selected records referencing any changed or removed target.
    let mut to_fetch_keys = directly_dirty;
    if !changed_targets.is_empty() {
        for item in &manifest.items {
            if !matches_target(&item.record_type) {
                continue;
            }
            let key = entry_key(item);
            if to_fetch_keys.contains(&key) {
                continue;
            }
            let references_changed = item.references.iter().any(|reference| {
                changed_targets.contains(&(reference.record_type.clone(), reference.id.clone()))
            }) || prev_entries.get(&key).is_some_and(|prev| {
                prev.references.iter().any(|reference| {
                    changed_targets.contains(&(reference.record_type.clone(), reference.id.clone()))
                })
            });
            if references_changed {
                to_fetch_keys.insert(key);
            }
        }
    }

    if !config.dry_run {
        fs::create_dir_all(&config.out_dir)?;
    }

    let mut new_entries: BTreeMap<String, SyncedEntry> = BTreeMap::new();
    let mut written_files: Vec<String> = Vec::new();
    let mut fetched_count = 0usize;
    let mut images = BTreeMap::new();
    let mut unchanged_count = 0usize;
    let mut selected_total = 0usize;
    let mut touched_sections: BTreeSet<String> = BTreeSet::new();

    for item in &manifest.items {
        let key = entry_key(item);
        if !matches_target(&item.record_type) {
            // Keep non-selected items in sync state purely for cross-type reference invalidation.
            new_entries.insert(
                key,
                SyncedEntry {
                    id: item.id.clone(),
                    record_type: item.record_type.clone(),
                    locale: item.resolved_locale.clone().or_else(|| item.locale.clone()),
                    content_hash: item.content_hash.clone(),
                    revision: item.revision,
                    file: String::new(),
                    references: item.references.clone(),
                },
            );
            continue;
        }
        selected_total += 1;
        let rel_path = target_relative_path(item)?;
        touched_sections.insert(item.record_type.clone());

        // If a record changed slug (renamed file), schedule the old tracked file for removal.
        if let Some(prev) = prev_entries.get(&key) {
            if !prev.file.is_empty() && prev.file != rel_path {
                removed_files.push(prev.file.clone());
            }
        }

        if !to_fetch_keys.contains(&key) {
            unchanged_count += 1;
            new_entries.insert(
                key,
                SyncedEntry {
                    id: item.id.clone(),
                    record_type: item.record_type.clone(),
                    locale: item.resolved_locale.clone().or_else(|| item.locale.clone()),
                    content_hash: item.content_hash.clone(),
                    revision: item.revision,
                    file: rel_path,
                    references: item.references.clone(),
                },
            );
            continue;
        }

        fetched_count += 1;
        written_files.push(rel_path.clone());

        if !config.dry_run {
            let record_json = fetch_record(&client, config, item).await?;
            fetch_images(&client, config, &record_json, &mut images).await?;
            let rendered = render_ssg_markdown(config.target, item, &record_json, &images)?;
            let dest = safe_join(&config.out_dir, &rel_path)?;
            write_file_atomic(&dest, rendered.as_bytes())?;
        }

        new_entries.insert(
            key,
            SyncedEntry {
                id: item.id.clone(),
                record_type: item.record_type.clone(),
                locale: item.resolved_locale.clone().or_else(|| item.locale.clone()),
                content_hash: item.content_hash.clone(),
                revision: item.revision,
                file: rel_path,
                references: item.references.clone(),
            },
        );
    }

    // For Zola, ensure each synced content-type directory has an `_index.md` section
    // file (without ever overwriting an operator-authored `_index.md`).
    if config.target == PullTarget::Zola && !config.dry_run {
        for section in &touched_sections {
            let index_rel = format!("{section}/_index.md");
            let index_path = safe_join(&config.out_dir, &index_rel)?;
            if !index_path.exists() {
                let title = humanise_heading(section);
                let section_content = format!("+++\ntitle = {}\n+++\n", toml_string(&title));
                write_file_atomic(&index_path, section_content.as_bytes())?;
            }
        }
    }

    // Remove only tracked files that are no longer referenced by any current entry.
    let active_files: BTreeSet<&str> = new_entries
        .values()
        .filter(|entry| !entry.file.is_empty())
        .map(|entry| entry.file.as_str())
        .collect();
    removed_files.sort();
    removed_files.dedup();
    removed_files.retain(|file| !active_files.contains(file.as_str()));

    if !config.dry_run {
        for rel in &removed_files {
            if let Ok(path) = safe_join(&config.out_dir, rel) {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }

        let next_state = SyncState {
            version: 1,
            target: config.target.as_str().to_string(),
            record_type: config.record_type.clone(),
            locale: config.locale.clone(),
            manifest_etag: new_etag,
            schema_version: Some(manifest.schema_version.clone()),
            entries: new_entries,
        };
        let state_json = format!("{}\n", serde_json::to_string_pretty(&next_state)?);
        write_file_atomic(&config.state_path, state_json.as_bytes())?;
    }

    Ok(PullSummary {
        target: config.target.as_str().to_string(),
        dry_run: config.dry_run,
        not_modified: false,
        schema_version: Some(manifest.schema_version),
        total_items: selected_total,
        fetched: fetched_count,
        unchanged: unchanged_count,
        removed: removed_files.len(),
        written_files,
        removed_files,
    })
}

/// Adds the images used in the record's rich text to `images`, with absolute addresses.
/// An image that is not public stays `None` and is left out of the page.
async fn fetch_images(
    client: &reqwest::Client,
    config: &PullConfig,
    envelope: &Value,
    images: &mut BTreeMap<String, Option<Value>>,
) -> Result<(), BoxError> {
    let documents = envelope.get("data").and_then(Value::as_object);
    for (_, id) in documents
        .into_iter()
        .flat_map(Map::values)
        .filter(|value| is_richtext_doc(value))
        .flat_map(|document| schema::rich_text::media_references(document, ""))
    {
        if images.contains_key(&id) {
            continue;
        }
        let url = format!(
            "{}/api/v1/content/{}/{}",
            config.base_url,
            schema::MEDIA_TYPE,
            encode_path_segment(&id)
        );
        let mut request = client.get(&url);
        if let Some(token) = &config.token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("failed to fetch image {url}: {error}"))?;
        let asset = if response.status() == reqwest::StatusCode::NOT_FOUND {
            eprintln!("warning: image {id} is not published and was left out");
            None
        } else {
            let bytes = response.error_for_status()?.bytes().await?;
            let media: Value = serde_json::from_slice(&bytes)?;
            application::media::asset_json(&id, &media["data"], true, &[], None).map(|mut asset| {
                let path = asset["url"].as_str().unwrap_or_default();
                asset["url"] = format!("{}{path}", config.base_url).into();
                asset
            })
        };
        images.insert(id, asset);
    }
    Ok(())
}

async fn fetch_record(
    client: &reqwest::Client,
    config: &PullConfig,
    item: &ManifestItem,
) -> Result<Value, BoxError> {
    let mut url = format!(
        "{}/api/v1/content/{}/{}",
        config.base_url,
        encode_path_segment(&item.record_type),
        encode_path_segment(&item.id)
    );
    let mut params: Vec<String> = Vec::new();
    let effective_locale = config
        .locale
        .as_deref()
        .or(item.resolved_locale.as_deref())
        .or(item.locale.as_deref());
    if let Some(loc) = effective_locale {
        params.push(format!("locale={}", encode_query_value(loc)));
    }
    if let Some(expand) = &config.expand {
        params.push(format!("expand={}", encode_query_value(expand)));
    }
    if !params.is_empty() {
        url.push('?');
        url.push_str(&params.join("&"));
    }

    let mut req = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(token) = &config.token {
        req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let resp = req
        .send()
        .await
        .map_err(|error| format!("failed to fetch record {url}: {error}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("fetching {url} returned HTTP {status}: {body}").into());
    }
    let bytes = resp.bytes().await?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid JSON from {url}: {error}"))?;
    Ok(value)
}

fn render_ssg_markdown(
    target: PullTarget,
    item: &ManifestItem,
    envelope: &Value,
    images: &BTreeMap<String, Option<Value>>,
) -> Result<String, BoxError> {
    let resolve = |id: &str| {
        images
            .get(id)?
            .as_ref()
            .and_then(application::media::image_source)
    };
    let expanded: BTreeMap<&str, &str> = envelope
        .get("_expanded")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|record| {
            let data = &record["data"];
            let label = data["title"].as_str().or_else(|| data["name"].as_str());
            Some((record["id"].as_str()?, label?))
        })
        .collect();
    let resolver = Resolver {
        image: &resolve,
        record: &|id| {
            let label = expanded.get(id).map(ToString::to_string);
            if label.is_none() {
                eprintln!(
                    "warning: {}/{}: the card for record {id} was left out; name its rich text \
                     field in --expand, and check that the record is published and has a title or name",
                    item.record_type, item.id
                );
            }
            label
        },
    };
    let data = envelope
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let title = data
        .get("title")
        .or_else(|| data.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || item.slug.clone().unwrap_or_else(|| item.id.clone()),
            str::to_owned,
        );

    let mut body_parts: Vec<String> = Vec::new();
    let mut frontmatter_fields: Map<String, Value> = Map::new();

    for (key, value) in &data {
        if is_richtext_doc(value) {
            let md = schema::rich_text::render_markdown(value, resolver);
            if !md.trim().is_empty() {
                body_parts.push(md);
            }
            continue;
        }
        frontmatter_fields.insert(key.clone(), value.clone());
    }

    let body = body_parts.join("\n\n");
    let created_at = envelope
        .get("created_at")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let updated_at = envelope
        .get("updated_at")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| (!item.updated_at.is_empty()).then_some(item.updated_at.as_str()));

    match target {
        PullTarget::Zola => Ok(render_zola_page(
            item,
            &title,
            created_at,
            updated_at,
            &frontmatter_fields,
            envelope.get("_expanded"),
            &body,
        )),
        PullTarget::Hugo => render_hugo_page(
            item,
            &title,
            created_at,
            updated_at,
            &frontmatter_fields,
            envelope.get("_expanded"),
            &body,
        ),
    }
}

fn render_zola_page(
    item: &ManifestItem,
    title: &str,
    created_at: Option<&str>,
    updated_at: Option<&str>,
    fields: &Map<String, Value>,
    expanded: Option<&Value>,
    body: &str,
) -> String {
    let mut out = String::from("+++\n");
    let _ = writeln!(out, "title = {}", toml_string(title));
    if let Some(slug) = &item.slug {
        let _ = writeln!(out, "slug = {}", toml_string(slug));
    }
    if let Some(date) = created_at.and_then(extract_rfc3339_date) {
        let _ = writeln!(out, "date = {date}");
    }
    if let Some(updated) = updated_at.and_then(extract_rfc3339_date) {
        let _ = writeln!(out, "updated = {updated}");
    }
    out.push_str("\n[extra]\n");
    let _ = writeln!(out, "seder_id = {}", toml_string(&item.id));
    let _ = writeln!(out, "seder_type = {}", toml_string(&item.record_type));
    let _ = writeln!(out, "seder_revision = {}", item.revision);
    let _ = writeln!(
        out,
        "seder_content_hash = {}",
        toml_string(&item.content_hash)
    );
    if let Some(loc) = item.resolved_locale.as_deref().or(item.locale.as_deref()) {
        let _ = writeln!(out, "seder_locale = {}", toml_string(loc));
    }

    // Emit flat scalar/array extra fields first, then nested objects as inline tables.
    for (key, value) in fields {
        if let Some(rendered) = toml_value(value) {
            let _ = writeln!(out, "{} = {rendered}", toml_key(key));
        }
    }
    if let Some(exp) = expanded {
        if let Some(rendered) = toml_value(exp) {
            let _ = writeln!(out, "seder_expanded = {rendered}");
        }
    }
    out.push_str("+++\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn render_hugo_page(
    item: &ManifestItem,
    title: &str,
    created_at: Option<&str>,
    updated_at: Option<&str>,
    fields: &Map<String, Value>,
    expanded: Option<&Value>,
    body: &str,
) -> Result<String, BoxError> {
    let mut fm = Map::new();
    fm.insert("title".to_string(), Value::String(title.to_string()));
    if let Some(slug) = &item.slug {
        fm.insert("slug".to_string(), Value::String(slug.clone()));
    }
    if let Some(date) = created_at {
        fm.insert("date".to_string(), Value::String(date.to_string()));
    }
    if let Some(lastmod) = updated_at {
        fm.insert("lastmod".to_string(), Value::String(lastmod.to_string()));
    }
    let mut params = Map::new();
    params.insert("seder_id".to_string(), Value::String(item.id.clone()));
    params.insert(
        "seder_type".to_string(),
        Value::String(item.record_type.clone()),
    );
    params.insert("seder_revision".to_string(), Value::from(item.revision));
    params.insert(
        "seder_content_hash".to_string(),
        Value::String(item.content_hash.clone()),
    );
    if let Some(loc) = item.resolved_locale.as_deref().or(item.locale.as_deref()) {
        params.insert("seder_locale".to_string(), Value::String(loc.to_string()));
    }
    for (key, value) in fields {
        params.insert(key.clone(), value.clone());
    }
    if let Some(exp) = expanded {
        params.insert("seder_expanded".to_string(), exp.clone());
    }
    fm.insert("params".to_string(), Value::Object(params));

    let yaml = serde_saphyr::to_string(&Value::Object(fm))?;
    let mut out = String::from("---\n");
    out.push_str(&yaml);
    if !yaml.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("---\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    Ok(out)
}

fn entry_key(item: &ManifestItem) -> String {
    let loc = item
        .resolved_locale
        .as_deref()
        .or(item.locale.as_deref())
        .unwrap_or("default");
    format!("{}:{}:{loc}", item.record_type, item.id)
}

fn target_relative_path(item: &ManifestItem) -> Result<String, String> {
    if !is_safe_segment(&item.record_type) {
        return Err(format!(
            "manifest returned unsafe record type {:?}",
            item.record_type
        ));
    }
    let stem = item
        .slug
        .as_deref()
        .filter(|slug| is_safe_segment(slug))
        .unwrap_or(&item.id);
    if !is_safe_segment(stem) {
        return Err(format!("manifest returned unsafe record stem {stem:?}"));
    }
    let file_name = match item.locale.as_deref() {
        Some(loc) if is_safe_segment(loc) => format!("{stem}.{loc}.md"),
        _ => format!("{stem}.md"),
    };
    Ok(format!("{}/{file_name}", item.record_type))
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains('\0')
}

fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(format!("refusing unsafe output path {relative:?}"));
    }
    Ok(root.join(rel))
}

fn write_file_atomic(dest: &Path, bytes: &[u8]) -> Result<(), BoxError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Err(error) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(error.into());
    }
    Ok(())
}

fn load_sync_state(path: &Path) -> Result<Option<SyncState>, BoxError> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let parsed: SyncState = serde_json::from_str(&raw)
                .map_err(|error| format!("corrupt sync state {}: {error}", path.display()))?;
            Ok(Some(parsed))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn is_richtext_doc(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("doc")
        && value.get("content").is_some_and(Value::is_array)
}

fn extract_rfc3339_date(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 10
        && trimmed.as_bytes()[4] == b'-'
        && trimmed.as_bytes()[7] == b'-'
        && trimmed[..4].bytes().all(|b| b.is_ascii_digit())
        && trimmed[5..7].bytes().all(|b| b.is_ascii_digit())
        && trimmed[8..10].bytes().all(|b| b.is_ascii_digit())
    {
        Some(&trimmed[..10])
    } else {
        None
    }
}

fn toml_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        key.to_string()
    } else {
        toml_string(key)
    }
}

fn toml_value(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(toml_string(s)),
        Value::Array(items) => {
            let rendered: Vec<String> = items.iter().filter_map(toml_value).collect();
            Some(format!("[{}]", rendered.join(", ")))
        }
        Value::Object(map) => {
            let pairs: Vec<String> = map
                .iter()
                .filter_map(|(k, v)| toml_value(v).map(|val| format!("{} = {val}", toml_key(k))))
                .collect();
            Some(format!("{{ {} }}", pairs.join(", ")))
        }
    }
}

fn humanise_heading(key: &str) -> String {
    let spaced = key.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => spaced,
    }
}

fn encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn encode_query_value(raw: &str) -> String {
    encode_path_segment(raw)
}

#[expect(
    deprecated,
    reason = "ring avoids aws-lc-sys C/CMake builds in single-binary and Docker images (ADR 0096)"
)]
fn install_ring_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admin::{self, settings::Runtime, AppState},
        graphql::{MutationRoot, QueryRoot},
    };
    use async_graphql::{EmptySubscription, Schema};
    use schema::Registry;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[test]
    fn partial_dates_stay_text_in_hugo_and_zola_front_matter() {
        let item: ManifestItem =
            serde_json::from_str(r#"{"id":"a","type":"events","revision":1,"content_hash":"h"}"#)
                .unwrap();
        let fields = serde_json::json!({"year": "2027", "season": "2027-05"});
        let fields = fields.as_object().unwrap();
        let hugo = render_hugo_page(&item, "T", None, None, fields, None, "").unwrap();
        let params: serde_json::Value = serde_saphyr::from_str(
            hugo.trim_start_matches("---\n")
                .split("---")
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(params["params"]["year"], "2027", "{hugo}");
        assert_eq!(params["params"]["season"], "2027-05", "{hugo}");
        let zola = render_zola_page(&item, "T", None, None, fields, None, "");
        assert!(zola.contains("year = \"2027\""), "{zola}");
        assert!(zola.contains("season = \"2027-05\""), "{zola}");
    }

    #[test]
    fn url_validation_allows_https_and_loopback_http_only() {
        assert!(validate_base_url("https://cms.example.org/").is_ok());
        assert!(validate_base_url("http://127.0.0.1:3000").is_ok());
        assert!(validate_base_url("http://localhost:3000").is_ok());
        assert!(validate_base_url("http://[::1]:3000").is_ok());
        assert!(validate_base_url("http://cms.example.org").is_err());
        assert!(validate_base_url("https://user:pass@cms.example.org").is_err());
        assert!(validate_base_url("https://cms.example.org/?a=1").is_err());
    }

    #[tokio::test]
    async fn incremental_pull_zola_and_hugo_short_circuit_304_cascade_references_and_preserve_manual_files(
    ) {
        let yaml = r#"
components:
  banners:
    name: Banners
    singular_name: Banner
    fields:
      headline: { type: text, required: true }
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      slug: { type: slug, uses: title }
      body: { type: richtext, records: [authors] }
      banner: { type: relation, to: banners }
"#;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo: Arc<dyn storage::Repository> = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let media_dir =
            std::env::temp_dir().join(format!("seder-pull-media-{}", std::process::id()));
        let service = Arc::new(
            application::ContentService::new(Arc::clone(&registry), Arc::clone(&repo))
                .with_media_store(application::media::MediaStore::new(&media_dir, 1024)),
        );
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let shown = service.upload_media("shown.png", png).await.unwrap();
        service.publish(&shown.id).await.unwrap();

        let author = service
            .create_draft("authors", serde_json::json!({"name": "Ada"}))
            .await
            .unwrap();
        service.publish(&author.id).await.unwrap();
        let banner = service
            .create_draft("banners", serde_json::json!({"headline": "Spring Sale"}))
            .await
            .unwrap();
        service.publish(&banner.id).await.unwrap();

        let article_a = service
            .create_draft(
                "articles",
                serde_json::json!({
                    "title": "First Post",
                    "body": {
                        "type": "doc",
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "Hello Zola" }] },
                            { "type": "image", "attrs": { "media": shown.id, "alt": "Pier" } },
                            { "type": "record", "attrs": { "type": "authors", "id": author.id } }
                        ]
                    },
                    "banner": banner.id
                }),
            )
            .await
            .unwrap();
        service.publish(&article_a.id).await.unwrap();

        let article_b = service
            .create_draft("articles", serde_json::json!({"title": "Second Post"}))
            .await
            .unwrap();
        service.publish(&article_b.id).await.unwrap();

        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            Arc::clone(&service),
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let runtime = Arc::new(Runtime::new(state.clone(), None));
        let app = admin::router(state, runtime, false);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_dir = std::env::temp_dir().join(format!(
            "seder-pull-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let zola_out = base_dir.join("zola");
        fs::create_dir_all(&zola_out).unwrap();
        let manual_readme = zola_out.join("README.md");
        fs::write(&manual_readme, "# Hand-authored note\n").unwrap();

        let zola_cfg = PullConfig {
            base_url: format!("http://{addr}"),
            target: PullTarget::Zola,
            out_dir: zola_out.clone(),
            state_path: zola_out.join(".seder-sync.json"),
            record_type: Some("articles".to_string()),
            locale: None,
            expand: Some("banner,body".to_string()),
            token: None,
            dry_run: false,
            json: false,
        };

        // Run 1: initial pull fetches both published articles with expanded banner and writes Zola TOML + _index.md.
        let run1 = run_pull(&zola_cfg).await.unwrap();
        assert!(!run1.not_modified);
        assert_eq!(run1.fetched, 2);
        assert_eq!(run1.removed, 0);
        let first_post = fs::read_to_string(zola_out.join("articles/first-post.md")).unwrap();
        assert!(
            first_post.starts_with("+++\ntitle = \"First Post\"\n"),
            "{first_post}"
        );
        assert!(first_post.contains("Hello Zola"), "{first_post}");
        let image = format!("http://{addr}/media/{}/original.png", shown.id);
        assert!(
            first_post.contains(&format!("![Pier]({image})")),
            "{first_post}"
        );
        assert!(first_post.contains("**Ada**"), "{first_post}");
        assert!(reqwest::get(&image).await.unwrap().status().is_success());
        assert!(first_post.contains("Spring Sale"), "{first_post}");
        assert!(zola_out.join("articles/_index.md").is_file());
        assert!(manual_readme.is_file());

        // Run 2: unchanged store short-circuits on 304 Not Modified with 0 fetches.
        let run2 = run_pull(&zola_cfg).await.unwrap();
        assert!(run2.not_modified);
        assert_eq!(run2.fetched, 0);
        assert_eq!(run2.unchanged, 2);
        assert_eq!(run2.removed, 0);

        // Run 3: update the referenced banner AND unpublish Second Post.
        // Banner changed across types -> dependent First Post must re-fetch via references cascade;
        // Second Post must be deleted; operator's README.md must remain untouched.
        service
            .update_draft(
                &banner.id,
                serde_json::json!({"headline": "Autumn Edition"}),
            )
            .await
            .unwrap();
        service.publish(&banner.id).await.unwrap();
        service.unpublish(&article_b.id).await.unwrap();

        // Dry-run first changes nothing on disk.
        let mut dry_cfg = zola_cfg.clone();
        dry_cfg.dry_run = true;
        let dry = run_pull(&dry_cfg).await.unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.fetched, 1);
        assert_eq!(dry.removed, 1);
        assert!(zola_out.join("articles/second-post.md").is_file());

        // Real incremental pull applies updates and removals.
        let run3 = run_pull(&zola_cfg).await.unwrap();
        assert!(!run3.not_modified);
        assert_eq!(
            run3.fetched, 1,
            "dependent article must re-fetch when referenced banner changes"
        );
        assert_eq!(run3.removed, 1, "unpublished second-post must be removed");
        assert!(!zola_out.join("articles/second-post.md").exists());
        assert!(
            manual_readme.is_file(),
            "operator files must never be deleted"
        );
        let updated_first = fs::read_to_string(zola_out.join("articles/first-post.md")).unwrap();
        assert!(updated_first.contains("Autumn Edition"), "{updated_first}");

        // Hugo target emits YAML `---` frontmatter.
        let hugo_out = base_dir.join("hugo");
        let hugo_cfg = PullConfig {
            base_url: format!("http://{addr}"),
            target: PullTarget::Hugo,
            out_dir: hugo_out.clone(),
            state_path: hugo_out.join(".seder-sync.json"),
            record_type: Some("articles".to_string()),
            locale: None,
            expand: None,
            token: None,
            dry_run: false,
            json: false,
        };
        let hugo_run = run_pull(&hugo_cfg).await.unwrap();
        assert_eq!(hugo_run.fetched, 1);
        let hugo_post = fs::read_to_string(hugo_out.join("articles/first-post.md")).unwrap();
        assert!(hugo_post.starts_with("---\n"), "{hugo_post}");
        assert!(hugo_post.contains("title: First Post"), "{hugo_post}");
        assert!(hugo_post.contains("Hello Zola"), "{hugo_post}");

        server.abort();
        let _ = fs::remove_dir_all(&base_dir);
        let _ = fs::remove_dir_all(&media_dir);
    }
}
