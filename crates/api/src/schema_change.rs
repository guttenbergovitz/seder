//! Startup check of `contenttypes.yaml` against stored content (ADR 0055).

use data_encoding::HEXLOWER;
use schema::{
    evolution::{self, Change, ChangeKind},
    Registry,
};
use sha2::{Digest, Sha256};
use std::{error::Error, fmt::Write as _};
use storage::Repository;

const HASH_KEY: &str = "schema_hash";
const DEFINITION_KEY: &str = "schema_definition";
/// The form settings as last checked. Changing them is not a schema hash change, so they have their own key.
const FORMS_KEY: &str = "schema_forms";
/// Problems listed in a report; the rest are counted.
const LISTED_PROBLEMS: usize = 20;

type BoxError = Box<dyn Error + Send + Sync>;

/// A stored value that does not fit the new schema.
struct Problem {
    record: String,
    path: String,
    message: String,
}

/// What a schema change does to stored content.
pub struct Plan {
    changes: Vec<Change>,
    /// The stored definition was missing or unreadable, so only data was checked.
    without_previous: bool,
    invalid: Vec<Problem>,
    /// Values of removed fields or types, kept in storage but no longer editable.
    orphaned: Vec<Problem>,
}

pub enum Decision {
    /// The stored schema matches.
    Unchanged,
    /// A first start, or a hash from before ADR 0055; recorded without a check.
    Record,
    /// Every stored value fits the new schema.
    Accept(Plan),
    /// Values of removed fields or types remain; needs acknowledgement.
    NeedsAcknowledgement(Plan),
    /// Stored values are invalid under the new schema.
    Refuse(Plan),
}

pub struct Evaluation {
    pub decision: Decision,
    hash: String,
    definition: String,
    forms: String,
    /// The stored hash this evaluation was read against; recording only succeeds while it holds.
    expected: Option<String>,
}

const CONFLICT: &str = "The stored schema changed while this change was being applied; another instance may have recorded a different schema. Reload Settings or restart, then try again.";

/// Whether a plan needs an operator's acknowledgement before the schema is recorded.
fn needs_acknowledgement(plan: &Plan) -> bool {
    !plan.orphaned.is_empty()
        || plan.without_previous
        || plan
            .changes
            .iter()
            .any(|change| change.kind == ChangeKind::Acknowledge)
}

fn decide(plan: Plan) -> Decision {
    if !plan.invalid.is_empty() {
        Decision::Refuse(plan)
    } else if needs_acknowledgement(&plan) {
        Decision::NeedsAcknowledgement(plan)
    } else {
        Decision::Accept(plan)
    }
}

/// A change to the form settings the schema comparison keeps, if the stored ones differ.
/// Without a stored copy (installs from before this check) there is nothing to compare.
async fn forms_change(
    repository: &dyn Repository,
    registry: &Registry,
) -> Result<Option<Change>, BoxError> {
    let current = evolution::forms_projection(registry)?;
    Ok(match repository.get_metadata(FORMS_KEY).await? {
        Some(stored) if stored != current => Some(Change {
            path: "forms".to_string(),
            kind: ChangeKind::Acknowledge,
            message: "form settings changed",
        }),
        _ => None,
    })
}

pub fn parse_registry(yaml: &str) -> Result<Registry, BoxError> {
    let registry = Registry::from_yaml(yaml)?;
    if let Err(errors) = schema::validate::validate_registry(&registry) {
        let details = errors
            .into_iter()
            .map(|error| format!("{}: {}", error.path, error.message))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!("Invalid content schema:\n{details}").into());
    }
    Ok(registry)
}

impl Evaluation {
    pub async fn record(&self, repository: &dyn Repository) -> Result<(), BoxError> {
        if repository
            .set_schema_checkpoint_if(
                self.expected.as_deref(),
                &self.hash,
                &self.definition,
                &self.forms,
            )
            .await?
        {
            Ok(())
        } else {
            Err(CONFLICT.into())
        }
    }
}

/// Puts back the checkpoint of `previous` after `recorded` was written and the file could not be
/// published. Only succeeds while `recorded` is still the stored checkpoint.
pub async fn roll_back(
    repository: &dyn Repository,
    recorded: &Evaluation,
    previous: &Registry,
) -> Result<(), BoxError> {
    let definition = evolution::normalised(previous)?;
    let forms = evolution::forms_projection(previous)?;
    if repository
        .set_schema_checkpoint_if(
            Some(&recorded.hash),
            &sha256(&definition),
            &definition,
            &forms,
        )
        .await?
    {
        Ok(())
    } else {
        Err(CONFLICT.into())
    }
}

fn sha256(text: &str) -> String {
    HEXLOWER.encode(&Sha256::digest(text.as_bytes()))
}

/// Compares the registry with the stored schema and checks stored records.
/// Nothing is written.
pub async fn evaluate(
    repository: &dyn Repository,
    registry: &Registry,
    schema_yaml: &str,
) -> Result<Evaluation, BoxError> {
    check_singletons(repository, registry).await?;
    check_hierarchies(repository, registry).await?;
    let definition = evolution::normalised(registry)?;
    let hash = sha256(&definition);
    let forms = evolution::forms_projection(registry)?;
    let stored_hash = repository.get_metadata(HASH_KEY).await?;
    let expected = stored_hash.clone();
    let decision = match stored_hash {
        None => Decision::Record,
        // Earlier versions hashed the raw YAML text.
        Some(stored) if stored == sha256(schema_yaml) => Decision::Record,
        Some(stored) if stored == hash => match forms_change(repository, registry).await? {
            None => Decision::Unchanged,
            Some(change) => {
                let previous = stored_definition(repository).await?;
                let mut plan = plan(repository, registry, previous.as_ref()).await?;
                plan.changes.push(change);
                decide(plan)
            }
        },
        Some(_) => {
            let previous = stored_definition(repository).await?;
            let mut plan = plan(repository, registry, previous.as_ref()).await?;
            if let Some(change) = forms_change(repository, registry).await? {
                plan.changes.push(change);
            }
            decide(plan)
        }
    };
    Ok(Evaluation {
        decision,
        hash,
        definition,
        forms,
        expected,
    })
}

async fn stored_definition(repository: &dyn Repository) -> Result<Option<Registry>, BoxError> {
    Ok(repository
        .get_metadata(DEFINITION_KEY)
        .await?
        .and_then(|json| serde_json::from_str::<Registry>(&json).ok()))
}

pub async fn evaluate_reload(
    repository: &dyn Repository,
    previous: &Registry,
    registry: &Registry,
) -> Result<Evaluation, BoxError> {
    check_singletons(repository, registry).await?;
    check_hierarchies(repository, registry).await?;
    let definition = evolution::normalised(registry)?;
    let hash = sha256(&definition);
    let forms = evolution::forms_projection(registry)?;
    let forms_before = evolution::forms_projection(previous)?;
    let expected = repository.get_metadata(HASH_KEY).await?;
    let decision = if definition == evolution::normalised(previous)? && forms == forms_before {
        Decision::Unchanged
    } else {
        let mut plan = plan(repository, registry, Some(previous)).await?;
        if forms != forms_before {
            plan.changes.push(Change {
                path: "forms".to_string(),
                kind: ChangeKind::Acknowledge,
                message: "form settings changed",
            });
        }
        decide(plan)
    };
    Ok(Evaluation {
        decision,
        hash,
        definition,
        forms,
        expected,
    })
}

async fn check_singletons(
    repository: &dyn Repository,
    registry: &Registry,
) -> Result<(), BoxError> {
    for key in registry.singletons.keys() {
        let records = repository.list(key, 2, 0).await?;
        if records.len() > 1 {
            return Err(format!("Singleton '{key}' has multiple records. Resolve the duplicates before loading this schema.").into());
        }
    }
    Ok(())
}

async fn check_hierarchies(
    repository: &dyn Repository,
    registry: &Registry,
) -> Result<(), BoxError> {
    for (key, taxonomy) in &registry.taxonomies {
        if taxonomy.hierarchical {
            repository
                .check_vocabulary_hierarchy(key, schema::TAXONOMY_PARENT)
                .await
                .map_err(|error| format!("taxonomies.{key}.fields.parent: {error}"))?;
        }
    }
    Ok(())
}

/// Strips operator secrets (webhook secrets, form webhook secrets, preview URLs) from any
/// legacy `schema_definition` / `schema_forms` checkpoint regardless of whether the current
/// startup check accepts, requires acknowledgement, or refuses (`seder-9nx.22`).
async fn purge_legacy_checkpoint_secrets(repository: &dyn Repository) -> Result<(), BoxError> {
    if let Some(raw_def) = repository.get_metadata(DEFINITION_KEY).await? {
        if let Ok(stored_registry) = serde_json::from_str::<Registry>(&raw_def) {
            let cleaned_def = evolution::normalised(&stored_registry)?;
            if raw_def != cleaned_def {
                repository
                    .set_metadata(DEFINITION_KEY, &cleaned_def)
                    .await?;
            }
        }
    }
    if let Some(raw_forms) = repository.get_metadata(FORMS_KEY).await? {
        if let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(&raw_forms) {
            let mut stripped = false;
            if let Some(forms_map) = parsed.as_object_mut() {
                for form in forms_map.values_mut() {
                    if let Some(obj) = form.as_object_mut() {
                        if obj.remove("webhook_secret").is_some() {
                            stripped = true;
                        }
                    }
                }
            }
            if stripped {
                let cleaned_forms = serde_json::to_string(&parsed)?;
                repository.set_metadata(FORMS_KEY, &cleaned_forms).await?;
            }
        }
    }
    Ok(())
}

/// Applies the startup rules: record the schema when it is safe, otherwise
/// fail with the report. Returns a report to print for accepted changes.
pub async fn check(
    repository: &dyn Repository,
    registry: &Registry,
    schema_yaml: &str,
    acknowledge: bool,
) -> Result<Option<String>, BoxError> {
    purge_legacy_checkpoint_secrets(repository).await?;
    let evaluation = evaluate(repository, registry, schema_yaml).await?;
    let report = match &evaluation.decision {
        Decision::Unchanged => {
            // Re-normalise missing or legacy stored metadata (for example checkpoints
            // recorded before webhook secrets or preview URLs were stripped from
            // `schema_definition` / `schema_forms`).
            if repository.get_metadata(DEFINITION_KEY).await?.as_deref()
                != Some(evaluation.definition.as_str())
            {
                repository
                    .set_metadata(DEFINITION_KEY, &evaluation.definition)
                    .await?;
            }
            if repository.get_metadata(FORMS_KEY).await?.as_deref()
                != Some(evaluation.forms.as_str())
            {
                repository.set_metadata(FORMS_KEY, &evaluation.forms).await?;
            }
            return Ok(None);
        }
        Decision::Record => None,
        Decision::Accept(plan) => Some(report(plan)),
        Decision::NeedsAcknowledgement(plan) if acknowledge => Some(report(plan)),
        Decision::NeedsAcknowledgement(plan) => {
            return Err(format!(
                "{}Stored values of removed fields or types would no longer be editable. Restore the definitions, or set ACCEPT_SCHEMA_CHANGE=1 to keep the values in storage and continue.",
                report(plan)
            )
            .into())
        }
        Decision::Refuse(plan) => {
            return Err(format!(
                "{}Stored content does not fit the new schema. Change the schema or the content first; ACCEPT_SCHEMA_CHANGE does not override this.",
                report(plan)
            )
            .into())
        }
    };
    evaluation.record(repository).await?;
    Ok(report)
}

async fn plan(
    repository: &dyn Repository,
    registry: &Registry,
    previous: Option<&Registry>,
) -> Result<Plan, BoxError> {
    const PAGE_SIZE: usize = 100;
    let mut plan = Plan {
        changes: previous.map_or_else(Vec::new, |previous| evolution::compare(previous, registry)),
        without_previous: previous.is_none(),
        invalid: Vec::new(),
        orphaned: Vec::new(),
    };
    let removed_types = plan
        .changes
        .iter()
        .filter(|change| change.kind == ChangeKind::Removed && !change.path.contains('.'))
        .map(|change| change.path.clone())
        .collect::<Vec<_>>();
    let types = registry
        .all_types()
        .map(|(key, _)| key.to_string())
        .chain(removed_types);
    // ponytail: reads every record once per start after a change; a large
    // site would want a streaming scan or a background check.
    for record_type in types {
        let removed = registry.get_type(&record_type).is_none();
        for published in [false, true] {
            let mut after = String::new();
            loop {
                let records = repository
                    .list_after(&record_type, published, &after, PAGE_SIZE)
                    .await?;
                for record in &records {
                    let label = format!(
                        "{} '{}' ({record_type})",
                        if published {
                            "published snapshot"
                        } else {
                            "current document"
                        },
                        record.id
                    );
                    if removed {
                        plan.orphaned.push(Problem {
                            record: label,
                            path: String::new(),
                            message: "record type removed".to_string(),
                        });
                        continue;
                    }
                    let Err(errors) =
                        schema::validate::validate_record(&record_type, &record.data, registry)
                    else {
                        continue;
                    };
                    for error in errors {
                        let problem = Problem {
                            record: label.clone(),
                            path: error.path,
                            message: error.message,
                        };
                        if problem.message == "unknown field" {
                            plan.orphaned.push(problem);
                        } else {
                            plan.invalid.push(problem);
                        }
                    }
                }
                match records.last() {
                    Some(last) if records.len() == PAGE_SIZE => after.clone_from(&last.id),
                    _ => break,
                }
            }
        }
    }
    Ok(plan)
}

/// A plain-text report of a plan, one finding per line.
pub fn report(plan: &Plan) -> String {
    let mut out = String::from("Schema change:\n");
    if plan.without_previous {
        out.push_str("  The previous definition is not stored; only stored content was checked.\n");
    }
    for change in &plan.changes {
        let kind = match change.kind {
            ChangeKind::Safe => "safe",
            ChangeKind::Checked => "checked",
            ChangeKind::Removed => "removed",
            ChangeKind::Acknowledge => "ack",
        };
        let _ = writeln!(out, "  {kind:<8} {}: {}", change.path, change.message);
    }
    for (heading, problems) in [
        ("Invalid stored values", &plan.invalid),
        ("Values no longer in the schema", &plan.orphaned),
    ] {
        if problems.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{heading} ({}):", problems.len());
        for problem in problems.iter().take(LISTED_PROBLEMS) {
            let at = if problem.path.is_empty() {
                String::new()
            } else {
                format!(" at '{}'", problem.path)
            };
            let _ = writeln!(out, "  {}{at}: {}", problem.record, problem.message);
        }
        if problems.len() > LISTED_PROBLEMS {
            let _ = writeln!(out, "  … and {} more", problems.len() - LISTED_PROBLEMS);
        }
    }
    if plan.changes.is_empty() && plan.invalid.is_empty() && plan.orphaned.is_empty() {
        out.push_str("  No field-level changes; stored content fits.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use storage::prelude::*;
    use storage::{sqlite::SqliteRepository, CreateRecord, UpdateRecord};

    const BASE: &str = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      legacy_note: {type: text}
      sections:
        type: collection
        fields:
          topic:
            type: select
            options: {news: News}
"#;

    #[tokio::test]
    async fn duplicate_existing_singletons_refuse_startup_and_reload() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        for name in ["First", "Second"] {
            repository
                .create(&CreateRecord {
                    record_type: "project_settings".to_string(),
                    data: json!({"name": name}),
                    locale: None,
                    base_id: None,
                    created_by: None,
                })
                .await
                .unwrap();
        }
        let yaml = "singletons:\n  project_settings:\n    name: Settings\n    singular_name: Settings\n    fields:\n      name: {type: text}\n";
        let registry = parse_registry(yaml).unwrap();
        let startup = evaluate(&repository, &registry, yaml).await.err().unwrap();
        assert!(startup.to_string().contains("multiple records"));
        let reload = evaluate_reload(&repository, &registry, &registry)
            .await
            .err()
            .unwrap();
        assert!(reload.to_string().contains("multiple records"));
    }

    async fn start(
        repository: &SqliteRepository,
        yaml: &str,
        acknowledge: bool,
    ) -> Result<Option<String>, BoxError> {
        let registry = Registry::from_yaml(yaml).unwrap();
        check(repository, &registry, yaml, acknowledge).await
    }

    async fn create(repository: &SqliteRepository, data: serde_json::Value) -> String {
        let record = repository
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data,
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        record.id
    }

    #[tokio::test]
    async fn flat_vocabulary_can_only_enable_hierarchy_when_existing_edges_are_acyclic() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let flat = r#"
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    hierarchical: false
    fields:
      parent: {type: relation, to: topics}
"#;
        let record = CreateRecord {
            record_type: "topics".to_owned(),
            data: json!({}),
            locale: None,
            base_id: None,
            created_by: None,
        };
        let a = repository.create(&record).await.unwrap();
        let b = repository.create(&record).await.unwrap();
        for (id, parent) in [(&a.id, &b.id), (&b.id, &a.id)] {
            repository
                .update(
                    id,
                    &UpdateRecord {
                        data: json!({"parent": parent}),
                    },
                )
                .await
                .unwrap();
        }
        start(&repository, flat, false).await.unwrap();
        let hierarchy = flat.replace("hierarchical: false", "hierarchical: true");
        let error = start(&repository, &hierarchy, true).await.unwrap_err();
        assert!(error
            .to_string()
            .contains("taxonomies.topics.fields.parent"));
        assert!(error.to_string().contains("cycle"));
        repository
            .update(&a.id, &UpdateRecord { data: json!({}) })
            .await
            .unwrap();
        start(&repository, &hierarchy, false).await.unwrap();
    }

    #[tokio::test]
    async fn unreadable_stored_definition_needs_acknowledgement_for_any_change() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        assert!(start(&repository, BASE, false).await.unwrap().is_none());
        // Removed fields cannot be detected without the stored definition, so a
        // change must be acknowledged explicitly instead of passing silently.
        repository
            .set_metadata("schema_definition", "{not json")
            .await
            .unwrap();
        let added = BASE.replace(
            "      title: {type: text}\n",
            "      title: {type: text}\n      summary: {type: textarea}\n",
        );
        assert!(start(&repository, &added, false).await.is_err());
        assert!(start(&repository, &added, true).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn form_locale_and_kind_changes_need_acknowledgement_but_secret_rotation_does_not() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let schema = |form_fields: &str, supported: &str, notes_kind: &str, notify: &str| {
            let notes = "  notes:\n    name: Notes\n    singular_name: Note\n    fields:\n      title: {type: text}\n";
            let types = if notes_kind == "collections" {
                format!("collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {{type: text}}\n{notes}")
            } else {
                format!("collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {{type: text}}\n{notes_kind}:\n{notes}")
            };
            format!(
                "locales:\n  default: en\n  supported: [{supported}]\n{types}forms:\n  contact:\n    name: Contact\n    notify:\n      to: [{notify}]\n    fields:\n      name: {{type: text}}\n{form_fields}"
            )
        };
        let base = schema("", "en, pl", "collections", "ops@example.test");
        assert!(start(&repository, &base, false).await.unwrap().is_none());

        // Rotating an operator setting (the notification address) is not a schema change.
        let rotated = schema("", "en, pl", "collections", "new-ops@example.test");
        assert!(start(&repository, &rotated, false).await.unwrap().is_none());

        // A changed form needs an explicit acknowledgement.
        let form_changed = schema(
            "      email: {type: text}\n",
            "en, pl",
            "collections",
            "new-ops@example.test",
        );
        assert!(start(&repository, &form_changed, false).await.is_err());
        assert!(start(&repository, &form_changed, true)
            .await
            .unwrap()
            .is_some());

        // Removing a locale needs one too.
        let locale_removed = schema(
            "      email: {type: text}\n",
            "en",
            "collections",
            "new-ops@example.test",
        );
        assert!(start(&repository, &locale_removed, false).await.is_err());
        assert!(start(&repository, &locale_removed, true).await.is_ok());

        // Moving a record type between kinds, here collection to singleton, needs one too.
        let kind_changed = schema(
            "      email: {type: text}\n",
            "en",
            "singletons",
            "new-ops@example.test",
        );
        assert!(start(&repository, &kind_changed, false).await.is_err());
        assert!(start(&repository, &kind_changed, true).await.is_ok());
    }

    #[tokio::test]
    async fn a_checkpoint_read_before_another_instance_recorded_is_not_written() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        assert!(start(&repository, BASE, false).await.unwrap().is_none());

        // This instance reads the checkpoint and prepares a compatible change.
        let ours = BASE.replace(
            "      title: {type: text}\n",
            "      title: {type: text}\n      summary: {type: textarea}\n",
        );
        let ours_registry = Registry::from_yaml(&ours).unwrap();
        let prepared = evaluate(&repository, &ours_registry, &ours).await.unwrap();

        // Another instance records a different schema first.
        let theirs = BASE.replace(
            "      title: {type: text}\n",
            "      title: {type: text}\n      teaser: {type: textarea}\n",
        );
        assert!(start(&repository, &theirs, false).await.unwrap().is_some());

        // Ours must not overwrite theirs.
        let error = prepared.record(&repository).await.err().unwrap();
        assert!(error
            .to_string()
            .contains("changed while this change was being applied"));
        let stored = repository
            .get_metadata("schema_definition")
            .await
            .unwrap()
            .unwrap();
        assert!(stored.contains("teaser") && !stored.contains("summary"));
    }

    #[tokio::test]
    async fn formatting_and_compatible_changes_start_without_acknowledgement() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        assert!(start(&repository, BASE, false).await.unwrap().is_none());
        create(
            &repository,
            json!({"title": "Kept", "sections": [{"topic": "news"}]}),
        )
        .await;
        let commented = format!("# Editorial types\n{BASE}");
        assert!(start(&repository, &commented, false)
            .await
            .unwrap()
            .is_none());

        let added = BASE.replace(
            "      title: {type: text}\n",
            "      title: {type: text, admin: {label: Headline}}\n      summary: {type: textarea}\n",
        );
        let report = start(&repository, &added, false).await.unwrap().unwrap();
        assert!(
            report.contains("safe     articles.summary: field added"),
            "{report}"
        );
        assert!(
            report.contains("safe     articles.title: editor presentation changed"),
            "{report}"
        );
        assert!(start(&repository, &added, false).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn hashes_from_before_normalisation_are_replaced_without_a_check() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        repository
            .set_metadata(HASH_KEY, &sha256(BASE))
            .await
            .unwrap();
        assert!(start(&repository, BASE, false).await.unwrap().is_none());
        let registry = Registry::from_yaml(BASE).unwrap();
        assert_eq!(
            repository.get_metadata(HASH_KEY).await.unwrap(),
            Some(sha256(&evolution::normalised(&registry).unwrap()))
        );
        assert!(repository
            .get_metadata(DEFINITION_KEY)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn invalid_drafts_and_published_snapshots_refuse_even_when_acknowledged() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        start(&repository, BASE, false).await.unwrap();
        let stored_hash = repository.get_metadata(HASH_KEY).await.unwrap();
        let id = create(&repository, json!({"sections": [{"topic": "news"}]})).await;
        assert!(repository.publish(&id).await.unwrap());
        let multiple = BASE.replace("type: select", "type: select\n            multiple: true");

        let error = start(&repository, &multiple, true)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("checked  articles.sections.topic: field definition changed"),
            "{error}"
        );
        assert!(
            error.contains(&format!(
                "current document '{id}' (articles) at 'sections[0].topic'"
            )),
            "{error}"
        );
        assert!(
            error.contains("ACCEPT_SCHEMA_CHANGE does not override"),
            "{error}"
        );
        assert_eq!(
            repository.get_metadata(HASH_KEY).await.unwrap(),
            stored_hash
        );

        repository
            .update(
                &id,
                &UpdateRecord {
                    data: json!({"sections": [{"topic": ["news"]}]}),
                },
            )
            .await
            .unwrap();
        let error = start(&repository, &multiple, true)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("published snapshot"), "{error}");
        assert!(!error.contains("current document"), "{error}");

        assert!(repository.publish(&id).await.unwrap());
        assert!(start(&repository, &multiple, false)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn removed_fields_and_types_with_values_need_acknowledgement_and_keep_the_values() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let with_pages = format!(
            "{BASE}  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {{type: text}}\n"
        );
        start(&repository, &with_pages, false).await.unwrap();
        let id = create(
            &repository,
            json!({"title": "Old", "legacy_note": "Keep me"}),
        )
        .await;
        repository
            .create(&CreateRecord {
                record_type: "pages".to_string(),
                data: json!({"title": "About"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        let removed = BASE.replace("      legacy_note: {type: text}\n", "");

        let error = start(&repository, &removed, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("removed  articles.legacy_note: field removed"),
            "{error}"
        );
        assert!(
            error.contains("removed  pages: record type removed"),
            "{error}"
        );
        assert!(
            error.contains(&format!(
                "current document '{id}' (articles) at 'legacy_note': unknown field"
            )),
            "{error}"
        );
        assert!(error.contains("(pages): record type removed"), "{error}");
        assert!(error.contains("ACCEPT_SCHEMA_CHANGE=1"), "{error}");

        let report = start(&repository, &removed, true).await.unwrap().unwrap();
        assert!(
            report.contains("Values no longer in the schema (2)"),
            "{report}"
        );
        let record = repository.read(&id).await.unwrap().unwrap();
        assert_eq!(record.data["legacy_note"], "Keep me");
    }

    #[tokio::test]
    async fn unchanged_startup_purges_legacy_secrets_from_stored_checkpoint() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let yaml = format!(
            "{BASE}webhooks:\n  - name: deploy\n    url: https://secret.example/hook\n    secret: top-secret-signing-key\n    events: [record.published]\n"
        );
        // First startup records the clean normalised checkpoint.
        assert!(start(&repository, &yaml, false).await.unwrap().is_none());

        // Simulate a legacy checkpoint written before webhook secrets were stripped.
        let raw_registry = Registry::from_yaml(&yaml).unwrap();
        let raw_with_secret = serde_json::to_string(&raw_registry).unwrap();
        assert!(raw_with_secret.contains("top-secret-signing-key"));
        repository
            .set_metadata(DEFINITION_KEY, &raw_with_secret)
            .await
            .unwrap();

        // Next startup sees Decision::Unchanged and must re-normalise away the secret.
        assert!(start(&repository, &yaml, false).await.unwrap().is_none());
        let cleaned = repository
            .get_metadata(DEFINITION_KEY)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !cleaned.contains("top-secret-signing-key"),
            "legacy webhook secret must be purged from schema_definition: {cleaned}"
        );
    }

    #[tokio::test]
    async fn refused_startup_still_purges_legacy_secrets_from_stored_checkpoint() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let initial = format!(
            "{BASE}      extra: {{type: text}}\nwebhooks:\n  - name: deploy\n    url: https://secret.example/hook\n    secret: legacy-secret-on-refused-start\n    events: [record.published]\n"
        );
        assert!(start(&repository, &initial, false).await.unwrap().is_none());
        repository
            .create(&CreateRecord {
                record_type: "articles".into(),
                data: serde_json::json!({"title": "Hello", "extra": "kept"}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();

        // Inject a legacy unnormalised checkpoint containing the secret.
        let raw_registry = Registry::from_yaml(&initial).unwrap();
        let raw_with_secret = serde_json::to_string(&raw_registry).unwrap();
        repository
            .set_metadata(DEFINITION_KEY, &raw_with_secret)
            .await
            .unwrap();

        // Next startup drops `extra` without ACCEPT_SCHEMA_CHANGE=1 -> refused, yet secret is purged!
        let err = start(&repository, BASE, false).await.unwrap_err();
        assert!(err.to_string().contains("ACCEPT_SCHEMA_CHANGE=1"), "{err}");
        let cleaned = repository
            .get_metadata(DEFINITION_KEY)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !cleaned.contains("legacy-secret-on-refused-start"),
            "legacy secret must be purged even when startup is refused: {cleaned}"
        );
    }

    /// The digest of the schema is stored: if it changed with a library upgrade, every
    /// existing site would report a schema change on start.
    #[test]
    fn the_stored_schema_digest_is_lower_case_sha_256() {
        assert_eq!(
            sha256("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
