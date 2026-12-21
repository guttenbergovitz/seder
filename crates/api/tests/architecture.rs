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

/// Dependency names declared in `[dependencies]` and `[dev-dependencies]`.
fn manifest_dependencies(krate: &str) -> Res<Vec<String>> {
    let manifest = root().join("crates").join(krate).join("Cargo.toml");
    let mut in_deps = false;
    let mut names = Vec::new();
    for line in fs::read_to_string(manifest)?.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]" || line == "[dev-dependencies]";
        } else if in_deps && !line.starts_with('#') {
            if let Some(end) = line.find(['=', '.', ' ']).filter(|end| *end > 0) {
                names.push(line[..end].to_owned());
            }
        }
    }
    Ok(names)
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

#[test]
fn application_uses_only_axum_http_types() -> Res<()> {
    // The media use cases and tests use axum::http, axum::response and axum::body
    // types only; routing, extractors and GraphQL belong to the api crate.
    assert_sources_omit(
        "application",
        &[
            "axum::Router",
            "axum::extract",
            "axum::routing",
            "axum::{",
            "async_graphql",
        ],
    )
}

/// Function names declared inside `impl Repository for <ty>`, which ends at the
/// first line that starts with `}`.
fn repository_methods(file: &str, ty: &str) -> Res<BTreeSet<String>> {
    let path = root().join("crates/storage/src").join(file);
    let text = fs::read_to_string(&path)?;
    let header = format!("impl Repository for {ty} {{");
    let body = text
        .lines()
        .skip_while(|l| *l != header)
        .skip(1)
        .take_while(|l| !l.starts_with('}'));
    let methods: BTreeSet<String> = body
        .filter_map(|l| {
            let l = l.strip_prefix("    ")?;
            let l = l.strip_prefix("async ").unwrap_or(l);
            let rest = l.strip_prefix("fn ")?;
            Some(rest.split(['(', '<']).next()?.to_owned())
        })
        .collect();
    assert!(
        !methods.is_empty(),
        "no `{header}` methods found in {}",
        path.display()
    );
    Ok(methods)
}

#[test]
fn storage_backends_implement_the_same_repository_methods() -> Res<()> {
    let sqlite = repository_methods("sqlite.rs", "SqliteRepository")?;
    let postgres = repository_methods("postgres.rs", "PostgresRepository")?;
    let only_sqlite: Vec<_> = sqlite.difference(&postgres).collect();
    let only_postgres: Vec<_> = postgres.difference(&sqlite).collect();
    assert!(
        only_sqlite.is_empty() && only_postgres.is_empty(),
        "Repository parity broken: only in sqlite.rs {only_sqlite:?}; only in postgres.rs {only_postgres:?}"
    );
    Ok(())
}
