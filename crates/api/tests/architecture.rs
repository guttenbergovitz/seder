//! Architecture rules for the workspace: crate layering, framework purity of
//! the inner crates and Repository parity between the storage backends.
//!
//! The checks read manifests and sources as text, so they need no dependency
//! and run with the normal test suite.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

type Res<T> = io::Result<T>;

/// Dependency names declared in any `dependencies`, `dev-dependencies` or
/// `build-dependencies` section: plain tables, `[dependencies.foo]` tables and
/// `[target.<cfg>.*]` variants.
fn dependency_names(manifest: &str) -> Vec<String> {
    let mut in_deps = false;
    let mut names = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_end_matches(']').trim_start_matches('[');
            in_deps = false;
            for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if header == kind || header.ends_with(&format!(".{kind}")) {
                    in_deps = true;
                } else if let Some(name) = header
                    .strip_prefix(&format!("{kind}."))
                    .or_else(|| header.rsplit_once(&format!(".{kind}.")).map(|(_, n)| n))
                {
                    names.push(name.trim_matches(['"', '\'']).to_owned());
                }
            }
        } else if in_deps && !line.starts_with('#') {
            if let Some(end) = line.find(['=', '.', ' ']).filter(|end| *end > 0) {
                names.push(line[..end].trim_matches(['"', '\'']).to_owned());
            }
        }
    }
    names
}
fn manifest_dependencies(krate: &str) -> Res<Vec<String>> {
    let manifest = root().join("crates").join(krate).join("Cargo.toml");
    Ok(dependency_names(&fs::read_to_string(manifest)?))
}
fn rust_sources(krate: &str) -> Res<Vec<(PathBuf, String)>> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) -> Res<()> {
        for path in fs::read_dir(dir)?.flatten().map(|e| e.path()) {
            if path.is_dir() {
                walk(&path, out)?;
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = fs::read_to_string(&path)?;
                out.push((path, text));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&root().join("crates").join(krate).join("src"), &mut out)?;
    assert!(!out.is_empty(), "crates/{krate}/src has no .rs files");
    Ok(out)
}

fn assert_manifest_omits(krate: &str, forbidden: &[&str]) -> Res<()> {
    let deps = manifest_dependencies(krate)?;
    for name in forbidden {
        assert!(
            !deps.iter().any(|d| d == name),
            "crates/{krate}/Cargo.toml must not depend on `{name}` (layering: schema < storage < application < api)"
        );
    }
    Ok(())
}

fn assert_sources_omit(krate: &str, forbidden: &[&str]) -> Res<()> {
    for (path, text) in rust_sources(krate)? {
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for needle in forbidden {
                assert!(
                    !line.contains(needle),
                    "{}:{} uses `{needle}`, which is not allowed in the {krate} crate",
                    path.display(),
                    n + 1
                );
            }
        }
    }
    Ok(())
}

#[test]
fn crate_dependencies_point_inwards() -> Res<()> {
    assert_manifest_omits("schema", &["storage", "application", "api"])?;
    assert_manifest_omits("storage", &["application", "api"])?;
    assert_manifest_omits("application", &["api"])
}

#[test]
fn schema_and_storage_are_framework_free() -> Res<()> {
    let frameworks = ["axum", "async-graphql", "tower", "hyper"];
    let idents = ["axum", "async_graphql", "tower::", "hyper::"];
    for krate in ["schema", "storage"] {
        assert_manifest_omits(krate, &frameworks)?;
        assert_sources_omit(krate, &idents)?;
    }
    Ok(())
}

/// `axum` modules the application crate may use (ADR 0092).
const ALLOWED_AXUM: [&str; 3] = ["http", "response", "body"];
/// Items imported from `axum::` (also inside grouped `axum::{..}` imports) that
/// are not in [`ALLOWED_AXUM`], as `(line, item)`. Comment lines are ignored.
fn disallowed_axum_items(text: &str) -> Vec<(usize, String)> {
    let code: String = text
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("//") {
                ""
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut found = Vec::new();
    for (pos, _) in code.match_indices("axum::") {
        let rest = &code[pos + "axum::".len()..];
        let mut items = Vec::new();
        if let Some(group) = rest.strip_prefix('{') {
            let (mut depth, mut start) = (0_usize, 0);
            for (i, c) in group.char_indices() {
                match c {
                    '{' => depth += 1,
                    ',' | '}' if depth == 0 => {
                        items.push(&group[start..i]);
                        start = i + 1;
                        if c == '}' {
                            break;
                        }
                    }
                    '}' => depth -= 1,
                    _ => {}
                }
            }
        } else {
            items.push(rest);
        }
        let line = code[..pos].matches('\n').count() + 1;
        for item in items {
            let module: String = item
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !module.is_empty() && !ALLOWED_AXUM.contains(&module.as_str()) {
                found.push((line, format!("axum::{module}")));
            }
        }
    }
    found
}
#[test]
fn application_uses_only_axum_http_types() -> Res<()> {
    // The media use cases and tests use axum::http, axum::response and axum::body
    // types only; routing, extractors and GraphQL belong to the api crate.
    for (path, text) in rust_sources("application")? {
        let bad = disallowed_axum_items(&text);
        assert!(
            bad.is_empty(),
            "{} uses {bad:?}, which is not allowed in the application crate (only axum::http, axum::response, axum::body)",
            path.display()
        );
    }
    assert_sources_omit("application", &["async_graphql"])
}
/// `(TraitName, method_name)` pairs declared inside `impl <Trait> for <ty>` across every
/// `.rs` file in `crates/storage/src/<dir>`. Each `impl` block ends at the first line
/// that starts with `}`.
fn repository_methods(dir: &str, ty: &str) -> Res<BTreeSet<String>> {
    let base = root().join("crates/storage/src").join(dir);
    let mut methods = BTreeSet::new();
    let suffix = format!(" for {ty} {{");
    for entry in fs::read_dir(&base)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let text = fs::read_to_string(&path)?;
        let lines: Vec<&str> = text.lines().collect();
        let mut idx = 0;
        while idx < lines.len() {
            if let Some(prefix) = lines[idx].strip_prefix("impl ") {
                if let Some(trait_path) = prefix.strip_suffix(&suffix) {
                    let trait_name = trait_path.rsplit("::").next().unwrap_or(trait_path);
                    idx += 1;
                    while idx < lines.len() && !lines[idx].starts_with('}') {
                        if let Some(rest) = lines[idx].strip_prefix("    ") {
                            let rest = rest.strip_prefix("async ").unwrap_or(rest);
                            if let Some(fn_rest) = rest.strip_prefix("fn ") {
                                if let Some(name) = fn_rest.split(['(', '<']).next() {
                                    methods.insert(format!("{trait_name}::{name}"));
                                }
                            }
                        }
                        idx += 1;
                    }
                }
            }
            idx += 1;
        }
    }
    assert!(
        !methods.is_empty(),
        "no trait impl methods for `{ty}` found in {}",
        base.display()
    );
    Ok(methods)
}

#[test]
fn storage_backends_implement_the_same_repository_methods() -> Res<()> {
    let sqlite = repository_methods("sqlite", "SqliteRepository")?;
    let postgres = repository_methods("postgres", "PostgresRepository")?;
    let only_sqlite: Vec<_> = sqlite.difference(&postgres).collect();
    let only_postgres: Vec<_> = postgres.difference(&sqlite).collect();
    assert!(
        only_sqlite.is_empty() && only_postgres.is_empty(),
        "Repository parity broken: only in sqlite/ {only_sqlite:?}; only in postgres/ {only_postgres:?}"
    );
    Ok(())
}

#[test]
fn api_never_reaches_for_raw_service_repository() -> Res<()> {
    // `crates/api` must go through `ContentService` use-cases (or narrow `.identity()`),
    // never bypassing application rules via `.repository()` (`seder-4os.11`).
    assert_sources_omit("api", &[".repository()"])
}

#[test]
fn api_mutation_surfaces_require_transactional_audit() -> Res<()> {
    // Every user-facing content mutation surface (REST, GraphQL, MCP, Admin) must call an
    // `*_audited` ContentService method carrying a required `&AuditEvent` instead of an
    // unaudited convenience wrapper (`seder-hf5.5`).
    let unaudited = [
        ".create_draft(",
        ".create_draft_by(",
        ".update_draft(",
        ".update_draft_expected(",
        ".publish(",
        ".publish_expected(",
        ".publish_snapshot(",
        ".unpublish(",
        ".trash_record(",
    ];
    let api_src = root().join("crates/api/src");
    let mut files = Vec::new();
    for rel in ["graphql.rs", "mcp.rs"] {
        files.push(api_src.join(rel));
    }
    for dir in ["rest", "admin"] {
        for entry in fs::read_dir(api_src.join(dir))? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().is_none_or(|n| n != "tests.rs")
            {
                files.push(path);
            }
        }
    }
    let mut violations = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path)?;
        // Only inspect production code (stop at the first `#[cfg(test)]` module).
        let prod = text.split("#[cfg(test)]").next().unwrap_or(&text);
        for (idx, line) in prod.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for forbidden in unaudited {
                if line.contains(forbidden) {
                    violations.push(format!("{}:{}: {}", path.display(), idx + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "API mutation handlers must use transactional `*_audited` methods with a required `&AuditEvent`:\n{}",
        violations.join("\n")
    );
    Ok(())
}

#[test]
fn manifest_parser_reads_every_dependency_form() {
    let manifest = r#"
[package]
name = "x"
[dependencies]
plain = "1"
dotted.workspace = true
[dev-dependencies.tabled]
version = "1"
[target.'cfg(unix)'.dependencies]
unixy = "1"
[target.'cfg(feature = "a.b")'.dev-dependencies.targeted]
version = "1"
[build-dependencies]
builder = "1"
[features]
notdep = []
"#;
    assert_eq!(
        dependency_names(manifest),
        ["plain", "dotted", "tabled", "unixy", "targeted", "builder"]
    );
}
#[test]
fn axum_check_allows_http_and_rejects_the_rest() {
    assert!(disallowed_axum_items("use axum::{http::StatusCode, response::Response};").is_empty());
    assert!(
        disallowed_axum_items("use axum::http::{self, HeaderMap};\n// axum::Router").is_empty()
    );
    let bad = disallowed_axum_items(
        "use axum::{\n    http::StatusCode,\n    extract::Json,\n};\nlet r = axum::Router::new();",
    );
    assert_eq!(
        bad,
        [
            (1, "axum::extract".to_owned()),
            (5, "axum::Router".to_owned())
        ]
    );
}
