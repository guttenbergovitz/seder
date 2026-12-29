use crate::*;

pub(crate) async fn verify_singleton_creation(first: &dyn Repository, second: &dyn Repository) {
    let record = CreateRecord {
        record_type: format!("singleton_{}", std::process::id()),
        data: serde_json::json!({"name": "Project"}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let (a, b) = tokio::join!(
        first.create_checked(&record, Vec::new(), true, None, None),
        second.create_checked(&record, Vec::new(), true, None, None)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let error = if let Err(error) = a {
        error
    } else {
        b.unwrap_err()
    };
    assert!(matches!(error, StorageError::SingletonExists(_)));
    assert_eq!(
        first.list(&record.record_type, 2, 0).await.unwrap().len(),
        1
    );
}

pub(crate) async fn verify_concurrent_parent_updates(
    first: &dyn Repository,
    second: &dyn Repository,
) {
    let record = CreateRecord {
        record_type: "topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let a = first.create(&record).await.unwrap();
    let b = first.create(&record).await.unwrap();
    let update = |id: &str| UpdateRecord {
        data: serde_json::json!({"parent": id}),
    };
    let parent = |id: &str| HierarchyParent {
        vocabulary: record.record_type.clone(),
        field: "parent",
        target_id: id.to_owned(),
    };
    let a_update = update(&b.id);
    let b_update = update(&a.id);
    let (a_result, b_result) = tokio::join!(
        first.update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id))),
        second.update_checked(&b.id, &b_update, Vec::new(), Some(parent(&a.id))),
    );
    let error = match (a_result, b_result) {
        (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
        (a, b) => panic!("expected exactly one write to succeed: {a:?}, {b:?}"),
    };
    assert!(matches!(error, StorageError::HierarchyCycle(_)), "{error}");
}

pub(crate) async fn verify_scheduled_parent_remains_in_the_graph(repository: &dyn Repository) {
    let source = CreateRecord {
        record_type: "scheduled_topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let a = repository.create(&source).await.unwrap();
    let b = repository.create(&source).await.unwrap();
    let parent = |id: &str| HierarchyParent {
        vocabulary: source.record_type.clone(),
        field: "parent",
        target_id: id.to_owned(),
    };
    let b_update = repository
        .update_checked(
            &b.id,
            &UpdateRecord {
                data: serde_json::json!({"parent": a.id}),
            },
            Vec::new(),
            Some(parent(&a.id)),
        )
        .await
        .unwrap();
    assert!(repository
        .change_schedule(
            &b.id,
            ScheduleChange {
                version: 0,
                revision: b_update.revision,
                publish_at: Some(60),
                unpublish_at: None,
            },
            Vec::new()
        )
        .await
        .unwrap());
    let b_update = repository
        .update(
            &b.id,
            &UpdateRecord {
                data: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let a_update = UpdateRecord {
        data: serde_json::json!({"parent": b.id}),
    };
    let error = repository
        .update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id)))
        .await
        .unwrap_err();
    assert!(matches!(error, StorageError::HierarchyCycle(_)), "{error}");

    assert!(repository
        .change_schedule(
            &b.id,
            ScheduleChange {
                version: 1,
                revision: b_update.revision,
                publish_at: None,
                unpublish_at: None,
            },
            Vec::new()
        )
        .await
        .unwrap());
    repository
        .update_checked(&a.id, &a_update, Vec::new(), Some(parent(&b.id)))
        .await
        .unwrap();
    repository
        .check_vocabulary_hierarchy(&source.record_type, "parent")
        .await
        .unwrap();
}

pub(crate) async fn verify_reference_guard_across_connections(
    writer: &dyn Repository,
    deleter: &dyn Repository,
) {
    use serde_json::json;

    fn document(record_type: &str, data: Value) -> CreateRecord {
        CreateRecord {
            record_type: record_type.to_string(),
            data,
            locale: None,
            base_id: None,
            created_by: None,
        }
    }

    fn inspector(target: &str) -> ReferenceInspector {
        let target = target.to_string();
        Box::new(move |target_type, source_type, data| {
            (target_type == "race_targets"
                && source_type == "race_hosts"
                && data["related"] == target)
                .then(|| "related".to_string())
        })
    }

    fn references(target: &str) -> Vec<RelationReference> {
        vec![RelationReference {
            path: "related".to_string(),
            target_type: "race_targets".to_string(),
            target_id: target.to_string(),
            filter: serde_json::Map::new(),
        }]
    }

    let target = writer
        .create(&document("race_targets", json!({})))
        .await
        .unwrap();
    let source = writer
        .create_with_references(
            &document("race_hosts", json!({"related": target.id})),
            references(&target.id),
        )
        .await
        .unwrap();
    assert!(writer.publish(&source.id).await.unwrap());
    writer
        .update(&source.id, &UpdateRecord { data: json!({}) })
        .await
        .unwrap();
    let error = deleter
        .delete_with_reference_check(&target.id, Some(inspector(&target.id)))
        .await
        .unwrap_err();
    let StorageError::InboundReference(conflict) = error else {
        panic!("expected StorageError::InboundReference, got {error:?}");
    };
    assert!(conflict.published);
    assert_eq!(conflict.record_id, source.id);
    assert_eq!(conflict.field_path, "related");
    assert!(writer.unpublish(&source.id).await.unwrap());
    assert!(deleter
        .delete_with_reference_check(&target.id, Some(inspector(&target.id)))
        .await
        .unwrap());
    assert!(writer.delete(&source.id).await.unwrap());

    for update in [false, true] {
        for _ in 0..5 {
            let target = writer
                .create(&document("race_targets", json!({})))
                .await
                .unwrap();
            let source = if update {
                Some(
                    writer
                        .create(&document("race_hosts", json!({})))
                        .await
                        .unwrap(),
                )
            } else {
                None
            };
            let save = async {
                let data = json!({"related": target.id});
                if let Some(source) = &source {
                    writer
                        .update_with_references(
                            &source.id,
                            &UpdateRecord { data },
                            references(&target.id),
                        )
                        .await
                } else {
                    writer
                        .create_with_references(
                            &document("race_hosts", data),
                            references(&target.id),
                        )
                        .await
                }
            };
            let delete =
                deleter.delete_with_reference_check(&target.id, Some(inspector(&target.id)));
            let (save, delete) = tokio::join!(save, delete);
            match (save, delete) {
                (Ok(saved), Err(error)) => {
                    assert!(
                        matches!(error, StorageError::InboundReference(_)),
                        "{error}"
                    );
                    assert_eq!(saved.data["related"], target.id);
                    assert!(deleter.read(&target.id).await.unwrap().is_some());
                    assert!(writer.delete(&saved.id).await.unwrap());
                    assert!(deleter.delete(&target.id).await.unwrap());
                }
                (Err(error), Ok(true)) => {
                    assert!(
                        matches!(error, StorageError::InvalidReference(_)),
                        "{error}"
                    );
                    assert!(writer.read(&target.id).await.unwrap().is_none());
                    if let Some(source) = source {
                        assert_eq!(
                            writer.read(&source.id).await.unwrap().unwrap().data,
                            json!({})
                        );
                        assert!(writer.delete(&source.id).await.unwrap());
                    }
                }
                outcome => panic!("write and delete must have exactly one winner: {outcome:?}"),
            }
        }
    }
}

/// Shared lifecycle check for both backends.
pub(crate) async fn check_publication_lifecycle(repo: &dyn Repository) {
    use serde_json::json;
    async fn state(repo: &dyn Repository, id: String) -> Publication {
        let mut states = repo.publication(std::slice::from_ref(&id)).await.unwrap();
        states.remove(&id).unwrap()
    }
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "One"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.clone();
    let draft = state(repo, id.clone()).await;
    assert_eq!(draft.status, PublicationStatus::Draft);
    assert_eq!(draft.first_published_at, None);

    assert!(repo.publish(&id).await.unwrap());
    let published_revision = repo.read_published(&id).await.unwrap().unwrap();
    let published = state(repo, id.clone()).await;
    assert_eq!(published.status, PublicationStatus::Published);
    let first = published.first_published_at.clone().unwrap();
    assert_eq!(published.last_published_at.as_deref(), Some(first.as_str()));

    let update = UpdateRecord {
        data: json!({"title": "Two"}),
    };
    let previous_draft = repo.update(&id, &update).await.unwrap();
    let latest_draft = repo.update(&id, &update).await.unwrap();
    assert!(!repo
        .publish_revision(&id, Some(previous_draft.revision))
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(&id).await.unwrap().unwrap().revision,
        published_revision.revision
    );
    assert_eq!(
        state(repo, id.clone()).await.status,
        PublicationStatus::Changed
    );

    assert!(repo.discard_draft(&id).await.unwrap());
    let after_discard = repo.read_published(&id).await.unwrap().unwrap();
    assert_eq!(after_discard.revision, published_revision.revision);
    assert_eq!(after_discard.updated_at, published_revision.updated_at);
    assert_eq!(
        repo.read(&id).await.unwrap().unwrap().data,
        json!({"title": "One"})
    );
    assert_eq!(
        state(repo, id.clone()).await.status,
        PublicationStatus::Published
    );
    let fresh_draft = repo.update(&id, &update).await.unwrap();
    assert!(fresh_draft.revision > latest_draft.revision);
    assert!(repo
        .publish_revision(&id, Some(fresh_draft.revision))
        .await
        .unwrap());

    assert!(repo.unpublish(&id).await.unwrap());
    let unpublished = state(repo, id.clone()).await;
    assert_eq!(unpublished.status, PublicationStatus::Draft);
    assert_eq!(
        unpublished.first_published_at.as_deref(),
        Some(first.as_str())
    );
    assert!(!repo.discard_draft(&id).await.unwrap());

    assert!(repo.publish(&id).await.unwrap());
    let republished = state(repo, id.clone()).await;
    assert_eq!(
        republished.first_published_at.as_deref(),
        Some(first.as_str())
    );
    assert!(
        republished
            .last_published_at
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= first.parse().unwrap()
    );
    assert!(repo
        .publication(&["missing".into()])
        .await
        .unwrap()
        .is_empty());
}

/// A review-gated scheduled publish applies only while the scheduled revision is approved at the
/// moment of the write, so a revoked approval between the check and the apply is not published.
pub(crate) async fn check_scheduled_publish_needs_approval_at_apply(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Live"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.as_str();
    assert!(repo.publish(id).await.unwrap());
    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Pending"}),
            },
        )
        .await
        .unwrap();
    let state = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert!(repo
        .change_schedule(
            id,
            ScheduleChange {
                version: state.schedule.version,
                revision: edited.revision,
                publish_at: Some(500),
                unpublish_at: None,
            },
            Vec::new(),
        )
        .await
        .unwrap());
    let review = |status| ReviewState {
        record_id: id.to_string(),
        revision: edited.revision,
        status,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(&review(ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(500, 10).await.unwrap();
    assert_eq!(due.len(), 1);

    // Approval is withdrawn after the due list was read: the apply must refuse.
    repo.set_review_state(&review(ReviewStatus::InReview), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Live"})
    );
    assert!(repo.publication(&[id.to_string()]).await.unwrap()[id]
        .schedule
        .is_active());

    // Approved again: the same schedule applies.
    repo.set_review_state(&review(ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    assert!(repo
        .apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Pending"})
    );
    let events = repo.list_audit_events(20, 0).await.unwrap();
    assert!(
        events.iter().any(|e| e.action == "scheduled.publish"
            && e.actor_username == "scheduler"
            && e.resource_id == id),
        "apply_due_publication must record a transactional scheduled.publish audit row: {events:?}"
    );
}

/// A review-gated publish applies only while the review of the revision it names is approved,
/// checked in the same write, so an approval withdrawn after the application's check is not used.
pub(crate) async fn check_publish_needs_approval_at_write(repo: &dyn Repository) {
    use serde_json::json;
    let created = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "First"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = created.id.as_str();
    let review = |revision, status| ReviewState {
        record_id: id.to_string(),
        revision,
        status,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(
        &review(created.revision, ReviewStatus::Approved),
        Vec::new(),
    )
    .await
    .unwrap();
    assert!(repo
        .publish_checked(
            id,
            Some(created.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());

    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Second"}),
            },
        )
        .await
        .unwrap();
    repo.set_review_state(&review(edited.revision, ReviewStatus::InReview), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .publish_checked(
            id,
            Some(edited.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "First"}),
        "an unapproved revision went live"
    );

    // Without a named revision the approval cannot be established, so the publish is refused.
    repo.set_review_state(&review(edited.revision, ReviewStatus::Approved), Vec::new())
        .await
        .unwrap();
    assert!(!repo
        .publish_checked(id, None, Vec::new(), None, Vec::new(), true)
        .await
        .unwrap());
    assert!(repo
        .publish_checked(
            id,
            Some(edited.revision),
            Vec::new(),
            None,
            Vec::new(),
            true
        )
        .await
        .unwrap());
    assert_eq!(
        repo.read_published(id).await.unwrap().unwrap().data,
        json!({"title": "Second"})
    );
}

/// A request is written only while the review it was based on is still stored, so a decision
/// made after the request read the review is not overwritten by it.
pub(crate) async fn check_trash_clears_review(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Reviewed"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: record.id.clone(),
        revision: record.revision,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "10".into(),
    };
    assert!(repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());
    let mut approved = waiting.clone();
    approved.status = ReviewStatus::Approved;
    approved.decided_by = Some("editor".into());
    approved.updated_at = "11".into();

    assert!(repo
        .trash_checked(&record.id, None, None, Vec::new())
        .await
        .unwrap());
    // The trash takes the review with it, so nothing is left to approve.
    assert!(repo.review_state(&record.id).await.unwrap().is_none());
    // A decision that reads the review before the trash and writes after it is refused.
    assert!(!repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
    assert!(repo.review_state(&record.id).await.unwrap().is_none());

    // After a restore the approval does not come back; the record must be requested again.
    assert!(repo
        .restore_checked(&record.id, Vec::new(), false, None)
        .await
        .unwrap());
    assert!(repo.review_state(&record.id).await.unwrap().is_none());
    assert!(!repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
}

pub(crate) async fn check_request_review_is_conditional(repo: &dyn Repository) {
    // A review needs a live record to attach to.
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: serde_json::json!({"title": "Requested"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: record.id.clone(),
        revision: 3,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "10".into(),
    };
    // No review stored yet: the first request lands, a second one that also expected none does not.
    assert!(repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());
    assert!(!repo
        .request_review_state(&waiting, None, Vec::new())
        .await
        .unwrap());

    // A request that read `waiting` and an approval that lands before the request writes:
    // the stale request is refused and the approval stands.
    let mut approved = waiting.clone();
    approved.status = ReviewStatus::Approved;
    approved.decided_by = Some("editor".into());
    approved.updated_at = "11".into();
    assert!(repo
        .decide_review_state(&approved, Vec::new())
        .await
        .unwrap());
    let mut again = waiting.clone();
    again.updated_at = "12".into();
    assert!(!repo
        .request_review_state(&again, Some(&waiting), Vec::new())
        .await
        .unwrap());
    let stored = repo.review_state(&record.id).await.unwrap().unwrap();
    assert_eq!(stored.status, ReviewStatus::Approved);
    assert_eq!(stored.decided_by.as_deref(), Some("editor"));

    // Read again after the decision: the request lands and replaces it.
    assert!(repo
        .request_review_state(&again, Some(&approved), Vec::new())
        .await
        .unwrap());
    assert_eq!(
        repo.review_state(&record.id).await.unwrap().unwrap().status,
        ReviewStatus::InReview
    );
}

/// Discarding the draft drops a scheduled publish of the discarded revision, and keeps a scheduled
/// unpublish of the live revision.
pub(crate) async fn check_discard_drops_only_the_scheduled_publish(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Live"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let id = record.id.as_str();
    assert!(repo.publish(id).await.unwrap());
    let edited = repo
        .update(
            id,
            &UpdateRecord {
                data: json!({"title": "Pending"}),
            },
        )
        .await
        .unwrap();
    let state = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert!(repo
        .change_schedule(
            id,
            ScheduleChange {
                version: state.schedule.version,
                revision: edited.revision,
                publish_at: Some(500),
                unpublish_at: Some(900),
            },
            Vec::new(),
        )
        .await
        .unwrap());
    assert!(repo.discard_draft(id).await.unwrap());
    let after = repo
        .publication(&[id.to_string()])
        .await
        .unwrap()
        .remove(id)
        .unwrap();
    assert_eq!(
        after.schedule.publish_at, None,
        "discard left the scheduled publish"
    );
    assert_eq!(
        after.schedule.revision, None,
        "discard left the scheduled revision"
    );
    assert_eq!(
        after.schedule.unpublish_at,
        Some(900),
        "discard dropped the live unpublish"
    );
    assert!(repo.due_publications(500, 10).await.unwrap().is_empty());
}

/// Shared scheduling check for both backends (ADR 0047).
pub(crate) async fn check_schedule_lifecycle(repo: &dyn Repository) {
    use serde_json::json;
    async fn state(repo: &dyn Repository, id: &str) -> Publication {
        let mut states = repo.publication(&[id.to_string()]).await.unwrap();
        states.remove(id).unwrap()
    }
    async fn create(repo: &dyn Repository, title: &str) -> Record {
        repo.create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": title}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap()
    }
    let change = |state: &Publication, publish_at, unpublish_at| ScheduleChange {
        version: state.schedule.version,
        revision: state.draft_revision,
        publish_at,
        unpublish_at,
    };

    // Scheduling pins the saved draft; a later edit is not what goes live.
    let record = create(repo, "Pinned").await;
    let id = record.id.as_str();
    let before = state(repo, id).await;
    assert!(repo
        .change_schedule(id, change(&before, Some(100), Some(200)), Vec::new())
        .await
        .unwrap());
    let scheduled = state(repo, id).await;
    assert!(scheduled.schedule.is_active());
    assert_eq!(scheduled.schedule.revision, Some(before.draft_revision));
    // A stale schedule version is rejected.
    assert!(!repo
        .change_schedule(id, change(&before, Some(150), None), Vec::new())
        .await
        .unwrap());
    repo.update(
        id,
        &UpdateRecord {
            data: json!({"title": "Later edit"}),
        },
    )
    .await
    .unwrap();
    assert!(repo.due_publications(99, 10).await.unwrap().is_empty());

    let due = repo.due_publications(100, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(!due[0].expires);
    assert_eq!(due[0].data, Some(json!({"title": "Pinned"})));
    assert!(repo
        .apply_due_publication(&due[0], 100, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    // Applying the same action twice does nothing.
    assert!(!repo
        .apply_due_publication(&due[0], 100, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    let published = repo.read_published(id).await.unwrap().unwrap();
    assert_eq!(published.data, json!({"title": "Pinned"}));
    let live = state(repo, id).await;
    assert_eq!(live.status, PublicationStatus::Changed);
    assert_eq!(live.first_published_at.as_deref(), Some("100"));
    assert_eq!(live.schedule.publish_at, None);
    assert_eq!(live.schedule.unpublish_at, Some(200));

    let due = repo.due_publications(200, 10).await.unwrap();
    assert!(due[0].expires);
    assert!(repo
        .apply_due_publication(&due[0], 200, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap());
    assert!(repo.read_published(id).await.unwrap().is_none());
    assert!(!state(repo, id).await.schedule.is_active());

    // When both deadlines passed during downtime, expiry wins and nothing goes live.
    let late = create(repo, "Late").await;
    let initial = state(repo, &late.id).await;
    repo.change_schedule(&late.id, change(&initial, Some(300), Some(400)), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(500, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].expires);
    repo.apply_due_publication(&due[0], 500, Vec::new(), None, Vec::new(), false)
        .await
        .unwrap();
    let after = state(repo, &late.id).await;
    assert_eq!(after.status, PublicationStatus::Draft);
    assert_eq!(after.first_published_at, None);

    // A failed action is kept for the editor and no longer retried.
    let failing = create(repo, "Failing").await;
    let initial = state(repo, &failing.id).await;
    repo.change_schedule(&failing.id, change(&initial, Some(600), None), Vec::new())
        .await
        .unwrap();
    let due = repo.due_publications(600, 10).await.unwrap();
    repo.fail_due_publication(&due[0], "title: required")
        .await
        .unwrap();
    assert_eq!(
        state(repo, &failing.id).await.schedule.error.as_deref(),
        Some("title: required")
    );
    assert!(repo.due_publications(700, 10).await.unwrap().is_empty());

    // Publish now cancels the schedule; an expiry alone needs a published record.
    let current = state(repo, &failing.id).await;
    assert!(!repo
        .change_schedule(&failing.id, change(&current, None, Some(900)), Vec::new())
        .await
        .unwrap());
    repo.publish(&failing.id).await.unwrap();
    let current = state(repo, &failing.id).await;
    assert!(!current.schedule.is_active());
    assert_eq!(current.schedule.error, None);
    assert!(repo
        .change_schedule(&failing.id, change(&current, None, Some(900)), Vec::new())
        .await
        .unwrap());
}

pub(crate) async fn verify_auth_lifecycle(repo: &dyn Repository) {
    let admin = User {
        email: None,
        id: "u-admin".into(),
        username: "admin".into(),
        password_hash: "hash-1".into(),
        role: Role::Admin,
        active: true,
        created_at: "10".into(),
        updated_at: "10".into(),
    };
    assert!(repo.bootstrap_admin(&admin).await.unwrap());
    // Second bootstrap is a no-op and never overwrites credentials.
    let second_boot = User {
        email: None,
        id: "u-other".into(),
        username: "other".into(),
        password_hash: "hash-2".into(),
        role: Role::Admin,
        active: true,
        created_at: "11".into(),
        updated_at: "11".into(),
    };
    assert!(!repo.bootstrap_admin(&second_boot).await.unwrap());
    assert_eq!(repo.count_users().await.unwrap(), 1);

    // Duplicate username rejected.
    let dup = repo.create_user(&admin).await;
    assert!(matches!(
        dup.unwrap_err(),
        StorageError::Auth(AuthError::UsernameTaken(_))
    ));

    // Last active admin cannot be demoted or disabled.
    assert!(matches!(
        repo.update_user("u-admin", Role::Editor, true, "12")
            .await
            .unwrap_err(),
        StorageError::Auth(AuthError::LastActiveAdmin)
    ));
    assert!(matches!(
        repo.update_user("u-admin", Role::Admin, false, "12")
            .await
            .unwrap_err(),
        StorageError::Auth(AuthError::LastActiveAdmin)
    ));

    // Create editor and session, verify expiry and revocation on deactivation.
    let editor = User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash-ed".into(),
        role: Role::Editor,
        active: true,
        created_at: "12".into(),
        updated_at: "12".into(),
    };
    repo.create_user(&editor).await.unwrap();
    repo.create_session(&Session {
        token_hash: "sess-hash".into(),
        user_id: "u-editor".into(),
        csrf_token: "csrf-1".into(),
        expires_at: 100,
        created_at: 50,
    })
    .await
    .unwrap();
    assert!(repo.get_session("sess-hash", 99).await.unwrap().is_some());
    assert!(repo.get_session("sess-hash", 100).await.unwrap().is_none());

    // API token lookup and revocation.
    repo.create_api_token(&ApiToken {
        id: "tok-1".into(),
        user_id: "u-editor".into(),
        name: "CI".into(),
        token_hash: "tok-hash".into(),
        created_at: "12".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    assert_eq!(
        repo.get_user_by_api_token("tok-hash")
            .await
            .unwrap()
            .unwrap()
            .0
            .username,
        "editor"
    );

    // Deactivating editor revokes sessions and blocks API tokens.
    repo.update_user("u-editor", Role::Editor, false, "13")
        .await
        .unwrap();
    assert!(repo.get_session("sess-hash", 60).await.unwrap().is_none());
    assert!(repo
        .get_user_by_api_token("tok-hash")
        .await
        .unwrap()
        .is_none());

    // Re-activating does not bring the deactivated token back: it stays ended.
    repo.update_user("u-editor", Role::Editor, true, "14")
        .await
        .unwrap();
    assert!(repo
        .get_user_by_api_token("tok-hash")
        .await
        .unwrap()
        .is_none());
    assert!(!repo.revoke_api_token("tok-1", "15").await.unwrap());

    // Operator recovery promotes/activates and resets password.
    let recovered = repo
        .recover_admin("u-rec", "editor", "hash-recovered", "16")
        .await
        .unwrap();
    assert_eq!(recovered.role, Role::Admin);
    assert!(recovered.active);
    assert_eq!(recovered.password_hash, "hash-recovered");
}

/// Contract for the paths added in 0.44 and 0.45, run against every backend so that
/// SQLite and PostgreSQL cannot drift apart.
pub(crate) async fn verify_recent_storage_paths(repo: &dyn Repository) {
    // Webhook deliveries: queued, due, written back, and kept in history.
    let now = 1_000;
    let delivery = WebhookDelivery {
        subject: None,
        id: 0,
        webhook: "rebuild".into(),
        url: "https://hooks.example.com/x".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: Some("abc".into()),
        signature_v2: None,
        signed_at: None,
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: now,
        created_at: now,
        updated_at: now,
    };
    let id = repo.enqueue_webhook_delivery(&delivery).await.unwrap();
    assert!(id > 0);
    let due = repo.due_webhook_deliveries(now, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].signature.as_deref(), Some("abc"));
    assert!(repo
        .due_webhook_deliveries(now - 1, 10)
        .await
        .unwrap()
        .is_empty());

    let mut done = due[0].clone();
    done.status = "delivered".into();
    done.attempts = 1;
    repo.save_webhook_delivery(&done).await.unwrap();
    assert!(repo
        .due_webhook_deliveries(now + 1_000, 10)
        .await
        .unwrap()
        .is_empty());
    let history = repo.recent_webhook_deliveries(5).await.unwrap();
    assert_eq!(history[0].status, "delivered");
    assert_eq!(history[0].attempts, 1);

    // Conditional review decision: only the first writer from `in_review` wins.
    // The review needs a live record to attach to.
    let reviewed = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: serde_json::json!({"title": "Review"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let waiting = ReviewState {
        record_id: reviewed.id.clone(),
        revision: 1,
        status: ReviewStatus::InReview,
        requested_by: Some("author".into()),
        decided_by: None,
        note: None,
        updated_at: "1".into(),
    };
    repo.set_review_state(&waiting, Vec::new()).await.unwrap();
    let mut first = waiting.clone();
    first.status = ReviewStatus::Approved;
    first.decided_by = Some("editor".into());
    assert!(repo.decide_review_state(&first, Vec::new()).await.unwrap());
    let mut late = waiting.clone();
    late.status = ReviewStatus::Rejected;
    late.decided_by = Some("second".into());
    assert!(!repo.decide_review_state(&late, Vec::new()).await.unwrap());
    let stored = repo.review_state(&reviewed.id).await.unwrap().unwrap();
    assert_eq!(stored.status, ReviewStatus::Approved);
    assert_eq!(stored.decided_by.as_deref(), Some("editor"));
}

/// Storage contract for slug prefiltering: the live records whose text contains a value,
/// in any draft, published revision or translation, and nothing else.
pub(crate) async fn verify_record_ids_mentioning(repo: &dyn Repository) {
    use serde_json::json;
    let draft_only = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "A", "slug": "needle-draft"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let translated = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "B", "slug": "other"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &translated.id,
        "pl",
        &json!({"slug": "needle-pl"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    assert!(repo
        .publish_translation(&translated.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    let unrelated = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "C", "slug": "elsewhere"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let ids = repo.record_ids_mentioning("pages", "needle").await.unwrap();
    assert!(ids.contains(&draft_only.id), "{ids:?}");
    assert!(ids.contains(&translated.id), "{ids:?}");
    assert!(!ids.contains(&unrelated.id), "{ids:?}");
    assert!(repo
        .record_ids_mentioning("articles", "needle")
        .await
        .unwrap()
        .is_empty());
}

/// Storage contract for schema migrations: a migration is one transaction. If any rewrite
/// is stale none is written and the migration is not recorded; when all are current, all are
/// written and the migration is recorded. Runs against every backend.
/// Stores the deliveries of a change with the change: a refused change stores none, an
/// applied one stores exactly its own rows. Shared by every backend's test module.
/// API tokens end with a password reset and with deactivation, and stay ended when the
/// account is reactivated. Shared by every backend's test module.
/// A limited token (ADR 0106) keeps its limit, protects its role from deletion, and is stored so
/// that a release without limits does not find it.
pub(crate) async fn verify_limited_api_tokens(repo: &dyn Repository) {
    use crate::auth::{ApiToken, AuthError, Role, RoleDefinition, User};
    repo.create_user(&User {
        id: "u-limits".into(),
        username: "limits".into(),
        email: None,
        password_hash: "h".into(),
        role: Role::Admin,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.upsert_role(RoleDefinition {
        slug: "indexer".into(),
        name: "Indexer".into(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    let token = |id: &str, role: Option<&str>, expires_at: Option<i64>| ApiToken {
        id: id.into(),
        user_id: "u-limits".into(),
        name: id.into(),
        token_hash: format!("digest-{id}"),
        created_at: "1".into(),
        revoked_at: None,
        role: role.map(|slug| Role::Custom(slug.into())),
        expires_at,
    };
    let far = 32_503_680_000;
    for new in [
        token("plain", None, None),
        token("limited", Some("indexer"), Some(far)),
        token("expired", Some("indexer"), Some(500)),
    ] {
        repo.create_api_token(&new).await.unwrap();
        let (user, found) = repo
            .get_user_by_api_token(&new.token_hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.id, "u-limits");
        assert_eq!((&found.role, found.expires_at), (&new.role, new.expires_at));
        // Older releases look for the bare digest.
        assert_eq!(found.token_hash == new.token_hash, new.id == "plain");
    }
    assert!(matches!(
        repo.create_api_token(&token("unknown", Some("nobody"), None))
            .await,
        Err(crate::StorageError::Auth(AuthError::UnknownRole(_)))
    ));

    assert_eq!(repo.count_role_uses("indexer").await.unwrap(), 1);
    assert!(matches!(
        repo.delete_role("indexer").await,
        Err(crate::StorageError::Auth(AuthError::RoleInUse(_)))
    ));
    assert!(matches!(
        repo.apply_roles_bundle(&[], &[], &[], &["indexer".to_string()])
            .await,
        Err(crate::StorageError::Auth(AuthError::RoleInUse(_)))
    ));
    assert!(repo.revoke_api_token("limited", "400").await.unwrap());
    assert!(
        repo.delete_role("indexer").await.unwrap(),
        "revoked and expired tokens do not hold a role"
    );

    assert_eq!(repo.purge_ended_api_tokens(501).await.unwrap(), 2);
    let left = repo.list_api_tokens(None).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "plain");
}

pub(crate) async fn verify_api_tokens_end_with_reset_and_deactivation(repo: &dyn Repository) {
    use crate::auth::{ApiToken, Role, User};
    let user = repo
        .create_user(&User {
            id: "u-token".into(),
            username: "tokenuser".into(),
            email: None,
            password_hash: "hash".into(),
            role: Role::Editor,
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repo.create_api_token(&ApiToken {
        id: "t-1".into(),
        user_id: user.id.clone(),
        name: "ci".into(),
        token_hash: "hash-of-ci".into(),
        created_at: "1".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    assert!(repo
        .get_user_by_api_token("hash-of-ci")
        .await
        .unwrap()
        .is_some());

    repo.reset_user_password(&user.id, "new-hash", "2")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-ci")
            .await
            .unwrap()
            .is_none(),
        "a password reset must end API tokens"
    );

    repo.create_api_token(&ApiToken {
        id: "t-2".into(),
        user_id: user.id.clone(),
        name: "after".into(),
        token_hash: "hash-of-after".into(),
        created_at: "3".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    repo.update_user(&user.id, Role::Editor, false, "4")
        .await
        .unwrap();
    repo.update_user(&user.id, Role::Editor, true, "5")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-after")
            .await
            .unwrap()
            .is_none(),
        "reactivation must not bring deactivated tokens back"
    );
}

/// The reset link and admin recovery end API tokens too, as an administrator reset does.
pub(crate) async fn verify_reset_link_and_recovery_end_api_tokens(repo: &dyn Repository) {
    use crate::auth::{ApiToken, PasswordReset, Role, User};
    repo.create_user(&User {
        id: "u-link".into(),
        username: "linkuser".into(),
        email: None,
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.create_api_token(&ApiToken {
        id: "t-link".into(),
        user_id: "u-link".into(),
        name: "ci".into(),
        token_hash: "hash-of-link".into(),
        created_at: "1".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "reset-link-token".into(),
        user_id: "u-link".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    let consumed = repo
        .consume_password_reset("reset-link-token", 2, "new-hash", "2")
        .await
        .unwrap();
    assert_eq!(consumed.as_deref(), Some("u-link"));
    assert!(
        repo.get_user_by_api_token("hash-of-link")
            .await
            .unwrap()
            .is_none(),
        "a reset link must end API tokens"
    );

    repo.create_api_token(&ApiToken {
        id: "t-recover".into(),
        user_id: "u-link".into(),
        name: "after-reset".into(),
        token_hash: "hash-of-recover".into(),
        created_at: "3".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    repo.recover_admin("u-link", "linkuser", "recovered-hash", "4")
        .await
        .unwrap();
    assert!(
        repo.get_user_by_api_token("hash-of-recover")
            .await
            .unwrap()
            .is_none(),
        "recovery must end API tokens"
    );
}

pub(crate) async fn verify_schema_checkpoint_compare_and_set(repo: &dyn Repository) {
    // Starts from whatever the store holds, so it works on a shared database too.
    let stored = repo.get_metadata("schema_hash").await.unwrap();
    assert!(repo
        .set_schema_checkpoint_if(stored.as_deref(), "h1", "{\"v\":1}", "[]")
        .await
        .unwrap());
    // A checkpoint read from a state that is no longer stored is refused and writes nothing.
    assert!(!repo
        .set_schema_checkpoint_if(Some("never-stored"), "h2", "{\"v\":2}", "[\"x\"]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h1")
    );
    assert_eq!(
        repo.get_metadata("schema_forms").await.unwrap().as_deref(),
        Some("[]")
    );

    assert!(repo
        .set_schema_checkpoint_if(Some("h1"), "h2", "{\"v\":2}", "[\"x\"]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h2")
    );
    assert_eq!(
        repo.get_metadata("schema_definition")
            .await
            .unwrap()
            .as_deref(),
        Some("{\"v\":2}")
    );
    assert_eq!(
        repo.get_metadata("schema_forms").await.unwrap().as_deref(),
        Some("[\"x\"]")
    );

    assert!(!repo
        .set_schema_checkpoint_if(Some("h1"), "h3", "{}", "[]")
        .await
        .unwrap());
    assert_eq!(
        repo.get_metadata("schema_hash").await.unwrap().as_deref(),
        Some("h2")
    );
}

pub(crate) async fn verify_webhook_retention_and_submission_deletes(repo: &dyn Repository) {
    fn delivery(status: &str, updated_at: i64, subject: Option<&str>) -> WebhookDelivery {
        WebhookDelivery {
            subject: subject.map(str::to_owned),
            id: 0,
            webhook: "hook".into(),
            url: "https://hooks.example.test/x".into(),
            event: "record.published".into(),
            body: "{}".into(),
            signature: None,
            signature_v2: None,
            signed_at: None,
            status: status.into(),
            attempts: 1,
            last_error: None,
            next_attempt_at: 0,
            created_at: updated_at,
            updated_at,
        }
    }
    // Purge removes only terminal rows last updated before the cutoff.
    for row in [
        delivery("delivered", 10, None),
        delivery("failed", 20, None),
        delivery("pending", 30, None),
        delivery("delivered", 500, None),
    ] {
        repo.enqueue_webhook_delivery(&row).await.unwrap();
    }
    assert_eq!(repo.purge_webhook_deliveries(100).await.unwrap(), 2);
    let left = repo.recent_webhook_deliveries(50).await.unwrap();
    assert!(left
        .iter()
        .any(|d| d.status == "pending" && d.updated_at == 30));
    assert!(left
        .iter()
        .any(|d| d.status == "delivered" && d.updated_at == 500));
    assert!(!left
        .iter()
        .any(|d| d.updated_at == 10 || d.updated_at == 20));

    // Deleting a form submission deletes the deliveries that carry it, pending ones included.
    let submission = FormSubmission {
        id: "sub-retention".into(),
        form_key: "contact".into(),
        data: serde_json::json!({"email": "a@example.test"}),
        status: "unread".into(),
        submitted_at: "1".into(),
        ip_hash: None,
    };
    repo.create_form_submission(
        &submission,
        vec![delivery("pending", 40, Some("sub-retention"))],
    )
    .await
    .unwrap();
    // Deleting with the wrong form_key must return false AND keep both the submission
    // and its queued webhook deliveries untouched.
    assert!(!repo
        .delete_form_submission("other-form", "sub-retention")
        .await
        .unwrap());
    let still_present = repo.recent_webhook_deliveries(50).await.unwrap();
    assert!(
        still_present
            .iter()
            .any(|d| d.subject.as_deref() == Some("sub-retention")),
        "wrong form_key must not delete another form's webhook deliveries"
    );
    assert!(repo
        .delete_form_submission("contact", "sub-retention")
        .await
        .unwrap());
    let after = repo.recent_webhook_deliveries(50).await.unwrap();
    assert!(!after
        .iter()
        .any(|d| d.subject.as_deref() == Some("sub-retention")));
    // The unrelated pending delivery is still there.
    assert!(after
        .iter()
        .any(|d| d.updated_at == 30 && d.status == "pending"));

    // Per-(webhook, subject) FIFO ordering, pre-send attempt persistence, and lease CAS.
    let first_id = repo
        .enqueue_webhook_delivery(&WebhookDelivery {
            attempts: 0,
            next_attempt_at: 100,
            ..delivery("pending", 100, Some("rec-order-1"))
        })
        .await
        .unwrap();
    let second_id = repo
        .enqueue_webhook_delivery(&WebhookDelivery {
            attempts: 0,
            next_attempt_at: 100,
            ..delivery("pending", 100, Some("rec-order-1"))
        })
        .await
        .unwrap();
    let other_subject_id = repo
        .enqueue_webhook_delivery(&WebhookDelivery {
            attempts: 0,
            next_attempt_at: 100,
            ..delivery("pending", 100, Some("rec-order-2"))
        })
        .await
        .unwrap();

    // `second_id` must stay gated behind `first_id`, while `other_subject_id` is eligible.
    let due_now = repo.due_webhook_deliveries(100, 50).await.unwrap();
    let due_ids: Vec<i64> = due_now.iter().map(|d| d.id).collect();
    assert!(due_ids.contains(&first_id));
    assert!(!due_ids.contains(&second_id));
    assert!(due_ids.contains(&other_subject_id));

    // Claiming persists `attempts = 1` before sending and moves `next_attempt_at` to lease.
    assert!(repo
        .claim_webhook_delivery(first_id, 100, 160)
        .await
        .unwrap());
    let claimed = repo
        .recent_webhook_deliveries(50)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.id == first_id)
        .unwrap();
    assert_eq!(claimed.attempts, 1);
    assert_eq!(claimed.next_attempt_at, 160);

    // Stale lease CAS completion must be rejected; matching lease succeeds and unlocks `second_id`.
    let mut done_first = claimed.clone();
    done_first.status = "delivered".into();
    done_first.updated_at = 105;
    assert!(!repo
        .complete_webhook_delivery(&done_first, 999)
        .await
        .unwrap());
    assert!(repo
        .complete_webhook_delivery(&done_first, 160)
        .await
        .unwrap());

    let due_after = repo.due_webhook_deliveries(100, 50).await.unwrap();
    assert!(
        due_after.iter().any(|d| d.id == second_id),
        "second delivery for rec-order-1 must unlock once first is delivered"
    );
}

pub(crate) async fn verify_outbox_commits_with_the_change(repo: &dyn Repository) {
    use crate::WebhookDelivery;
    use serde_json::json;
    let created = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Outbox"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let row = |webhook: &str| WebhookDelivery {
        subject: None,
        id: 0,
        webhook: webhook.into(),
        url: "http://127.0.0.1:9/hook".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: None,
        signature_v2: None,
        signed_at: None,
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: 0,
        created_at: 0,
        updated_at: 0,
    };
    // A stale expected revision is refused, and its delivery is not stored.
    assert!(!repo
        .publish_checked(
            &created.id,
            Some(created.revision + 1),
            Vec::new(),
            None,
            vec![row("stale")],
            false
        )
        .await
        .unwrap());
    assert!(repo
        .due_webhook_deliveries(i64::MAX, 10)
        .await
        .unwrap()
        .is_empty());
    // An applied publish stores its delivery with it.
    assert!(repo
        .publish_checked(
            &created.id,
            Some(created.revision),
            Vec::new(),
            None,
            vec![row("applied")],
            false
        )
        .await
        .unwrap());
    let due = repo.due_webhook_deliveries(i64::MAX, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].webhook, "applied");
}

pub(crate) async fn verify_migration_commits_all_or_none(repo: &dyn Repository) {
    use crate::{AppliedMigration, MigrationRewrite};
    use serde_json::json;
    let mut ids = Vec::new();
    for title in ["First", "Second"] {
        let created = repo
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": title}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        ids.push((created.id, created.revision));
    }
    let applied = AppliedMigration {
        id: "0001_retitle".into(),
        checksum: "abc".into(),
        applied_at: "1".into(),
    };
    let stale = vec![
        MigrationRewrite::Record {
            id: ids[0].0.clone(),
            expected_revision: ids[0].1,
            expected_published: None,
            draft: json!({"title": "Renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
        MigrationRewrite::Record {
            id: ids[1].0.clone(),
            expected_revision: ids[1].1 + 7,
            expected_published: None,
            draft: json!({"title": "Stale"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
    ];
    assert!(!repo.apply_migration(&applied, &stale, None).await.unwrap());
    assert_eq!(
        repo.read(&ids[0].0).await.unwrap().unwrap().data["title"],
        "First"
    );
    assert!(repo.list_applied_migrations().await.unwrap().is_empty());

    let current = vec![
        MigrationRewrite::Record {
            id: ids[0].0.clone(),
            expected_revision: ids[0].1,
            expected_published: None,
            draft: json!({"title": "Renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
        MigrationRewrite::Record {
            id: ids[1].0.clone(),
            expected_revision: ids[1].1,
            expected_published: None,
            draft: json!({"title": "Also renamed"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: Vec::new(),
            published_claims: Vec::new(),
        },
    ];
    assert!(repo
        .apply_migration(&applied, &current, None)
        .await
        .unwrap());
    assert_eq!(
        repo.read(&ids[0].0).await.unwrap().unwrap().data["title"],
        "Renamed"
    );
    assert_eq!(
        repo.read(&ids[1].0).await.unwrap().unwrap().data["title"],
        "Also renamed"
    );
    let recorded = repo.list_applied_migrations().await.unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].id, "0001_retitle");
}

/// Storage contract for former slugs (ADR 0105): only a published slug is remembered, a live
/// slug always wins, a renamed field takes its history along, and a purge removes it.
pub(crate) async fn verify_former_slugs(repo: &dyn Repository) {
    use serde_json::json;
    async fn page(repo: &dyn Repository) -> Record {
        repo.create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Page"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap()
    }
    fn claims(field: &str, value: &str, source: ClaimSource) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Record,
            field: field.into(),
            locale: String::new(),
            value: value.into(),
            source,
        }]
    }
    async fn claim(repo: &dyn Repository, id: &str, value: Option<&str>, source: ClaimSource) {
        let claims = value.map_or_default(|value| claims("slug", value, source));
        repo.replace_slug_claims(id, ClaimScope::Record, None, source, claims)
            .await
            .unwrap();
    }
    async fn history(repo: &dyn Repository) -> Vec<(String, String, String, Option<String>)> {
        repo.former_slugs(FormerSlugQuery::Type("pages"))
            .await
            .unwrap()
            .into_iter()
            .map(|former| (former.field, former.value, former.record_id, former.current))
            .collect()
    }
    let entry = |value: &str, id: &str, current: Option<&str>| {
        (
            "slug".to_owned(),
            value.to_owned(),
            id.to_owned(),
            current.map(str::to_owned),
        )
    };
    let first = page(repo).await.id;
    let second = page(repo).await.id;

    // Publishing the same slug again, or changing a draft, adds nothing.
    claim(repo, &first, Some("never-public"), ClaimSource::Draft).await;
    claim(repo, &first, Some("one"), ClaimSource::Draft).await;
    claim(repo, &first, Some("one"), ClaimSource::Published).await;
    claim(repo, &first, Some("one"), ClaimSource::Published).await;
    assert!(history(repo).await.is_empty());

    claim(repo, &first, Some("two"), ClaimSource::Published).await;
    claim(repo, &first, None, ClaimSource::Draft).await;
    assert_eq!(history(repo).await, [entry("one", &first, Some("two"))]);

    // Another record takes the slug over, then gives it up: it leads to the later owner.
    claim(repo, &second, Some("one"), ClaimSource::Published).await;
    assert!(history(repo).await.is_empty());
    claim(repo, &second, Some("three"), ClaimSource::Published).await;
    assert_eq!(history(repo).await, [entry("one", &second, Some("three"))]);

    // A withdrawn record keeps its entry without a present slug; its return clears the entry.
    claim(repo, &first, None, ClaimSource::Published).await;
    assert_eq!(
        history(repo).await,
        [
            entry("one", &second, Some("three")),
            entry("two", &first, None)
        ]
    );
    claim(repo, &first, Some("two"), ClaimSource::Published).await;
    claim(repo, &first, Some("four"), ClaimSource::Published).await;

    // Renaming the field moves the history, and the present slug does not become history.
    let published = repo.read(&first).await.unwrap().unwrap();
    assert!(repo
        .apply_migration(
            &AppliedMigration {
                id: "0001_rename_slug".into(),
                checksum: "abc".into(),
                applied_at: "1".into(),
            },
            &[
                MigrationRewrite::Record {
                    id: first.clone(),
                    expected_revision: published.revision,
                    expected_published: None,
                    draft: json!({"title": "Page", "address": "four"}),
                    published: None,
                    draft_references: Vec::new(),
                    published_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published_claims: claims("address", "four", ClaimSource::Published),
                },
                MigrationRewrite::RenameFormerSlugs {
                    record_type: "pages".into(),
                    from: "slug".into(),
                    to: "address".into(),
                },
            ],
            None,
        )
        .await
        .unwrap());
    let found = repo
        .former_slugs(FormerSlugQuery::Record(&first))
        .await
        .unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].field.as_str(), found[0].value.as_str()),
        ("address", "two")
    );
    assert_eq!(found[0].current.as_deref(), Some("four"));

    // Removal by a person is audited once, and only when there was something to remove.
    let audit = |id: &str| AuditEvent {
        id: id.into(),
        timestamp: "1".into(),
        actor_id: None,
        actor_username: "ada".into(),
        action: "remove_former_slug".into(),
        resource_type: "pages".into(),
        resource_id: first.clone(),
        details: json!({}),
    };
    assert!(repo
        .forget_former_slug(&found[0], &audit("a1"))
        .await
        .unwrap());
    assert!(!repo
        .forget_former_slug(&found[0], &audit("a2"))
        .await
        .unwrap());
    let removals = repo.list_audit_events(10, 0).await.unwrap();
    assert_eq!(
        removals
            .iter()
            .filter(|event| event.action == "remove_former_slug")
            .count(),
        1
    );

    // The trash hides the entry, and permanent deletion removes it.
    let lookup = FormerSlugQuery::Value {
        record_type: "pages",
        field: "address",
        value: "one",
    };
    assert_eq!(repo.former_slugs(lookup).await.unwrap().len(), 1);
    assert!(repo
        .trash_checked(&second, None, None, Vec::new())
        .await
        .unwrap());
    assert!(repo.former_slugs(lookup).await.unwrap().is_empty());
    assert!(repo.purge_trashed(&second).await.unwrap());
    let snapshot = repo.verify_store_snapshot().await.unwrap();
    assert!(
        snapshot.storage_integrity_errors.is_empty(),
        "{:?}",
        snapshot.storage_integrity_errors
    );
}

/// Storage contract for slug claims (ADR 0089): a write holding a claim another
/// record holds is refused, and trashing releases the claim.
pub(crate) async fn verify_slug_claims(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Record,
            field: "slug".into(),
            locale: String::new(),
            value: value.into(),
            source: ClaimSource::Draft,
        }]
    }
    fn draft(value: &str) -> CreateRecord {
        CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": value, "slug": value}),
            locale: None,
            base_id: None,
            created_by: None,
        }
    }
    let first = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .unwrap();
    let clash = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .expect_err("second record must not claim a held slug");
    assert!(matches!(clash, StorageError::SlugConflict(_)), "{clash}");

    assert!(repo
        .trash_checked(&first.id, None, None, Vec::new())
        .await
        .unwrap());
    let reused = repo
        .create_checked(
            &draft("taken"),
            Vec::new(),
            false,
            Some(claim("taken")),
            None,
        )
        .await
        .expect("trashing releases the slug");

    let restore = repo
        .restore_checked(&first.id, Vec::new(), false, Some(claim("taken")))
        .await
        .expect_err("restore must not revive a held slug");
    assert!(
        matches!(restore, StorageError::SlugConflict(_)),
        "{restore}"
    );

    // Writes without claims never touch the table.
    repo.update_checked_revision(
        &reused.id,
        &UpdateRecord {
            data: json!({"title": "moved", "slug": "moved"}),
        },
        Vec::new(),
        None,
        None,
        Some(claim("moved")),
    )
    .await
    .unwrap();
    repo.create_checked(
        &draft("taken"),
        Vec::new(),
        false,
        Some(claim("taken")),
        None,
    )
    .await
    .expect("the old value is released by the update");
}

/// Storage contract for translation slug claims (ADR 0089): a translation draft holds
/// its slug against other records in the same locale, publish and unpublish move the
/// published source, and trash keeps the draft claim.
pub(crate) async fn verify_translation_writes_refuse_trashed_records(repo: &dyn Repository) {
    use serde_json::json;
    let record = repo
        .create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &record.id,
        "pl",
        &json!({"title": "Tytul"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    assert!(repo
        .publish_translation(&record.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    assert!(repo
        .trash_checked(&record.id, None, None, Vec::new())
        .await
        .unwrap());

    // A write that was read before the trash is refused, and the trashed translation keeps its text.
    assert!(repo
        .upsert_translation(
            &record.id,
            "pl",
            &json!({"title": "Zmienione"}),
            Vec::new(),
            None
        )
        .await
        .is_err());
    assert!(!repo
        .unpublish_translation(&record.id, "pl", Vec::new())
        .await
        .unwrap());
    assert!(!repo.delete_translation(&record.id, "pl").await.unwrap());
    let kept = repo
        .get_translation(&record.id, "pl")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.data["title"], "Tytul");
}

/// Racing creates of one slug across two connections admit exactly one winner. Each connection
/// is a separate instance of the server sharing the database.
pub(crate) async fn verify_concurrent_slug_create(
    first: std::sync::Arc<dyn Repository>,
    second: std::sync::Arc<dyn Repository>,
) {
    use serde_json::json;
    let mut tasks = Vec::new();
    for attempt in 0..8 {
        let repo = if attempt % 2 == 0 {
            std::sync::Arc::clone(&first)
        } else {
            std::sync::Arc::clone(&second)
        };
        tasks.push(tokio::spawn(async move {
            repo.create_checked(
                &CreateRecord {
                    record_type: "pages".into(),
                    data: json!({"title": "Contested", "slug": "contested"}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                },
                Vec::new(),
                false,
                Some(vec![SlugClaim {
                    scope: ClaimScope::Record,
                    field: "slug".into(),
                    locale: String::new(),
                    value: "contested".into(),
                    source: ClaimSource::Draft,
                }]),
                None,
            )
            .await
            .map_err(|error| error.to_string())
        }));
    }
    let mut winners = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => winners += 1,
            Err(error) => assert!(error.contains("already in use"), "{error}"),
        }
    }
    assert_eq!(winners, 1, "exactly one racing create keeps the slug");
}

/// A login challenge does not survive deactivation, a password reset, or a consumed reset,
/// and an unused reset does not survive an administrator's password reset.
pub(crate) async fn verify_credential_changes_end_login_challenges(repo: &dyn Repository) {
    let user = User {
        id: "u-chal".into(),
        username: "challenger".into(),
        email: None,
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.create_user(&user).await.unwrap();

    // Deactivation, then reactivation before the challenge expires: the challenge stays dead.
    repo.create_login_challenge("chal-deactivated", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.update_user("u-chal", Role::Editor, false, "2")
        .await
        .unwrap();
    repo.update_user("u-chal", Role::Editor, true, "3")
        .await
        .unwrap();
    assert!(repo
        .get_login_challenge("chal-deactivated", 2)
        .await
        .unwrap()
        .is_none());

    // An administrator's reset ends a live challenge and cancels an unused reset link.
    repo.create_login_challenge("chal-reset", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "unused-reset".into(),
        user_id: "u-chal".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    repo.reset_user_password("u-chal", "new-hash", "4")
        .await
        .unwrap();
    assert!(repo
        .get_login_challenge("chal-reset", 2)
        .await
        .unwrap()
        .is_none());
    assert!(repo
        .consume_password_reset("unused-reset", 2, "x", "5")
        .await
        .unwrap()
        .is_none());

    // A consumed reset ends the challenges that were open for the account.
    repo.create_login_challenge("chal-consumed", "u-chal", 4_000_000_000)
        .await
        .unwrap();
    repo.create_password_reset(&PasswordReset {
        token_hash: "live-reset".into(),
        user_id: "u-chal".into(),
        expires_at: 4_000_000_000,
        created_at: 1,
    })
    .await
    .unwrap();
    assert_eq!(
        repo.consume_password_reset("live-reset", 2, "y", "6")
            .await
            .unwrap()
            .as_deref(),
        Some("u-chal")
    );
    assert!(repo
        .get_login_challenge("chal-consumed", 2)
        .await
        .unwrap()
        .is_none());
}

/// Unpublishing a record releases the slug it published, as expiry does.
pub(crate) async fn verify_unpublish_releases_published_slug(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(source: ClaimSource, value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Record,
            field: "slug".into(),
            locale: String::new(),
            value: value.into(),
            source,
        }]
    }
    fn draft(value: &str) -> CreateRecord {
        CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": value, "slug": value}),
            locale: None,
            base_id: None,
            created_by: None,
        }
    }
    let live = repo
        .create_checked(
            &draft("draft-only"),
            Vec::new(),
            false,
            Some(claim(ClaimSource::Draft, "draft-only")),
            None,
        )
        .await
        .unwrap();
    assert!(repo
        .publish_checked(
            &live.id,
            None,
            Vec::new(),
            Some(claim(ClaimSource::Published, "live")),
            Vec::new(),
            false,
        )
        .await
        .unwrap());
    let blocked = repo
        .create_checked(
            &draft("live"),
            Vec::new(),
            false,
            Some(claim(ClaimSource::Draft, "live")),
            None,
        )
        .await
        .expect_err("a published slug is held while the record is live");
    assert!(
        matches!(blocked, StorageError::SlugConflict(_)),
        "{blocked}"
    );

    assert!(repo.unpublish(&live.id).await.unwrap());
    repo.create_checked(
        &draft("live"),
        Vec::new(),
        false,
        Some(claim(ClaimSource::Draft, "live")),
        None,
    )
    .await
    .expect("unpublishing releases the published slug");
}

pub(crate) async fn verify_translation_slug_claims(repo: &dyn Repository) {
    use serde_json::json;
    fn claim(value: &str) -> Vec<SlugClaim> {
        vec![SlugClaim {
            scope: ClaimScope::Translation,
            field: "slug".into(),
            locale: "pl".into(),
            value: value.into(),
            source: ClaimSource::Draft,
        }]
    }
    async fn page(repo: &dyn Repository) -> Record {
        repo.create(&CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap()
    }
    let a = page(repo).await;
    let b = page(repo).await;
    repo.upsert_translation(
        &a.id,
        "pl",
        &json!({"slug": "x"}),
        Vec::new(),
        Some(claim("x")),
    )
    .await
    .unwrap();
    let clash = repo
        .upsert_translation(
            &b.id,
            "pl",
            &json!({"slug": "x"}),
            Vec::new(),
            Some(claim("x")),
        )
        .await
        .expect_err("same locale slug is held");
    assert!(matches!(clash, StorageError::SlugConflict(_)), "{clash}");

    // Publishing and unpublishing leave the draft claim in place.
    assert!(repo
        .publish_translation(&a.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap());
    assert!(repo
        .unpublish_translation(&a.id, "pl", Vec::new())
        .await
        .unwrap());
    assert!(repo
        .upsert_translation(
            &b.id,
            "pl",
            &json!({"slug": "x"}),
            Vec::new(),
            Some(claim("x"))
        )
        .await
        .is_err());

    // Moving the draft to another slug releases the old one.
    repo.upsert_translation(
        &a.id,
        "pl",
        &json!({"slug": "y"}),
        Vec::new(),
        Some(claim("y")),
    )
    .await
    .unwrap();
    repo.upsert_translation(
        &b.id,
        "pl",
        &json!({"slug": "x"}),
        Vec::new(),
        Some(claim("x")),
    )
    .await
    .expect("old slug released");

    // Trashing keeps the translation draft, so its slug stays held.
    assert!(repo
        .trash_checked(&a.id, None, None, Vec::new())
        .await
        .unwrap());
    let c = page(repo).await;
    let held = repo
        .upsert_translation(
            &c.id,
            "pl",
            &json!({"slug": "y"}),
            Vec::new(),
            Some(claim("y")),
        )
        .await
        .expect_err("trashed record keeps its translation slug");
    assert!(matches!(held, StorageError::SlugConflict(_)), "{held}");

    // A trashed record's translation is not deleted, so its slug stays held.
    assert!(!repo.delete_translation(&a.id, "pl").await.unwrap());
    assert!(repo
        .upsert_translation(
            &c.id,
            "pl",
            &json!({"slug": "y"}),
            Vec::new(),
            Some(claim("y")),
        )
        .await
        .is_err());

    // Restoring the record and deleting the translation releases it.
    assert!(repo
        .restore_checked(&a.id, Vec::new(), false, None)
        .await
        .unwrap());
    assert!(repo.delete_translation(&a.id, "pl").await.unwrap());
    repo.upsert_translation(
        &c.id,
        "pl",
        &json!({"slug": "y"}),
        Vec::new(),
        Some(claim("y")),
    )
    .await
    .expect("deleted translation releases its slug");
}

pub(crate) async fn verify_inspection_queries(repo: &dyn Repository) {
    use serde_json::json;

    let article = repo
        .create_checked(
            &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Hello", "slug": "hello"}),
                locale: None,
                base_id: None,
                created_by: None,
            },
            Vec::new(),
            false,
            Some(vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "hello".into(),
                source: ClaimSource::Draft,
            }]),
            None,
        )
        .await
        .unwrap();
    let trashed = repo
        .create(&CreateRecord {
            record_type: "obsolete".into(),
            data: json!({"title": "Gone"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    assert!(repo
        .trash_checked(&trashed.id, None, None, Vec::new())
        .await
        .unwrap());
    repo.upsert_search_document(
        &article.id,
        "articles",
        SearchScope::Draft,
        "",
        "Hello",
        "Body text",
    )
    .await
    .unwrap();

    let types = repo.list_record_types().await.unwrap();
    assert_eq!(types, vec!["articles".to_string()]);

    let claims = repo.list_slug_claims().await.unwrap();
    assert_eq!(
        claims,
        vec![StoredSlugClaim {
            record_type: "articles".into(),
            scope: ClaimScope::Record,
            locale: String::new(),
            field: "slug".into(),
            value: "hello".into(),
            source: ClaimSource::Draft,
            record_id: article.id.clone(),
        }]
    );

    let search_entries = repo.list_search_index_entries().await.unwrap();
    assert_eq!(
        search_entries,
        vec![StoredSearchEntry {
            record_id: article.id.clone(),
            record_type: "articles".into(),
            scope: SearchScope::Draft,
            locale: String::new(),
            title: "Hello".into(),
            body: "Body text".into(),
        }]
    );

    // Single-snapshot verification read must report matching state with zero anomalies.
    let snapshot = repo.verify_store_snapshot().await.unwrap();
    assert_eq!(snapshot.record_types, vec!["articles".to_string()]);
    assert_eq!(snapshot.live_records.len(), 1);
    assert_eq!(snapshot.live_records[0].id, article.id);
    assert_eq!(snapshot.trashed_records.len(), 1);
    assert_eq!(snapshot.trashed_records[0].record.id, trashed.id);
    assert_eq!(snapshot.slug_claims, claims);
    assert_eq!(snapshot.search_entries, search_entries);
    assert!(
        snapshot.published_missing_revision_ids.is_empty(),
        "unexpected missing published revisions: {:?}",
        snapshot.published_missing_revision_ids
    );
    assert!(
        snapshot.slug_claim_owner_anomalies.is_empty(),
        "unexpected slug_claim_owner anomalies: {:?}",
        snapshot.slug_claim_owner_anomalies
    );
    assert!(
        snapshot.storage_integrity_errors.is_empty(),
        "unexpected storage integrity errors: {:?}",
        snapshot.storage_integrity_errors
    );
}

pub(crate) async fn verify_migration_lock_and_single_bump(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Lock exclusivity, expiry takeover, and owner-checked release.
    assert!(repo
        .acquire_migration_lock("runner-a", 200, 100)
        .await
        .unwrap());
    assert!(!repo
        .acquire_migration_lock("runner-b", 250, 150)
        .await
        .unwrap());
    // Wrong owner cannot renew or release runner-a's lock; owning runner can renew.
    assert!(!repo
        .renew_migration_lock("runner-b", 300, 150)
        .await
        .unwrap());
    assert!(repo
        .renew_migration_lock("runner-a", 250, 150)
        .await
        .unwrap());
    // Renewal after expiry is refused even for runner-a.
    assert!(!repo
        .renew_migration_lock("runner-a", 400, 250)
        .await
        .unwrap());
    repo.release_migration_lock("runner-b").await.unwrap();
    assert!(!repo
        .acquire_migration_lock("runner-b", 260, 150)
        .await
        .unwrap());
    // Expired lock can be taken over by runner-b.
    assert!(repo
        .acquire_migration_lock("runner-b", 300, 250)
        .await
        .unwrap());
    // runner-a releasing must not drop runner-b's lease.
    repo.release_migration_lock("runner-a").await.unwrap();
    assert!(!repo
        .acquire_migration_lock("runner-c", 400, 250)
        .await
        .unwrap());
    repo.release_migration_lock("runner-b").await.unwrap();
    assert!(repo
        .acquire_migration_lock("runner-c", 400, 250)
        .await
        .unwrap());
    repo.release_migration_lock("runner-c").await.unwrap();

    // 2. One record + 2 translations rewritten together bump revision by exactly +1
    //    and update slug_claims atomically.
    let base = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Old", "slug": "old-en"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let pl = repo
        .upsert_translation(
            &base.id,
            "pl",
            &json!({"slug": "stary-pl"}),
            Vec::new(),
            None,
        )
        .await
        .unwrap();
    let de = repo
        .upsert_translation(&base.id, "de", &json!({"slug": "alt-de"}), Vec::new(), None)
        .await
        .unwrap();
    let rev_before = repo.read(&base.id).await.unwrap().unwrap().revision;

    let applied = AppliedMigration {
        id: "0002_single_bump".into(),
        checksum: "sum".into(),
        applied_at: "100".into(),
    };
    let rewrites = vec![
        MigrationRewrite::Record {
            id: base.id.clone(),
            expected_revision: rev_before,
            expected_published: None,
            draft: json!({"title": "New", "slug": "new-en"}),
            published: None,
            draft_references: Vec::new(),
            published_references: Vec::new(),
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "new-en".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
        MigrationRewrite::Translation {
            record_id: base.id.clone(),
            locale: "pl".into(),
            expected_revision: pl.revision,
            expected_published: None,
            draft: json!({"slug": "nowy-pl"}),
            published: None,
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Translation,
                field: "slug".into(),
                locale: "pl".into(),
                value: "nowy-pl".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
        MigrationRewrite::Translation {
            record_id: base.id.clone(),
            locale: "de".into(),
            expected_revision: de.revision,
            expected_published: None,
            draft: json!({"slug": "neu-de"}),
            published: None,
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Translation,
                field: "slug".into(),
                locale: "de".into(),
                value: "neu-de".into(),
                source: ClaimSource::Draft,
            }],
            published_claims: Vec::new(),
        },
    ];
    // Transactional fencing: if runner-b holds the lock, runner-a's fenced apply_migration
    // fails with StorageError::MigrationLockLost and rolls back every rewrite and claim.
    assert!(repo
        .acquire_migration_lock("runner-b", 500, 300)
        .await
        .unwrap());
    let fenced_err = repo
        .apply_migration(&applied, &rewrites, Some("runner-a"))
        .await;
    assert!(
        matches!(fenced_err, Err(crate::StorageError::MigrationLockLost(ref owner)) if owner == "runner-a"),
        "superseded migrator must fail with MigrationLockLost, got {fenced_err:?}"
    );
    assert_eq!(
        repo.read(&base.id).await.unwrap().unwrap().revision,
        rev_before,
        "fenced migration must roll back record rewrites"
    );
    assert!(
        repo.list_applied_migrations().await.unwrap().is_empty(),
        "fenced migration must not record schema_migrations"
    );

    // Current lock owner succeeds cleanly.
    assert!(repo
        .apply_migration(&applied, &rewrites, Some("runner-b"))
        .await
        .unwrap());
    repo.release_migration_lock("runner-b").await.unwrap();
    let rev_after = repo.read(&base.id).await.unwrap().unwrap().revision;
    assert_eq!(
        rev_after,
        rev_before + 1,
        "base + 2 translations must bump revision exactly once"
    );
    let claims = repo.list_slug_claims().await.unwrap();
    assert_eq!(
        claims.len(),
        3,
        "expected 3 updated slug claims: {claims:?}"
    );
}

pub(crate) async fn verify_roles_bundle_atomicity_and_snapshot(repo: &dyn Repository) {
    let custom_role = |slug: &str, name: &str| RoleDefinition {
        slug: slug.into(),
        name: name.into(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    let perm = |role_slug: &str, record_type: &str| RolePermission {
        role_slug: role_slug.into(),
        record_type: record_type.into(),
        create_scope: AccessScope::All,
        read_scope: AccessScope::All,
        update_scope: AccessScope::Own,
        delete_scope: AccessScope::None,
        publish_scope: AccessScope::None,
        approve_scope: AccessScope::None,
        request_review_scope: AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    };

    // 1. Failure on the last permission (unknown role slug) rolls back the entire bundle.
    let bad = repo
        .apply_roles_bundle(
            &[custom_role("writer", "Writer")],
            &[perm("writer", "articles"), perm("ghost_role", "articles")],
            &[],
            &[],
        )
        .await;
    assert!(bad.is_err(), "unknown role permission must fail the bundle");
    assert!(
        repo.get_role("writer").await.unwrap().is_none(),
        "rolled-back bundle must not leave 'writer' behind"
    );

    // 2. Attempting to overwrite a system role ('editor') rolls back the entire bundle.
    let sys_attempt = repo
        .apply_roles_bundle(
            &[
                custom_role("writer", "Writer"),
                custom_role("editor", "Hijacked Editor"),
            ],
            &[],
            &[],
            &[],
        )
        .await;
    assert!(
        sys_attempt.is_err(),
        "mutating built-in system role must fail"
    );
    assert!(repo.get_role("writer").await.unwrap().is_none());

    // 3. Valid bundle commits atomically, and snapshot export reads roles + permissions together.
    repo.apply_roles_bundle(
        &[custom_role("writer", "Writer"), custom_role("old", "Old")],
        &[
            perm("writer", "articles"),
            perm("writer", "pages"),
            perm("old", "articles"),
        ],
        &[],
        &[],
    )
    .await
    .unwrap();

    let snap = repo.export_roles_snapshot().await.unwrap();
    let writer_snap = snap.iter().find(|(r, _)| r.slug == "writer").unwrap();
    assert_eq!(writer_snap.1.len(), 2);

    // 4. Prune revokes omitted permissions and omitted custom roles in one transaction.
    repo.apply_roles_bundle(
        &[custom_role("writer", "Writer Updated")],
        &[perm("writer", "articles")],
        &[("writer".into(), "pages".into())],
        &["old".into()],
    )
    .await
    .unwrap();
    assert!(repo.get_role("old").await.unwrap().is_none());
    let writer_perms = repo.list_role_permissions("writer").await.unwrap();
    assert_eq!(writer_perms.len(), 1);
    assert_eq!(writer_perms[0].record_type, "articles");
}

pub(crate) async fn verify_content_bundle_atomicity(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Failure on the last item (dangling relation target) rolls back the entire bundle.
    let bad_bundle = vec![
        ImportBundleRecord {
            id: "rec-ok".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "First", "slug": "first"}),
            draft_references: Vec::new(),
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "first".into(),
                source: ClaimSource::Draft,
            }],
            published: true,
            published_data: None,
            published_references: Vec::new(),
            published_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "first".into(),
                source: ClaimSource::Published,
            }],
            translations: Vec::new(),
            singleton: false,
            hierarchy_field: None,
        },
        ImportBundleRecord {
            id: "rec-bad".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "Second", "author": "missing-author"}),
            draft_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "missing-author".into(),
                filter: serde_json::Map::new(),
            }],
            draft_claims: Vec::new(),
            published: false,
            published_data: None,
            published_references: Vec::new(),
            published_claims: Vec::new(),
            translations: Vec::new(),
            singleton: false,
            hierarchy_field: None,
        },
    ];
    let err = repo.apply_content_bundle(&bad_bundle, &[]).await;
    assert!(
        err.is_err(),
        "broken relation on last item must fail bundle"
    );
    assert!(
        repo.read("rec-ok").await.unwrap().is_none(),
        "first item must be rolled back when last item fails"
    );
    assert!(repo.list_slug_claims().await.unwrap().is_empty());

    // 2. Valid bundle with forward relation + translation + draft/published split commits atomically.
    let good_bundle = vec![
        ImportBundleRecord {
            id: "article-1".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "Draft title", "slug": "draft-slug", "author": "author-1"}),
            draft_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "author-1".into(),
                filter: serde_json::Map::new(),
            }],
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "draft-slug".into(),
                source: ClaimSource::Draft,
            }],
            published: true,
            published_data: Some(
                json!({"title": "Live title", "slug": "live-slug", "author": "author-1"}),
            ),
            published_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "author-1".into(),
                filter: serde_json::Map::new(),
            }],
            published_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "live-slug".into(),
                source: ClaimSource::Published,
            }],
            translations: vec![ImportBundleTranslation {
                locale: "pl".into(),
                draft_data: json!({"title": "Szkic", "slug": "szkic"}),
                draft_claims: vec![SlugClaim {
                    scope: ClaimScope::Translation,
                    field: "slug".into(),
                    locale: "pl".into(),
                    value: "szkic".into(),
                    source: ClaimSource::Draft,
                }],
                published: true,
                published_data: None,
                published_claims: vec![SlugClaim {
                    scope: ClaimScope::Translation,
                    field: "slug".into(),
                    locale: "pl".into(),
                    value: "szkic".into(),
                    source: ClaimSource::Published,
                }],
            }],
            singleton: false,
            hierarchy_field: None,
        },
        ImportBundleRecord {
            id: "author-1".into(),
            record_type: "authors".into(),
            locale: None,
            draft_data: json!({"name": "Ada"}),
            draft_references: Vec::new(),
            draft_claims: Vec::new(),
            published: true,
            published_data: None,
            published_references: Vec::new(),
            published_claims: Vec::new(),
            translations: Vec::new(),
            singleton: false,
            hierarchy_field: None,
        },
    ];
    let outcome = repo.apply_content_bundle(&good_bundle, &[]).await.unwrap();
    assert_eq!(outcome.records_written, 2);
    assert_eq!(outcome.records_published, 2);
    assert_eq!(outcome.translations_written, 1);

    let draft = repo.read("article-1").await.unwrap().unwrap();
    let live = repo.read_published("article-1").await.unwrap().unwrap();
    assert_eq!(draft.data["title"], "Draft title");
    assert_eq!(live.data["title"], "Live title");
    let tr = repo
        .get_translation("article-1", "pl")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tr.data["title"], "Szkic");
    assert!(tr.published_data.is_some());

    // 3. Updating a scheduled record via apply_content_bundle clears pending schedules so
    //    an old scheduled revision or unpublish_at cannot revert promoted content later.
    let pub_state = repo
        .publication(&["article-1".into()])
        .await
        .unwrap()
        .remove("article-1")
        .unwrap();
    assert!(repo
        .change_schedule(
            "article-1",
            ScheduleChange {
                version: pub_state.schedule.version,
                revision: pub_state.draft_revision,
                publish_at: Some(100),
                unpublish_at: Some(200),
            },
            Vec::new(),
        )
        .await
        .unwrap());
    assert!(!repo.due_publications(150, 10).await.unwrap().is_empty());
    repo.apply_content_bundle(
        &[ImportBundleRecord {
            id: "article-1".into(),
            record_type: "articles".into(),
            locale: None,
            draft_data: json!({"title": "Promoted v2", "slug": "draft-slug", "author": "author-1"}),
            draft_references: vec![RelationReference {
                path: "author".into(),
                target_type: "authors".into(),
                target_id: "author-1".into(),
                filter: serde_json::Map::new(),
            }],
            draft_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "draft-slug".into(),
                source: ClaimSource::Draft,
            }],
            published: true,
            published_data: None,
            published_references: Vec::new(),
            published_claims: vec![SlugClaim {
                scope: ClaimScope::Record,
                field: "slug".into(),
                locale: String::new(),
                value: "draft-slug".into(),
                source: ClaimSource::Published,
            }],
            translations: Vec::new(),
            singleton: false,
            hierarchy_field: None,
        }],
        &[],
    )
    .await
    .unwrap();
    assert!(
        repo.due_publications(300, 10).await.unwrap().is_empty(),
        "apply_content_bundle must clear stale schedules on updated records"
    );
    let bundle_audits = repo.list_audit_events(20, 0).await.unwrap();
    assert!(
        bundle_audits
            .iter()
            .any(|e| e.action == "content.import" && e.actor_username == "cli"),
        "apply_content_bundle must record a transactional content.import audit row: {bundle_audits:?}"
    );

    // 4. Importing a hierarchical taxonomy cycle fails with HierarchyCycle and rolls back.
    let cycle_err = repo
        .apply_content_bundle(
            &[
                ImportBundleRecord {
                    id: "cat-a".into(),
                    record_type: "categories".into(),
                    locale: None,
                    draft_data: json!({"title": "A", "parent": "cat-b"}),
                    draft_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published: true,
                    published_data: None,
                    published_references: Vec::new(),
                    published_claims: Vec::new(),
                    translations: Vec::new(),
                    singleton: false,
                    hierarchy_field: Some("parent".into()),
                },
                ImportBundleRecord {
                    id: "cat-b".into(),
                    record_type: "categories".into(),
                    locale: None,
                    draft_data: json!({"title": "B", "parent": "cat-a"}),
                    draft_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published: true,
                    published_data: None,
                    published_references: Vec::new(),
                    published_claims: Vec::new(),
                    translations: Vec::new(),
                    singleton: false,
                    hierarchy_field: Some("parent".into()),
                },
            ],
            &[],
        )
        .await;
    assert!(
        matches!(cycle_err, Err(crate::StorageError::HierarchyCycle(_))),
        "hierarchical taxonomy cycle in bundle must fail with HierarchyCycle, got {cycle_err:?}"
    );
    assert!(repo.read("cat-a").await.unwrap().is_none());
    assert!(repo.read("cat-b").await.unwrap().is_none());
}

pub(crate) async fn verify_audit_commits_with_mutation(repo: &dyn Repository) {
    use serde_json::json;
    let make_event = |id: &str, action: &str, resource_id: &str, details: Value| AuditEvent {
        id: id.to_string(),
        timestamp: "1700000000".to_string(),
        actor_id: Some("user-1".to_string()),
        actor_username: "editor".to_string(),
        action: action.to_string(),
        resource_type: "articles".to_string(),
        resource_id: resource_id.to_string(),
        details,
    };

    // Pre-insert a sentinel audit event so reusing its ID triggers a PRIMARY KEY failure
    // inside the mutation transaction.
    let sentinel_id = "audit-sentinel-collision";
    repo.append_audit_event(&make_event(
        sentinel_id,
        "sentinel",
        "sentinel-resource",
        json!({}),
    ))
    .await
    .unwrap();

    // 1. Create: audit failure rolls back record creation.
    let create_fail = repo
        .create_record(CreateRecordCommand {
            record: &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Should roll back"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            references: Vec::new(),
            singleton: false,
            claims: None,
            fixed_id: Some("rolled-back-create".into()),
            audit: Some(&make_event(
                sentinel_id,
                "create",
                "",
                json!({"revision": 1}),
            )),
            idempotency: None,
        })
        .await;
    assert!(
        create_fail.is_err(),
        "audit insert failure must fail create_record"
    );
    assert!(
        repo.read("rolled-back-create").await.unwrap().is_none(),
        "failed audit insert must roll back the created record"
    );

    // 1b. Create: happy path commits record and populates empty resource_id.
    let created = repo
        .create_record(CreateRecordCommand {
            record: &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Audited create"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            references: Vec::new(),
            singleton: false,
            claims: None,
            fixed_id: None,
            audit: Some(&make_event(
                "audit-create-ok",
                "create",
                "",
                json!({"revision": 1}),
            )),
            idempotency: None,
        })
        .await
        .unwrap();
    let events = repo.list_audit_events(50, 0).await.unwrap();
    let create_audit = events
        .iter()
        .find(|e| e.id == "audit-create-ok")
        .expect("create audit event must commit with the record");
    assert_eq!(create_audit.resource_id, created.id);

    // 2. Update: audit failure rolls back the update and revision bump.
    let update_fail = repo
        .update_record(UpdateRecordCommand {
            id: &created.id,
            record: &UpdateRecord {
                data: json!({"title": "Should not persist"}),
            },
            references: Vec::new(),
            parent: None,
            expected_revision: Some(1),
            claims: None,
            audit: Some(&make_event(
                sentinel_id,
                "update",
                &created.id,
                json!({"revision": null}),
            )),
        })
        .await;
    assert!(
        update_fail.is_err(),
        "audit insert failure must fail update_record"
    );
    let after_failed_update = repo.read(&created.id).await.unwrap().unwrap();
    assert_eq!(after_failed_update.revision, 1);
    assert_eq!(after_failed_update.data["title"], "Audited create");

    // 2b. Update: happy path fills null revision with the new revision number.
    let updated = repo
        .update_record(UpdateRecordCommand {
            id: &created.id,
            record: &UpdateRecord {
                data: json!({"title": "Audited update"}),
            },
            references: Vec::new(),
            parent: None,
            expected_revision: Some(1),
            claims: None,
            audit: Some(&make_event(
                "audit-update-ok",
                "update",
                &created.id,
                json!({"revision": null}),
            )),
        })
        .await
        .unwrap();
    assert_eq!(updated.revision, 2);
    let events = repo.list_audit_events(50, 0).await.unwrap();
    let update_audit = events
        .iter()
        .find(|e| e.id == "audit-update-ok")
        .expect("update audit event must commit with the revision");
    assert_eq!(update_audit.details["revision"], 2);

    // 3. Publish: audit failure rolls back publication.
    let publish_fail = repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(2),
            references: Vec::new(),
            claims: None,
            outbox: Vec::new(),
            require_approval: false,
            audit: Some(&make_event(
                sentinel_id,
                "publish",
                &created.id,
                json!({"revision": 2}),
            )),
            idempotency: None,
        })
        .await;
    assert!(
        publish_fail.is_err(),
        "audit insert failure must fail publish_record"
    );
    assert!(
        repo.read_published(&created.id).await.unwrap().is_none(),
        "failed audit insert must roll back publication"
    );

    // 3b. Publish: happy path commits publication and audit row.
    assert!(repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(2),
            references: Vec::new(),
            claims: None,
            outbox: Vec::new(),
            require_approval: false,
            audit: Some(&make_event(
                "audit-publish-ok",
                "publish",
                &created.id,
                json!({"revision": 2}),
            )),
            idempotency: None,
        })
        .await
        .unwrap());
    assert!(repo.read_published(&created.id).await.unwrap().is_some());

    // 4. Unpublish: audit failure leaves the record published.
    let unpublish_fail = repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            Some(&make_event(
                sentinel_id,
                "unpublish",
                &created.id,
                json!({}),
            )),
            None,
        )
        .await;
    assert!(
        unpublish_fail.is_err(),
        "audit insert failure must fail unpublish_with_outbox_audited"
    );
    assert!(
        repo.read_published(&created.id).await.unwrap().is_some(),
        "failed audit insert must roll back unpublish"
    );

    // 4b. Unpublish: happy path commits unpublish and audit row.
    assert!(repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            Some(&make_event(
                "audit-unpublish-ok",
                "unpublish",
                &created.id,
                json!({}),
            )),
            None,
        )
        .await
        .unwrap());
    assert!(repo.read_published(&created.id).await.unwrap().is_none());

    // 5. Trash: audit failure leaves the record active.
    let trash_fail = repo
        .trash_checked_audited(
            &created.id,
            Some("user-1"),
            None,
            Vec::new(),
            Some(&make_event(sentinel_id, "delete", &created.id, json!({}))),
        )
        .await;
    assert!(
        trash_fail.is_err(),
        "audit insert failure must fail trash_checked_audited"
    );
    assert!(
        repo.read(&created.id).await.unwrap().is_some(),
        "failed audit insert must roll back trash"
    );

    // 5b. Trash: happy path moves record to trash and commits audit row.
    assert!(repo
        .trash_checked_audited(
            &created.id,
            Some("user-1"),
            None,
            Vec::new(),
            Some(&make_event(
                "audit-trash-ok",
                "delete",
                &created.id,
                json!({}),
            )),
        )
        .await
        .unwrap());
    assert!(repo.read(&created.id).await.unwrap().is_none());
    let events = repo.list_audit_events(50, 0).await.unwrap();
    for expected_id in [
        "audit-create-ok",
        "audit-update-ok",
        "audit-publish-ok",
        "audit-unpublish-ok",
        "audit-trash-ok",
    ] {
        assert!(
            events.iter().any(|e| e.id == expected_id),
            "expected audit event {expected_id} to be persisted"
        );
    }
}

pub(crate) async fn verify_idempotency_keys_and_publish_idempotency(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Idempotency key store/lookup (first writer wins on duplicate scope_key).
    let scope_key = "actor-1:POST:/api/v1/content/articles:key-abc";
    assert!(repo.get_idempotency_key(scope_key).await.unwrap().is_none());
    let first = IdempotencyRecord {
        scope_key: scope_key.to_string(),
        request_hash: "sha256:aaa".to_string(),
        status_code: 201,
        response_body: r#"{"id":"rec-1"}"#.to_string(),
        created_at: "1700000000".to_string(),
        claim_token: "tok-1".to_string(),
    };
    repo.store_idempotency_key(&first).await.unwrap();
    let second = IdempotencyRecord {
        scope_key: scope_key.to_string(),
        request_hash: "sha256:bbb".to_string(),
        status_code: 201,
        response_body: r#"{"id":"rec-2"}"#.to_string(),
        created_at: "1700000001".to_string(),
        claim_token: "tok-2".to_string(),
    };
    repo.store_idempotency_key(&second).await.unwrap();
    let loaded = repo
        .get_idempotency_key(scope_key)
        .await
        .unwrap()
        .expect("stored idempotency key");
    assert_eq!(
        loaded, first,
        "first writer must win on duplicate scope_key"
    );

    // 2. Publishing an already-published revision is idempotent: one webhook, one audit row.
    let created = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Idempotent Publish"}),
            locale: None,
            base_id: None,
            created_by: Some("user-1".into()),
        })
        .await
        .unwrap();
    let delivery = WebhookDelivery {
        id: 0,
        webhook: "rebuild".into(),
        url: "https://example.invalid/hook".into(),
        event: "record.published".into(),
        body: "{}".into(),
        signature: Some("sig".into()),
        signature_v2: Some("sig2".into()),
        signed_at: Some(1_700_000_000),
        status: "pending".into(),
        attempts: 0,
        last_error: None,
        next_attempt_at: 1_700_000_000,
        created_at: 1_700_000_000,
        updated_at: 1_700_000_000,
        subject: Some(created.id.clone()),
    };
    let audit1 = AuditEvent {
        id: "idem-pub-audit-1".into(),
        timestamp: "1700000000".into(),
        actor_id: Some("user-1".into()),
        actor_username: "editor".into(),
        action: "publish".into(),
        resource_type: "articles".into(),
        resource_id: created.id.clone(),
        details: json!({"revision": 1}),
    };
    let audit2 = AuditEvent {
        id: "idem-pub-audit-2".into(),
        ..audit1.clone()
    };

    assert!(repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(1),
            references: Vec::new(),
            claims: None,
            outbox: vec![delivery.clone()],
            require_approval: false,
            audit: Some(&audit1),
            idempotency: None,
        })
        .await
        .unwrap());
    // Second publish of the exact same live revision succeeds without duplicating side effects.
    assert!(repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(1),
            references: Vec::new(),
            claims: None,
            outbox: vec![delivery],
            require_approval: false,
            audit: Some(&audit2),
            idempotency: None,
        })
        .await
        .unwrap());

    let deliveries: Vec<_> = repo
        .recent_webhook_deliveries(20)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.subject.as_deref() == Some(created.id.as_str()))
        .collect();
    assert_eq!(
        deliveries.len(),
        1,
        "double publish of the same revision must enqueue only one webhook"
    );
    let audits = repo.list_audit_events(50, 0).await.unwrap();
    assert!(audits.iter().any(|e| e.id == "idem-pub-audit-1"));
    assert!(
        !audits.iter().any(|e| e.id == "idem-pub-audit-2"),
        "double publish of the same revision must write only one audit row"
    );
}

pub(crate) async fn verify_atomic_idempotency_and_concurrency(repo: &dyn Repository) {
    use serde_json::json;

    let scope = "actor-atomic:POST:/api/v1/content/articles:key-race";
    let hash_a = "sha256:aaaa";
    let hash_b = "sha256:bbbb";
    let now = 1_700_000_100;

    // 1. Concurrent claims on the same scope_key admit exactly one Acquired and InProgress for others.
    let (c1, c2, c3) = tokio::join!(
        repo.claim_idempotency_key(scope, hash_a, now),
        repo.claim_idempotency_key(scope, hash_a, now),
        repo.claim_idempotency_key(scope, hash_a, now),
    );
    let results = [c1.unwrap(), c2.unwrap(), c3.unwrap()];
    let acquired_tokens: Vec<String> = results
        .iter()
        .filter_map(|c| match c {
            IdempotencyClaim::Acquired { claim_token } => Some(claim_token.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        acquired_tokens.len(),
        1,
        "exactly one concurrent caller must acquire the idempotency slot"
    );
    let token_0 = acquired_tokens[0].clone();
    assert!(!token_0.is_empty());
    assert_eq!(
        results
            .iter()
            .filter(|c| matches!(c, IdempotencyClaim::InProgress))
            .count(),
        2,
        "competing callers with the same hash must see InProgress"
    );

    // 2. Different request hash on an in-progress key reports Conflict.
    assert_eq!(
        repo.claim_idempotency_key(scope, hash_b, now)
            .await
            .unwrap(),
        IdempotencyClaim::Conflict
    );

    // 3. Releasing with a wrong token is a no-op; releasing with the owning token frees the slot.
    repo.release_idempotency_key(scope, "wrong-token")
        .await
        .unwrap();
    assert_eq!(
        repo.claim_idempotency_key(scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::InProgress,
        "wrong claim_token must not release another owner's in-progress slot"
    );
    repo.release_idempotency_key(scope, &token_0).await.unwrap();
    let token_stale = match repo
        .claim_idempotency_key(scope, hash_a, now)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired after release, got {other:?}"),
    };

    // 4. Stale in-progress claims past TTL are reclaimed with a fresh fencing token, and
    // the superseded worker is fenced out with StorageError::IdempotencyFenced + full rollback!
    let token_winner = match repo
        .claim_idempotency_key(scope, hash_a, now + IDEMPOTENCY_IN_PROGRESS_TTL_SECS + 1)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired after TTL expiry, got {other:?}"),
    };
    assert_ne!(token_stale, token_winner);

    let count_before_fenced = repo.list("articles", 100, 0).await.unwrap().len();
    let stale_attempt = repo
        .create_record(CreateRecordCommand {
            record: &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Stale Worker Must Roll Back"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            references: Vec::new(),
            singleton: false,
            claims: None,
            fixed_id: None,
            audit: None,
            idempotency: Some(&IdempotencyComplete {
                scope_key: scope.to_string(),
                claim_token: token_stale.clone(),
                status_code: 201,
                response_body: String::new(),
                pending_publish: false,
            }),
        })
        .await;
    assert!(
        matches!(stale_attempt, Err(crate::StorageError::IdempotencyFenced)),
        "superseded worker must fail with StorageError::IdempotencyFenced, got {stale_attempt:?}"
    );
    assert_eq!(
        repo.list("articles", 100, 0).await.unwrap().len(),
        count_before_fenced,
        "fenced worker transaction must roll back its record insert"
    );
    // Stale worker releasing its expired token must NOT delete the winner's slot.
    repo.release_idempotency_key(scope, &token_stale)
        .await
        .unwrap();

    // 5. Winning worker completes atomically inside create_record (including pending_publish flag).
    let create_complete = IdempotencyComplete {
        scope_key: scope.to_string(),
        claim_token: token_winner.clone(),
        status_code: 201,
        response_body: String::new(),
        pending_publish: true,
    };
    let created = repo
        .create_record(CreateRecordCommand {
            record: &CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": "Atomic Idempotent Create"}),
                locale: None,
                base_id: None,
                created_by: Some("user-1".into()),
            },
            references: Vec::new(),
            singleton: false,
            claims: None,
            fixed_id: None,
            audit: None,
            idempotency: Some(&create_complete),
        })
        .await
        .unwrap();

    // Release must never delete a completed idempotency record.
    repo.release_idempotency_key(scope, &token_winner)
        .await
        .unwrap();
    let replay = repo
        .claim_idempotency_key(scope, hash_a, now + 200)
        .await
        .unwrap();
    match replay {
        IdempotencyClaim::Replay(rec) => {
            assert_eq!(rec.status_code, 201);
            assert_eq!(rec.claim_token, token_winner);
            let parsed: Value = serde_json::from_str(&rec.response_body).unwrap();
            assert_eq!(parsed[IDEMPOTENCY_CREATED_ID_SENTINEL], created.id);
            assert_eq!(parsed[IDEMPOTENCY_PENDING_PUBLISH_SENTINEL], true);
        }
        other => panic!("expected Replay after atomic create, got {other:?}"),
    }

    // Wrong token cannot overwrite the cached envelope; owning token can.
    repo.complete_idempotency_key(scope, &token_stale, 201, r#"{"id":"hijacked"}"#)
        .await
        .unwrap();
    repo.complete_idempotency_key(scope, &token_winner, 201, r#"{"id":"full-envelope"}"#)
        .await
        .unwrap();
    match repo
        .claim_idempotency_key(scope, hash_a, now + 201)
        .await
        .unwrap()
    {
        IdempotencyClaim::Replay(rec) => {
            assert_eq!(rec.response_body, r#"{"id":"full-envelope"}"#);
        }
        other => panic!("expected upgraded Replay, got {other:?}"),
    }

    // 5b. Retention purge removes keys strictly older than the cutoff while preserving newer ones.
    let fresh_scope = "actor-atomic:POST:/fresh:key-retention";
    let fresh_token = match repo
        .claim_idempotency_key(fresh_scope, hash_a, now + 10_000)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired for fresh key, got {other:?}"),
    };
    repo.complete_idempotency_key(fresh_scope, &fresh_token, 201, r#"{"fresh":true}"#)
        .await
        .unwrap();
    let purged = repo
        .purge_expired_idempotency_keys(now + 5_000)
        .await
        .unwrap();
    assert!(purged >= 1, "expected at least one expired key purged");
    assert!(repo.get_idempotency_key(scope).await.unwrap().is_none());
    assert!(repo
        .get_idempotency_key(fresh_scope)
        .await
        .unwrap()
        .is_some());

    // 6. Atomic completion inside publish_record & unpublish_with_outbox_audited.
    let pub_scope = "actor-atomic:POST:/publish:key-1";
    let pub_token = match repo
        .claim_idempotency_key(pub_scope, hash_a, now)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired, got {other:?}"),
    };
    let pub_body = format!(r#"{{"id":"{}","published":true}}"#, created.id);
    assert!(repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(1),
            references: Vec::new(),
            claims: None,
            outbox: Vec::new(),
            require_approval: false,
            audit: None,
            idempotency: Some(&IdempotencyComplete {
                scope_key: pub_scope.to_string(),
                claim_token: pub_token,
                status_code: 200,
                response_body: pub_body.clone(),
                pending_publish: false,
            }),
        })
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(pub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == pub_body
    ));

    // Re-publish of the same live revision with a fresh key also completes atomically.
    let pub_scope_2 = "actor-atomic:POST:/publish:key-2";
    let pub_token_2 = match repo
        .claim_idempotency_key(pub_scope_2, hash_a, now)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired, got {other:?}"),
    };
    assert!(repo
        .publish_record(PublishRecordCommand {
            id: &created.id,
            expected_revision: Some(1),
            references: Vec::new(),
            claims: None,
            outbox: Vec::new(),
            require_approval: false,
            audit: None,
            idempotency: Some(&IdempotencyComplete {
                scope_key: pub_scope_2.to_string(),
                claim_token: pub_token_2,
                status_code: 200,
                response_body: pub_body.clone(),
                pending_publish: false,
            }),
        })
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(pub_scope_2, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == pub_body
    ));

    // Unpublish completes atomically inside its transaction too.
    let unpub_scope = "actor-atomic:POST:/unpublish:key-1";
    let unpub_token = match repo
        .claim_idempotency_key(unpub_scope, hash_a, now)
        .await
        .unwrap()
    {
        IdempotencyClaim::Acquired { claim_token } => claim_token,
        other => panic!("expected Acquired, got {other:?}"),
    };
    let unpub_body = format!(r#"{{"id":"{}","published":false}}"#, created.id);
    assert!(repo
        .unpublish_with_outbox_audited(
            &created.id,
            Vec::new(),
            None,
            Some(&IdempotencyComplete {
                scope_key: unpub_scope.to_string(),
                claim_token: unpub_token,
                status_code: 200,
                response_body: unpub_body.clone(),
                pending_publish: false,
            }),
        )
        .await
        .unwrap());
    assert!(matches!(
        repo.claim_idempotency_key(unpub_scope, hash_a, now)
            .await
            .unwrap(),
        IdempotencyClaim::Replay(rec) if rec.status_code == 200 && rec.response_body == unpub_body
    ));
}

pub(crate) async fn verify_published_manifest_snapshot(repo: &dyn Repository) {
    use serde_json::json;

    // Published base record with a published translation.
    let published = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Published Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.publish(&published.id).await.unwrap();
    repo.upsert_translation(
        &published.id,
        "pl",
        &json!({"title": "Opublikowany"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    repo.publish_translation(&published.id, "pl", Vec::new(), None, Vec::new())
        .await
        .unwrap();

    // Draft-only record (must NOT appear in snapshot).
    let draft_only = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Pure Draft"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();

    // Unpublished base with a published translation (document-mode case — MUST appear).
    let trans_only = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Unpublished Base"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_translation(
        &trans_only.id,
        "de",
        &json!({"title": "Veröffentlicht"}),
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    repo.publish_translation(&trans_only.id, "de", Vec::new(), None, Vec::new())
        .await
        .unwrap();

    let snapshot = repo
        .published_manifest_snapshot(&["articles".to_string()])
        .await
        .unwrap();
    let ids: Vec<&str> = snapshot
        .records
        .iter()
        .map(|row| row.draft.id.as_str())
        .collect();
    assert!(ids.contains(&published.id.as_str()));
    assert!(ids.contains(&trans_only.id.as_str()));
    assert!(!ids.contains(&draft_only.id.as_str()));

    let pub_row = snapshot
        .records
        .iter()
        .find(|row| row.draft.id == published.id)
        .unwrap();
    assert!(pub_row.published.is_some());
    assert!(pub_row.publication.first_published_at.is_some());
    assert_eq!(snapshot.translations[&published.id].len(), 1);
    assert_eq!(snapshot.translations[&published.id][0].locale, "pl");

    let trans_row = snapshot
        .records
        .iter()
        .find(|row| row.draft.id == trans_only.id)
        .unwrap();
    assert!(trans_row.published.is_none());
    assert_eq!(snapshot.translations[&trans_only.id].len(), 1);
    assert_eq!(snapshot.translations[&trans_only.id][0].locale, "de");
}

pub(crate) async fn verify_migration_replaces_search_atomically(repo: &dyn Repository) {
    use serde_json::json;

    let record = repo
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({"title": "Before Migration"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    repo.upsert_search_document(
        &record.id,
        "articles",
        SearchScope::Draft,
        "",
        "Before Migration",
        "oldbodytoken",
    )
    .await
    .unwrap();

    // 1. A migration whose revision check fails must roll back ReplaceSearch too.
    let stale_migration = AppliedMigration {
        id: "m-fts-rollback".into(),
        checksum: "sha256:stale".into(),
        applied_at: "1700000001".into(),
    };
    let applied = repo
        .apply_migration(
            &stale_migration,
            &[
                MigrationRewrite::ReplaceSearch {
                    record_id: record.id.clone(),
                    entries: vec![StoredSearchEntry {
                        record_id: record.id.clone(),
                        record_type: "articles".into(),
                        scope: SearchScope::Draft,
                        locale: String::new(),
                        title: "Rolled Back Title".into(),
                        body: "rolledbacktoken".into(),
                    }],
                },
                MigrationRewrite::Record {
                    id: record.id.clone(),
                    expected_revision: 999,
                    expected_published: None,
                    draft: json!({"title": "Rolled Back Title"}),
                    published: None,
                    draft_references: Vec::new(),
                    published_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published_claims: Vec::new(),
                },
            ],
            None,
        )
        .await
        .unwrap();
    assert!(!applied, "mismatched revision must abort migration");
    let hits_old = repo
        .search_documents(
            "oldbodytoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(hits_old.len(), 1, "rolled-back migration must preserve FTS");
    let hits_rolled = repo
        .search_documents(
            "rolledbacktoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits_rolled.is_empty());

    // 2. A valid migration commits ReplaceSearch inside the same transaction.
    let ok_migration = AppliedMigration {
        id: "m-fts-commit".into(),
        checksum: "sha256:ok".into(),
        applied_at: "1700000002".into(),
    };
    let applied = repo
        .apply_migration(
            &ok_migration,
            &[
                MigrationRewrite::Record {
                    id: record.id.clone(),
                    expected_revision: 1,
                    expected_published: None,
                    draft: json!({"title": "After Migration"}),
                    published: None,
                    draft_references: Vec::new(),
                    published_references: Vec::new(),
                    draft_claims: Vec::new(),
                    published_claims: Vec::new(),
                },
                MigrationRewrite::ReplaceSearch {
                    record_id: record.id.clone(),
                    entries: vec![StoredSearchEntry {
                        record_id: record.id.clone(),
                        record_type: "articles".into(),
                        scope: SearchScope::Draft,
                        locale: String::new(),
                        title: "After Migration".into(),
                        body: "migratednewtoken".into(),
                    }],
                },
            ],
            None,
        )
        .await
        .unwrap();
    assert!(applied);
    let hits_new = repo
        .search_documents(
            "migratednewtoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(hits_new.len(), 1);
    assert_eq!(hits_new[0].id, record.id);
    let hits_old_after = repo
        .search_documents(
            "oldbodytoken",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits_old_after.is_empty());
}

/// Verifies deterministic search tie-breaking (`rank DESC, record_id ASC, locale ASC`) and
/// safe numeric sorting on `list_published_matching` when non-numeric or `null` JSON values
/// are present (preventing PostgreSQL `22P02` cast errors).
pub(crate) async fn verify_search_tiebreaker_and_safe_numeric_sort(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Equal-rank search documents must return in deterministic `(record_id ASC, locale ASC)` order.
    for (id, locale) in [
        ("tie-b", "pl"),
        ("tie-a", "en"),
        ("tie-b", "en"),
        ("tie-a", ""),
    ] {
        repo.upsert_search_document(
            id,
            "articles",
            SearchScope::Published,
            locale,
            "Uniform Tie Title",
            "uniformtietoken",
        )
        .await
        .unwrap();
    }
    let hits = repo
        .search_documents(
            "uniformtietoken",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    let order: Vec<(&str, Option<&str>)> = hits
        .iter()
        .map(|hit| (hit.id.as_str(), hit.locale.as_deref()))
        .collect();
    assert_eq!(
        order,
        vec![
            ("tie-a", None),
            ("tie-a", Some("en")),
            ("tie-b", Some("en")),
            ("tie-b", Some("pl")),
        ],
        "equal-rank search hits must break ties by record_id ASC, locale ASC"
    );

    // 1b. Diacritic-insensitive parity both ways, Polish `ł`/`Ł`, and prefix matching (`seder-4os.6`).
    repo.upsert_search_document(
        "diacritic-pl",
        "articles",
        SearchScope::Published,
        "pl",
        "Łódź i zażółć gęślą jaźń",
        "Kraków café naïve über Straße",
    )
    .await
    .unwrap();
    repo.upsert_search_document(
        "diacritic-ascii",
        "articles",
        SearchScope::Published,
        "pl",
        "Lodz zazolc gesla jazn",
        "Krakow cafe naive uber Strasse",
    )
    .await
    .unwrap();
    for (query, prefix) in [
        ("lodz", false),
        ("Łódź", false),
        ("zazolc", false),
        ("zażółć", false),
        ("cafe", false),
        ("café", false),
        ("strasse", false),
        ("Straße", false),
        ("zażó", true),
        ("zazo", true),
        ("łód", true),
        ("lod", true),
    ] {
        let hits = repo
            .search_documents(
                query,
                Some("articles"),
                Some("pl"),
                SearchScope::Published,
                prefix,
                10,
            )
            .await
            .unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["diacritic-ascii", "diacritic-pl"],
            "diacritic parity failed for query='{query}' prefix={prefix}: {hits:?}"
        );
    }
    // Original verbatim text is preserved for verification snapshots.
    let entries = repo.list_search_index_entries().await.unwrap();
    let pl_entry = entries
        .iter()
        .find(|e| e.record_id == "diacritic-pl")
        .expect("diacritic-pl search entry stored");
    assert_eq!(pl_entry.title, "Łódź i zażółć gęślą jaźń");

    // 2. Numeric sort over mixed numeric, null, missing, and non-numeric JSON values must never fail.
    let bad = repo
        .create(&CreateRecord {
            record_type: "scores".into(),
            data: json!({"score": "not-a-number"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let null_rec = repo
        .create(&CreateRecord {
            record_type: "scores".into(),
            data: json!({"score": null}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let low = repo
        .create(&CreateRecord {
            record_type: "scores".into(),
            data: json!({"score": 2.5}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let high = repo
        .create(&CreateRecord {
            record_type: "scores".into(),
            data: json!({"score": 10}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    for id in [&bad.id, &null_rec.id, &low.id, &high.id] {
        assert!(repo.publish(id).await.unwrap());
    }

    let sorted = repo
        .list_published_matching(
            "scores",
            &PublishedSelect {
                equals: Vec::new(),
                contains: Vec::new(),
                ranges: Vec::new(),
                locale: None,
                base_id: None,
                references_to: None,
                sort: Some(PublishedSort {
                    field: "score".into(),
                    ascending: true,
                    numeric: true,
                }),
                limit: 10,
                offset: 0,
            },
        )
        .await
        .expect("numeric sort with non-numeric JSON value must not raise a cast error");
    assert_eq!(sorted.len(), 4);
    let low_pos = sorted.iter().position(|r| r.id == low.id).unwrap();
    let high_pos = sorted.iter().position(|r| r.id == high.id).unwrap();
    assert!(
        low_pos < high_pos,
        "2.5 must sort before 10 when ascending: {:?}",
        sorted.iter().map(|r| (&r.id, &r.data)).collect::<Vec<_>>()
    );

    let translation = repo
        .create(&CreateRecord {
            record_type: "scores".into(),
            data: json!({"score": 1}),
            locale: Some("pl".into()),
            base_id: Some(low.id.clone()),
            created_by: None,
        })
        .await
        .unwrap();
    assert!(repo.publish(&translation.id).await.unwrap());
    for (base, expected) in [(&low.id, vec![translation.id.clone()]), (&high.id, vec![])] {
        let linked = repo
            .list_published_matching(
                "scores",
                &PublishedSelect {
                    base_id: Some(base.clone()),
                    locale: Some("pl".into()),
                    limit: 10,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let ids: Vec<String> = linked.into_iter().map(|r| r.id).collect();
        assert_eq!(ids, expected);
    }
}

/// Verifies `find_record_ids_by_slug_claim`, `collection_dashboard_stats` (>200 records),
/// `recent_dashboard_records`, and batch reads (`read_batch`, `read_published_batch`,
/// `list_translations_batch`) across SQLite and PostgreSQL (`seder-4os.3`, `.4`, `.5`).
pub(crate) async fn verify_epic7_scale_and_batch_storage(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Insert 215 records (>200 old cap): 100 published, 60 changed, 55 draft-only,
    //    with 25 scheduled and split across two owners (`alice` and `bob`).
    let mut all_ids = Vec::with_capacity(215);
    let mut published_ids = Vec::new();
    let mut target_slug_id = String::new();
    for i in 0..215usize {
        let owner = if i % 2 == 0 { "alice" } else { "bob" };
        let slug = format!("article-{i:03}");
        let draft_claims = vec![SlugClaim {
            scope: ClaimScope::Record,
            locale: String::new(),
            field: "slug".into(),
            value: slug.clone(),
            source: ClaimSource::Draft,
        }];
        let pub_claims = vec![SlugClaim {
            scope: ClaimScope::Record,
            locale: String::new(),
            field: "slug".into(),
            value: slug.clone(),
            source: ClaimSource::Published,
        }];
        let rec = repo
            .create_checked(
                &CreateRecord {
                    record_type: "articles".into(),
                    data: json!({"title": format!("Article {i}"), "slug": slug}),
                    locale: None,
                    base_id: None,
                    created_by: Some(owner.into()),
                },
                Vec::new(),
                false,
                Some(draft_claims),
                None,
            )
            .await
            .unwrap();
        if i == 210 {
            target_slug_id = rec.id.clone();
        }
        if i < 160 {
            assert!(repo
                .publish_checked(
                    &rec.id,
                    Some(1),
                    Vec::new(),
                    Some(pub_claims),
                    Vec::new(),
                    false,
                )
                .await
                .unwrap());
            published_ids.push(rec.id.clone());
        }
        if (100..160).contains(&i) {
            let updated_slug = format!("article-{i:03}-v2");
            let updated_claims = vec![SlugClaim {
                scope: ClaimScope::Record,
                locale: String::new(),
                field: "slug".into(),
                value: updated_slug.clone(),
                source: ClaimSource::Draft,
            }];
            repo.update_checked_revision(
                &rec.id,
                &UpdateRecord {
                    data: json!({"title": format!("Article {i} v2"), "slug": updated_slug}),
                },
                Vec::new(),
                None,
                Some(1),
                Some(updated_claims),
            )
            .await
            .unwrap();
        }
        if i < 25 {
            assert!(repo
                .change_schedule(
                    &rec.id,
                    ScheduleChange {
                        version: 1,
                        publish_at: None,
                        unpublish_at: Some(4_000_000_000),
                        revision: 1,
                    },
                    Vec::new(),
                )
                .await
                .unwrap());
        }
        all_ids.push(rec.id);
    }

    // Also create & publish one translation on `target_slug_id` (`i = 210` is draft-only, so publish it first).
    let target_claims = vec![SlugClaim {
        scope: ClaimScope::Record,
        locale: String::new(),
        field: "slug".into(),
        value: "article-210".into(),
        source: ClaimSource::Published,
    }];
    assert!(repo
        .publish_checked(
            &target_slug_id,
            Some(1),
            Vec::new(),
            Some(target_claims),
            Vec::new(),
            false,
        )
        .await
        .unwrap());
    let pl_claims = vec![SlugClaim {
        scope: ClaimScope::Translation,
        locale: "pl".into(),
        field: "slug".into(),
        value: "artykul-210".into(),
        source: ClaimSource::Draft,
    }];
    repo.upsert_translation(
        &target_slug_id,
        "pl",
        &json!({"title": "Artykuł 210", "slug": "artykul-210"}),
        Vec::new(),
        Some(pl_claims),
    )
    .await
    .unwrap();
    assert!(repo
        .publish_translation(&target_slug_id, "pl", Vec::new(), Some(1), Vec::new())
        .await
        .unwrap());

    // 2. Dashboard aggregates across all 215 records (exceeds old 200 cap!).
    //    Published clean = 100 (0..100) + 1 (210) = 101; pending = 60 (changed) + 54 (draft) = 114; scheduled = 25.
    let stats_all = repo
        .collection_dashboard_stats(&["articles".into()], None)
        .await
        .unwrap();
    let art = stats_all.get("articles").expect("articles stats present");
    assert_eq!(art.total, 215);
    assert_eq!(art.published, 101);
    assert_eq!(art.pending, 114);
    assert_eq!(art.scheduled, 25);

    // Owner-scoped aggregate (`alice` owns even indices 0, 2, ..., 214 => 108 records).
    let stats_alice = repo
        .collection_dashboard_stats(&["articles".into()], Some("alice"))
        .await
        .unwrap();
    let alice = stats_alice.get("articles").expect("alice stats present");
    assert_eq!(alice.total, 108);
    assert_eq!(alice.published + alice.pending, 108);

    // Recent dashboard records respect limit and pending_only.
    let recent_pending = repo
        .recent_dashboard_records(&["articles".into()], None, true, 8)
        .await
        .unwrap();
    assert_eq!(recent_pending.len(), 8);

    // 3. Slug lookup via `slug_claims` resolves both base and translation published slugs.
    let base_hits = repo
        .find_record_ids_by_slug_claim("articles", "slug", "article-210", ClaimSource::Published)
        .await
        .unwrap();
    assert_eq!(base_hits, vec![target_slug_id.clone()]);
    let tr_hits = repo
        .find_record_ids_by_slug_claim("articles", "slug", "artykul-210", ClaimSource::Published)
        .await
        .unwrap();
    assert_eq!(tr_hits, vec![target_slug_id.clone()]);

    // 4. Batch reads return exact records and translations in constant query count.
    let batch_ids = vec![
        all_ids[0].clone(),
        all_ids[105].clone(),
        target_slug_id.clone(),
    ];
    let drafts = repo.read_batch(&batch_ids).await.unwrap();
    assert_eq!(drafts.len(), 3);
    let published = repo.read_published_batch(&batch_ids).await.unwrap();
    assert_eq!(published.len(), 3);
    let translations = repo.list_translations_batch(&batch_ids).await.unwrap();
    assert_eq!(translations.get(&target_slug_id).map(Vec::len), Some(1));
    assert!(!translations.contains_key(&all_ids[0]));
}

/// Verifies deterministic `COLLATE "C"` / binary collation (`Zebra`/`abc`/`ąbc`),
/// TOTP confirm secret binding (`seder-l58.20`), and retention purges for sessions,
/// revoked tokens, and audit events (`seder-l58.18`) across SQLite and PostgreSQL.
pub(crate) async fn verify_epic5_storage_and_retention(repo: &dyn Repository) {
    use serde_json::json;

    // 1. Deterministic byte-order collation (`seder-l58.11`): `Zebra` < `abc` < `ąbc`.
    for title in ["ąbc", "abc", "Zebra"] {
        let rec = repo
            .create(&CreateRecord {
                record_type: "collation_items".into(),
                data: json!({ "title": title }),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        assert!(repo.publish(&rec.id).await.unwrap());
    }
    let ordered = repo
        .list_published_matching(
            "collation_items",
            &PublishedSelect {
                equals: Vec::new(),
                contains: Vec::new(),
                ranges: Vec::new(),
                locale: None,
                base_id: None,
                references_to: None,
                sort: Some(PublishedSort {
                    field: "title".into(),
                    ascending: true,
                    numeric: false,
                }),
                limit: 10,
                offset: 0,
            },
        )
        .await
        .unwrap();
    let titles: Vec<&str> = ordered
        .iter()
        .map(|r| r.data["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        vec!["Zebra", "abc", "ąbc"],
        "text sort order must match deterministic binary/C collation on both backends"
    );

    // 2. TOTP confirm binds to the verified pending secret (`seder-l58.20`).
    let user = User {
        id: "u-epic5".into(),
        username: "epic5-user".into(),
        email: None,
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "100".into(),
        updated_at: "100".into(),
    };
    repo.create_user(&user).await.unwrap();
    assert!(repo
        .store_totp_pending(&user.id, "sealed-v1", 100)
        .await
        .unwrap());
    // Another tab rotates the pending secret before the first tab calls confirm.
    assert!(repo
        .store_totp_pending(&user.id, "sealed-v2", 101)
        .await
        .unwrap());
    assert!(
        !repo
            .confirm_totp(&user.id, "sealed-v1", 50, &["rc-1".into()])
            .await
            .unwrap(),
        "confirm_totp must refuse a superseded pending secret"
    );
    assert!(
        repo.confirm_totp(&user.id, "sealed-v2", 50, &["rc-1".into()])
            .await
            .unwrap(),
        "confirm_totp must succeed when expected_secret matches"
    );

    // 3. Retention purges (`seder-l58.18`): active sessions & tokens survive; old rows purge.
    repo.create_session(&Session {
        token_hash: "sess-expired".into(),
        user_id: user.id.clone(),
        csrf_token: "c1".into(),
        expires_at: 100,
        created_at: 50,
    })
    .await
    .unwrap();
    repo.create_session(&Session {
        token_hash: "sess-active".into(),
        user_id: user.id.clone(),
        csrf_token: "c2".into(),
        expires_at: 5_000,
        created_at: 100,
    })
    .await
    .unwrap();
    assert_eq!(repo.purge_expired_sessions(500).await.unwrap(), 1);
    assert!(repo
        .get_session("sess-expired", 10)
        .await
        .unwrap()
        .is_none());
    assert!(repo
        .get_session("sess-active", 500)
        .await
        .unwrap()
        .is_some());

    repo.create_api_token(&ApiToken {
        id: "tok-active".into(),
        user_id: user.id.clone(),
        name: "active".into(),
        token_hash: "h-active".into(),
        created_at: "100".into(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    repo.create_api_token(&ApiToken {
        id: "tok-revoked-old".into(),
        user_id: user.id.clone(),
        name: "old".into(),
        token_hash: "h-old".into(),
        created_at: "100".into(),
        revoked_at: Some("200".into()),
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    repo.create_api_token(&ApiToken {
        id: "tok-revoked-new".into(),
        user_id: user.id.clone(),
        name: "new".into(),
        token_hash: "h-new".into(),
        created_at: "100".into(),
        revoked_at: Some("900".into()),
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();
    assert_eq!(repo.purge_ended_api_tokens(500).await.unwrap(), 1);
    let remaining_tokens = repo.list_api_tokens(Some(&user.id)).await.unwrap();
    let token_ids: Vec<&str> = remaining_tokens.iter().map(|t| t.id.as_str()).collect();
    assert!(token_ids.contains(&"tok-active"));
    assert!(token_ids.contains(&"tok-revoked-new"));
    assert!(!token_ids.contains(&"tok-revoked-old"));

    repo.append_audit_event(&AuditEvent {
        id: "ev-old".into(),
        timestamp: "200".into(),
        actor_id: Some(user.id.clone()),
        actor_username: "epic5-user".into(),
        action: "record.created".into(),
        resource_type: "articles".into(),
        resource_id: "r1".into(),
        details: json!({}),
    })
    .await
    .unwrap();
    repo.append_audit_event(&AuditEvent {
        id: "ev-new".into(),
        timestamp: "900".into(),
        actor_id: Some(user.id.clone()),
        actor_username: "epic5-user".into(),
        action: "record.created".into(),
        resource_type: "articles".into(),
        resource_id: "r2".into(),
        details: json!({}),
    })
    .await
    .unwrap();
    assert_eq!(repo.purge_audit_events(500).await.unwrap(), 1);
    let remaining_events = repo.list_audit_events(20, 0).await.unwrap();
    assert_eq!(remaining_events.len(), 1);
    assert_eq!(remaining_events[0].id, "ev-new");
}

pub(crate) async fn verify_keyset_paging(repo: &dyn Repository) {
    fn ids(records: &[Record]) -> Vec<String> {
        records.iter().map(|record| record.id.clone()).collect()
    }
    let record = CreateRecord {
        record_type: format!("keyset_{}", std::process::id()),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
        created_by: None,
    };
    let kind = record.record_type.as_str();
    let mut all = Vec::new();
    for _ in 0..5 {
        all.push(repo.create(&record).await.unwrap().id);
    }
    all.sort();

    let first = repo.list_after(kind, false, "", 2).await.unwrap();
    assert_eq!(ids(&first), all[..2]);
    // A row leaving a page already read must not shift the next one, as an offset would.
    assert!(repo
        .trash_checked(&all[0], None, None, Vec::new())
        .await
        .unwrap());
    let rest = repo.list_after(kind, false, &all[1], 10).await.unwrap();
    assert_eq!(ids(&rest), all[2..]);

    assert!(repo
        .list_after(kind, true, "", 10)
        .await
        .unwrap()
        .is_empty());
    for id in [&all[3], &all[1]] {
        assert!(repo.publish(id).await.unwrap());
    }
    let published = repo.list_after(kind, true, "", 1).await.unwrap();
    assert_eq!(ids(&published), [all[1].clone()]);
    let published = repo.list_after(kind, true, &all[1], 10).await.unwrap();
    assert_eq!(ids(&published), [all[3].clone()]);
}

pub(crate) async fn verify_source_runs_and_updates(repo: &dyn Repository) {
    let source = format!("fleet_{}", std::process::id());
    let claim =
        |owner: &'static str, now: i64| repo.claim_source_run(&source, owner, now, now + 60);
    assert!(claim("a", 100).await.unwrap());
    assert!(!claim("b", 159).await.unwrap(), "the lease is still held");
    assert!(
        claim("a", 150).await.unwrap(),
        "the owner extends its lease"
    );
    assert_eq!(
        repo.source_run(&source).await.unwrap().unwrap().started_at,
        100
    );
    assert!(claim("b", 210).await.unwrap(), "an abandoned lease expires");
    assert!(!repo
        .finish_source_run(&source, "a", 215, "{}")
        .await
        .unwrap());
    assert!(repo
        .finish_source_run(&source, "b", 220, "{}")
        .await
        .unwrap());
    let run = repo.source_run(&source).await.unwrap().unwrap();
    assert_eq!((run.started_at, run.finished_at), (210, Some(220)));
    assert!(
        claim("a", 221).await.unwrap(),
        "a finished run frees the source"
    );

    let record = repo
        .create(&CreateRecord {
            record_type: "ships".into(),
            data: serde_json::json!({"title": "Old"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let mut item = SourceItem {
        external_id: "42".into(),
        record_id: record.id.clone(),
        missing_since: None,
        withdrawn_revision: None,
        acknowledged: true,
    };
    repo.save_source_item(&source, &item).await.unwrap();
    item.missing_since = Some(5);
    repo.save_source_item(&source, &item).await.unwrap();
    assert_eq!(repo.source_items(&source).await.unwrap(), [item.clone()]);
    item.acknowledged = false;
    repo.save_source_item(&source, &item).await.unwrap();
    assert_eq!(repo.missing_source_items(&source).await.unwrap(), [item]);
    assert!(repo
        .acknowledge_source_item(&source, &record.id)
        .await
        .unwrap());
    assert!(!repo
        .acknowledge_source_item(&source, &record.id)
        .await
        .unwrap());
    let missing = repo.missing_source_items(&source).await.unwrap();
    assert!(missing[0].acknowledged);

    let version = |title: &str, note: Option<&str>| SourceVersion {
        data: serde_json::json!({"title": title, "note": note}),
        references: Vec::new(),
        claims: Vec::new(),
    };
    let update = |expected_revision, next_revision| SourceUpdateCommand {
        id: &record.id,
        expected_revision,
        next_revision,
        live: Some(version("New", None)),
        draft: Some(version("New", Some("unfinished"))),
        outbox: Vec::new(),
    };
    repo.apply_source_update(update(1, 2)).await.unwrap();
    let live = repo.read_published(&record.id).await.unwrap().unwrap();
    let draft = repo.read(&record.id).await.unwrap().unwrap();
    assert_eq!((live.revision, live.data["note"].as_str()), (2, None));
    assert_eq!(
        (draft.revision, draft.data["note"].as_str()),
        (3, Some("unfinished"))
    );
    let stale = repo.apply_source_update(update(1, 2)).await.unwrap_err();
    assert!(
        matches!(stale, StorageError::RevisionConflict(_)),
        "{stale}"
    );

    let live_only = SourceUpdateCommand {
        draft: None,
        ..update(3, 4)
    };
    repo.apply_source_update(live_only).await.unwrap();
    let live = repo.read_published(&record.id).await.unwrap().unwrap();
    let draft = repo.read(&record.id).await.unwrap().unwrap();
    assert_eq!((live.revision, draft.revision), (4, 4));
}
