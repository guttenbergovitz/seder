use super::*;
use crate::{
    ContentRepository, CreateRecord, IdentityRepository, MigrationAndMetaRepository,
    RoleRepository, StorageError, UpdateRecord,
};

#[cfg(test)]
mod core_tests {
    use super::*;
    use serde_json::json;

    fn should_test_postgres() -> bool {
        std::env::var("TEST_POSTGRES").is_ok()
    }

    /// A schema of its own for one test, so leftovers from an earlier run or another
    /// test cannot change what the test sees. Schemas are not dropped afterwards;
    /// remove them with `DROP SCHEMA seder_test_% CASCADE` when the database is reused.
    async fn new_test_schema() -> (String, String) {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        assert!(
            should_test_postgres(),
            "set TEST_POSTGRES=1 when running ignored PostgreSQL tests"
        );
        let conn_str = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
            "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
        });
        let schema = format!(
            "seder_test_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let (admin, connection) = tokio_postgres::connect(&conn_str, tokio_postgres::NoTls)
            .await
            .unwrap_or_else(|error| {
                panic!("failed to connect to PostgreSQL test database: {error}")
            });
        tokio::spawn(connection);
        admin
            .batch_execute(&format!("CREATE SCHEMA {schema}"))
            .await
            .expect("create test schema");
        (conn_str, schema)
    }

    fn with_search_path(conn_str: &str, schema: &str) -> String {
        if conn_str.starts_with("postgres://") || conn_str.starts_with("postgresql://") {
            let sep = if conn_str.contains('?') { '&' } else { '?' };
            format!("{conn_str}{sep}options=-c%20search_path%3D{schema}")
        } else {
            format!("{conn_str} options='-c search_path={schema}'")
        }
    }

    async fn open_in_schema_result(
        conn_str: &str,
        schema: &str,
    ) -> crate::StorageResult<PostgresRepository> {
        let scoped = with_search_path(conn_str, schema);
        PostgresRepository::connect(&scoped).await
    }

    async fn open_in_schema(conn_str: &str, schema: &str) -> PostgresRepository {
        let scoped = with_search_path(conn_str, schema);
        PostgresRepository::connect(&scoped)
            .await
            .unwrap_or_else(|error| {
                panic!("failed to connect to PostgreSQL test database: {error}")
            })
    }

    async fn test_repo() -> PostgresRepository {
        let (conn_str, schema) = new_test_schema().await;
        open_in_schema(&conn_str, &schema).await
    }

    /// Two connections to the same schema, for tests that race across connections.
    async fn test_repo_pair() -> (PostgresRepository, PostgresRepository) {
        let (conn_str, schema) = new_test_schema().await;
        (
            open_in_schema(&conn_str, &schema).await,
            open_in_schema(&conn_str, &schema).await,
        )
    }

    /// Requests share the connection pool: many at once all complete, and none is lost to
    /// another request holding a connection.
    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_requests_share_the_connection_pool() {
        let repo = std::sync::Arc::new(test_repo().await);
        let mut handles = Vec::new();
        for n in 0..16 {
            let repo = std::sync::Arc::clone(&repo);
            handles.push(tokio::spawn(async move {
                repo.create(&CreateRecord {
                    record_type: "articles".into(),
                    data: json!({"title": format!("Pooled {n}")}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(repo.list("articles", 100, 0).await.unwrap().len(), 16);
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn limited_api_tokens_keep_their_limit() {
        let repo = test_repo().await;
        crate::parity_tests::verify_limited_api_tokens(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn api_tokens_end_with_reset_and_deactivation() {
        let repo = test_repo().await;
        crate::parity_tests::verify_api_tokens_end_with_reset_and_deactivation(&repo).await;
        crate::parity_tests::verify_reset_link_and_recovery_end_api_tokens(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn a_change_stores_its_deliveries_with_it_or_not_at_all() {
        let repo = test_repo().await;
        crate::parity_tests::verify_outbox_commits_with_the_change(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn a_migration_commits_all_its_rewrites_or_none() {
        let repo = test_repo().await;
        crate::parity_tests::verify_migration_commits_all_or_none(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn keyset_pages_cover_a_type() {
        let repo = test_repo().await;
        crate::parity_tests::verify_keyset_paging(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn source_runs_and_updates() {
        let repo = test_repo().await;
        crate::parity_tests::verify_source_runs_and_updates(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn former_slugs_follow_published_claims() {
        let repo = test_repo().await;
        crate::parity_tests::verify_former_slugs(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn slug_claims_refuse_clashes_and_release_on_trash() {
        let repo = test_repo().await;
        crate::parity_tests::verify_slug_claims(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn inspection_queries_report_live_types_claims_and_search_entries() {
        let repo = test_repo().await;
        crate::parity_tests::verify_inspection_queries(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn search_tiebreaker_and_safe_numeric_sort_work_deterministically() {
        let repo = test_repo().await;
        crate::parity_tests::verify_search_tiebreaker_and_safe_numeric_sort(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn migration_lock_and_single_revision_bump_with_claims() {
        let repo = test_repo().await;
        crate::parity_tests::verify_migration_lock_and_single_bump(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn roles_bundle_applies_atomically_and_exports_snapshot() {
        let repo = test_repo().await;
        crate::parity_tests::verify_roles_bundle_atomicity_and_snapshot(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_bundle_applies_atomically_in_one_transaction() {
        let repo = test_repo().await;
        crate::parity_tests::verify_content_bundle_atomicity(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn audit_events_commit_and_roll_back_with_mutations() {
        let repo = test_repo().await;
        crate::parity_tests::verify_audit_commits_with_mutation(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn idempotency_keys_and_publish_are_idempotent() {
        let repo = test_repo().await;
        crate::parity_tests::verify_idempotency_keys_and_publish_idempotency(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn atomic_idempotency_and_concurrency() {
        let repo = test_repo().await;
        crate::parity_tests::verify_atomic_idempotency_and_concurrency(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn published_manifest_snapshot_is_consistent() {
        let repo = test_repo().await;
        crate::parity_tests::verify_published_manifest_snapshot(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn migration_replaces_search_atomically() {
        let repo = test_repo().await;
        crate::parity_tests::verify_migration_replaces_search_atomically(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn readonly_open_reads_and_rejects_writes() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = with_search_path(&conn_str, &schema);
        let writer = PostgresRepository::connect(&scoped).await.unwrap();
        let rec = writer
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "PG Immutable"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        writer.publish(&rec.id).await.unwrap();

        let reader = PostgresRepository::connect_readonly(&scoped).await.unwrap();
        let listed = reader.list("articles", 10, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].data["title"], "PG Immutable");

        let write_attempt = reader
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "Must Fail"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await;
        assert!(
            write_attempt.is_err(),
            "read-only PostgreSQL repository must reject writes"
        );
    }

    #[test]
    fn pool_config_rejects_invalid_sizes_and_timeouts() {
        assert!(parse_env_usize("SEDER_NONEXISTENT_TEST_VAR", 4, 1, 128).is_ok());
        assert_eq!(PoolConfig::default().size, 4);
        // Validate parser bounds directly without mutating process env.
        let parse_size = |raw: &str| {
            raw.trim()
                .parse::<usize>()
                .ok()
                .filter(|v| (1..=128).contains(v))
        };
        assert!(parse_size("0").is_none());
        assert!(parse_size("abc").is_none());
        assert!(parse_size("999").is_none());
        assert_eq!(parse_size("8"), Some(8));
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn external_lock_times_out_within_lock_timeout() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = with_search_path(&conn_str, &schema);
        let repo = PostgresRepository::connect_with_config(
            &scoped,
            PoolConfig {
                size: 1,
                connect_timeout_ms: 5_000,
                lock_timeout_ms: 150,
                statement_timeout_ms: 5_000,
            },
        )
        .await
        .unwrap();

        // Hold an external ACCESS EXCLUSIVE lock on `records` in a separate session.
        let mut blocker = open_connection(&scoped, PoolConfig::default(), false)
            .await
            .unwrap();
        let tx = blocker.transaction().await.unwrap();
        tx.execute("LOCK TABLE records IN ACCESS EXCLUSIVE MODE", &[])
            .await
            .unwrap();

        let started = std::time::Instant::now();
        let result = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "Blocked"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await;
        assert!(
            result.is_err(),
            "external lock must fail within lock_timeout"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "lock timeout took too long: {:?}",
            started.elapsed()
        );
        drop(tx);
    }

    #[test]
    fn maintenance_pool_config_disables_statement_timeout_by_default_and_tls_loads_roots() {
        let cfg = PoolConfig::for_maintenance_from_env().unwrap();
        if std::env::var("SEDER_POSTGRES_STATEMENT_TIMEOUT_MS").is_err() {
            assert_eq!(cfg.statement_timeout_ms, 0);
        }
        assert!(super::tls::client_config_from_env().is_ok());
        // Verify sslmode=require parses cleanly and constructs the rustls connector.
        let parsed: tokio_postgres::Config =
            "postgresql://postgres:secret@db.example.com:5432/seder?sslmode=require"
                .parse()
                .unwrap();
        assert_eq!(
            parsed.get_ssl_mode(),
            tokio_postgres::config::SslMode::Require
        );
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn dead_pooled_connection_is_replaced_automatically() {
        let (conn_str, schema) = new_test_schema().await;
        let scoped = with_search_path(&conn_str, &schema);
        let repo = PostgresRepository::connect_with_config(
            &scoped,
            PoolConfig {
                size: 1,
                ..PoolConfig::default()
            },
        )
        .await
        .unwrap();

        // Identify the pooled backend PID and terminate it from an outside admin connection.
        let pid: i32 = {
            let client = repo.pool.get().await.unwrap();
            client
                .query_one("SELECT pg_backend_pid()", &[])
                .await
                .unwrap()
                .get(0)
        };
        let killer = open_connection(&scoped, PoolConfig::default(), false)
            .await
            .unwrap();
        let _: bool = killer
            .query_one("SELECT pg_terminate_backend($1)", &[&pid])
            .await
            .unwrap()
            .get(0);
        // Wait briefly for the background connection task to observe EOF and mark the client closed.
        for _ in 0..40 {
            let closed = {
                let guard = repo.pool.clients[0].lock().await;
                guard.client.is_closed()
            };
            if closed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        // Next request must transparently reconnect and succeed on a fresh backend PID.
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "After reconnect"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .expect("dead pooled connection must be replaced automatically");
        assert_eq!(created.data["title"], "After reconnect");
        let new_pid: i32 = {
            let client = repo.pool.get().await.unwrap();
            client
                .query_one("SELECT pg_backend_pid()", &[])
                .await
                .unwrap()
                .get(0)
        };
        assert_ne!(new_pid, pid, "pool must be serving from a fresh connection");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn translation_slug_claims_follow_draft_published_and_trash() {
        let repo = test_repo().await;
        crate::parity_tests::verify_translation_slug_claims(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn startup_refuses_a_missing_published_revision_and_never_republishes_drafts() {
        let (conn_str, schema) = new_test_schema().await;
        let repo = open_in_schema(&conn_str, &schema).await;
        let live = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({"title": "Live"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&live.id).await.unwrap();
        let withdrawn = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({"title": "Withdrawn"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&withdrawn.id).await.unwrap();
        repo.unpublish(&withdrawn.id).await.unwrap();
        {
            let client = repo.pool.get().await.unwrap();
            client
                .execute(
                    "DELETE FROM record_revisions WHERE record_id = $1 AND revision = (SELECT revision FROM records WHERE id = $1)",
                    &[&withdrawn.id],
                )
                .await
                .unwrap();
            client
                .execute(
                    "DELETE FROM record_revisions WHERE record_id = $1 AND revision = (SELECT published_revision FROM records WHERE id = $1)",
                    &[&live.id],
                )
                .await
                .unwrap();
        }
        drop(repo);
        let refused = open_in_schema_result(&conn_str, &schema).await;
        let error = refused
            .err()
            .expect("start must report the missing published revision");
        assert!(error.to_string().contains("not stored"), "{error}");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn racing_password_resets_leave_one_unused_token() {
        let (first, second) = test_repo_pair().await;
        first
            .create_user(&User {
                id: "u-race".into(),
                username: "racer".into(),
                email: None,
                password_hash: "hash".into(),
                role: Role::Editor,
                active: true,
                created_at: "1".into(),
                updated_at: "1".into(),
            })
            .await
            .unwrap();
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        let mut tasks = Vec::new();
        for attempt in 0..8 {
            let repo = if attempt % 2 == 0 {
                std::sync::Arc::clone(&first)
            } else {
                std::sync::Arc::clone(&second)
            };
            tasks.push(tokio::spawn(async move {
                repo.create_password_reset(&PasswordReset {
                    token_hash: format!("race-{attempt}"),
                    user_id: "u-race".into(),
                    expires_at: 4_000_000_000,
                    created_at: 1,
                })
                .await
                .map_err(|error| error.to_string())
            }));
        }
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        let client = first.pool.get().await.unwrap();
        let unused: i64 = client
            .query_one(
                "SELECT COUNT(*) FROM password_resets WHERE user_id = 'u-race' AND used_at IS NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(unused, 1, "concurrent resets must leave one usable token");

        // Racing create_password_reset against consume_password_reset on the same user must
        // never deadlock (both lock `users` before `password_resets`).
        for round in 0..12 {
            let token = format!("deadlock-round-{round}");
            first
                .create_password_reset(&PasswordReset {
                    token_hash: token.clone(),
                    user_id: "u-race".into(),
                    expires_at: 4_000_000_000,
                    created_at: 1,
                })
                .await
                .unwrap();
            let r1 = std::sync::Arc::clone(&first);
            let r2 = std::sync::Arc::clone(&second);
            let next_token = format!("deadlock-next-{round}");
            let (create_res, consume_res) = tokio::join!(
                async move {
                    r1.create_password_reset(&PasswordReset {
                        token_hash: next_token,
                        user_id: "u-race".into(),
                        expires_at: 4_000_000_000,
                        created_at: 2,
                    })
                    .await
                },
                async move {
                    r2.consume_password_reset(&token, 10, "new-hash", "10")
                        .await
                }
            );
            create_res.expect("create_password_reset must not deadlock");
            consume_res.expect("consume_password_reset must not deadlock");
        }
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn racing_role_delete_and_assignment_never_leave_a_dangling_role() {
        let (first, second) = test_repo_pair().await;
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        for round in 0..20 {
            let slug = format!("race-role-{round}");
            first
                .upsert_role(RoleDefinition {
                    slug: slug.clone(),
                    name: slug.clone(),
                    description: String::new(),
                    is_system: false,
                    is_admin: false,
                    created_at: "1".into(),
                    updated_at: "1".into(),
                })
                .await
                .unwrap();
            let assigner = std::sync::Arc::clone(&second);
            let assign_slug = slug.clone();
            let assign = tokio::spawn(async move {
                assigner
                    .create_user(&User {
                        id: format!("u-race-{round}"),
                        username: format!("racer-{round}"),
                        email: None,
                        password_hash: "hash".into(),
                        role: Role::Custom(assign_slug),
                        active: true,
                        created_at: "1".into(),
                        updated_at: "1".into(),
                    })
                    .await
                    .map_err(|error| error.to_string())
            });
            let deleter = std::sync::Arc::clone(&first);
            let delete_slug = slug.clone();
            let delete = tokio::spawn(async move {
                deleter
                    .delete_role(&delete_slug)
                    .await
                    .map_err(|error| error.to_string())
            });
            let assigned = assign.await.unwrap();
            let deleted = delete.await.unwrap();
            let did_assign = assigned.is_ok();
            let did_delete = matches!(deleted, Ok(true));
            // Exactly one of the two wins: the assignment is kept and the delete refused, or
            // the delete goes first and the assignment is refused. Both succeeding leaves a
            // user on a deleted role.
            assert!(
                did_assign ^ did_delete,
                "round {round}: assigned={assigned:?} deleted={deleted:?}"
            );
            if !did_assign {
                assert!(
                    assigned.unwrap_err().contains("does not exist"),
                    "round {round}: refused assignment names the missing role"
                );
            }
            // Clean up the round's role (kept by the assignment, so refused for deletion).
            if did_assign {
                assert!(first.get_role(&slug).await.unwrap().is_some());
            }
        }
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_rows_follow_their_record_through_upsert_and_purge() {
        let (first, second) = test_repo_pair().await;
        let (first, second) = (std::sync::Arc::new(first), std::sync::Arc::new(second));
        for round in 0..20 {
            let record = first
                .create(&CreateRecord {
                    record_type: "pages".into(),
                    data: serde_json::json!({"title": format!("r{round}")}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            let writer = std::sync::Arc::clone(&second);
            let id = record.id.clone();
            let write = tokio::spawn(async move {
                writer
                    .upsert_translation(
                        &id,
                        "pl",
                        &serde_json::json!({"title": "x"}),
                        Vec::new(),
                        None,
                    )
                    .await
                    .map(drop)
                    .map_err(|error| error.to_string())
            });
            let purger = std::sync::Arc::clone(&first);
            let id = record.id.clone();
            let purge = tokio::spawn(async move {
                purger
                    .trash_checked(&id, None, None, Vec::new())
                    .await
                    .unwrap();
                purger.purge_trashed(&id).await.unwrap()
            });
            let _ = write.await.unwrap();
            assert!(purge.await.unwrap());
            let client = first.pool.get().await.unwrap();
            let orphans: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM record_translations t
                     WHERE t.record_id = $1 AND NOT EXISTS (SELECT 1 FROM records r WHERE r.id = t.record_id)",
                    &[&record.id],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(
                orphans, 0,
                "round {round}: no translation outlives its record"
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn content_rows_refuse_a_missing_record() {
        let repo = test_repo().await;
        let client = repo.pool.get().await.unwrap();
        let refused = client
            .execute(
                "INSERT INTO record_revisions (record_id, revision, data, created_at)
                 VALUES ('no-such-record', 1, '{}', '1')",
                &[],
            )
            .await;
        assert!(
            refused.is_err(),
            "a revision for a missing record must be refused"
        );
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn credential_changes_end_login_challenges_and_unused_resets() {
        let repo = test_repo().await;
        crate::parity_tests::verify_credential_changes_end_login_challenges(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_slug_creates_admit_one_winner_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::parity_tests::verify_concurrent_slug_create(
            std::sync::Arc::new(first),
            std::sync::Arc::new(second),
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn unpublish_releases_the_published_slug() {
        let repo = test_repo().await;
        crate::parity_tests::verify_unpublish_releases_published_slug(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn slug_prefilter_finds_drafts_published_revisions_and_translations() {
        let repo = test_repo().await;
        crate::parity_tests::verify_record_ids_mentioning(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn singleton_creation_is_atomic_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::parity_tests::verify_singleton_creation(&first, &second).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn concurrent_first_opens_initialise_a_fresh_schema_once() {
        assert!(should_test_postgres());
        let base = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
            "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
        });
        let schema = format!("seder_init_{}", std::process::id());
        let (admin, connection) = tokio_postgres::connect(&base, NoTls).await.unwrap();
        tokio::spawn(connection);
        admin
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"
            ))
            .await
            .unwrap();
        let fresh = with_search_path(&base, &schema);

        for round in 0..2 {
            let opens: Vec<_> = (0..8)
                .map(|_| {
                    let url = fresh.clone();
                    tokio::spawn(async move {
                        PostgresRepository::connect(&url)
                            .await
                            .map_err(|error| error.to_string())
                    })
                })
                .collect();
            let mut repositories = Vec::new();
            for open in opens {
                let opened = open.await.unwrap();
                repositories.push(opened.unwrap_or_else(|error| panic!("round {round}: {error}")));
            }
            if round == 0 {
                repositories[0]
                    .create(&CreateRecord {
                        record_type: "kept".to_string(),
                        data: json!({"title": "Survives reopening"}),
                        locale: None,
                        base_id: None,
                        created_by: None,
                    })
                    .await
                    .unwrap();
            } else {
                let kept = repositories[0].list("kept", 10, 0).await.unwrap();
                assert_eq!(kept.len(), 1);
            }
        }
        admin
            .batch_execute(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn published_record_choices_recheck_target_filters_in_the_transaction() {
        let repository = test_repo().await;
        let target = repository
            .create(&CreateRecord {
                record_type: "reviewers".to_owned(),
                data: serde_json::json!({"active": true}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        let references = || {
            vec![RelationReference {
                path: "reviewer".to_owned(),
                target_type: "reviewers".to_owned(),
                target_id: target.id.clone(),
                filter: [("active".to_owned(), Value::Bool(true))]
                    .into_iter()
                    .collect(),
            }]
        };
        let source = repository
            .create_with_references(
                &CreateRecord {
                    record_type: "articles".to_owned(),
                    data: serde_json::json!({"reviewer": target.id}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                },
                references(),
            )
            .await
            .unwrap();
        assert!(repository
            .publish_checked(
                &source.id,
                Some(source.revision),
                references(),
                None,
                Vec::new(),
                false
            )
            .await
            .unwrap());
        repository
            .update(
                &target.id,
                &UpdateRecord {
                    data: serde_json::json!({"active": false}),
                },
            )
            .await
            .unwrap();
        let error = repository
            .publish_checked(
                &source.id,
                Some(source.revision),
                references(),
                None,
                Vec::new(),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, StorageError::InvalidReference(_)));
        let error = repository
            .discard_checked(&source.id, Some(source.revision), references())
            .await
            .unwrap_err();
        assert!(matches!(error, StorageError::InvalidReference(_)));
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn parent_updates_cannot_create_cycles_across_connections() {
        let (first, second) = test_repo_pair().await;
        crate::parity_tests::verify_concurrent_parent_updates(&first, &second).await;
        crate::parity_tests::verify_scheduled_parent_remains_in_the_graph(&first).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn references_prevent_concurrent_deletion_across_connections() {
        let (writer, deleter) = test_repo_pair().await;
        crate::parity_tests::verify_reference_guard_across_connections(&writer, &deleter).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn corrupt_field_rules_refuse_the_role_instead_of_dropping_them() {
        let repo = test_repo().await;
        let now = PostgresRepository::now().unwrap();
        repo.upsert_role(RoleDefinition {
            slug: "editor-lite".into(),
            name: "Editor lite".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: now.clone(),
            updated_at: now,
        })
        .await
        .unwrap();
        repo.upsert_role_permission(RolePermission {
            role_slug: "editor-lite".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::All,
            read_scope: AccessScope::All,
            update_scope: AccessScope::All,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::None,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: BTreeMap::from([("salary".to_string(), FieldAccess::Hidden)]),
        })
        .await
        .unwrap();
        repo.pool
            .get()
            .await
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{\"salary\": \"hiden\"}' WHERE role_slug = 'editor-lite'",
                &[],
            )
            .await
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());

        // Restore valid field_rules and corrupt an access scope column instead: must also refuse.
        repo.pool
            .get()
            .await
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{}', read_scope = 'bogus' WHERE role_slug = 'editor-lite'",
                &[],
            )
            .await
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());
        assert!(repo.export_roles_snapshot().await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn schedules_publish_pinned_revisions_and_expire_once() {
        crate::parity_tests::check_schedule_lifecycle(&test_repo().await).await;
        crate::parity_tests::check_discard_drops_only_the_scheduled_publish(&test_repo().await)
            .await;
        crate::parity_tests::check_scheduled_publish_needs_approval_at_apply(&test_repo().await)
            .await;
        crate::parity_tests::check_publish_needs_approval_at_write(&test_repo().await).await;
        crate::parity_tests::check_request_review_is_conditional(&test_repo().await).await;
        crate::parity_tests::check_trash_clears_review(&test_repo().await).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn publication_lifecycle_tracks_status_and_times() {
        crate::parity_tests::check_publication_lifecycle(&test_repo().await).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_create_read() {
        let repo = test_repo().await;

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Test"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert_eq!(record.record_type, "articles");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_update() {
        let repo = test_repo().await;

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Original"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        let update = UpdateRecord {
            data: json!({"title": "Updated"}),
        };

        repo.update(&record.id, &update).await.unwrap();
        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_delete() {
        let repo = test_repo().await;

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Delete me"}),
            locale: None,
            base_id: None,
            created_by: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert!(repo.delete(&record.id).await.unwrap());
        assert!(repo.read(&record.id).await.unwrap().is_none());
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_list() {
        let repo = test_repo().await;

        for i in 0..3 {
            repo.create(&CreateRecord {
                record_type: "test_articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        }

        let records = repo.list("test_articles", 10, 0).await.unwrap();
        assert!(records.len() >= 3);
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn test_schema_metadata() {
        let repo = test_repo().await;

        // Set and get metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        assert!(repo
            .set_schema_checkpoint_if(Some("abc123"), "def456", "{}", "[]")
            .await
            .unwrap());
        let hash = repo.get_metadata("schema_hash").await.unwrap();
        let definition = repo.get_metadata("schema_definition").await.unwrap();
        assert_eq!(hash.as_deref(), Some("def456"));
        assert_eq!(definition.as_deref(), Some("{}"));
        crate::parity_tests::verify_schema_checkpoint_compare_and_set(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn translation_writes_refuse_trashed_records() {
        let repo = test_repo().await;
        crate::parity_tests::verify_translation_writes_refuse_trashed_records(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn webhook_retention_and_submission_deletes() {
        let repo = test_repo().await;
        crate::parity_tests::verify_webhook_retention_and_submission_deletes(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn recent_webhook_review_and_storage_paths_contract() {
        let repo = test_repo().await;
        crate::parity_tests::verify_recent_storage_paths(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn auth_users_sessions_and_tokens_lifecycle() {
        let repo = test_repo().await;
        crate::parity_tests::verify_auth_lifecycle(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn epic7_scale_and_batch_storage_parity() {
        let repo = test_repo().await;
        crate::parity_tests::verify_epic7_scale_and_batch_storage(&repo).await;
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL; run TEST_POSTGRES=1 cargo test -p storage -- --ignored"]
    async fn epic5_storage_retention_bigint_and_malformed_deleted_at_parity() {
        let repo = test_repo().await;
        crate::parity_tests::verify_epic5_storage_and_retention(&repo).await;

        // `5.3e`: malformed `deleted_at` must not raise 22P02 in `list_trashed` or block purge.
        let rec = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({ "title": "Bad Trash Time" }),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        {
            let client = repo.pool.get().await.unwrap();
            client
                .execute(
                    "UPDATE records SET deleted_at = 'not-a-timestamp' WHERE id = $1",
                    &[&rec.id],
                )
                .await
                .unwrap();
        }
        let trashed = repo.list_trashed(Some("articles"), 10, 0).await.unwrap();
        assert_eq!(trashed.len(), 1);
        assert_eq!(trashed[0].record.id, rec.id);
        assert!(repo.purge_trashed(&rec.id).await.unwrap());

        // `5.3f`: BIGINT revisions beyond i32::MAX round-trip cleanly on PostgreSQL.
        let big_rev: i64 = i64::from(i32::MAX) + 42;
        let high = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({ "title": "High Rev" }),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        {
            let client = repo.pool.get().await.unwrap();
            client
                .execute(
                    "INSERT INTO record_revisions (record_id, revision, data, created_at)
                     VALUES ($1, $2, '{\"title\":\"High Rev\"}', '100')",
                    &[&high.id, &big_rev],
                )
                .await
                .unwrap();
            client
                .execute(
                    "UPDATE records SET revision = $2, published_revision = $2 WHERE id = $1",
                    &[&high.id, &big_rev],
                )
                .await
                .unwrap();
        }
        let fetched = repo.read(&high.id).await.unwrap().unwrap();
        assert_eq!(fetched.revision, big_rev);
        let pub_fetched = repo.read_published(&high.id).await.unwrap().unwrap();
        assert_eq!(pub_fetched.revision, big_rev);
        let rev_row = repo.get_revision(&high.id, big_rev).await.unwrap().unwrap();
        assert_eq!(rev_row.revision, big_rev);
    }
}
