use super::*;
use crate::{
    ContentRepository, CreateRecord, IdentityRepository, MigrationAndMetaRepository, Repository,
    RoleRepository, StorageError, UpdateRecord, WebhookAndFormRepository,
};

#[cfg(test)]
mod core_tests {
    use super::*;
    use serde_json::json;

    async fn test_repo() -> SqliteRepository {
        SqliteRepository::connect(":memory:").await.unwrap()
    }

    #[tokio::test]
    async fn corrupt_field_rules_refuse_the_role_instead_of_dropping_them() {
        let repo = test_repo().await;
        let now = SqliteRepository::now().unwrap();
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
        assert_eq!(
            repo.get_role_permission("editor-lite", "articles")
                .await
                .unwrap()
                .unwrap()
                .field_rules
                .get("salary"),
            Some(&FieldAccess::Hidden)
        );

        // A value that no longer parses must not turn into "no field rules".
        repo.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{\"salary\": \"hiden\"}' WHERE role_slug = 'editor-lite'",
                [],
            )
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());

        // Restore valid field_rules and corrupt an access scope column instead: must also refuse.
        repo.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE role_permissions SET field_rules = '{}', read_scope = 'bogus' WHERE role_slug = 'editor-lite'",
                [],
            )
            .unwrap();
        assert!(repo
            .get_role_permission("editor-lite", "articles")
            .await
            .is_err());
        assert!(repo.list_role_permissions("editor-lite").await.is_err());
        assert!(repo.export_roles_snapshot().await.is_err());
    }

    #[tokio::test]
    async fn singleton_creation_is_atomic_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-singleton-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let second = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::parity_tests::verify_singleton_creation(&first, &second).await;
        drop((first, second));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn parent_updates_cannot_create_cycles_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-hierarchy-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let second = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::parity_tests::verify_concurrent_parent_updates(&first, &second).await;
        crate::parity_tests::verify_scheduled_parent_remains_in_the_graph(&first).await;
        drop((first, second));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn references_prevent_concurrent_deletion_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-reference-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let writer = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        let deleter = SqliteRepository::connect(path.to_str().unwrap())
            .await
            .unwrap();
        crate::parity_tests::verify_reference_guard_across_connections(&writer, &deleter).await;
        drop(writer);
        drop(deleter);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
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
        assert_eq!(record.data["title"], "Test");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.id, record.id);
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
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

        let updated = repo.update(&record.id, &update).await.unwrap();
        assert_eq!(updated.data["title"], "Updated");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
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
    async fn test_list() {
        let repo = test_repo().await;

        for i in 0..5 {
            repo.create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        }

        let records = repo.list("articles", 10, 0).await.unwrap();
        assert_eq!(records.len(), 5);

        let page1 = repo.list("articles", 2, 0).await.unwrap();
        assert_eq!(page1.len(), 2);

        let page2 = repo.list("articles", 2, 2).await.unwrap();
        assert_eq!(page2.len(), 2);
    }

    #[tokio::test]
    async fn test_schema_metadata() {
        let repo = test_repo().await;

        // No metadata initially
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert!(result.is_none());

        // Set metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();

        // Get metadata
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        // Update metadata
        repo.set_metadata("schema_hash", "def456").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));

        // Different key
        repo.set_metadata("other_key", "value").await.unwrap();
        let result = repo.get_metadata("other_key").await.unwrap();
        assert_eq!(result, Some("value".to_string()));

        // Original key unchanged
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));
    }

    #[tokio::test]
    async fn translation_writes_refuse_trashed_records() {
        crate::parity_tests::verify_translation_writes_refuse_trashed_records(&test_repo().await)
            .await;
    }

    #[tokio::test]
    async fn webhook_retention_and_submission_deletes() {
        crate::parity_tests::verify_webhook_retention_and_submission_deletes(&test_repo().await)
            .await;
    }

    #[tokio::test]
    async fn schema_checkpoint_is_compare_and_set() {
        crate::parity_tests::verify_schema_checkpoint_compare_and_set(&test_repo().await).await;
    }

    #[tokio::test]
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
    async fn publication_lifecycle_tracks_status_and_times() {
        crate::parity_tests::check_publication_lifecycle(&test_repo().await).await;
    }

    #[tokio::test]
    async fn reconnecting_backfills_publication_times_from_the_published_revision() {
        let path = std::env::temp_dir().join(format!(
            "seder-publication-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path = path.to_str().unwrap();
        let repo = SqliteRepository::connect(path).await.unwrap();
        let record = repo
            .create(&CreateRecord {
                record_type: "pages".into(),
                data: serde_json::json!({}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.publish(&record.id).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            conn.execute(
                "UPDATE records SET first_published_at = NULL, last_published_at = NULL",
                [],
            )
            .unwrap();
            conn.execute("UPDATE record_revisions SET created_at = '100'", [])
                .unwrap();
        }
        drop(repo);
        let repo = SqliteRepository::connect(path).await.unwrap();
        let state = repo
            .publication(std::slice::from_ref(&record.id))
            .await
            .unwrap();
        assert_eq!(state[&record.id].first_published_at.as_deref(), Some("100"));
        assert_eq!(state[&record.id].last_published_at.as_deref(), Some("100"));
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn published_snapshot_survives_draft_edits_and_repository_restart() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_DB: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "seder-workflow-{}-{}.db",
            std::process::id(),
            NEXT_DB.fetch_add(1, Ordering::Relaxed)
        ));
        let path_string = path.to_string_lossy().into_owned();

        let repo = SqliteRepository::connect(&path_string).await.unwrap();
        let record = repo
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "Published title"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert!(repo.read_published(&record.id).await.unwrap().is_none());
        assert!(repo.publish(&record.id).await.unwrap());

        repo.update(
            &record.id,
            &UpdateRecord {
                data: json!({"title": "Draft title"}),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            repo.read(&record.id).await.unwrap().unwrap().data["title"],
            "Draft title"
        );
        assert_eq!(
            repo.read_published(&record.id).await.unwrap().unwrap().data["title"],
            "Published title"
        );
        drop(repo);

        let reopened = SqliteRepository::connect(&path_string).await.unwrap();
        assert_eq!(
            reopened
                .read_published(&record.id)
                .await
                .unwrap()
                .unwrap()
                .data["title"],
            "Published title"
        );
        let next_record = reopened
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "After restart"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert_ne!(record.id, next_record.id);
        assert!(reopened.publish(&record.id).await.unwrap());
        assert_eq!(
            reopened
                .read_published(&record.id)
                .await
                .unwrap()
                .unwrap()
                .data["title"],
            "Draft title"
        );
        assert!(reopened.unpublish(&record.id).await.unwrap());
        assert!(reopened.read_published(&record.id).await.unwrap().is_none());
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn recent_webhook_review_and_storage_paths_contract() {
        let repo = test_repo().await;
        crate::parity_tests::verify_recent_storage_paths(&repo).await;
    }

    #[tokio::test]
    async fn auth_users_sessions_and_tokens_lifecycle() {
        let repo = test_repo().await;
        crate::parity_tests::verify_auth_lifecycle(&repo).await;
    }

    #[tokio::test]
    async fn translations_lifecycle_and_delete_cascade() {
        let repo = test_repo().await;
        let base = repo
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": "Hello"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();

        let pl = repo
            .upsert_translation(&base.id, "pl", &json!({"title": "Cześć"}), Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(pl.revision, 1);
        assert_eq!(pl.publication_status(), crate::PublicationStatus::Draft);
        assert!(pl.published_data.is_none());

        assert!(repo
            .publish_translation(&base.id, "pl", Vec::new(), None, Vec::new())
            .await
            .unwrap());
        let pl_pub = repo.get_translation(&base.id, "pl").await.unwrap().unwrap();
        assert_eq!(
            pl_pub.publication_status(),
            crate::PublicationStatus::Published
        );
        assert_eq!(pl_pub.published_data.unwrap()["title"], "Cześć");

        let pl_v2 = repo
            .upsert_translation(&base.id, "pl", &json!({"title": "Hej"}), Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(pl_v2.revision, 2);
        assert_eq!(
            pl_v2.publication_status(),
            crate::PublicationStatus::Changed
        );
        assert_eq!(pl_v2.published_data.unwrap()["title"], "Cześć");

        assert!(repo
            .unpublish_translation(&base.id, "pl", Vec::new())
            .await
            .unwrap());
        let pl_unpub = repo.get_translation(&base.id, "pl").await.unwrap().unwrap();
        assert_eq!(
            pl_unpub.publication_status(),
            crate::PublicationStatus::Draft
        );
        assert!(pl_unpub.published_data.is_none());

        assert!(repo.delete(&base.id).await.unwrap());
        assert!(repo.list_translations(&base.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn backup_database_refuses_missing_source_and_live_destination() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-guard-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.db");
        let live = dir.join("live.db");
        let dst = dir.join("snapshot.db");
        assert!(super::backup_database(missing.to_str().unwrap(), &dst, false).is_err());
        assert!(!missing.exists());
        assert!(!dst.exists());

        let repo = crate::create_repository(live.to_str().unwrap())
            .await
            .unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Still here"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        drop(repo);
        let live_str = live.to_str().unwrap();
        assert!(super::backup_database(live_str, &live, true).is_err());
        let kept = crate::create_repository(live_str).await.unwrap();
        assert!(kept.read(&created.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn backup_database_never_targets_the_live_files() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-sidecar-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");
        let repo = crate::create_repository(live.to_str().unwrap())
            .await
            .unwrap();
        drop(repo);
        let live_str = live.to_str().unwrap();
        let before = std::fs::read(&live).unwrap();
        assert!(super::backup_database(live_str, &dir.join("live.db-wal"), true).is_err());
        assert!(super::backup_database(live_str, &dir.join("live.db"), true).is_err());
        assert_eq!(std::fs::read(&live).unwrap(), before);

        let empty = dir.join("empty.db");
        std::fs::write(&empty, b"").unwrap();
        let target = dir.join("good.db");
        assert!(super::backup_database(empty.to_str().unwrap(), &target, true).is_err());
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn backup_database_creates_consistent_standalone_snapshot() {
        let dir = std::env::temp_dir().join(format!(
            "seder-backup-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("live.db");
        let dst = dir.join("snapshot.db");
        let repo = crate::create_repository(src.to_str().unwrap())
            .await
            .unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Backed up"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();

        let bytes = super::backup_database(src.to_str().unwrap(), &dst, false).unwrap();
        assert!(bytes > 0);
        // Without --force, overwriting fails.
        assert!(super::backup_database(src.to_str().unwrap(), &dst, false).is_err());
        // With --force, overwriting succeeds.
        assert!(super::backup_database(src.to_str().unwrap(), &dst, true).is_ok());

        let restored = crate::create_repository(dst.to_str().unwrap())
            .await
            .unwrap();
        let fetched = restored.read(&created.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Backed up");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn identity_links_keep_the_first_user_and_respect_issuer() {
        let repo = test_repo().await;
        let user = |id: &str, email: Option<&str>| User {
            id: id.into(),
            username: format!("{id}-name"),
            password_hash: "hash".into(),
            role: Role::parse("editor").unwrap(),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
            email: email.map(str::to_string),
        };
        repo.create_user(&user("user-1", Some("editor@example.com")))
            .await
            .unwrap();
        repo.create_user(&user("user-2", None)).await.unwrap();

        assert!(repo
            .get_user_by_identity("https://idp.example", "sub-1")
            .await
            .unwrap()
            .is_none());
        repo.link_identity("https://idp.example", "sub-1", "user-1", "2")
            .await
            .unwrap();
        // A second link for the same identity is ignored, so it cannot move to another account.
        repo.link_identity("https://idp.example", "sub-1", "user-2", "3")
            .await
            .unwrap();
        let linked = repo
            .get_user_by_identity("https://idp.example", "sub-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(linked.id, "user-1");
        assert_eq!(linked.email.as_deref(), Some("editor@example.com"));
        // The same subject from another issuer is a different identity.
        assert!(repo
            .get_user_by_identity("https://other.example", "sub-1")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn email_is_unique_and_can_be_set_or_cleared() {
        let repo = test_repo().await;
        let user = |id: &str, email: Option<&str>| User {
            id: id.into(),
            username: format!("{id}-name"),
            password_hash: "hash".into(),
            role: Role::parse("editor").unwrap(),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
            email: email.map(str::to_string),
        };
        repo.create_user(&user("user-1", Some("a@example.com")))
            .await
            .unwrap();
        repo.create_user(&user("user-2", None)).await.unwrap();

        let taken = repo
            .create_user(&user("user-3", Some("a@example.com")))
            .await
            .unwrap_err();
        assert!(matches!(
            taken,
            StorageError::Auth(AuthError::EmailTaken(_))
        ));
        let taken = repo
            .set_user_email("user-2", Some("a@example.com"), "2")
            .await
            .unwrap_err();
        assert!(matches!(
            taken,
            StorageError::Auth(AuthError::EmailTaken(_))
        ));

        repo.set_user_email("user-2", Some("b@example.com"), "2")
            .await
            .unwrap();
        assert_eq!(
            repo.get_user_by_email("b@example.com")
                .await
                .unwrap()
                .unwrap()
                .id,
            "user-2"
        );
        repo.set_user_email("user-2", None, "3").await.unwrap();
        assert!(repo
            .get_user_by_email("b@example.com")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn keyset_pages_cover_a_type() {
        crate::parity_tests::verify_keyset_paging(&test_repo().await).await;
    }

    /// Without an index in id order every page sorts the whole type, and reading a type
    /// page by page turns quadratic.
    #[tokio::test]
    async fn type_pages_read_the_index_in_order() {
        let repo = test_repo().await;
        let conn = repo.conn.lock().unwrap();
        for sql in [
            crate::sqlite::content::LIST_AFTER_SQL,
            crate::sqlite::content::LIST_PUBLISHED_AFTER_SQL,
        ] {
            let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan: Vec<String> = statement
                .query_map(rusqlite::params!["pages", "", 500], |row| row.get(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let plan = plan.join("; ");
            assert!(plan.contains("idx_records_type_id"), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }
}

#[cfg(test)]
mod legacy_schema_tests {
    use super::*;
    use crate::AccessScope;

    /// A database created before approval scopes existed must open and keep its grants.
    #[tokio::test]
    async fn role_permissions_gain_approval_scopes_without_losing_grants() {
        let path = std::env::temp_dir().join(format!(
            "seder-legacy-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().into_owned();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE role_permissions (
                    role_slug TEXT NOT NULL,
                    record_type TEXT NOT NULL,
                    create_scope TEXT NOT NULL DEFAULT 'none',
                    read_scope TEXT NOT NULL DEFAULT 'none',
                    update_scope TEXT NOT NULL DEFAULT 'none',
                    delete_scope TEXT NOT NULL DEFAULT 'none',
                    publish_scope TEXT NOT NULL DEFAULT 'none',
                    field_rules TEXT NOT NULL DEFAULT '{}',
                    PRIMARY KEY (role_slug, record_type)
                );
                INSERT INTO role_permissions (role_slug, record_type, read_scope, publish_scope)
                    VALUES ('copywriter', 'articles', 'all', 'own');",
            )
            .unwrap();
        }

        let repo = SqliteRepository::connect(&path_str).await.unwrap();
        let permission = repo
            .get_role_permission("copywriter", "articles")
            .await
            .unwrap()
            .expect("legacy grant survives migration");
        assert_eq!(permission.read_scope, AccessScope::All);
        assert_eq!(permission.publish_scope, AccessScope::Own);
        assert_eq!(permission.approve_scope, AccessScope::None);
        assert_eq!(permission.request_review_scope, AccessScope::None);

        drop(repo);
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod migration_rewrite_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn limited_api_tokens_keep_their_limit() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_limited_api_tokens(&repo).await;
    }

    #[tokio::test]
    async fn api_tokens_end_with_reset_and_deactivation() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_api_tokens_end_with_reset_and_deactivation(&repo).await;
        crate::parity_tests::verify_reset_link_and_recovery_end_api_tokens(&repo).await;
    }

    #[tokio::test]
    async fn a_change_stores_its_deliveries_with_it_or_not_at_all() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_outbox_commits_with_the_change(&repo).await;
    }

    #[tokio::test]
    async fn a_migration_commits_all_its_rewrites_or_none() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_migration_commits_all_or_none(&repo).await;
    }

    /// A migration rewrite is a new revision, so anything that was approved or scheduled for
    /// the old content stops matching it.
    #[tokio::test]
    async fn rewriting_a_record_moves_it_to_a_new_revision() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Before"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        let before = created.revision;
        assert!(repo
            .rewrite_record_snapshots(
                &created.id,
                before,
                &json!({"title": "After"}),
                None,
                &[],
                &[]
            )
            .await
            .unwrap());
        let after = repo.read(&created.id).await.unwrap().unwrap();
        assert_eq!(after.revision, before + 1, "rewrite must bump the revision");
        assert_eq!(after.data["title"], "After");
        // A second rewrite that still names the old revision is refused.
        assert!(!repo
            .rewrite_record_snapshots(
                &created.id,
                before,
                &json!({"title": "Stale"}),
                None,
                &[],
                &[]
            )
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn migration_rewrite_refuses_to_overwrite_a_newer_revision() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "First"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        // The record moves on to a newer revision after the migration read it.
        let newer = repo
            .update_checked_revision(
                &created.id,
                &UpdateRecord {
                    data: json!({"title": "Newer edit"}),
                },
                Vec::new(),
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert!(!repo
            .rewrite_record_snapshots(
                &created.id,
                created.revision,
                &json!({"title": "Migrated"}),
                None,
                &[],
                &[],
            )
            .await
            .unwrap());
        let current = repo.read(&created.id).await.unwrap().unwrap();
        assert_eq!(current.data, json!({"title": "Newer edit"}));
        assert!(repo
            .rewrite_record_snapshots(
                &created.id,
                newer.revision,
                &json!({"title": "Migrated"}),
                None,
                &[],
                &[],
            )
            .await
            .unwrap());
    }
}

#[cfg(test)]
mod trash_translation_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn restored_record_does_not_bring_back_published_translations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Base"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        repo.upsert_translation(
            &created.id,
            "pl",
            &json!({"title": "Polski"}),
            Vec::new(),
            None,
        )
        .await
        .unwrap();
        // A stale revision is refused, so a concurrent save cannot be published unchecked.
        assert!(!repo
            .publish_translation(&created.id, "pl", Vec::new(), Some(99), Vec::new())
            .await
            .unwrap());
        assert!(repo
            .publish_translation(&created.id, "pl", Vec::new(), Some(1), Vec::new())
            .await
            .unwrap());
        assert!(repo
            .trash_checked(&created.id, None, None, Vec::new())
            .await
            .unwrap());
        // Trashed records are not published, even by a direct call.
        assert!(!repo
            .publish_translation(&created.id, "pl", Vec::new(), None, Vec::new())
            .await
            .unwrap());
        assert!(repo
            .restore_checked(&created.id, Vec::new(), false, None)
            .await
            .unwrap());

        let translation = repo
            .get_translation(&created.id, "pl")
            .await
            .unwrap()
            .expect("translation kept");
        assert!(translation.published_revision.is_none());
        assert!(translation.published_data.is_none());
    }
}

#[cfg(test)]
mod webhook_claim_tests {
    use super::*;

    #[tokio::test]
    async fn a_delivery_can_be_claimed_by_one_worker_only() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let id = repo
            .enqueue_webhook_delivery(&WebhookDelivery {
                subject: None,
                id: 0,
                webhook: "hook".into(),
                url: "http://127.0.0.1:1/".into(),
                event: "record.published".into(),
                body: "{}".into(),
                signature: None,
                signature_v2: None,
                signed_at: None,
                status: "pending".into(),
                attempts: 0,
                last_error: None,
                next_attempt_at: 100,
                created_at: 100,
                updated_at: 100,
            })
            .await
            .unwrap();
        assert!(repo.claim_webhook_delivery(id, 100, 160).await.unwrap());
        // The second worker still sees the old due time and must not send again.
        assert!(!repo.claim_webhook_delivery(id, 100, 160).await.unwrap());
    }
}

#[cfg(test)]
mod record_ids_mentioning_tests {
    use super::*;

    #[tokio::test]
    async fn slug_prefilter_finds_drafts_published_revisions_and_translations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_record_ids_mentioning(&repo).await;
    }
}

#[cfg(test)]
mod slug_claims_tests {
    use super::*;

    #[tokio::test]
    async fn source_runs_and_updates() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_source_runs_and_updates(&repo).await;
    }

    #[tokio::test]
    async fn former_slugs_follow_published_claims() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_former_slugs(&repo).await;
    }

    #[tokio::test]
    async fn slug_claims_refuse_clashes_and_release_on_trash() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_slug_claims(&repo).await;
    }

    #[tokio::test]
    async fn inspection_queries_report_live_types_claims_and_search_entries() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_inspection_queries(&repo).await;
    }

    #[tokio::test]
    async fn search_tiebreaker_and_safe_numeric_sort_work_deterministically() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_search_tiebreaker_and_safe_numeric_sort(&repo).await;
    }

    #[tokio::test]
    async fn migration_lock_and_single_revision_bump_with_claims() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_migration_lock_and_single_bump(&repo).await;
    }

    #[tokio::test]
    async fn roles_bundle_applies_atomically_and_exports_snapshot() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_roles_bundle_atomicity_and_snapshot(&repo).await;
    }

    #[tokio::test]
    async fn content_bundle_applies_atomically_in_one_transaction() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_content_bundle_atomicity(&repo).await;
    }

    #[tokio::test]
    async fn audit_events_commit_and_roll_back_with_mutations() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_audit_commits_with_mutation(&repo).await;
    }

    #[tokio::test]
    async fn idempotency_keys_and_publish_are_idempotent() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_idempotency_keys_and_publish_idempotency(&repo).await;
    }

    #[tokio::test]
    async fn atomic_idempotency_and_concurrency() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_atomic_idempotency_and_concurrency(&repo).await;
    }

    #[tokio::test]
    async fn published_manifest_snapshot_is_consistent() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_published_manifest_snapshot(&repo).await;
    }

    #[tokio::test]
    async fn migration_replaces_search_atomically() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_migration_replaces_search_atomically(&repo).await;
    }

    #[tokio::test]
    async fn readonly_open_does_not_mutate_file_and_rejects_writes() {
        let dir = std::env::temp_dir().join(format!(
            "seder-readonly-test-{}",
            SqliteRepository::generate_id().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        let path_str = path.to_str().unwrap().to_string();

        // Populate a real database and drop the writer so WAL is cleanly checkpointed.
        {
            let writer = SqliteRepository::connect(&path_str).await.unwrap();
            let rec = writer
                .create(&CreateRecord {
                    record_type: "articles".into(),
                    data: serde_json::json!({"title": "Immutable"}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
            writer.publish(&rec.id).await.unwrap();
        }

        // Remove permissions so any accidental write to the database file fails at OS level too.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let before_bytes = std::fs::read(&path).unwrap();

        let reader = SqliteRepository::connect_readonly(&path_str).await.unwrap();
        let listed = reader.list("articles", 10, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].data["title"], "Immutable");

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
            "read-only SQLite repository must reject writes"
        );
        drop(reader);

        let after_bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            before_bytes, after_bytes,
            "connect_readonly must not modify database file bytes"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn startup_deduplicates_legacy_slug_claims_and_enforces_unique_constraint() {
        let path = std::env::temp_dir().join(format!(
            "seder-slug-dedup-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_str = path.to_str().unwrap();
        {
            let conn = Connection::open(path_str).unwrap();
            conn.execute_batch(
                "CREATE TABLE records (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    data TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    locale TEXT,
                    base_id TEXT,
                    revision INTEGER NOT NULL DEFAULT 1,
                    published_revision INTEGER,
                    first_published_at TEXT,
                    last_published_at TEXT,
                    created_by TEXT,
                    deleted_at TEXT,
                    deleted_by TEXT,
                    scheduled_publish_at TEXT,
                    scheduled_unpublish_at TEXT,
                    scheduled_revision INTEGER
                );
                CREATE TABLE slug_claims (
                    record_type TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    field TEXT NOT NULL,
                    value TEXT NOT NULL,
                    source TEXT NOT NULL,
                    record_id TEXT NOT NULL,
                    PRIMARY KEY (record_type, scope, locale, field, value, source, record_id)
                );
                INSERT INTO records (id, type, data, created_at, updated_at) VALUES
                    ('rec-a', 'articles', '{}', '1', '1'),
                    ('rec-b', 'articles', '{}', '1', '1');
                INSERT INTO slug_claims VALUES
                    ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-a'),
                    ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-b'),
                    ('articles', 'record', '', 'slug', 'live-url', 'draft', 'rec-a'),
                    ('articles', 'record', '', 'slug', 'live-url', 'published', 'rec-b');",
            )
            .unwrap();
        }
        let repo = SqliteRepository::connect(path_str).await.unwrap();
        let claims = repo.list_slug_claims().await.unwrap();
        assert_eq!(
            claims.len(),
            2,
            "duplicate claims must be deduplicated on connect: {claims:?}"
        );
        let shared = claims.iter().find(|c| c.value == "shared").unwrap();
        assert_eq!(shared.record_id, "rec-a");
        let live = claims.iter().find(|c| c.value == "live-url").unwrap();
        assert_eq!(
            live.record_id, "rec-b",
            "published claim must survive over a lexicographically smaller draft ID"
        );

        // Literal UNIQUE constraint refuses a second owner directly at SQL level.
        let direct = Connection::open(path_str).unwrap();
        let err = direct.execute(
            "INSERT INTO slug_claims VALUES ('articles', 'record', '', 'slug', 'shared', 'draft', 'rec-b')",
            [],
        );
        assert!(
            err.is_err(),
            "UNIQUE index on slug_claims must reject duplicate owner"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn concurrent_slug_creates_admit_one_winner_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "seder-slug-race-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let first: Arc<dyn Repository> = Arc::new(
            SqliteRepository::connect(path.to_str().unwrap())
                .await
                .unwrap(),
        );
        let second: Arc<dyn Repository> = Arc::new(
            SqliteRepository::connect(path.to_str().unwrap())
                .await
                .unwrap(),
        );
        crate::parity_tests::verify_concurrent_slug_create(first, second).await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn credential_changes_end_login_challenges_and_unused_resets() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_credential_changes_end_login_challenges(&repo).await;
    }

    #[tokio::test]
    async fn unpublish_releases_the_published_slug() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_unpublish_releases_published_slug(&repo).await;
    }

    #[tokio::test]
    async fn translation_slug_claims_follow_draft_published_and_trash() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_translation_slug_claims(&repo).await;
    }
}

#[cfg(test)]
mod foreign_key_tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_bootstrap_succeeds_on_fresh_and_legacy_files() {
        for legacy in [false, true] {
            let path = std::env::temp_dir().join(format!(
                "seder-bootstrap-{}.db",
                SqliteRepository::generate_id().unwrap()
            ));
            let path_text = path.to_str().unwrap().to_string();
            if legacy {
                // A file from before the column additions the bootstrap backfills.
                drop(SqliteRepository::connect(&path_text).await.unwrap());
                let old = Connection::open(&path_text).unwrap();
                old.execute_batch(
                    "DROP INDEX IF EXISTS idx_users_email;
                     ALTER TABLE users DROP COLUMN email;
                     ALTER TABLE role_permissions DROP COLUMN approve_scope;
                     ALTER TABLE role_permissions DROP COLUMN request_review_scope;",
                )
                .unwrap();
                drop(old);
            }
            let connects: Vec<_> = (0..8)
                .map(|_| {
                    let path = path_text.clone();
                    tokio::spawn(async move {
                        SqliteRepository::connect(&path)
                            .await
                            .map(drop)
                            .map_err(|error| error.to_string())
                    })
                })
                .collect();
            for connect in connects {
                connect
                    .await
                    .unwrap()
                    .unwrap_or_else(|error| panic!("legacy={legacy}: {error}"));
            }
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
            }
        }
    }

    #[tokio::test]
    async fn startup_refuses_a_missing_published_revision_and_never_republishes_drafts() {
        let path = std::env::temp_dir().join(format!(
            "seder-revision-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        let repo = SqliteRepository::connect(&path_text).await.unwrap();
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
        let revision: i64 = {
            let conn = repo.conn.lock().unwrap();
            conn.query_row(
                "SELECT revision FROM records WHERE id = ?1",
                [&withdrawn.id],
                |row| row.get(0),
            )
            .unwrap()
        };
        drop(repo);

        // The withdrawn record's stored revision is deleted. Startup must not bring it back as
        // a published copy of the draft.
        {
            let conn = Connection::open(&path_text).unwrap();
            conn.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1 AND revision = ?2",
                params![&withdrawn.id, revision],
            )
            .unwrap();
        }
        let reopened = SqliteRepository::connect(&path_text).await.unwrap();
        assert!(reopened
            .read_published(&withdrawn.id)
            .await
            .unwrap()
            .is_none());
        drop(reopened);

        // A live record whose published revision row is gone is corruption: start refuses.
        {
            let conn = Connection::open(&path_text).unwrap();
            conn.execute(
                "DELETE FROM record_revisions WHERE record_id = ?1 AND revision = (SELECT published_revision FROM records WHERE id = ?1)",
                params![&live.id],
            )
            .unwrap();
        }
        let refused = SqliteRepository::connect(&path_text).await;
        let error = refused
            .err()
            .expect("start must report the missing published revision");
        assert!(error.to_string().contains("not stored"), "{error}");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn content_rows_refuse_a_missing_record_and_startup_removes_leftovers() {
        let path = std::env::temp_dir().join(format!(
            "seder-content-fk-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        let repo = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            let refused = conn.execute(
                "INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                 VALUES ('no-such-record', 'pl', '{}', 1, '1')",
                [],
            );
            assert!(
                refused.is_err(),
                "a translation for a missing record must be refused"
            );
        }
        drop(repo);

        // A legacy file, written before the triggers, holding a leftover translation.
        {
            let legacy = Connection::open(&path_text).unwrap();
            legacy
                .execute_batch(
                    "DROP TRIGGER IF EXISTS record_translations_requires_record_insert;
                     DROP TRIGGER IF EXISTS record_translations_requires_record_update;
                     INSERT INTO record_translations (record_id, locale, data, revision, updated_at)
                     VALUES ('gone', 'pl', '{}', 1, '1');",
                )
                .unwrap();
        }
        let reopened = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = reopened.conn.lock().unwrap();
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM record_translations WHERE record_id = 'gone'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "startup removes the leftover");
        }
        drop(reopened);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn startup_removes_orphaned_sessions_and_enables_wal() {
        let path = std::env::temp_dir().join(format!(
            "seder-startup-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path_text = path.to_str().unwrap().to_string();
        drop(SqliteRepository::connect(&path_text).await.unwrap());

        // A legacy file: a session whose user is gone, written with enforcement off.
        {
            let legacy = Connection::open(&path_text).unwrap();
            legacy.pragma_update(None, "foreign_keys", false).unwrap();
            legacy
                .execute(
                    "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
                     VALUES ('orphan', 'gone', 'c', 1, 1)",
                    [],
                )
                .unwrap();
        }

        let repo = SqliteRepository::connect(&path_text).await.unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sessions WHERE token_hash = 'orphan'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "startup removes the orphaned session");
            let mode: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
        }
        drop(repo);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_text}{suffix}"));
        }
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced_and_cascade_on_user_delete() {
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        let conn = repo.conn.lock().unwrap();
        let enabled: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(enabled, 1);
        let orphan = conn.execute(
            "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
             VALUES ('h', 'missing-user', 'c', 1, 1)",
            [],
        );
        assert!(
            orphan.is_err(),
            "session for a missing user must be refused"
        );
        conn.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at, updated_at)
             VALUES ('u1', 'u', 'p', 'admin', 1, '1', '1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, created_at)
             VALUES ('h', 'u1', 'c', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM users WHERE id = 'u1'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0, "deleting the user removes its sessions");
    }
}

#[cfg(all(test, unix))]
mod backup_permission_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn backup_is_owner_only() {
        let dir = std::env::temp_dir().join(format!("seder-backup-perm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("live.db");
        let repo = SqliteRepository::connect(source.to_str().unwrap())
            .await
            .unwrap();
        drop(repo);
        let destination = dir.join("backup.db");
        backup_database(source.to_str().unwrap(), &destination, false).unwrap();
        let mode = std::fs::metadata(&destination)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "backup must not be readable by others");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod restore_tests {
    use super::{backup_database, restore_database};
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "seder-restore-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn database_with(path: &Path, value: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS t (x TEXT);")
            .unwrap();
        conn.execute("DELETE FROM t", []).unwrap();
        conn.execute("INSERT INTO t (x) VALUES (?1)", [value])
            .unwrap();
    }

    fn value_in(path: &Path) -> String {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT x FROM t", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_backup_restores_to_a_new_database() {
        let dir = scratch("round");
        let live = dir.join("live.db");
        database_with(&live, "kept");
        let backup = dir.join("backup.db");
        backup_database(live.to_str().unwrap(), &backup, false).unwrap();

        let target = dir.join("restored.db");
        restore_database(&backup, target.to_str().unwrap(), false).unwrap();
        assert_eq!(value_in(&target), "kept");
    }

    #[test]
    fn a_damaged_backup_is_refused_and_nothing_is_written() {
        let dir = scratch("damaged");
        let backup = dir.join("backup.db");
        std::fs::write(
            &backup,
            b"this is not a database, just bytes padding it out",
        )
        .unwrap();
        let target = dir.join("target.db");

        assert!(restore_database(&backup, target.to_str().unwrap(), false).is_err());
        assert!(
            !target.exists(),
            "a refused restore must not create the target"
        );
    }

    #[test]
    fn an_existing_database_is_replaced_only_with_force() {
        let dir = scratch("force");
        let backup = dir.join("backup.db");
        database_with(&backup, "from-backup");
        let target = dir.join("target.db");
        database_with(&target, "current");

        let refused = restore_database(&backup, target.to_str().unwrap(), false).unwrap_err();
        assert!(refused.to_string().contains("--force"), "{refused}");
        assert_eq!(
            value_in(&target),
            "current",
            "a refused restore changed the target"
        );

        restore_database(&backup, target.to_str().unwrap(), true).unwrap();
        assert_eq!(value_in(&target), "from-backup");
    }

    #[test]
    fn a_stale_wal_of_the_old_database_is_removed_before_the_swap() {
        let dir = scratch("wal");
        let backup = dir.join("backup.db");
        database_with(&backup, "restored");
        let target = dir.join("target.db");
        database_with(&target, "old");
        let wal = dir.join("target.db-wal");
        std::fs::write(&wal, b"stale write-ahead log").unwrap();

        restore_database(&backup, target.to_str().unwrap(), true).unwrap();
        assert!(!wal.exists(), "the old database's WAL survived the restore");
        assert_eq!(value_in(&target), "restored");
    }

    #[tokio::test]
    async fn sqlite_search_upsert_is_transactional_when_insert_fails() {
        use crate::sqlite::SqliteRepository;
        use crate::{SearchRepository, SearchScope};
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        repo.upsert_search_document(
            "rec-tx",
            "articles",
            SearchScope::Published,
            "",
            "Original Search Title",
            "originaltxbody",
        )
        .await
        .unwrap();

        // Inject a failure on the FTS5 content shadow table so DELETE runs and INSERT fails.
        {
            let conn = repo.conn.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_fts_insert
                 BEFORE INSERT ON records_fts_content
                 BEGIN
                     SELECT RAISE(ABORT, 'injected fts insert failure');
                 END;",
            )
            .unwrap();
        }

        let err = repo
            .upsert_search_document(
                "rec-tx",
                "articles",
                SearchScope::Published,
                "",
                "Replacement Title",
                "replacementtxbody",
            )
            .await
            .expect_err("injected insert error must surface");
        let msg = err.to_string().to_lowercase();
        assert!(
            msg.contains("injected") || msg.contains("constraint"),
            "unexpected error: {err}"
        );

        {
            let conn = repo.conn.lock().unwrap();
            conn.execute_batch("DROP TRIGGER fail_fts_insert;").unwrap();
        }

        // The previous search index row must survive untouched because DELETE+INSERT rolled back.
        let hits = repo
            .search_documents(
                "originaltxbody",
                Some("articles"),
                None,
                SearchScope::Published,
                false,
                10,
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "rec-tx");
    }

    #[tokio::test]
    async fn epic7_scale_and_batch_storage_parity() {
        use crate::sqlite::SqliteRepository;
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_epic7_scale_and_batch_storage(&repo).await;
    }

    #[tokio::test]
    async fn epic5_storage_retention_and_malformed_deleted_at_parity() {
        use crate::sqlite::SqliteRepository;
        use crate::{ContentRepository, CreateRecord};
        let repo = SqliteRepository::connect(":memory:").await.unwrap();
        crate::parity_tests::verify_epic5_storage_and_retention(&repo).await;

        // `5.3e`: malformed `deleted_at` must not break `list_trashed` or `purge_trashed`.
        let rec = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({ "title": "Bad Trash Time" }),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        {
            let conn = repo.conn.lock().unwrap();
            conn.execute(
                "UPDATE records SET deleted_at = 'not-a-timestamp' WHERE id = ?1",
                [&rec.id],
            )
            .unwrap();
        }
        let trashed = repo.list_trashed(Some("articles"), 10, 0).await.unwrap();
        assert_eq!(trashed.len(), 1);
        assert_eq!(trashed[0].record.id, rec.id);
        assert!(repo.purge_trashed(&rec.id).await.unwrap());
    }

    /// ADR 0101: a row is replaced by its derived `rowid`, and an index holding any other
    /// `rowid` (written by an older release) is recreated on open.
    #[tokio::test]
    async fn search_rows_are_keyed_by_rowid_and_a_foreign_index_is_recreated() {
        use crate::sqlite::SqliteRepository;
        use crate::{SearchRepository, SearchScope};
        let path = std::env::temp_dir().join(format!(
            "seder-search-rowid-{}.db",
            SqliteRepository::generate_id().unwrap()
        ));
        let path = path.to_str().unwrap();
        let repo = SqliteRepository::connect(path).await.unwrap();
        for title in ["First", "Second"] {
            repo.upsert_search_document("a", "articles", SearchScope::Draft, "en", title, "")
                .await
                .unwrap();
        }
        let rows = repo.list_search_index_entries().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Second");
        drop(repo);

        // Reopening keeps rows written this way.
        let repo = SqliteRepository::connect(path).await.unwrap();
        assert_eq!(repo.list_search_index_entries().await.unwrap().len(), 1);
        repo.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO records_fts (record_id, record_type, scope, locale, title, body, title_folded, body_folded)
                 VALUES ('b', 'articles', 'draft', 'en', 'Old', '', 'old', '')",
                [],
            )
            .unwrap();
        drop(repo);

        let repo = SqliteRepository::connect(path).await.unwrap();
        assert!(repo.list_search_index_entries().await.unwrap().is_empty());
        drop(repo);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path}{suffix}"));
        }
    }
}
