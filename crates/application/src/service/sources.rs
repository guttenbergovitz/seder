//! Copies the items of external sources into records (ADR 0102).

use crate::{
    record_write_error,
    sources::{Fetched, SourceClient, SourceError},
    webhooks::unix_now,
    AccessScope, ApplicationError, ContentService, FieldAccess, Record, SearchScope, StorageError,
    TypePolicy,
};
use schema::source::SourceDefinition;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};
use storage::{SourceItem, SourceUpdateCommand, SourceVersion};

/// Records read and written between two lease extensions.
const BATCH: usize = 200;
const LEASE_SECONDS: i64 = 15 * 60;
/// A failed run is repeated after this long, or after the source's own period if shorter.
const RETRY_SECONDS: i64 = 60 * 60;
/// Rejected items described in a report; the rest are counted.
const MAX_REJECTED: usize = 20;
/// Records named in a notice or an email; the rest are counted.
const MAX_NAMED: usize = 50;

/// A record that is no longer public because its item left the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithdrawnItem {
    /// Record identifier.
    pub record_id: String,
    /// The record's label.
    pub label: String,
}

/// What one run of a source did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceReport {
    /// Items read from the source.
    pub fetched: usize,
    /// Records created.
    pub created: usize,
    /// Records changed, including those that returned to the source.
    pub updated: usize,
    /// Items whose record an editor deleted. They are not created again.
    pub deleted_here: usize,
    /// Records unpublished because their item is gone.
    pub withdrawn: Vec<WithdrawnItem>,
    /// Items that disappeared but wait for confirmation, because they are too many.
    pub held: usize,
    /// Labels of the first held items.
    pub held_labels: Vec<String>,
    /// Items that could not be stored.
    pub rejected: usize,
    /// The first of the reasons for `rejected`.
    pub rejections: Vec<String>,
    /// Why the run stopped, if it did.
    pub error: Option<String>,
}

impl SourceReport {
    fn reject(&mut self, reason: String) {
        self.rejected += 1;
        if self.rejections.len() < MAX_REJECTED {
            self.rejections.push(reason);
        }
    }

    /// The report as stored with the run.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "fetched": self.fetched,
            "created": self.created,
            "updated": self.updated,
            "deleted_here": self.deleted_here,
            "withdrawn": self.withdrawn.len(),
            "held": self.held,
            "held_labels": self.held_labels,
            "rejected": self.rejected,
            "rejections": self.rejections,
            "error": self.error,
        })
    }
}

enum Change {
    Created,
    Updated,
    Unchanged,
    DeletedHere,
}

/// Why a run stopped early.
enum Stop {
    Source(SourceError),
    Application(ApplicationError),
    LostLease,
}

impl From<ApplicationError> for Stop {
    fn from(error: ApplicationError) -> Self {
        Self::Application(error)
    }
}

impl From<StorageError> for Stop {
    fn from(error: StorageError) -> Self {
        Self::Application(ApplicationError::Storage(error))
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(error) => error.fmt(formatter),
            Self::Application(error) => error.fmt(formatter),
            Self::LostLease => formatter.write_str("another server took over this source"),
        }
    }
}

/// The record that holds an item. Derived from the item, so a run interrupted between
/// creating a record and remembering it finds that record again.
fn record_id(source: &str, external_id: &str) -> String {
    let digest = Sha256::digest(format!("{source}\0{external_id}"));
    hex(&digest[..16])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// The email about a run, if it has news. A state that lasts is announced once.
fn announcement(name: &str, report: &SourceReport, previous: &Value) -> Option<(String, String)> {
    let mut body = String::new();
    let mut subject = None;
    if let Some(error) = &report.error {
        if previous["error"].is_null() {
            subject = Some(format!("Source {name} cannot be read"));
            let _ = writeln!(body, "{error}.\nThe content in Seder stays as it was.\n");
        }
    }
    if report.error.is_none() && !previous["error"].is_null() {
        subject = Some(format!("Source {name} can be read again"));
        let _ = writeln!(
            body,
            "The source answers again and the content is up to date.\n"
        );
    }
    if report.held > 0 && previous["held"].as_u64().unwrap_or(0) == 0 {
        subject = Some(format!("Source {name}: {} items disappeared", report.held));
        let _ = writeln!(
            body,
            "{} items are no longer in the source. That is more than a fifth, so nothing was \
             withdrawn. Confirm it in the admin under Settings, External sources.\n",
            report.held
        );
        write_labels(&mut body, report.held_labels.iter(), report.held);
    }
    if !report.withdrawn.is_empty() {
        let count = report.withdrawn.len();
        subject = Some(format!("Source {name}: {count} withdrawn"));
        let _ = writeln!(body, "No longer in the source, so no longer published:\n");
        write_labels(
            &mut body,
            report.withdrawn.iter().map(|item| &item.label),
            count,
        );
    }
    subject.map(|subject| (subject, body))
}

fn write_labels<'a>(body: &mut String, labels: impl Iterator<Item = &'a String>, count: usize) {
    for label in labels.take(MAX_NAMED) {
        let _ = writeln!(body, "- {label}");
    }
    if count > MAX_NAMED {
        let _ = writeln!(body, "and {} more", count - MAX_NAMED);
    }
}

fn has_failed(run: &storage::SourceRun) -> bool {
    run.report
        .as_deref()
        .and_then(|report| serde_json::from_str::<Value>(report).ok())
        .is_some_and(|report| !report["error"].is_null())
}

struct Run<'a> {
    name: &'a str,
    owner: String,
    source: &'a SourceDefinition,
}

impl ContentService {
    /// Fields a source fills are read-only for everybody, and only the source creates records.
    pub(crate) fn restrict_to_source(
        &self,
        record_type: &str,
        mut policy: TypePolicy,
    ) -> TypePolicy {
        let source = self
            .registry
            .sources
            .values()
            .find(|source| source.record_type == record_type);
        if let Some(source) = source {
            policy.create = AccessScope::None;
            for (field, _) in source.owned_fields() {
                if policy.field_access(field) == FieldAccess::Editable {
                    policy
                        .field_rules
                        .insert(field.to_string(), FieldAccess::ReadOnly);
                }
            }
        }
        policy
    }

    /// Runs every source whose period has passed. Failures are stored with the run and logged.
    // ponytail: one source after another; run them side by side if a slow one delays the rest.
    pub async fn run_due_sources(&self) {
        for (name, source) in &self.registry.sources {
            let due = match self.repository.source_run(name).await {
                Ok(run) => run.is_none_or(|run| {
                    let every = source.every.seconds().cast_signed();
                    let wait = if has_failed(&run) {
                        every.min(RETRY_SECONDS)
                    } else {
                        every
                    };
                    run.finished_at.is_none() || unix_now() - run.started_at >= wait
                }),
                Err(error) => {
                    tracing::error!(source = %name, error = %error, "Source state could not be read");
                    false
                }
            };
            if !due {
                continue;
            }
            self.sync_source_logged(name, false).await;
        }
    }

    /// [`ContentService::sync_source`] for callers with nobody waiting for the report.
    pub async fn sync_source_logged(&self, name: &str, confirm: bool) {
        match self.sync_source(name, confirm).await {
            Ok(None) => {}
            Ok(Some(report)) => {
                let report = report.to_json();
                if report["error"].is_null() {
                    tracing::info!(source = %name, %report, "Source synchronised");
                } else {
                    tracing::warn!(source = %name, %report, "Source synchronisation failed");
                }
            }
            Err(error) => {
                tracing::error!(source = %name, error = %error, "Source synchronisation failed");
            }
        }
    }

    /// The latest run of a source.
    ///
    /// # Errors
    ///
    /// Fails if the repository fails.
    pub async fn source_run(
        &self,
        name: &str,
    ) -> Result<Option<storage::SourceRun>, ApplicationError> {
        self.repository
            .source_run(name)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Records withdrawn by `name` whose notice nobody has dismissed, latest first.
    ///
    /// # Errors
    ///
    /// Fails if the repository fails.
    pub async fn source_notices(&self, name: &str) -> Result<Vec<Record>, ApplicationError> {
        let ids: Vec<String> = self
            .repository
            .missing_source_items(name)
            .await
            .map_err(ApplicationError::Storage)?
            .into_iter()
            .filter(|item| !item.acknowledged)
            .take(MAX_NAMED)
            .map(|item| item.record_id)
            .collect();
        let mut records = self
            .repository
            .read_batch(&ids)
            .await
            .map_err(ApplicationError::Storage)?;
        Ok(ids.iter().filter_map(|id| records.remove(id)).collect())
    }

    /// Records of a type filled by a source whose item has left it; `None` for other types.
    pub(crate) async fn missing_records(
        &self,
        record_type: &str,
    ) -> Result<Option<HashSet<String>>, ApplicationError> {
        let source = self
            .registry
            .sources
            .iter()
            .find(|(_, source)| source.record_type == record_type);
        let Some((name, _)) = source else {
            return Ok(None);
        };
        let missing = self
            .repository
            .missing_source_items(name)
            .await
            .map_err(ApplicationError::Storage)?;
        Ok(Some(
            missing.into_iter().map(|item| item.record_id).collect(),
        ))
    }

    /// Dismisses the notice about one withdrawn record. Returns `false` when there is none.
    ///
    /// # Errors
    ///
    /// Fails if the repository fails.
    pub async fn dismiss_source_notice(
        &self,
        name: &str,
        record_id: &str,
    ) -> Result<bool, ApplicationError> {
        self.repository
            .acknowledge_source_item(name, record_id)
            .await
            .map_err(ApplicationError::Storage)
    }

    /// Copies `name` now. `confirm` withdraws missing items however many they are. Returns
    /// `None` while another run of the same source is in progress.
    ///
    /// # Errors
    ///
    /// Fails if the source is not declared or the outcome cannot be stored. A failure of the
    /// source itself is part of the report.
    pub async fn sync_source(
        &self,
        name: &str,
        confirm: bool,
    ) -> Result<Option<SourceReport>, ApplicationError> {
        let source = self
            .registry
            .sources
            .get(name)
            .ok_or_else(|| ApplicationError::NotFound(format!("unknown source '{name}'")))?;
        let mut owner = [0_u8; 16];
        getrandom::fill(&mut owner)
            .map_err(|error| ApplicationError::Storage(StorageError::from(error.to_string())))?;
        let run = Run {
            name,
            owner: hex(&owner),
            source,
        };
        if !self.hold_lease(&run).await? {
            return Ok(None);
        }
        let previous = self
            .source_run(name)
            .await?
            .and_then(|run| serde_json::from_str(&run.report?).ok())
            .unwrap_or(Value::Null);
        let mut report = SourceReport::default();
        if let Err(stop) = self.run_source(&run, confirm, &mut report).await {
            report.error = Some(stop.to_string());
        }
        self.repository
            .finish_source_run(name, &run.owner, unix_now(), &report.to_json().to_string())
            .await
            .map_err(ApplicationError::Storage)?;
        if let Some((subject, body)) = announcement(name, &report, &previous) {
            let mailer = crate::mailer::Mailer::from_env();
            for address in &source.notify {
                // The dashboard keeps the notice, so a lost email hides nothing.
                if let Err(error) = mailer.send_text(address, &subject, body.clone()).await {
                    tracing::error!(source = %name, error = %error, "Source email was not sent");
                }
            }
        }
        Ok(Some(report))
    }

    async fn hold_lease(&self, run: &Run<'_>) -> Result<bool, ApplicationError> {
        let now = unix_now();
        self.repository
            .claim_source_run(run.name, &run.owner, now, now + LEASE_SECONDS)
            .await
            .map_err(ApplicationError::Storage)
    }

    async fn fetch_source(&self, source: &SourceDefinition) -> Result<Fetched, Stop> {
        let source = source.clone();
        let fields = self
            .registry
            .get_type(&source.record_type)
            .map_or_default(|definition| definition.fields.clone());
        tokio::task::spawn_blocking(move || SourceClient::new(&source)?.fetch_all(&fields))
            .await
            .map_err(|error| Stop::from(StorageError::from(error.to_string())))?
            .map_err(Stop::Source)
    }

    async fn run_source(
        &self,
        run: &Run<'_>,
        confirm: bool,
        report: &mut SourceReport,
    ) -> Result<(), Stop> {
        let fetched = self.fetch_source(run.source).await?;
        report.fetched = fetched.items.len();
        let known: HashMap<String, SourceItem> = self
            .repository
            .source_items(run.name)
            .await?
            .into_iter()
            .map(|item| (item.external_id.clone(), item))
            .collect();
        let items: Vec<(&String, &Map<String, Value>)> = fetched.items.iter().collect();
        for batch in items.chunks(BATCH) {
            if !self.hold_lease(run).await? {
                return Err(Stop::LostLease);
            }
            self.store_batch(run, batch, &known, report).await?;
        }
        if !fetched.unusable.is_empty() {
            // Such an item cannot be told from a missing one, so nothing is withdrawn.
            for reason in fetched.unusable {
                report.reject(reason);
            }
            return Ok(());
        }
        self.withdraw_missing(run, &fetched.items, &known, confirm, report)
            .await
    }

    async fn store_batch(
        &self,
        run: &Run<'_>,
        batch: &[(&String, &Map<String, Value>)],
        known: &HashMap<String, SourceItem>,
        report: &mut SourceReport,
    ) -> Result<(), Stop> {
        let ids: Vec<String> = batch
            .iter()
            .map(|(external_id, _)| {
                known.get(*external_id).map_or_else(
                    || record_id(run.name, external_id),
                    |item| item.record_id.clone(),
                )
            })
            .collect();
        let drafts = self.repository.read_batch(&ids).await?;
        let live = self.repository.read_published_batch(&ids).await?;
        for ((external_id, values), id) in batch.iter().zip(&ids) {
            let item = known.get(*external_id);
            let stored = self
                .store_item(run, id, values, item, drafts.get(id), live.get(id))
                .await;
            match stored {
                Ok(Change::DeletedHere) => {
                    report.deleted_here += 1;
                    continue;
                }
                Ok(Change::Created) => report.created += 1,
                Ok(Change::Updated) => report.updated += 1,
                Ok(Change::Unchanged) => {}
                Err(error @ ApplicationError::Storage(_)) => return Err(error.into()),
                Err(error) => {
                    report.reject(format!("{external_id}: {error}"));
                    continue;
                }
            }
            if item.is_none_or(|item| item.missing_since.is_some()) {
                let item = SourceItem {
                    external_id: (*external_id).clone(),
                    record_id: id.clone(),
                    missing_since: None,
                    withdrawn_revision: None,
                    acknowledged: false,
                };
                self.repository.save_source_item(run.name, &item).await?;
            }
        }
        Ok(())
    }

    async fn store_item(
        &self,
        run: &Run<'_>,
        id: &str,
        values: &Map<String, Value>,
        item: Option<&SourceItem>,
        draft: Option<&Record>,
        live: Option<&Record>,
    ) -> Result<Change, ApplicationError> {
        let record_type = run.source.record_type.as_str();
        let Some(draft) = draft else {
            if item.is_some() {
                return Ok(Change::DeletedHere);
            }
            let data = self.with_source_values(record_type, &json!({}), values);
            let record = self.create_draft_with_id(id, record_type, data).await?;
            self.publish_snapshot(&record).await?;
            return Ok(Change::Created);
        };
        // What the public should see: the live version, the one withdrawn while the item was
        // missing, or a draft left by a run that stopped before publishing it. A record that
        // an editor unpublished stays unpublished.
        let live_before = match (live, item) {
            (Some(live), _) => Some(live.data.clone()),
            (None, None) => Some(draft.data.clone()),
            (None, Some(item)) => match item.withdrawn_revision {
                Some(revision) => self
                    .repository
                    .get_revision(id, revision)
                    .await
                    .map_err(ApplicationError::Storage)?
                    .map(|revision| revision.data),
                None => None,
            },
        };
        let live_after = live_before
            .map(|data| self.with_source_values(record_type, &data, values))
            .filter(|data| live.is_none_or(|live| live.data != *data));
        let draft_after = self.with_source_values(record_type, &draft.data, values);
        if live_after.is_none() && draft_after == draft.data {
            return Ok(Change::Unchanged);
        }
        self.write_source_update(draft, live_after, draft_after)
            .await?;
        Ok(Change::Updated)
    }

    /// `data` with the source's values in place, normalised like an editor's save.
    fn with_source_values(
        &self,
        record_type: &str,
        data: &Value,
        values: &Map<String, Value>,
    ) -> Value {
        let mut merged = data.as_object().cloned().unwrap_or_default();
        for (field, value) in values {
            if value.is_null() {
                merged.remove(field);
            } else {
                merged.insert(field.clone(), value.clone());
            }
        }
        let mut merged = Value::Object(merged);
        if merged != *data {
            self.prepare_record(record_type, &mut merged);
        }
        merged
    }

    async fn write_source_update(
        &self,
        draft: &Record,
        live_after: Option<Value>,
        draft_after: Value,
    ) -> Result<(), ApplicationError> {
        let next_revision = self
            .repository
            .list_revisions(&draft.id)
            .await
            .map_err(ApplicationError::Storage)?
            .iter()
            .map(|revision| revision.revision)
            .max()
            .unwrap_or(draft.revision)
            + 1;
        let version = |data: &Value, source| {
            Ok::<_, ApplicationError>(SourceVersion {
                references: self.validate_shape(&draft.record_type, data)?,
                claims: self.slug_claims(
                    &draft.record_type,
                    data,
                    storage::ClaimScope::Record,
                    source,
                    draft.locale.as_deref(),
                ),
                data: data.clone(),
            })
        };
        let live = live_after
            .as_ref()
            .map(|data| version(data, storage::ClaimSource::Published))
            .transpose()?;
        let live_record = live_after.map(|data| Record {
            data,
            revision: next_revision,
            ..draft.clone()
        });
        let same = live_record
            .as_ref()
            .is_some_and(|live| live.data == draft_after);
        let new_draft = (!same)
            .then(|| version(&draft_after, storage::ClaimSource::Draft))
            .transpose()?;
        let outbox = match &live_record {
            Some(live) => self.outbox(schema::WebhookEvent::RecordPublished, live)?,
            None => Vec::new(),
        };
        self.repository
            .apply_source_update(SourceUpdateCommand {
                id: &draft.id,
                expected_revision: draft.revision,
                next_revision,
                live,
                draft: new_draft,
                outbox,
            })
            .await
            .map_err(record_write_error)?;
        if let Some(live) = &live_record {
            self.index_record(live, SearchScope::Published).await;
            self.notify_change(format!(
                "content({}): publish {}",
                live.record_type, live.id
            ));
        }
        let draft = Record {
            data: draft_after,
            ..draft.clone()
        };
        self.index_record(&draft, SearchScope::Draft).await;
        Ok(())
    }

    async fn withdraw_missing(
        &self,
        run: &Run<'_>,
        fetched: &BTreeMap<String, Map<String, Value>>,
        known: &HashMap<String, SourceItem>,
        confirm: bool,
        report: &mut SourceReport,
    ) -> Result<(), Stop> {
        let mut missing: Vec<&SourceItem> = known
            .values()
            .filter(|item| !fetched.contains_key(&item.external_id))
            .collect();
        missing.sort_by(|a, b| a.external_id.cmp(&b.external_id));
        let present_before = known
            .values()
            .filter(|item| item.missing_since.is_none())
            .count();
        let is_new = |item: &SourceItem| item.missing_since.is_none();
        if missing.iter().any(|item| is_new(item)) {
            // A list that changes while its pages are read can skip an item. Only items
            // absent from a second reading are gone.
            let again = self.fetch_source(run.source).await?;
            missing.retain(|item| !again.items.contains_key(&item.external_id));
        }
        let new = missing.iter().filter(|item| is_new(item)).count();
        if new * 5 > present_before && !confirm {
            report.held = new;
            let ids: Vec<String> = missing
                .iter()
                .filter(|item| is_new(item))
                .take(MAX_NAMED)
                .map(|item| item.record_id.clone())
                .collect();
            let records = self.repository.read_batch(&ids).await?;
            report.held_labels = ids
                .iter()
                .filter_map(|id| records.get(id))
                .map(|record| self.record_label(record))
                .collect();
            return Ok(());
        }
        for batch in missing.chunks(BATCH) {
            if !self.hold_lease(run).await? {
                return Err(Stop::LostLease);
            }
            let ids: Vec<String> = batch.iter().map(|item| item.record_id.clone()).collect();
            let live = self.repository.read_published_batch(&ids).await?;
            for item in batch {
                self.withdraw(run, item, live.get(&item.record_id), report)
                    .await?;
            }
        }
        Ok(())
    }

    async fn withdraw(
        &self,
        run: &Run<'_>,
        item: &SourceItem,
        live: Option<&Record>,
        report: &mut SourceReport,
    ) -> Result<(), Stop> {
        if live.is_none() && item.missing_since.is_some() {
            return Ok(());
        }
        // Saved first: a run that stops here finds the record still public and withdraws it.
        let saved = SourceItem {
            missing_since: item.missing_since.or_else(|| Some(unix_now())),
            withdrawn_revision: live.map(|record| record.revision),
            // Nobody has to be told about a record that was not public.
            acknowledged: live.is_none(),
            ..item.clone()
        };
        self.repository.save_source_item(run.name, &saved).await?;
        let Some(live) = live else {
            return Ok(());
        };
        let audit = self.build_audit_event(
            None,
            &format!("source:{}", run.name),
            "record.unpublished",
            &live.record_type,
            &live.id,
            json!({"reason": "missing from the source", "external_id": item.external_id}),
        )?;
        self.unpublish_audited(&live.id, &audit).await?;
        report.withdrawn.push(WithdrawnItem {
            record_id: live.id.clone(),
            label: self.record_label(live),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Arc, Role};
    use std::{
        io::{BufRead as _, BufReader, Write as _},
        net::TcpListener,
        sync::Mutex,
    };
    use storage::sqlite::SqliteRepository;

    /// What the pretend PIM answers. Two items a page.
    #[derive(Default)]
    struct Pim {
        items: Vec<Value>,
        refuse: bool,
        next: Option<String>,
    }

    type Shared = Arc<Mutex<Pim>>;

    /// Answers one request with `status` and a JSON body.
    fn answer(pim: &Shared, head: &str) -> (u16, String) {
        let pim = pim.lock().unwrap();
        if pim.refuse || !head.to_lowercase().contains("x-api-key: s3cret\r\n") {
            return (401, String::new());
        }
        let page: usize = head
            .split_once("?page=")
            .and_then(|(_, rest)| rest.split(' ').next()?.parse().ok())
            .unwrap_or(0);
        let more = pim.items.len() > (page + 1) * 2;
        let next = more.then(|| format!("/ships?page={}", page + 1));
        let items: Vec<&Value> = pim.items.iter().skip(page * 2).take(2).collect();
        let body = json!({"results": items, "next": pim.next.clone().or(next)});
        (200, body.to_string())
    }

    fn serve(listener: &TcpListener, pim: &Shared) {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).unwrap(), 0);
            }
            let (status, body) = answer(pim, &head);
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    }

    async fn setup(count: usize) -> (ContentService, Shared) {
        std::env::set_var("SEDER_TEST_SOURCE_KEY", "s3cret");
        let pim = Shared::default();
        pim.lock().unwrap().items = (0..count)
            .map(|n| json!({"sku": n, "name": format!("Ship {n}"), "cost": 9}))
            .collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let served = Arc::clone(&pim);
        std::thread::spawn(move || serve(&listener, &served));
        let registry = schema::Registry::from_yaml(&format!(
            "collections:\n  ships:\n    name: Ships\n    singular_name: Ship\n    fields:\n      title: {{ type: text, required: true, max_length: 20 }}\n      slug: {{ type: slug, uses: title, required: true }}\n      note: {{ type: textarea }}\nsources:\n  fleet:\n    type: ships\n    url: http://{address}/ships\n    every: 10m\n    auth: {{ type: header, name: X-API-Key, value: \"${{SEDER_TEST_SOURCE_KEY}}\" }}\n    items: results\n    next: next\n    map: {{ id: sku, title: name }}\n"
        ))
        .unwrap();
        schema::validate::validate_registry(&registry).unwrap();
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        (
            ContentService::new(Arc::new(registry), Arc::new(repository)),
            pim,
        )
    }

    async fn sync(service: &ContentService) -> SourceReport {
        service.sync_source("fleet", false).await.unwrap().unwrap()
    }

    fn id(external: &str) -> String {
        record_id("fleet", external)
    }

    async fn live(service: &ContentService, external: &str) -> Option<Value> {
        let record = service.repository.read_published(&id(external)).await;
        record.unwrap().map(|record| record.data)
    }

    #[tokio::test]
    async fn copies_every_page_and_only_writes_what_changed() {
        let (service, pim) = setup(5).await;
        let first = sync(&service).await;
        assert_eq!((first.fetched, first.created, first.error), (5, 5, None));
        let ship = live(&service, "4").await.unwrap();
        assert_eq!(ship, json!({"title": "Ship 4", "slug": "ship-4"}));

        let again = sync(&service).await;
        assert_eq!((again.created, again.updated), (0, 0));
        assert_eq!(service.list_revisions(&id("4")).await.unwrap().len(), 1);

        // An editor's unfinished note stays a draft while the new name goes live.
        let draft = json!({"title": "Ship 4", "slug": "ship-4", "note": "unfinished"});
        service.update_draft(&id("4"), draft).await.unwrap();
        pim.lock().unwrap().items[4]["name"] = json!("Renamed");
        assert_eq!(sync(&service).await.updated, 1);
        let ship = live(&service, "4").await.unwrap();
        assert_eq!(ship, json!({"title": "Renamed", "slug": "ship-4"}));
        let draft = service.repository.read(&id("4")).await.unwrap().unwrap();
        assert_eq!(
            (&draft.data["title"], &draft.data["note"]),
            (&json!("Renamed"), &json!("unfinished"))
        );
        assert_eq!(sync(&service).await.updated, 0);
    }

    #[tokio::test]
    async fn withdraws_missing_items_and_brings_them_back() {
        let (service, pim) = setup(6).await;
        sync(&service).await;
        let gone = pim.lock().unwrap().items.remove(5);
        let report = sync(&service).await;
        assert_eq!(
            report.withdrawn,
            [WithdrawnItem {
                record_id: id("5"),
                label: "Ship 5".into()
            }]
        );
        assert!(live(&service, "5").await.is_none());
        let audit = service.repository.list_audit_events(10, 0).await.unwrap();
        assert!(audit
            .iter()
            .any(|event| event.actor_username == "source:fleet" && event.resource_id == id("5")));
        assert!(sync(&service).await.withdrawn.is_empty(), "announced once");
        let notices = service.source_notices("fleet").await.unwrap();
        assert_eq!((notices.len(), &notices[0].id), (1, &id("5")));
        let options = service
            .readable_record_options("ships", &Role::Admin, None, "", 20, &Map::new())
            .await
            .unwrap();
        assert_eq!(options.len(), 5, "a withdrawn item is not offered");

        pim.lock().unwrap().items.push(gone);
        assert_eq!(sync(&service).await.updated, 1);
        assert!(live(&service, "5").await.is_some());
        assert!(service.source_notices("fleet").await.unwrap().is_empty());

        // Two of six are too many to withdraw without a person agreeing.
        pim.lock().unwrap().items.truncate(4);
        let report = sync(&service).await;
        assert_eq!((report.held, report.withdrawn.len()), (2, 0));
        assert!(live(&service, "5").await.is_some());
        let report = service.sync_source("fleet", true).await.unwrap().unwrap();
        assert_eq!((report.held, report.withdrawn.len()), (0, 2));
        assert!(service
            .dismiss_source_notice("fleet", &id("5"))
            .await
            .unwrap());
        assert_eq!(service.source_notices("fleet").await.unwrap().len(), 1);
    }

    #[test]
    fn emails_news_once() {
        let failed = SourceReport {
            error: Some("it is down".into()),
            ..Default::default()
        };
        let (subject, body) = announcement("fleet", &failed, &Value::Null).unwrap();
        assert!(subject.contains("cannot be read") && body.contains("it is down"));
        assert!(announcement("fleet", &failed, &failed.to_json()).is_none());
        let held = SourceReport {
            held: 2,
            held_labels: vec!["Ship 4".into()],
            ..Default::default()
        };
        assert!(announcement("fleet", &held, &failed.to_json())
            .unwrap()
            .1
            .contains("- Ship 4"));
        assert!(announcement("fleet", &held, &held.to_json()).is_none());
        let item = WithdrawnItem {
            record_id: "x".into(),
            label: "Ship 5".into(),
        };
        let withdrawn = SourceReport {
            withdrawn: vec![item; 51],
            ..Default::default()
        };
        let (_, body) = announcement("fleet", &withdrawn, &withdrawn.to_json()).unwrap();
        assert!(body.contains("- Ship 5") && body.ends_with("and 1 more\n"));
        let fine = SourceReport::default();
        let (subject, _) = announcement("fleet", &fine, &failed.to_json()).unwrap();
        assert!(subject.contains("read again"));
        assert!(announcement("fleet", &fine, &fine.to_json()).is_none());
    }

    #[tokio::test]
    async fn respects_what_editors_unpublish_and_delete() {
        let (service, pim) = setup(6).await;
        sync(&service).await;
        service.unpublish(&id("0")).await.unwrap();
        service.delete_draft(&id("1")).await.unwrap();
        pim.lock().unwrap().items[0]["name"] = json!("Renamed");
        let report = sync(&service).await;
        assert_eq!(
            (report.updated, report.deleted_here, report.created),
            (1, 1, 0)
        );
        assert!(live(&service, "0").await.is_none());
    }

    #[tokio::test]
    async fn a_failed_run_changes_nothing() {
        let (service, pim) = setup(3).await;
        sync(&service).await;
        pim.lock().unwrap().refuse = true;
        let error = sync(&service).await.error.unwrap();
        assert!(error.contains("refused the credentials"), "{error}");
        {
            let mut pim = pim.lock().unwrap();
            pim.refuse = false;
            pim.next = Some("http://127.0.0.1:9/ships".into());
        }
        let error = sync(&service).await.error.unwrap();
        assert!(error.contains("different scheme, host or port"), "{error}");
        {
            let mut pim = pim.lock().unwrap();
            pim.next = None;
            for item in &mut pim.items {
                let name = item.as_object_mut().unwrap().remove("name").unwrap();
                item["label"] = name;
            }
        }
        let error = sync(&service).await.error.unwrap();
        assert!(error.contains("no item has 'name'"), "{error}");
        pim.lock().unwrap().items.clear();
        assert_eq!(sync(&service).await.held, 3);
        assert_eq!(live(&service, "0").await.unwrap()["title"], "Ship 0");
    }

    #[tokio::test]
    async fn a_bad_item_is_rejected_and_the_rest_are_stored() {
        let (service, pim) = setup(3).await;
        pim.lock().unwrap().items[1]["name"] = json!("A name far longer than the field allows");
        let report = sync(&service).await;
        assert_eq!((report.created, report.rejected), (2, 1));
        assert!(
            report.rejections[0].starts_with("1: "),
            "{:?}",
            report.rejections
        );
        // An item without an identifier could be any missing one, so nothing is withdrawn.
        pim.lock().unwrap().items[2] = json!({"name": "Nameless"});
        let report = sync(&service).await;
        assert_eq!((report.withdrawn.len(), report.held), (0, 0));
        assert!(live(&service, "2").await.is_some());
    }

    #[tokio::test]
    async fn source_fields_are_read_only_even_for_administrators() {
        let (service, _pim) = setup(0).await;
        let policy = service.resolve_policy("ships", &Role::Admin).await;
        assert!(!policy.scope_for(Action::Create).allows_any());
        assert!(!policy.is_field_writable("title"));
        assert!(policy.is_field_writable("note"));
    }
}
