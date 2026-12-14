use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, error::Error, fmt};

mod hierarchy;
pub mod postgres;
mod schedule;
pub mod sqlite;
pub use hierarchy::{HierarchyCycle, HierarchyParent};
pub use schedule::{DuePublication, Schedule, ScheduleChange};

#[derive(Debug, Clone)]
pub struct SortOptions {
    pub field: String,
    pub ascending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip)]
    pub revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
}

/// Whether the public API serves a record and how its draft relates to it
/// (ADR 0043).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationStatus {
    /// Never published, or unpublished.
    Draft,
    /// The draft is the published revision.
    Published,
    /// Published, with newer draft changes.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub status: PublicationStatus,
    pub draft_revision: i64,
    pub schedule: Schedule,
    /// Unix seconds, like the other record timestamps.
    pub first_published_at: Option<String>,
    pub last_published_at: Option<String>,
}

impl Publication {
    fn new(
        revision: i64,
        published_revision: Option<i64>,
        first_published_at: Option<String>,
        last_published_at: Option<String>,
        schedule: Schedule,
    ) -> Self {
        let status = match published_revision {
            None => PublicationStatus::Draft,
            Some(published) if published == revision => PublicationStatus::Published,
            Some(_) => PublicationStatus::Changed,
        };
        Self {
            status,
            draft_revision: revision,
            schedule,
            first_published_at,
            last_published_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub data: Value,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RelationReference {
    pub path: String,
    pub target_type: String,
    pub target_id: String,
    pub filter: serde_json::Map<String, Value>,
}

impl RelationReference {
    pub fn matches_filter(&self, data: &Value) -> bool {
        self.filter
            .iter()
            .all(|(field, expected)| data.get(field) == Some(expected))
    }
}

#[derive(Debug)]
pub struct InvalidReference(pub RelationReference);

impl fmt::Display for InvalidReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reference = &self.0;
        if !reference.filter.is_empty() {
            return write!(
                formatter, "field '{}' references '{}', which is missing, has the wrong type or does not match the target filter",
                reference.path, reference.target_id,
            );
        }
        write!(
            formatter,
            "field '{}' references '{}', which is missing or not a '{}' record",
            reference.path, reference.target_id, reference.target_type
        )
    }
}

impl Error for InvalidReference {}

#[derive(Debug)]
pub struct InboundReference {
    pub record_id: String,
    pub record_type: String,
    pub published: bool,
    pub field_path: String,
}

impl fmt::Display for InboundReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let version = if self.published {
            "published snapshot"
        } else {
            "current document"
        };
        write!(
            formatter,
            "cannot delete a referenced record: {version} '{}' ({}) uses it at '{}'",
            self.record_id, self.record_type, self.field_path
        )
    }
}

impl Error for InboundReference {}

pub type ReferenceInspector = Box<dyn Fn(&str, &str, &Value) -> Option<String> + Send + Sync>;

fn inspect_active_references(
    inspect: &ReferenceInspector,
    target_type: &str,
    id: &str,
    record_type: &str,
    draft: &str,
    published: Option<&str>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    for (published, data) in [(false, Some(draft)), (true, published)] {
        if let Some(data) = data {
            let data = serde_json::from_str(data)?;
            if let Some(field_path) = inspect(target_type, record_type, &data) {
                return Err(Box::new(InboundReference {
                    record_id: id.to_string(),
                    record_type: record_type.to_string(),
                    published,
                    field_path,
                }));
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct SingletonExists(pub String);

impl std::fmt::Display for SingletonExists {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Singleton '{}' already has a record.", self.0)
    }
}

impl std::error::Error for SingletonExists {}

#[async_trait]
pub trait Repository: Send + Sync {
    async fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.create_with_references(record, Vec::new()).await
    }
    async fn create_with_references(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.create_checked(record, references, false).await
    }
    async fn create_checked(
        &self,
        record: &CreateRecord,
        references: Vec<RelationReference>,
        singleton: bool,
    ) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn update(
        &self,
        id: &str,
        record: &UpdateRecord,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_with_references(id, record, Vec::new()).await
    }
    async fn update_with_references(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>> {
        self.update_checked(id, record, references, None).await
    }
    async fn update_checked(
        &self,
        id: &str,
        record: &UpdateRecord,
        references: Vec<RelationReference>,
        parent: Option<HierarchyParent>,
    ) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn check_vocabulary_hierarchy(
        &self,
        vocabulary: &str,
        field: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn delete(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.delete_with_reference_check(id, None).await
    }
    async fn delete_with_reference_check(
        &self,
        id: &str,
        inspector: Option<ReferenceInspector>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn publish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.publish_revision(id, None).await
    }
    async fn publish_revision(
        &self,
        id: &str,
        expected: Option<i64>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.publish_checked(id, expected, Vec::new()).await
    }
    async fn publish_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Replaces the draft with a new revision holding the published data.
    /// Returns `false` when the record is missing or not published.
    async fn discard_draft(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        self.discard_checked(id, None, Vec::new()).await
    }
    async fn discard_checked(
        &self,
        id: &str,
        expected: Option<i64>,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    /// Publication state for each existing record among `ids`.
    async fn publication(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Publication>, Box<dyn Error + Send + Sync>>;
    async fn unpublish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn change_schedule(
        &self,
        id: &str,
        change: ScheduleChange,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn due_publications(
        &self,
        now: i64,
        limit: i64,
    ) -> Result<Vec<DuePublication>, Box<dyn Error + Send + Sync>>;
    async fn apply_due_publication(
        &self,
        due: &DuePublication,
        now: i64,
        references: Vec<RelationReference>,
    ) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn fail_due_publication(
        &self,
        due: &DuePublication,
        error: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn read_published(
        &self,
        id: &str,
    ) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn list_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort: Option<&SortOptions>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn get_metadata(&self, key: &str)
        -> Result<Option<String>, Box<dyn Error + Send + Sync>>;
    async fn set_schema_checkpoint(
        &self,
        hash: &str,
        definition: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
}

pub async fn create_repository(
    database_url: &str,
) -> Result<Box<dyn Repository>, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let repo = postgres::PostgresRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    } else {
        // Default to SQLite
        let repo = sqlite::SqliteRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    }
}

#[cfg(test)]
async fn verify_singleton_creation(first: &dyn Repository, second: &dyn Repository) {
    let record = CreateRecord {
        record_type: format!("singleton_{}", std::process::id()),
        data: serde_json::json!({"name": "Project"}),
        locale: None,
        base_id: None,
    };
    let (a, b) = tokio::join!(
        first.create_checked(&record, Vec::new(), true),
        second.create_checked(&record, Vec::new(), true)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let error = if let Err(error) = a {
        error
    } else {
        b.unwrap_err()
    };
    assert!(error.downcast_ref::<SingletonExists>().is_some());
    assert_eq!(
        first.list(&record.record_type, 2, 0).await.unwrap().len(),
        1
    );
}

#[cfg(test)]
async fn verify_concurrent_parent_updates(first: &dyn Repository, second: &dyn Repository) {
    let record = CreateRecord {
        record_type: "topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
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
    assert!(error.is::<HierarchyCycle>(), "{error}");
}

#[cfg(test)]
async fn verify_scheduled_parent_remains_in_the_graph(repository: &dyn Repository) {
    let source = CreateRecord {
        record_type: "scheduled_topics".to_owned(),
        data: serde_json::json!({}),
        locale: None,
        base_id: None,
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
    assert!(error.is::<HierarchyCycle>(), "{error}");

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

#[cfg(test)]
async fn verify_reference_guard_across_connections(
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
    let conflict = error.downcast_ref::<InboundReference>().unwrap();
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
                    assert!(error.is::<InboundReference>(), "{error}");
                    assert_eq!(saved.data["related"], target.id);
                    assert!(deleter.read(&target.id).await.unwrap().is_some());
                    assert!(writer.delete(&saved.id).await.unwrap());
                    assert!(deleter.delete(&target.id).await.unwrap());
                }
                (Err(error), Ok(true)) => {
                    assert!(error.is::<InvalidReference>(), "{error}");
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
#[cfg(test)]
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

/// Shared scheduling check for both backends (ADR 0047).
#[cfg(test)]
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
        .apply_due_publication(&due[0], 100, Vec::new())
        .await
        .unwrap());
    // Applying the same action twice does nothing.
    assert!(!repo
        .apply_due_publication(&due[0], 100, Vec::new())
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
        .apply_due_publication(&due[0], 200, Vec::new())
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
    repo.apply_due_publication(&due[0], 500, Vec::new())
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
