//! Guarantees verification matrix mapped 1:1 to
//! `docs-site/content/developer-guide/guarantees.md` (ADR 0093).
//!
//! Each test exercises a concrete, observable guarantee through either the
//! compiled `seder` CLI binary or the shared `application` + `storage` layer.
//! PostgreSQL parity for storage-level invariants (migrations, atomic bundles,
//! slug claims, transactional audit, outbox, lock timeout, and pool recovery)
//! lives in `crates/storage/src/postgres/` and runs in CI against live
//! PostgreSQL 16.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use application::{AccessScope, Action, ApplicationError, ContentService, FieldAccess, TypePolicy};
use schema::Registry;
use serde_json::json;
use storage::prelude::*;
use storage::sqlite::SqliteRepository;

type Res<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

fn seder_bin() -> &'static str {
    env!("CARGO_BIN_EXE_seder")
}

fn scratch_dir(label: &str) -> Res<PathBuf> {
    let mut rand = [0_u8; 6];
    getrandom::fill(&mut rand).map_err(|e| format!("random bytes: {e}"))?;
    let hex: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("seder-guarantees-{label}-{hex}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn run_seder(args: &[&str], envs: &[(&str, &str)]) -> Res<std::process::Output> {
    let mut cmd = Command::new(seder_bin());
    cmd.args(args);
    // Clear inherited env vars that could interfere with isolated CLI runs.
    for key in [
        "DATABASE_URL",
        "SCHEMA_PATH",
        "ACCEPT_SCHEMA_CHANGE",
        "SEDER_WEBHOOK_SECRET",
    ] {
        cmd.env_remove(key);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    Ok(cmd.output()?)
}

fn base_schema_yaml() -> &'static str {
    r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name:
        type: text
        required: true
      slug:
        type: slug
        required: true
  articles:
    name: Articles
    singular_name: Article
    permissions:
      hidden_from_public: [internal_notes]
    fields:
      title:
        type: text
        required: true
      slug:
        type: slug
        required: true
      internal_notes:
        type: text
      author:
        type: relation
        to: authors
"#
}

fn registry_from_yaml(yaml: &str) -> Res<Arc<Registry>> {
    let registry = Registry::from_yaml(yaml)?;
    Ok(Arc::new(registry))
}

async fn memory_service(yaml: &str) -> Res<(Arc<SqliteRepository>, ContentService)> {
    let registry = registry_from_yaml(yaml)?;
    let repo = Arc::new(SqliteRepository::connect(":memory:").await?);
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo) as Arc<dyn Repository>,
    );
    Ok((repo, service))
}

/// G01 — Schema drift: incompatible stored data blocks startup / `schema-plan`
/// even when `ACCEPT_SCHEMA_CHANGE=1` is set.
#[tokio::test]
async fn g01_schema_drift_refuses_incompatible_stored_data() -> Res {
    let dir = scratch_dir("g01")?;
    let db = dir.join("cms.db");
    let db_str = db.to_str().ok_or("non-utf8 db path")?;
    let schema_v1 = dir.join("schema-v1.yaml");
    let schema_v2 = dir.join("schema-v2.yaml");

    fs::write(&schema_v1, base_schema_yaml())?;
    let registry_v1 = registry_from_yaml(base_schema_yaml())?;
    let repo = Arc::new(SqliteRepository::connect(db_str).await?);
    repo.set_schema_checkpoint_if(
        None,
        "v1-checkpoint",
        &serde_json::to_string(registry_v1.as_ref())?,
        &serde_json::to_string(&registry_v1.forms)?,
    )
    .await?;
    let service = ContentService::new(registry_v1, repo);
    service
        .create_draft("authors", json!({ "name": "Ada", "slug": "ada" }))
        .await?;

    // Tighten schema so existing stored `authors` record violates a new required field.
    fs::write(
        &schema_v2,
        r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name:
        type: text
        required: true
      slug:
        type: slug
        required: true
      biography:
        type: text
        required: true
"#,
    )?;
    let schema_v2_str = schema_v2.to_str().ok_or("non-utf8 schema path")?;

    let out = run_seder(
        &["schema-plan"],
        &[
            ("DATABASE_URL", db_str),
            ("SCHEMA_PATH", schema_v2_str),
            ("ACCEPT_SCHEMA_CHANGE", "1"),
        ],
    )?;
    assert!(
        !out.status.success(),
        "schema-plan must refuse invalid stored data even with ACCEPT_SCHEMA_CHANGE=1; stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G02 — Offline verification: `seder verify --json` exits 0 on a clean store and
/// exits 1 when store drift exists, without writing to the database.
#[tokio::test]
async fn g02_offline_verify_passes_clean_and_detects_drift_read_only() -> Res {
    let dir = scratch_dir("g02")?;
    let db = dir.join("cms.db");
    let db_str = db.to_str().ok_or("non-utf8 db path")?;
    let schema_file = dir.join("schema.yaml");
    fs::write(&schema_file, base_schema_yaml())?;
    let schema_str = schema_file.to_str().ok_or("non-utf8 schema path")?;

    let registry = registry_from_yaml(base_schema_yaml())?;
    let repo = Arc::new(SqliteRepository::connect(db_str).await?);
    let service = ContentService::new(registry, Arc::clone(&repo) as Arc<dyn Repository>);
    let author = service
        .create_draft("authors", json!({ "name": "Ada", "slug": "ada" }))
        .await?;
    service.publish(&author.id).await?;

    let clean = run_seder(
        &["verify", "--json"],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_str)],
    )?;
    assert!(
        clean.status.success(),
        "clean store should pass verify; stderr={}",
        String::from_utf8_lossy(&clean.stderr)
    );
    let clean_json: serde_json::Value = serde_json::from_slice(&clean.stdout)?;
    assert_eq!(clean_json["ok"], true);

    // Introduce slug_claims drift directly and confirm `verify` detects it read-only.
    repo.replace_slug_claims(
        &author.id,
        storage::ClaimScope::Record,
        None,
        storage::ClaimSource::Draft,
        Vec::new(),
    )
    .await?;
    let drifted = run_seder(
        &["verify", "--json"],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_str)],
    )?;
    assert_eq!(
        drifted.status.code(),
        Some(1),
        "drifted store must exit 1; stdout={}",
        String::from_utf8_lossy(&drifted.stdout)
    );
    let drifted_json: serde_json::Value = serde_json::from_slice(&drifted.stdout)?;
    assert_eq!(drifted_json["ok"], false);
    assert!(
        drifted_json["issues"]
            .as_array()
            .is_some_and(|issues| !issues.is_empty()),
        "drifted store must report at least one issue"
    );

    // Runtime / CLI error (missing SQLite database) must exit 2 and still emit valid JSON with --json.
    let missing_db = dir.join("does-not-exist.db");
    let missing_db_str = missing_db.to_str().ok_or("non-utf8 missing db path")?;
    let runtime_err = run_seder(
        &["verify", "--json"],
        &[
            ("DATABASE_URL", missing_db_str),
            ("SCHEMA_PATH", schema_str),
        ],
    )?;
    assert_eq!(
        runtime_err.status.code(),
        Some(2),
        "runtime verify error must exit 2; stderr={}",
        String::from_utf8_lossy(&runtime_err.stderr)
    );
    let err_json: serde_json::Value = serde_json::from_slice(&runtime_err.stdout)?;
    assert_eq!(err_json["ok"], false);
    assert!(
        err_json["error"]
            .as_str()
            .is_some_and(|msg| !msg.is_empty()),
        "verify --json error output must include non-empty error string: {err_json}"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G02c — Offline verification on PostgreSQL: `seder verify --json` runs strictly read-only
/// inside a `REPEATABLE READ READ ONLY` snapshot against live PostgreSQL, exiting `0` when
/// clean and `1` when drift is injected.
#[tokio::test]
#[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p api --test guarantees_matrix -- --ignored"]
async fn g02c_postgres_verify_passes_clean_and_detects_drift_read_only() -> Res {
    assert!(
        std::env::var("TEST_POSTGRES").is_ok(),
        "set TEST_POSTGRES=1 when running ignored PostgreSQL tests"
    );
    let base_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgresql://postgres:postgres@localhost:5432/seder_test".to_string());
    assert!(
        base_url.starts_with("postgres://") || base_url.starts_with("postgresql://"),
        "DATABASE_URL for CLI PostgreSQL test must be a postgres:// or postgresql:// URI, got '{base_url}'"
    );

    let dir = scratch_dir("g02-pg")?;
    let schema_file = dir.join("schema.yaml");
    fs::write(&schema_file, base_schema_yaml())?;
    let schema_str = schema_file.to_str().ok_or("non-utf8 schema path")?;

    let mut rand = [0_u8; 4];
    getrandom::fill(&mut rand).map_err(|e| format!("random bytes: {e}"))?;
    let suffix: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let pg_schema = format!("seder_verify_{suffix}");
    let scoped_url = storage::postgres::create_isolated_schema(&base_url, &pg_schema).await?;

    let registry = registry_from_yaml(base_schema_yaml())?;
    let repo = Arc::new(storage::postgres::PostgresRepository::connect(&scoped_url).await?);
    let service = ContentService::new(registry, Arc::clone(&repo) as Arc<dyn Repository>);
    let author = service
        .create_draft("authors", json!({ "name": "Ada PG", "slug": "ada-pg" }))
        .await?;
    service.publish(&author.id).await?;

    let clean = run_seder(
        &["verify", "--json"],
        &[("DATABASE_URL", &scoped_url), ("SCHEMA_PATH", schema_str)],
    )?;
    assert!(
        clean.status.success(),
        "clean PostgreSQL store must pass verify; stdout={} stderr={}",
        String::from_utf8_lossy(&clean.stdout),
        String::from_utf8_lossy(&clean.stderr)
    );
    let clean_json: serde_json::Value = serde_json::from_slice(&clean.stdout)?;
    assert_eq!(clean_json["ok"], true);

    // Inject slug_claims drift and confirm `seder verify --json` detects it read-only.
    repo.replace_slug_claims(
        &author.id,
        storage::ClaimScope::Record,
        None,
        storage::ClaimSource::Draft,
        Vec::new(),
    )
    .await?;
    let drifted = run_seder(
        &["verify", "--json"],
        &[("DATABASE_URL", &scoped_url), ("SCHEMA_PATH", schema_str)],
    )?;
    assert_eq!(
        drifted.status.code(),
        Some(1),
        "drifted PostgreSQL store must exit 1; stdout={}",
        String::from_utf8_lossy(&drifted.stdout)
    );
    let drifted_json: serde_json::Value = serde_json::from_slice(&drifted.stdout)?;
    assert_eq!(drifted_json["ok"], false);
    assert!(
        drifted_json["issues"]
            .as_array()
            .is_some_and(|issues| !issues.is_empty()),
        "drifted PostgreSQL store must report at least one issue"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G03 — Multi-instance schema checkpoint compare-and-swap prevents silent overwrites.
#[tokio::test]
async fn g03_multi_instance_schema_checkpoint_compare_and_set() -> Res {
    let repo = SqliteRepository::connect(":memory:").await?;
    assert!(
        repo.set_schema_checkpoint_if(None, "hash-1", "{}", "[]")
            .await?
    );
    assert!(
        !repo
            .set_schema_checkpoint_if(None, "hash-stale", "{}", "[]")
            .await?,
        "second writer racing from empty checkpoint must be rejected"
    );
    assert!(
        repo.set_schema_checkpoint_if(Some("hash-1"), "hash-2", "{}", "[]")
            .await?
    );
    assert_eq!(
        repo.get_metadata("schema_hash").await?.as_deref(),
        Some("hash-2")
    );
    Ok(())
}

/// G04 — Data migrations: real field-rename transform with dry-run classification, `--backup`,
/// atomic apply across draft and published snapshots, canonical checksum tamper detection,
/// and clean `seder verify` afterwards.
#[tokio::test]
async fn g04_data_migrations_dry_run_backup_apply_tamper_and_verify() -> Res {
    let dir = scratch_dir("g04")?;
    let db = dir.join("cms.db");
    let db_str = db.to_str().ok_or("non-utf8 db path")?;
    let backup = dir.join("pre-migration.db");
    let backup_str = backup.to_str().ok_or("non-utf8 backup path")?;
    let schema_v2 = dir.join("schema-v2.yaml");
    let mig_dir = dir.join("migrations");
    fs::create_dir_all(&mig_dir)?;

    let registry_v1 = registry_from_yaml(base_schema_yaml())?;
    let repo = Arc::new(SqliteRepository::connect(db_str).await?);
    repo.set_schema_checkpoint_if(
        None,
        "v1-checkpoint",
        &serde_json::to_string(registry_v1.as_ref())?,
        &serde_json::to_string(&registry_v1.forms)?,
    )
    .await?;
    let service = ContentService::new(registry_v1, Arc::clone(&repo) as Arc<dyn Repository>);
    let a = service
        .create_draft("authors", json!({ "name": "Ada", "slug": "ada" }))
        .await?;
    service.publish(&a.id).await?;
    drop(service);
    drop(repo);

    // Evolve schema: rename `authors.name` -> `authors.full_name`.
    let v2_yaml = base_schema_yaml().replace("      name:\n", "      full_name:\n");
    fs::write(&schema_v2, &v2_yaml)?;
    let schema_v2_str = schema_v2.to_str().ok_or("non-utf8 schema path")?;
    let mig_dir_str = mig_dir.to_str().ok_or("non-utf8 migrations path")?;

    let mig_file = mig_dir.join("0001_rename_name_to_full_name.yaml");
    fs::write(
        &mig_file,
        r#"
description: "Rename author name to full_name"
operations:
  - op: rename_field
    record_type: authors
    from: name
    to: full_name
"#,
    )?;

    let dry = run_seder(
        &["migrate", "--dir", mig_dir_str, "--dry-run"],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_v2_str)],
    )?;
    assert!(
        dry.status.success(),
        "migrate --dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!backup.exists(), "dry-run must not write backup");

    let apply = run_seder(
        &["migrate", "--dir", mig_dir_str, "--backup", backup_str],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_v2_str)],
    )?;
    assert!(
        apply.status.success(),
        "migrate apply failed: {}",
        String::from_utf8_lossy(&apply.stderr)
    );
    assert!(
        backup.exists(),
        "--backup must write a verified SQLite backup"
    );

    // Confirm both draft and published snapshots were genuinely transformed in storage.
    let migrated_repo = SqliteRepository::connect(db_str).await?;
    let migrated_draft = migrated_repo
        .read(&a.id)
        .await?
        .ok_or("migrated draft missing")?;
    let migrated_pub = migrated_repo
        .read_published(&a.id)
        .await?
        .ok_or("migrated published missing")?;
    assert_eq!(migrated_draft.data["full_name"], "Ada");
    assert!(migrated_draft.data.get("name").is_none());
    assert_eq!(migrated_pub.data["full_name"], "Ada");
    assert!(migrated_pub.data.get("name").is_none());
    drop(migrated_repo);

    let verify = run_seder(
        &["verify"],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_v2_str)],
    )?;
    assert!(
        verify.status.success(),
        "post-migration verify must pass: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    // Tampering with an already-applied migration file must be refused.
    fs::write(
        &mig_file,
        r#"
description: "Tampered"
operations:
  - op: rename_field
    record_type: authors
    from: name
    to: tampered_name
"#,
    )?;
    let tampered = run_seder(
        &["migrate", "--dir", mig_dir_str],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_v2_str)],
    )?;
    assert!(
        !tampered.status.success(),
        "tampered migration checksum must be refused"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G05 — Atomic bundle imports: `roles import` and `content import` roll back
/// completely on error and protect system roles.
#[tokio::test]
async fn g05_atomic_bundle_imports_roll_back_and_protect_system_roles() -> Res {
    let dir = scratch_dir("g05")?;
    let db = dir.join("cms.db");
    let db_str = db.to_str().ok_or("non-utf8 db path")?;
    let schema_file = dir.join("schema.yaml");
    fs::write(&schema_file, base_schema_yaml())?;
    let schema_str = schema_file.to_str().ok_or("non-utf8 schema path")?;

    // Initialise DB.
    let _repo = SqliteRepository::connect(db_str).await?;

    // 5a. Roles bundle referencing a system role name ("admin") must be refused.
    let bad_roles = dir.join("bad-roles.yaml");
    fs::write(
        &bad_roles,
        r#"
version: 1
roles:
  - name: custom_editor
    label: "Custom Editor"
    permissions:
      authors:
        read: all
  - name: admin
    label: "Shadow Admin"
    permissions: {}
"#,
    )?;
    let bad_roles_str = bad_roles.to_str().ok_or("non-utf8 roles path")?;
    let roles_out = run_seder(
        &["roles", "import", "--file", bad_roles_str],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_str)],
    )?;
    assert!(
        !roles_out.status.success(),
        "roles import touching system role must fail"
    );
    let repo = SqliteRepository::connect(db_str).await?;
    assert!(
        repo.get_role("custom_editor").await?.is_none(),
        "failed roles import must roll back earlier roles in the same bundle"
    );

    // 5b. Content bundle with a broken relation must roll back earlier records in the bundle.
    let content_dir = dir.join("bad-content");
    fs::create_dir_all(content_dir.join("authors"))?;
    fs::create_dir_all(content_dir.join("articles"))?;
    fs::write(
        content_dir.join("authors/ada.yaml"),
        r#"
id: author-ada
type: authors
published: true
data:
  name: "Ada"
  slug: "ada"
"#,
    )?;
    fs::write(
        content_dir.join("articles/broken.yaml"),
        r#"
id: article-broken
type: articles
published: true
data:
  title: "Broken Ref"
  slug: "broken-ref"
  author: "missing-author-id"
"#,
    )?;
    let content_dir_str = content_dir.to_str().ok_or("non-utf8 content path")?;
    let content_out = run_seder(
        &["content", "import", "--dir", content_dir_str],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_str)],
    )?;
    assert!(
        !content_out.status.success(),
        "content import with dangling relation must fail"
    );
    assert!(
        repo.read("author-ada").await?.is_none(),
        "failed content import must roll back earlier valid records in the bundle"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G06 — Draft isolation: saving a draft update never alters the live published snapshot.
#[tokio::test]
async fn g06_draft_isolation_preserves_live_published_snapshot() -> Res {
    let (_repo, service) = memory_service(base_schema_yaml()).await?;
    let created = service
        .create_draft("authors", json!({ "name": "Ada v1", "slug": "ada" }))
        .await?;
    service.publish(&created.id).await?;

    service
        .update_draft(
            &created.id,
            json!({ "name": "Ada v2 draft", "slug": "ada" }),
        )
        .await?;

    let draft = service.preview(&created.id).await?.ok_or("missing draft")?;
    let live = service
        .public_record(&created.id)
        .await?
        .ok_or("missing live record")?;
    assert_eq!(draft.data["name"], "Ada v2 draft");
    assert_eq!(live.data["name"], "Ada v1");
    Ok(())
}

/// G07 — Concurrency: stale updates, stale revision-pinned publishes, and fenced
/// `Idempotency-Key` retries are handled safely.
#[tokio::test]
async fn g07_concurrency_rejects_stale_updates_and_stale_publishes() -> Res {
    let (repo, service) = memory_service(base_schema_yaml()).await?;
    let created = service
        .create_draft("authors", json!({ "name": "Ada v1", "slug": "ada" }))
        .await?;
    let updated = service
        .update_draft_checked(
            &created.id,
            json!({ "name": "Ada v2", "slug": "ada" }),
            Some(1),
        )
        .await?;
    assert_eq!(updated.revision, 2);

    let stale_update = service
        .update_draft_checked(
            &created.id,
            json!({ "name": "Stale write", "slug": "ada" }),
            Some(1),
        )
        .await;
    assert!(
        matches!(
            stale_update,
            Err(ApplicationError::RevisionConflict {
                expected: 1,
                actual: 2
            })
        ),
        "stale update must fail with RevisionConflict, got {stale_update:?}"
    );

    let stale_publish = service.publish_expected(&created.id, 1).await;
    assert!(
        matches!(stale_publish, Err(ApplicationError::PublicationConflict)),
        "stale publish_expected must fail with PublicationConflict, got {stale_publish:?}"
    );

    // Fenced idempotency claim prevents duplicate writes and caches replay after commit.
    let scope_key = "actor:POST:/api/v1/content/authors:idem-g07";
    let now = 1_700_000_000;
    let first_token = match repo
        .claim_idempotency_key(scope_key, "sha256:g07", now)
        .await?
    {
        storage::IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => return Err(format!("expected Acquired, got {other:?}").into()),
    };
    assert!(matches!(
        repo.claim_idempotency_key(scope_key, "sha256:g07", now + 1)
            .await?,
        storage::IdempotencyClaim::InProgress
    ));
    let audit = service.build_audit_event(
        Some("u1"),
        "editor",
        "create",
        "authors",
        "",
        json!({ "revision": 1 }),
    )?;
    let idem_done = storage::IdempotencyComplete {
        scope_key: scope_key.into(),
        claim_token: first_token,
        status_code: 201,
        response_body: r#"{"ok":true}"#.into(),
        pending_publish: false,
    };
    service
        .create_draft_audited_idempotent(
            "authors",
            json!({ "name": "Grace", "slug": "grace" }),
            None,
            None,
            Some("u1".into()),
            &audit,
            Some(&idem_done),
        )
        .await?;
    assert!(matches!(
        repo.claim_idempotency_key(scope_key, "sha256:g07", now + 2)
            .await?,
        storage::IdempotencyClaim::Replay(_)
    ));
    assert!(matches!(
        repo.claim_idempotency_key(scope_key, "sha256:different-body", now + 2)
            .await?,
        storage::IdempotencyClaim::Conflict
    ));
    Ok(())
}

/// G08 — Slug uniqueness: concurrent creates racing on the same slug allow only one winner.
#[tokio::test]
async fn g08_slug_uniqueness_allows_single_winner_under_concurrency() -> Res {
    let (_repo, service) = memory_service(base_schema_yaml()).await?;
    let service = Arc::new(service);
    let mut handles = Vec::new();
    for i in 0..4 {
        let svc = Arc::clone(&service);
        handles.push(tokio::spawn(async move {
            svc.create_draft(
                "authors",
                json!({ "name": format!("Author {i}"), "slug": "shared-slug" }),
            )
            .await
        }));
    }
    let mut winners = 0usize;
    let mut conflicts = 0usize;
    for handle in handles {
        match handle.await? {
            Ok(_) => winners += 1,
            Err(ApplicationError::Validation(_)) => conflicts += 1,
            Err(other) => return Err(format!("unexpected error: {other}").into()),
        }
    }
    assert_eq!(winners, 1, "exactly one concurrent slug claim must succeed");
    assert_eq!(
        conflicts, 3,
        "the remaining concurrent claims must be rejected"
    );
    Ok(())
}

/// G09 — Referential integrity: a record referenced by another active record cannot be trashed.
#[tokio::test]
async fn g09_referential_integrity_blocks_deleting_referenced_record() -> Res {
    let (_repo, service) = memory_service(base_schema_yaml()).await?;
    let author = service
        .create_draft("authors", json!({ "name": "Ada", "slug": "ada" }))
        .await?;
    service
        .create_draft(
            "articles",
            json!({
                "title": "Linked",
                "slug": "linked",
                "author": author.id,
            }),
        )
        .await?;

    let delete_result = service.delete_draft(&author.id).await;
    assert!(
        matches!(delete_result, Err(ApplicationError::RecordReferenced(_))),
        "deleting a referenced record must return RecordReferenced, got {delete_result:?}"
    );
    assert!(service.preview(&author.id).await?.is_some());
    Ok(())
}

/// G10 — Visibility & access: `hidden_from_public` is stripped from public reads, and
/// `TypePolicy` enforces ownership and field-level hidden/readonly rules.
#[tokio::test]
async fn g10_visibility_and_type_policy_enforce_field_and_owner_boundaries() -> Res {
    let (_repo, service) = memory_service(base_schema_yaml()).await?;
    let article = service
        .create_draft_by(
            "articles",
            json!({
                "title": "Public Post",
                "slug": "public-post",
                "internal_notes": "top secret editorial note",
            }),
            Some("user-a".into()),
        )
        .await?;
    service.publish(&article.id).await?;

    let published = service
        .public_record(&article.id)
        .await?
        .ok_or("missing published article")?;
    let public = service.public_record_view(published);
    assert!(
        public.data.get("internal_notes").is_none(),
        "hidden_from_public field must never appear in public reads"
    );

    let mut fields = BTreeMap::new();
    fields.insert("internal_notes".to_string(), FieldAccess::Hidden);
    fields.insert("slug".to_string(), FieldAccess::ReadOnly);
    let policy = TypePolicy {
        read: AccessScope::Own,
        create: AccessScope::Own,
        update: AccessScope::Own,
        publish: AccessScope::None,
        delete: AccessScope::None,
        approve: AccessScope::None,
        request_review: AccessScope::None,
        field_rules: fields,
    };

    assert!(policy.allows_record(Action::Update, Some("user-a"), Some("user-a")));
    assert!(!policy.allows_record(Action::Update, Some("user-b"), Some("user-a")));
    let filtered = policy.filter_read_record(article.clone());
    assert!(filtered.data.get("internal_notes").is_none());
    assert!(policy
        .check_write_data(&json!({ "slug": "hijacked-slug" }), Some(&article.data))
        .is_err());
    Ok(())
}

/// G11 — Transactional audit trail: an audit insert failure rolls back the content mutation.
#[tokio::test]
async fn g11_transactional_audit_rolls_back_mutation_on_audit_failure() -> Res {
    let (repo, service) = memory_service(base_schema_yaml()).await?;

    let collision_audit = service.build_audit_event(
        Some("u1"),
        "editor",
        "sentinel",
        "authors",
        "sentinel",
        json!({}),
    )?;
    repo.append_audit_event(&collision_audit).await?;

    // Reusing `collision_audit` triggers a PRIMARY KEY conflict inside the transaction.
    let failed_create = service
        .create_draft_audited(
            "authors",
            json!({ "name": "Ghost", "slug": "ghost" }),
            None,
            None,
            Some("u1".into()),
            &collision_audit,
        )
        .await;
    assert!(
        failed_create.is_err(),
        "audit insert failure must fail create_draft_audited"
    );
    assert!(
        repo.list("authors", 10, 0).await?.is_empty(),
        "rolled-back audited create must leave zero records behind"
    );

    // Happy path commits both the record and the audit event.
    let ok_audit = service.build_audit_event(
        Some("u1"),
        "editor",
        "create",
        "authors",
        "",
        json!({ "revision": 1 }),
    )?;
    let created = service
        .create_draft_audited(
            "authors",
            json!({ "name": "Real", "slug": "real" }),
            None,
            None,
            Some("u1".into()),
            &ok_audit,
        )
        .await?;
    let events = service.list_audit_events(20, 0).await?;
    let stored = events
        .iter()
        .find(|e| e.id == ok_audit.id)
        .ok_or("audit event missing after committed create")?;
    assert_eq!(stored.resource_id, created.id);
    Ok(())
}

/// G12 — Outbox durability: refused publishes enqueue zero webhook deliveries;
/// accepted publishes enqueue deliveries atomically in the same transaction.
#[tokio::test]
async fn g12_outbox_durability_commits_only_on_accepted_changes() -> Res {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
webhooks:
  - name: site_rebuild
    url: https://example.invalid/hook
    events: [record.published]
    secret: test-secret
"#;
    let (repo, service) = memory_service(yaml).await?;
    let article = service
        .create_draft("articles", json!({ "title": "Hello" }))
        .await?;

    // A stale publish is refused and must not enqueue any outbox row.
    assert!(service.publish_expected(&article.id, 99).await.is_err());
    assert!(
        repo.recent_webhook_deliveries(10).await?.is_empty(),
        "refused publish must not leave an outbox delivery"
    );

    // A valid publish commits the delivery in the same transaction.
    assert!(service.publish_expected(&article.id, 1).await?);
    let deliveries = repo.recent_webhook_deliveries(10).await?;
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].event, "record.published");
    Ok(())
}

/// G13 — SQLite backup & restore: verified online backup restores cleanly and passes `verify`.
#[tokio::test]
async fn g13_sqlite_backup_and_restore_round_trip_passes_verify() -> Res {
    let dir = scratch_dir("g13")?;
    let db = dir.join("live.db");
    let backup = dir.join("snapshot.db");
    let schema_file = dir.join("schema.yaml");
    fs::write(&schema_file, base_schema_yaml())?;
    let db_str = db.to_str().ok_or("non-utf8 db path")?;
    let backup_str = backup.to_str().ok_or("non-utf8 backup path")?;
    let schema_str = schema_file.to_str().ok_or("non-utf8 schema path")?;

    let registry = registry_from_yaml(base_schema_yaml())?;
    let repo = Arc::new(SqliteRepository::connect(db_str).await?);
    let service = ContentService::new(Arc::clone(&registry), repo);
    let a = service
        .create_draft("authors", json!({ "name": "Before", "slug": "before" }))
        .await?;
    service.publish(&a.id).await?;

    let b = run_seder(&["backup", backup_str], &[("DATABASE_URL", db_str)])?;
    assert!(
        b.status.success(),
        "seder backup failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );

    // Mutate live database after the backup.
    service
        .create_draft("authors", json!({ "name": "After", "slug": "after" }))
        .await?;

    let r = run_seder(
        &["restore", backup_str, "--force"],
        &[("DATABASE_URL", db_str)],
    )?;
    assert!(
        r.status.success(),
        "seder restore failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );

    let v = run_seder(
        &["verify"],
        &[("DATABASE_URL", db_str), ("SCHEMA_PATH", schema_str)],
    )?;
    assert!(
        v.status.success(),
        "verify after restore must pass: {}",
        String::from_utf8_lossy(&v.stderr)
    );

    let restored_repo = SqliteRepository::connect(db_str).await?;
    let authors = restored_repo.list("authors", 10, 0).await?;
    assert_eq!(authors.len(), 1);
    assert_eq!(authors[0].data["name"], "Before");

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G02b — Offline verification is strictly read-only: opening a `0444` SQLite store via
/// `create_readonly_repository` and running `verify_store()` succeeds without modifying a
/// single byte of the database file.
#[tokio::test]
async fn g02b_verify_store_runs_on_strict_readonly_sqlite_file_without_mutation() -> Res {
    let dir = scratch_dir("readonly-verify")?;
    let db_path = dir.join("readonly.db");
    let db_str = db_path.to_string_lossy().to_string();
    let registry = Arc::new(Registry::from_yaml(base_schema_yaml())?);

    // Populate a valid store and drop the writer so all WAL frames are checkpointed.
    {
        let writer: Arc<dyn Repository> = Arc::from(storage::create_repository(&db_str).await?);
        let service = ContentService::new(Arc::clone(&registry), Arc::clone(&writer));
        let author = service
            .create_draft("authors", json!({ "name": "Grace", "slug": "grace" }))
            .await?;
        service.publish(&author.id).await?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&db_path, fs::Permissions::from_mode(0o444))?;
    }
    let before = fs::read(&db_path)?;

    let readonly_repo: Arc<dyn Repository> =
        Arc::from(storage::create_readonly_repository(&db_str).await?);
    let readonly_service = ContentService::new(Arc::clone(&registry), Arc::clone(&readonly_repo));
    let report = readonly_service.verify_store().await?;
    assert!(
        report.is_ok(),
        "readonly verify_store must pass on clean DB: {:?}",
        report.issues
    );
    drop(readonly_service);
    drop(readonly_repo);

    let after = fs::read(&db_path)?;
    assert_eq!(
        before, after,
        "readonly verification must not modify database file bytes"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o644));
    }
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// G14 — Contract documentation check: every row in the `## Guarantee summary` table of
/// `docs-site/content/developer-guide/guarantees.md` maps 1:1 to a verified guarantee area
/// in this suite (no unverified doc rows and no undocumented matrix areas).
#[test]
fn g14_guarantees_doc_covers_all_matrix_areas() -> Res {
    use std::collections::BTreeSet;

    let doc_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs-site/content/developer-guide/guarantees.md");
    let text = fs::read_to_string(&doc_path)?;

    let mut in_summary = false;
    let mut doc_areas = BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "## Guarantee summary" {
            in_summary = true;
            continue;
        }
        if in_summary && trimmed.starts_with("## ") {
            break;
        }
        if !in_summary || !trimmed.starts_with('|') {
            continue;
        }
        let Some(first_cell) = trimmed.split('|').nth(1).map(str::trim) else {
            continue;
        };
        if first_cell.is_empty()
            || first_cell == "Area"
            || first_cell.chars().all(|c| c == '-' || c == ':' || c == ' ')
        {
            continue;
        }
        doc_areas.insert(first_cell.to_string());
    }

    let expected_areas: BTreeSet<String> = [
        "Schema drift",
        "Offline verification",
        "Multi-instance schema",
        "Data migrations",
        "Atomic bundle imports",
        "Draft isolation",
        "Concurrency",
        "Slug uniqueness",
        "Referential integrity",
        "Visibility & access",
        "Transactional audit trail",
        "Outbox durability",
        "SQLite backup & restore",
        "Storage parity",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    assert_eq!(
        doc_areas, expected_areas,
        "Guarantee summary table in guarantees.md must match the 1:1 matrix areas"
    );
    Ok(())
}
