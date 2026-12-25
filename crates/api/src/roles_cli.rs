//! CLI export and import for custom roles and permission matrices
//! (`seder roles export` / `seder roles import`, `seder-aze.58`, ADR 0093).

use schema::Registry;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    error::Error,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use storage::{AccessScope, FieldAccess, RoleDefinition, RolePermission, RoleRepository};

const BUNDLE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Yaml,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolesBundle {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub roles: Vec<ExportedRole>,
}

fn default_version() -> u32 {
    BUNDLE_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportedRole {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<ExportedPermission>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportedPermission {
    pub record_type: String,
    pub create_scope: AccessScope,
    pub read_scope: AccessScope,
    pub update_scope: AccessScope,
    pub delete_scope: AccessScope,
    pub publish_scope: AccessScope,
    /// Absent in bundles exported before ADR 0085; defaults to `none` with an explicit warning.
    #[serde(default)]
    pub approve_scope: Option<AccessScope>,
    /// Absent in bundles exported before ADR 0085; defaults to `none` with an explicit warning.
    #[serde(default)]
    pub request_review_scope: Option<AccessScope>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_rules: BTreeMap<String, FieldAccess>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub roles_upserted: usize,
    pub permissions_upserted: usize,
    pub roles_pruned: usize,
    pub permissions_pruned: usize,
    pub leftover_roles: Vec<String>,
    pub leftover_permissions: Vec<(String, String)>,
    pub skipped_admin: bool,
    pub warnings: Vec<String>,
}

/// Options controlling `seder roles import`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    pub dry_run: bool,
    pub prune: bool,
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn run_cli(
    repo: &dyn RoleRepository,
    registry: Option<&Registry>,
    args: &[String],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    match args.get(2).map(String::as_str) {
        Some("export") => {
            let mut format: Option<OutputFormat> = None;
            let mut output: Option<PathBuf> = None;
            let mut include_system = false;
            let mut idx = 3;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--include-system" => include_system = true,
                    "--format" | "-f" => {
                        idx += 1;
                        let value = args
                            .get(idx)
                            .filter(|v| !v.starts_with('-'))
                            .ok_or("missing value after --format (expected 'yaml' or 'json')")?;
                        format = Some(parse_format(value)?);
                    }
                    "--output" | "-o" => {
                        idx += 1;
                        let path = args
                            .get(idx)
                            .filter(|v| !v.starts_with('-'))
                            .ok_or("missing path after --output")?;
                        output = Some(PathBuf::from(path));
                    }
                    other => {
                        return Err(
                            format!("unknown option for `seder roles export`: {other}").into()
                        );
                    }
                }
                idx += 1;
            }
            let effective_format = format.unwrap_or_else(|| {
                if output
                    .as_deref()
                    .and_then(|p| p.extension().and_then(|e| e.to_str()))
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    OutputFormat::Json
                } else {
                    OutputFormat::Yaml
                }
            });
            let bundle = export_roles(repo, include_system).await?;
            let rendered = serialize_bundle(&bundle, effective_format)?;
            match output {
                Some(path) => {
                    write_atomic(&path, rendered.as_bytes())?;
                    println!(
                        "Exported {} role(s) to '{}'.",
                        bundle.roles.len(),
                        path.display()
                    );
                }
                None => print!("{rendered}"),
            }
            Ok(())
        }
        Some("import") => {
            let mut input_path: Option<PathBuf> = None;
            let mut options = ImportOptions::default();
            for arg in args.iter().skip(3) {
                match arg.as_str() {
                    "--dry-run" => options.dry_run = true,
                    "--prune" => options.prune = true,
                    flag if flag.starts_with('-') => {
                        return Err(format!(
                            "unknown option for `seder roles import`: {flag}"
                        )
                        .into());
                    }
                    _ if input_path.is_none() => input_path = Some(PathBuf::from(arg)),
                    _ => {
                        return Err(
                            format!("unexpected argument for `seder roles import`: {arg}").into(),
                        );
                    }
                }
            }
            let path = input_path.ok_or(
                "usage: seder roles import <file.yaml|file.json> [--dry-run] [--prune]",
            )?;
            let registry =
                registry.ok_or("SCHEMA_PATH is required to validate roles during import")?;
            let raw = schema::read_document(&path)?;
            let bundle = parse_bundle(&raw, &path)?;
            let summary = import_roles(repo, registry, &bundle, options).await?;
            for warning in &summary.warnings {
                eprintln!("Warning: {warning}");
            }
            let prefix = if options.dry_run {
                "Dry run OK: would"
            } else {
                "Imported:"
            };
            println!(
                "{prefix} upsert {} role(s) and {} permission rule(s){}{}{}.",
                summary.roles_upserted,
                summary.permissions_upserted,
                if summary.roles_pruned > 0 || summary.permissions_pruned > 0 {
                    format!(
                        ", pruned {} role(s) and {} permission rule(s)",
                        summary.roles_pruned, summary.permissions_pruned
                    )
                } else {
                    String::new()
                },
                if summary.skipped_admin {
                    " (built-in 'admin' role skipped)"
                } else {
                    ""
                },
                if !options.prune
                    && (!summary.leftover_roles.is_empty()
                        || !summary.leftover_permissions.is_empty())
                {
                    format!(
                        " ({} role(s) and {} permission rule(s) outside bundle kept; pass --prune to revoke)",
                        summary.leftover_roles.len(),
                        summary.leftover_permissions.len()
                    )
                } else {
                    String::new()
                }
            );
            Ok(())
        }
        _ => Err(
            "usage:\n  seder roles export [--format yaml|json] [--output <file>] [--include-system]\n  seder roles import <file.yaml|file.json> [--dry-run] [--prune]"
                .into(),
        ),
    }
}

fn parse_format(raw: &str) -> Result<OutputFormat, Box<dyn Error + Send + Sync>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "yaml" | "yml" => Ok(OutputFormat::Yaml),
        "json" => Ok(OutputFormat::Json),
        other => Err(format!("unsupported format '{other}' (expected 'yaml' or 'json')").into()),
    }
}

/// Writes `bytes` to `path` via a sibling temporary file, fsyncing both file and parent
/// directory so an interrupted export never truncates or corrupts a previous export file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error + Send + Sync>> {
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
    let tmp = parent.join(format!(".roles-export-{}-{suffix}.tmp", std::process::id()));
    let write_res = (|| -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

/// Exports roles and their permissions from one consistent database snapshot.
pub async fn export_roles(
    repo: &dyn RoleRepository,
    include_system: bool,
) -> Result<RolesBundle, Box<dyn Error + Send + Sync>> {
    let snapshot = repo.export_roles_snapshot().await?;
    let mut exported = Vec::new();
    for (role, perms) in snapshot {
        if role.is_admin && !include_system {
            continue;
        }
        if role.is_system && !include_system && perms.is_empty() {
            continue;
        }
        exported.push(ExportedRole {
            slug: role.slug,
            name: role.name,
            description: role.description,
            permissions: perms
                .into_iter()
                .map(|p| ExportedPermission {
                    record_type: p.record_type,
                    create_scope: p.create_scope,
                    read_scope: p.read_scope,
                    update_scope: p.update_scope,
                    delete_scope: p.delete_scope,
                    publish_scope: p.publish_scope,
                    approve_scope: Some(p.approve_scope),
                    request_review_scope: Some(p.request_review_scope),
                    field_rules: p.field_rules,
                })
                .collect(),
        });
    }

    Ok(RolesBundle {
        version: BUNDLE_VERSION,
        roles: exported,
    })
}

pub fn serialize_bundle(
    bundle: &RolesBundle,
    format: OutputFormat,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    match format {
        OutputFormat::Yaml => Ok(serde_saphyr::to_string(bundle)?),
        OutputFormat::Json => {
            let mut json = serde_json::to_string_pretty(bundle)?;
            json.push('\n');
            Ok(json)
        }
    }
}

pub fn parse_bundle(raw: &str, path: &Path) -> Result<RolesBundle, Box<dyn Error + Send + Sync>> {
    let is_json = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let bundle: RolesBundle = if is_json {
        schema::parse_json_strict(raw)?
    } else {
        schema::parse_yaml(raw)?
    };
    if bundle.version != BUNDLE_VERSION {
        return Err(format!(
            "unsupported roles bundle version {} (expected {BUNDLE_VERSION})",
            bundle.version
        )
        .into());
    }
    let mut seen_roles: BTreeSet<String> = BTreeSet::new();
    for role in &bundle.roles {
        if !is_valid_slug(&role.slug) {
            return Err(format!(
                "invalid role slug '{}' (use lowercase ASCII letters, digits, '-' or '_')",
                role.slug
            )
            .into());
        }
        if !seen_roles.insert(role.slug.clone()) {
            return Err(format!("duplicate role slug '{}' in roles bundle", role.slug).into());
        }
        if role.name.trim().is_empty() {
            return Err(format!("role '{}' must have a non-empty name", role.slug).into());
        }
        let mut seen_types: BTreeSet<&str> = BTreeSet::new();
        for perm in &role.permissions {
            if perm.record_type.trim().is_empty() {
                return Err(format!(
                    "permission entry on role '{}' has an empty record_type",
                    role.slug
                )
                .into());
            }
            if !seen_types.insert(perm.record_type.as_str()) {
                return Err(format!(
                    "duplicate permission for record_type '{}' on role '{}'",
                    perm.record_type, role.slug
                )
                .into());
            }
        }
    }
    Ok(bundle)
}

/// Validates every role and permission rule against the active schema registry and rejects
/// duplicates or mutations of built-in system roles.
pub fn validate_bundle_against_registry(
    bundle: &RolesBundle,
    registry: &Registry,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut seen_roles: BTreeSet<&str> = BTreeSet::new();
    for role in &bundle.roles {
        if !seen_roles.insert(role.slug.as_str()) {
            return Err(format!("duplicate role slug '{}' in roles bundle", role.slug).into());
        }
        if role.slug == "admin" {
            continue;
        }
        let mut seen_types: BTreeSet<&str> = BTreeSet::new();
        for perm in &role.permissions {
            if !seen_types.insert(perm.record_type.as_str()) {
                return Err(format!(
                    "duplicate permission for record_type '{}' on role '{}'",
                    perm.record_type, role.slug
                )
                .into());
            }
            let Some(definition) = registry.get_type(&perm.record_type) else {
                return Err(format!(
                    "role '{}' references unknown record_type '{}' not defined in schema",
                    role.slug, perm.record_type
                )
                .into());
            };
            for field_name in perm.field_rules.keys() {
                if !definition.fields.contains_key(field_name) {
                    return Err(format!(
                        "role '{}' permission for '{}' references unknown field '{}'",
                        role.slug, perm.record_type, field_name
                    )
                    .into());
                }
            }
        }
    }
    Ok(())
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub async fn import_roles(
    repo: &dyn RoleRepository,
    registry: &Registry,
    bundle: &RolesBundle,
    options: ImportOptions,
) -> Result<ImportSummary, Box<dyn Error + Send + Sync>> {
    validate_bundle_against_registry(bundle, registry)?;

    let existing_snapshot = repo.export_roles_snapshot().await?;
    let existing_map: HashMap<String, (RoleDefinition, Vec<RolePermission>)> = existing_snapshot
        .into_iter()
        .map(|(role, perms)| (role.slug.clone(), (role, perms)))
        .collect();

    let now = unix_now_string();
    let mut roles_to_upsert: Vec<RoleDefinition> = Vec::new();
    let mut perms_to_upsert: Vec<RolePermission> = Vec::new();
    let mut bundle_role_slugs: BTreeSet<String> = BTreeSet::new();
    let mut bundle_perm_keys: BTreeSet<(String, String)> = BTreeSet::new();
    let mut skipped_admin = false;
    let mut warnings = Vec::new();

    for item in &bundle.roles {
        let existing = existing_map.get(&item.slug);
        if item.slug == "admin" || existing.is_some_and(|(role, _)| role.is_admin) {
            skipped_admin = true;
            continue;
        }
        let is_system = existing.is_some_and(|(role, _)| role.is_system)
            || matches!(item.slug.as_str(), "editor" | "viewer");
        if is_system {
            // Built-in non-admin system roles (`editor`, `viewer`) keep immutable role
            // metadata (name/description), while their per-type `permissions` round-trip
            // cleanly between environments.
            if let Some((stored, _)) = existing {
                let name_changed = !item.name.trim().is_empty() && item.name.trim() != stored.name;
                let desc_changed =
                    !item.description.is_empty() && item.description != stored.description;
                if name_changed || desc_changed {
                    return Err(format!(
                        "cannot modify built-in system role '{}' metadata via `seder roles import`; keep its built-in name/description or remove it from the bundle",
                        item.slug
                    )
                    .into());
                }
            }
            bundle_role_slugs.insert(item.slug.clone());
        } else {
            bundle_role_slugs.insert(item.slug.clone());
            let created_at =
                existing.map_or_else(|| now.clone(), |(role, _)| role.created_at.clone());
            roles_to_upsert.push(RoleDefinition {
                slug: item.slug.clone(),
                name: item.name.trim().to_string(),
                description: item.description.clone(),
                is_system: false,
                is_admin: false,
                created_at,
                updated_at: now.clone(),
            });
        }

        for perm in &item.permissions {
            let approve_scope = if let Some(scope) = perm.approve_scope {
                scope
            } else {
                warnings.push(format!(
                    "role '{}' permission for '{}' omits approve_scope; defaulting to 'none'",
                    item.slug, perm.record_type
                ));
                AccessScope::None
            };
            let request_review_scope = if let Some(scope) = perm.request_review_scope {
                scope
            } else {
                warnings.push(format!(
                        "role '{}' permission for '{}' omits request_review_scope; defaulting to 'none'",
                        item.slug, perm.record_type
                    ));
                AccessScope::None
            };
            bundle_perm_keys.insert((item.slug.clone(), perm.record_type.clone()));
            perms_to_upsert.push(RolePermission {
                role_slug: item.slug.clone(),
                record_type: perm.record_type.clone(),
                create_scope: perm.create_scope,
                read_scope: perm.read_scope,
                update_scope: perm.update_scope,
                delete_scope: perm.delete_scope,
                publish_scope: perm.publish_scope,
                approve_scope,
                request_review_scope,
                field_rules: perm.field_rules.clone(),
            });
        }
    }

    // Identify custom roles and permissions currently in storage that are absent from the bundle.
    // Built-in non-admin system roles are never pruned as roles, but if the bundle explicitly
    // declares them, stale custom permissions on them are tracked/pruned just like custom roles.
    let mut extra_roles: Vec<String> = Vec::new();
    let mut extra_permissions: Vec<(String, String)> = Vec::new();
    for (slug, (role, perms)) in &existing_map {
        if role.is_admin {
            continue;
        }
        if role.is_system {
            if bundle_role_slugs.contains(slug) {
                for perm in perms {
                    if !bundle_perm_keys.contains(&(slug.clone(), perm.record_type.clone())) {
                        extra_permissions.push((slug.clone(), perm.record_type.clone()));
                    }
                }
            }
            continue;
        }
        if bundle_role_slugs.contains(slug) {
            for perm in perms {
                if !bundle_perm_keys.contains(&(slug.clone(), perm.record_type.clone())) {
                    extra_permissions.push((slug.clone(), perm.record_type.clone()));
                }
            }
        } else {
            extra_roles.push(slug.clone());
        }
    }
    extra_roles.sort();
    extra_permissions.sort();

    let (prune_roles, prune_permissions, leftover_roles, leftover_permissions) = if options.prune {
        // Validate in-use role refusal identically in `--dry-run` and real `apply`.
        for slug in &extra_roles {
            if repo.count_users_with_role(slug).await? > 0 {
                return Err(Box::new(storage::AuthError::RoleInUse(slug.clone())));
            }
        }
        (extra_roles, extra_permissions, Vec::new(), Vec::new())
    } else {
        (Vec::new(), Vec::new(), extra_roles, extra_permissions)
    };

    if !options.dry_run {
        repo.apply_roles_bundle(
            &roles_to_upsert,
            &perms_to_upsert,
            &prune_permissions,
            &prune_roles,
        )
        .await?;
    }

    Ok(ImportSummary {
        roles_upserted: roles_to_upsert.len(),
        permissions_upserted: perms_to_upsert.len(),
        roles_pruned: prune_roles.len(),
        permissions_pruned: prune_permissions.len(),
        leftover_roles,
        leftover_permissions,
        skipped_admin,
        warnings,
    })
}

fn is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 64
        && slug.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

fn unix_now_string() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |_| "0".to_string(),
        |duration| duration.as_secs().to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::sqlite::SqliteRepository;

    fn sample_registry() -> Registry {
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      featured: {type: boolean}
  pages:
    name: Pages
    singular_name: Page
    fields:
      title: {type: text, required: true}
"#,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn exports_and_imports_custom_roles_in_yaml_and_json_and_protects_admin() {
        let registry = sample_registry();
        let source = SqliteRepository::connect(":memory:").await.unwrap();
        source
            .upsert_role(RoleDefinition {
                slug: "contributor".into(),
                name: "Contributor".into(),
                description: "Guest authors".into(),
                is_system: false,
                is_admin: false,
                created_at: "1".into(),
                updated_at: "1".into(),
            })
            .await
            .unwrap();
        let mut field_rules = BTreeMap::new();
        field_rules.insert("featured".into(), FieldAccess::Hidden);
        field_rules.insert("slug".into(), FieldAccess::ReadOnly);
        source
            .upsert_role_permission(RolePermission {
                role_slug: "contributor".into(),
                record_type: "articles".into(),
                create_scope: AccessScope::All,
                read_scope: AccessScope::Own,
                update_scope: AccessScope::Own,
                delete_scope: AccessScope::None,
                publish_scope: AccessScope::None,
                approve_scope: AccessScope::None,
                request_review_scope: AccessScope::None,
                field_rules,
            })
            .await
            .unwrap();

        let bundle = export_roles(&source, false).await.unwrap();
        assert_eq!(bundle.roles.len(), 1);
        assert_eq!(bundle.roles[0].slug, "contributor");
        assert_eq!(bundle.roles[0].permissions.len(), 1);

        let yaml = serialize_bundle(&bundle, OutputFormat::Yaml).unwrap();
        let json = serialize_bundle(&bundle, OutputFormat::Json).unwrap();
        let parsed_yaml = parse_bundle(&yaml, Path::new("roles.yaml")).unwrap();
        let parsed_json = parse_bundle(&json, Path::new("roles.json")).unwrap();
        assert_eq!(parsed_yaml, bundle);
        assert_eq!(parsed_json, bundle);

        // Dry run does not mutate target DB.
        let target = SqliteRepository::connect(":memory:").await.unwrap();
        let dry = import_roles(
            &target,
            &registry,
            &parsed_yaml,
            ImportOptions {
                dry_run: true,
                prune: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(dry.roles_upserted, 1);
        assert_eq!(dry.permissions_upserted, 1);
        assert!(dry.warnings.is_empty());
        assert!(target.get_role("contributor").await.unwrap().is_none());

        // Real import writes role + field rules, and skips built-in admin.
        let mut with_admin = parsed_json;
        with_admin.roles.push(ExportedRole {
            slug: "admin".into(),
            name: "Hijacked".into(),
            description: String::new(),
            permissions: Vec::new(),
        });
        let applied = import_roles(&target, &registry, &with_admin, ImportOptions::default())
            .await
            .unwrap();
        assert_eq!(applied.roles_upserted, 1);
        assert_eq!(applied.permissions_upserted, 1);
        assert!(applied.skipped_admin);

        let imported = target.get_role("contributor").await.unwrap().unwrap();
        assert_eq!(imported.name, "Contributor");
        let perms = target.list_role_permissions("contributor").await.unwrap();
        assert_eq!(perms.len(), 1);
        assert_eq!(perms[0].read_scope, AccessScope::Own);
        assert_eq!(
            perms[0].field_rules.get("featured"),
            Some(&FieldAccess::Hidden)
        );
        assert_eq!(
            perms[0].field_rules.get("slug"),
            Some(&FieldAccess::ReadOnly)
        );

        // Built-in admin remains untouched.
        let admin = target.get_role("admin").await.unwrap().unwrap();
        assert!(admin.is_admin);
        assert_ne!(admin.name, "Hijacked");
    }

    #[tokio::test]
    async fn dry_run_rejects_unknown_types_unknown_fields_duplicates_and_system_roles() {
        let registry = sample_registry();
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let dry = ImportOptions {
            dry_run: true,
            prune: false,
        };

        // Unknown record_type fails in dry-run.
        let bad_type = RolesBundle {
            version: 1,
            roles: vec![ExportedRole {
                slug: "writer".into(),
                name: "Writer".into(),
                description: String::new(),
                permissions: vec![ExportedPermission {
                    record_type: "nonexistent".into(),
                    create_scope: AccessScope::All,
                    read_scope: AccessScope::All,
                    update_scope: AccessScope::Own,
                    delete_scope: AccessScope::None,
                    publish_scope: AccessScope::None,
                    approve_scope: Some(AccessScope::None),
                    request_review_scope: Some(AccessScope::None),
                    field_rules: BTreeMap::new(),
                }],
            }],
        };
        let err = import_roles(&repo, &registry, &bad_type, dry)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("unknown record_type 'nonexistent'"),
            "{err}"
        );

        // Unknown field in field_rules fails in dry-run.
        let mut bad_fields = BTreeMap::new();
        bad_fields.insert("ghost_field".into(), FieldAccess::Hidden);
        let bad_field_bundle = RolesBundle {
            version: 1,
            roles: vec![ExportedRole {
                slug: "writer".into(),
                name: "Writer".into(),
                description: String::new(),
                permissions: vec![ExportedPermission {
                    record_type: "articles".into(),
                    create_scope: AccessScope::All,
                    read_scope: AccessScope::All,
                    update_scope: AccessScope::Own,
                    delete_scope: AccessScope::None,
                    publish_scope: AccessScope::None,
                    approve_scope: Some(AccessScope::None),
                    request_review_scope: Some(AccessScope::None),
                    field_rules: bad_fields,
                }],
            }],
        };
        let err = import_roles(&repo, &registry, &bad_field_bundle, dry)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("unknown field 'ghost_field'"),
            "{err}"
        );

        // Duplicate role slug rejected by parse_bundle and validate_bundle.
        let dup_yaml = r#"
version: 1
roles:
  - slug: writer
    name: Writer A
  - slug: writer
    name: Writer B
"#;
        let err = parse_bundle(dup_yaml, Path::new("roles.yaml")).unwrap_err();
        assert!(err.to_string().contains("duplicate role slug"), "{err}");

        // Mutating a non-admin built-in system role ('editor' or 'viewer') is refused.
        let editor_bundle = RolesBundle {
            version: 1,
            roles: vec![ExportedRole {
                slug: "editor".into(),
                name: "Modified Editor".into(),
                description: String::new(),
                permissions: Vec::new(),
            }],
        };
        let err = import_roles(&repo, &registry, &editor_bundle, dry)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("built-in system role 'editor'"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn prune_revokes_extra_grants_and_missing_scopes_emit_warnings() {
        let registry = sample_registry();
        let repo = SqliteRepository::connect(":memory:").await.unwrap();

        let full = RolesBundle {
            version: 1,
            roles: vec![
                ExportedRole {
                    slug: "writer".into(),
                    name: "Writer".into(),
                    description: String::new(),
                    permissions: vec![
                        ExportedPermission {
                            record_type: "articles".into(),
                            create_scope: AccessScope::All,
                            read_scope: AccessScope::All,
                            update_scope: AccessScope::Own,
                            delete_scope: AccessScope::None,
                            publish_scope: AccessScope::None,
                            approve_scope: Some(AccessScope::All),
                            request_review_scope: Some(AccessScope::Own),
                            field_rules: BTreeMap::new(),
                        },
                        ExportedPermission {
                            record_type: "pages".into(),
                            create_scope: AccessScope::None,
                            read_scope: AccessScope::All,
                            update_scope: AccessScope::None,
                            delete_scope: AccessScope::None,
                            publish_scope: AccessScope::None,
                            approve_scope: Some(AccessScope::None),
                            request_review_scope: Some(AccessScope::None),
                            field_rules: BTreeMap::new(),
                        },
                    ],
                },
                ExportedRole {
                    slug: "obsolete".into(),
                    name: "Obsolete".into(),
                    description: String::new(),
                    permissions: Vec::new(),
                },
            ],
        };
        import_roles(&repo, &registry, &full, ImportOptions::default())
            .await
            .unwrap();

        // Reduced legacy bundle omits `pages`, `obsolete`, and `approve_scope`/`request_review_scope`.
        let legacy_yaml = r#"
version: 1
roles:
  - slug: writer
    name: Writer
    permissions:
      - record_type: articles
        create_scope: all
        read_scope: all
        update_scope: own
        delete_scope: none
        publish_scope: none
"#;
        let reduced = parse_bundle(legacy_yaml, Path::new("roles.yaml")).unwrap();

        // Without --prune: leftover role & permission are reported, and omitted scopes warn.
        let keep = import_roles(
            &repo,
            &registry,
            &reduced,
            ImportOptions {
                dry_run: true,
                prune: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(keep.leftover_roles, vec!["obsolete".to_string()]);
        assert_eq!(
            keep.leftover_permissions,
            vec![("writer".to_string(), "pages".to_string())]
        );
        assert_eq!(keep.warnings.len(), 2);

        // With --prune: revokes `pages` permission and removes `obsolete` role atomically.
        let pruned = import_roles(
            &repo,
            &registry,
            &reduced,
            ImportOptions {
                dry_run: false,
                prune: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(pruned.roles_pruned, 1);
        assert_eq!(pruned.permissions_pruned, 1);
        assert!(repo.get_role("obsolete").await.unwrap().is_none());
        let writer_perms = repo.list_role_permissions("writer").await.unwrap();
        assert_eq!(writer_perms.len(), 1);
        assert_eq!(writer_perms[0].record_type, "articles");
    }

    #[test]
    fn write_atomic_replaces_file_cleanly_without_leaving_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "seder-roles-atomic-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("roles.yaml");
        write_atomic(&path, b"first").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(Result::ok).collect();
        assert_eq!(entries.len(), 1, "no temporary files should remain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn customised_system_role_permissions_round_trip_and_dry_run_refuses_in_use_prune() {
        use storage::{IdentityRepository, Role, User};

        let registry = sample_registry();
        let src = SqliteRepository::connect(":memory:").await.unwrap();
        let dst = SqliteRepository::connect(":memory:").await.unwrap();

        // Customise `editor` permissions on source and export both with and without --include-system.
        src.upsert_role_permission(RolePermission {
            role_slug: "editor".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::All,
            read_scope: AccessScope::All,
            update_scope: AccessScope::Own,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::Own,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::Own,
            field_rules: BTreeMap::from([("featured".into(), FieldAccess::ReadOnly)]),
        })
        .await
        .unwrap();

        let default_bundle = export_roles(&src, false).await.unwrap();
        assert!(default_bundle.roles.iter().any(|r| r.slug == "editor"));
        let full_bundle = export_roles(&src, true).await.unwrap();
        assert!(full_bundle.roles.iter().any(|r| r.slug == "editor"));
        assert!(full_bundle.roles.iter().any(|r| r.slug == "viewer"));

        // Pre-seed a stale `pages` permission on dst's `editor` and verify --prune cleans it up.
        dst.upsert_role_permission(RolePermission {
            role_slug: "editor".into(),
            record_type: "pages".into(),
            create_scope: AccessScope::All,
            read_scope: AccessScope::All,
            update_scope: AccessScope::All,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::None,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: BTreeMap::new(),
        })
        .await
        .unwrap();

        let summary = import_roles(
            &dst,
            &registry,
            &full_bundle,
            ImportOptions {
                dry_run: false,
                prune: true,
            },
        )
        .await
        .unwrap();
        assert!(summary.skipped_admin);
        assert_eq!(summary.permissions_upserted, 1);
        assert_eq!(summary.permissions_pruned, 1);
        let dst_perms = dst.list_role_permissions("editor").await.unwrap();
        assert_eq!(dst_perms.len(), 1);
        assert_eq!(dst_perms[0].record_type, "articles");
        assert_eq!(dst_perms[0].update_scope, AccessScope::Own);
        assert_eq!(
            dst_perms[0].field_rules.get("featured"),
            Some(&FieldAccess::ReadOnly)
        );
        // Default export bundle also round-trips cleanly.
        import_roles(&dst, &registry, &default_bundle, ImportOptions::default())
            .await
            .unwrap();

        // Dry-run with --prune MUST refuse pruning a custom role still assigned to a user.
        dst.upsert_role(RoleDefinition {
            slug: "in_use_role".into(),
            name: "In Use".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        dst.create_user(&User {
            id: "u-assigned".into(),
            username: "assigned".into(),
            email: None,
            password_hash: "x".into(),
            role: Role::Custom("in_use_role".into()),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        let err = import_roles(
            &dst,
            &registry,
            &default_bundle,
            ImportOptions {
                dry_run: true,
                prune: true,
            },
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("in_use_role"),
            "dry-run --prune must refuse pruning a role assigned to users: {err}"
        );
    }
}
