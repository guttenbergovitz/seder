//! CLI export and import for custom roles and permission matrices
//! (`seder roles export` / `seder roles import`, `seder-aze.58`).

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use storage::{AccessScope, FieldAccess, Repository, RoleDefinition, RolePermission};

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
    /// Absent in bundles exported before ADR 0085; defaults to no access.
    #[serde(default)]
    pub approve_scope: AccessScope,
    #[serde(default)]
    pub request_review_scope: AccessScope,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_rules: BTreeMap<String, FieldAccess>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportSummary {
    pub roles_upserted: usize,
    pub permissions_upserted: usize,
    pub skipped_admin: bool,
}

pub async fn run_cli(
    repo: &dyn Repository,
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
                            .ok_or("missing value after --format (expected 'yaml' or 'json')")?;
                        format = Some(parse_format(value)?);
                    }
                    "--output" | "-o" => {
                        idx += 1;
                        let path = args.get(idx).ok_or("missing path after --output")?;
                        output = Some(PathBuf::from(path));
                    }
                    other => {
                        return Err(format!("unknown option for `seder roles export`: {other}").into());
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
                    if let Some(parent) = path.parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent)?;
                        }
                    }
                    fs::write(&path, rendered)?;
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
            let mut dry_run = false;
            for arg in args.iter().skip(3) {
                if arg == "--dry-run" {
                    dry_run = true;
                } else if input_path.is_none() {
                    input_path = Some(PathBuf::from(arg));
                } else {
                    return Err(format!("unexpected argument for `seder roles import`: {arg}").into());
                }
            }
            let path = input_path
                .ok_or("usage: seder roles import <file.yaml|file.json> [--dry-run]")?;
            let raw = schema::read_document(&path)?;
            let bundle = parse_bundle(&raw, &path)?;
            let summary = import_roles(repo, &bundle, dry_run).await?;
            if dry_run {
                println!(
                    "Dry run OK: would upsert {} role(s) and {} permission rule(s){}.",
                    summary.roles_upserted,
                    summary.permissions_upserted,
                    if summary.skipped_admin {
                        " (built-in 'admin' role skipped)"
                    } else {
                        ""
                    }
                );
            } else {
                println!(
                    "Imported {} role(s) and {} permission rule(s){}.",
                    summary.roles_upserted,
                    summary.permissions_upserted,
                    if summary.skipped_admin {
                        " (built-in 'admin' role skipped)"
                    } else {
                        ""
                    }
                );
            }
            Ok(())
        }
        _ => Err(
            "usage:\n  seder roles export [--format yaml|json] [--output <file>] [--include-system]\n  seder roles import <file.yaml|file.json> [--dry-run]"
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

pub async fn export_roles(
    repo: &dyn Repository,
    include_system: bool,
) -> Result<RolesBundle, Box<dyn Error + Send + Sync>> {
    let mut roles = repo.list_roles().await?;
    roles.sort_by(|a, b| a.slug.cmp(&b.slug));

    let mut exported = Vec::new();
    for role in roles {
        if role.is_admin && !include_system {
            continue;
        }
        let mut perms = repo.list_role_permissions(&role.slug).await?;
        perms.sort_by(|a, b| a.record_type.cmp(&b.record_type));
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
                    approve_scope: p.approve_scope,
                    request_review_scope: p.request_review_scope,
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
        OutputFormat::Yaml => Ok(serde_yaml::to_string(bundle)?),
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
        serde_json::from_str(raw)?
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
    for role in &bundle.roles {
        if !is_valid_slug(&role.slug) {
            return Err(format!(
                "invalid role slug '{}' (use lowercase ASCII letters, digits, '-' or '_')",
                role.slug
            )
            .into());
        }
        if role.name.trim().is_empty() {
            return Err(format!("role '{}' must have a non-empty name", role.slug).into());
        }
        for perm in &role.permissions {
            if perm.record_type.trim().is_empty() {
                return Err(format!(
                    "permission entry on role '{}' has an empty record_type",
                    role.slug
                )
                .into());
            }
        }
    }
    Ok(bundle)
}

pub async fn import_roles(
    repo: &dyn Repository,
    bundle: &RolesBundle,
    dry_run: bool,
) -> Result<ImportSummary, Box<dyn Error + Send + Sync>> {
    let now = unix_now_string();
    let mut roles_upserted = 0;
    let mut permissions_upserted = 0;
    let mut skipped_admin = false;

    for item in &bundle.roles {
        let existing = repo.get_role(&item.slug).await?;
        if item.slug == "admin" || existing.as_ref().is_some_and(|role| role.is_admin) {
            skipped_admin = true;
            continue;
        }
        roles_upserted += 1;
        permissions_upserted += item.permissions.len();

        if dry_run {
            continue;
        }

        let is_system = existing.as_ref().is_some_and(|role| role.is_system);
        let created_at = existing
            .as_ref()
            .map_or_else(|| now.clone(), |role| role.created_at.clone());
        repo.upsert_role(RoleDefinition {
            slug: item.slug.clone(),
            name: item.name.trim().to_string(),
            description: item.description.clone(),
            is_system,
            is_admin: false,
            created_at,
            updated_at: now.clone(),
        })
        .await?;

        for perm in &item.permissions {
            repo.upsert_role_permission(RolePermission {
                role_slug: item.slug.clone(),
                record_type: perm.record_type.clone(),
                create_scope: perm.create_scope,
                read_scope: perm.read_scope,
                update_scope: perm.update_scope,
                delete_scope: perm.delete_scope,
                publish_scope: perm.publish_scope,
                approve_scope: perm.approve_scope,
                request_review_scope: perm.request_review_scope,
                field_rules: perm.field_rules.clone(),
            })
            .await?;
        }
    }

    Ok(ImportSummary {
        roles_upserted,
        permissions_upserted,
        skipped_admin,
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
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::sqlite::SqliteRepository;

    #[tokio::test]
    async fn exports_and_imports_custom_roles_in_yaml_and_json_and_protects_admin() {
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
        let dry = import_roles(&target, &parsed_yaml, true).await.unwrap();
        assert_eq!(dry.roles_upserted, 1);
        assert_eq!(dry.permissions_upserted, 1);
        assert!(target.get_role("contributor").await.unwrap().is_none());

        // Real import writes role + field rules, and skips built-in admin.
        let mut with_admin = parsed_json;
        with_admin.roles.push(ExportedRole {
            slug: "admin".into(),
            name: "Hijacked".into(),
            description: String::new(),
            permissions: Vec::new(),
        });
        let applied = import_roles(&target, &with_admin, false).await.unwrap();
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
}
