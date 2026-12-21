use application::{
    query::{Direction, Operator, Predicate, PublishedQuery, Sort},
    Action, ContentService, ResolvedRecord, Role,
};
use async_graphql::{ComplexObject, Context, Enum, InputObject, Object, Result, SimpleObject};
use schema::{validate::validate, Registry};
use serde_json::Value;
use std::sync::Arc;

pub struct QueryRoot;

#[derive(Default, InputObject)]
struct ListDocumentsOptions {
    filter: Option<String>,
    locale: Option<String>,
    sort_by: Option<String>,
    sort_order: Option<String>,
    limit: Option<i32>,
    offset: Option<i32>,
    predicates: Option<Vec<ContentPredicate>>,
    order: Option<ContentOrder>,
    /// Return records that directly reference this published document.
    references_id: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum PredicateOperator {
    Equal,
    Contains,
}

#[derive(InputObject)]
struct ContentPredicate {
    field: String,
    operator: PredicateOperator,
    value: Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum SortDirection {
    Asc,
    Desc,
}

#[derive(InputObject)]
struct ContentOrder {
    field: String,
    direction: SortDirection,
}

#[derive(SimpleObject)]
struct SearchDocumentHit {
    id: String,
    #[graphql(name = "type")]
    record_type: String,
    locale: Option<String>,
    title: String,
    slug: Option<String>,
    rank: f64,
    snippet: Option<String>,
}

#[Object]
impl QueryRoot {
    /// Full-text search across published documents, with optional locale filter and prefix autocomplete (ADR 0019).
    /// Costs its effective limit times the selection, so a wide page is priced as the rows it returns.
    #[graphql(complexity = "limit.unwrap_or(20).clamp(1, 50) as usize * child_complexity")]
    // GraphQL arguments map one to one onto the fields of the query, so there are many.
    #[expect(
        clippy::too_many_arguments,
        reason = "GraphQL field arguments map one-to-one to the schema"
    )]
    async fn search_documents(
        &self,
        ctx: &Context<'_>,
        query: String,
        #[graphql(name = "type")] type_key: Option<String>,
        locale: Option<String>,
        limit: Option<i32>,
        offset: Option<i32>,
        autocomplete: Option<bool>,
    ) -> Result<Vec<SearchDocumentHit>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let limit = limit.unwrap_or(20);
        if !(1..=50).contains(&limit) {
            return Err("limit must be between 1 and 50.".into());
        }
        let offset = offset.unwrap_or(0);
        if offset < 0 {
            return Err("offset must be 0 or more.".into());
        }
        let prefix = autocomplete.unwrap_or(false);
        let page = service
            .search_page(
                query.trim(),
                type_key.as_deref(),
                locale.as_deref(),
                application::SearchScope::Published,
                prefix,
                limit as usize,
                offset as usize,
            )
            .await?;
        let hits = page.results;
        Ok(hits
            .into_iter()
            .map(|hit| SearchDocumentHit {
                id: hit.id,
                record_type: hit.record_type,
                locale: hit.locale,
                title: hit.title,
                slug: hit.slug,
                rank: hit.rank,
                snippet: hit.snippet,
            })
            .collect())
    }

    async fn validate_document(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] type_key: String,
        data: Value,
    ) -> Result<ValidationResult> {
        let registry = ctx.data::<Arc<Registry>>()?;

        match validate(&type_key, &data, registry) {
            Ok(()) => Ok(ValidationResult {
                valid: true,
                errors: vec![],
            }),
            Err(errors) => Ok(ValidationResult {
                valid: false,
                errors: errors
                    .into_iter()
                    .map(|e| FieldError {
                        path: e.path,
                        message: e.message,
                    })
                    .collect::<Vec<_>>(),
            }),
        }
    }

    /// Expands a table node into rows of equal length; a merged cell
    /// appears in every position it covers (ADR 0053).
    async fn table_grid(&self, table: Value) -> Result<Vec<Vec<TableSlot>>> {
        let grid = schema::rich_text::table_grid(&table, "table").map_err(|error| {
            async_graphql::Error::new(format!("{}: {}", error.path, error.message))
        })?;
        Ok(grid
            .into_iter()
            .map(|slots| {
                slots
                    .into_iter()
                    .map(|slot| TableSlot {
                        row: slot.row,
                        cell: slot.cell,
                        origin: slot.origin,
                        header: slot.header,
                    })
                    .collect()
            })
            .collect())
    }

    async fn publication_schedule(
        &self,
        ctx: &Context<'_>,
        id: String,
    ) -> Result<Option<PublicationSchedule>> {
        require_action(ctx, Action::Publish)?;
        let service = ctx.data::<Arc<ContentService>>()?;
        record_policy(ctx, service, &id, Action::Publish).await?;
        Ok(publication(ctx, &id)
            .await?
            .map(|state| schedule_view(&state)))
    }

    /// Returns the published singleton for a declared type.
    async fn get_singleton(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] type_key: String,
        locale: Option<String>,
    ) -> Result<Option<Document>> {
        let registry = ctx.data::<Arc<Registry>>()?;
        if !registry.singletons.contains_key(&type_key) {
            return Err(format!("Unknown singleton type '{type_key}'").into());
        }
        let service = ctx.data::<Arc<ContentService>>()?;
        let resolved = service
            .public_singleton_view_localized(&type_key, locale.as_deref())
            .await
            .map_err(|error| error.to_string())?;
        Ok(resolved.map(Document::from))
    }

    async fn get_document(
        &self,
        ctx: &Context<'_>,
        id: String,
        locale: Option<String>,
    ) -> Result<Option<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let resolved = service
            .public_record_view_localized(&id, locale.as_deref())
            .await
            .map(|found| found.map(|r| service.public_resolved_view(r)))
            .map_err(|error| error.to_string())?;
        Ok(resolved.map(Document::from))
    }

    /// Returns the published document matching `(type, slug, locale)` (ADR 0070).
    async fn get_document_by_slug(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        slug: String,
        locale: Option<String>,
    ) -> Result<Option<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let resolved = service
            .public_record_by_slug(&record_type, &slug, locale.as_deref())
            .await
            .map(|found| found.map(|r| service.public_resolved_view(r)))
            .map_err(|error| error.to_string())?;
        Ok(resolved.map(Document::from))
    }

    // ponytail: locale fallback query - finds translation or base
    async fn get_localized_document(
        &self,
        ctx: &Context<'_>,
        base_id: String,
        locale: String,
    ) -> Result<Option<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let base = service
            .public_record(&base_id)
            .await
            .map(|found| found.map(|r| service.public_record_view(r)))
            .map_err(|error| error.to_string())?;
        let record_type = match base.as_ref() {
            Some(record) => record.record_type.clone(),
            None => return Ok(None),
        };

        // Search for translation
        let records = service
            .public_records(&record_type)
            .await
            .map(|list| {
                list.into_iter()
                    .map(|r| service.public_record_view(r))
                    .collect::<Vec<_>>()
            })
            .map_err(|error| error.to_string())?;
        let record = records
            .into_iter()
            .find(|record| {
                record.base_id.as_ref() == Some(&base_id) && record.locale.as_ref() == Some(&locale)
            })
            .or(base);
        match record {
            Some(record) => {
                // Resolution can fill a hidden field from a visible fallback, so the
                // public view is applied again after it.
                let resolved = service
                    .resolve_record(record)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Some(service.public_resolved_view(resolved).into()))
            }
            None => Ok(None),
        }
    }

    /// Costs its effective limit times the selection, so a wide page is priced as the rows it returns.
    #[graphql(
        complexity = "options.as_ref().and_then(|o| o.limit).unwrap_or(10).clamp(1, 100) as usize * child_complexity"
    )]
    async fn list_documents(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        options: Option<ListDocumentsOptions>,
    ) -> Result<Vec<Document>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let ListDocumentsOptions {
            filter,
            locale,
            sort_by,
            sort_order,
            limit,
            offset,
            predicates,
            order,
            references_id,
        } = options.unwrap_or_default();
        let limit = limit.unwrap_or(10);
        if !(1..=100).contains(&limit) {
            return Err("limit must be between 1 and 100.".into());
        }
        let offset = offset.unwrap_or(0);
        if offset < 0 {
            return Err("offset must be 0 or more.".into());
        }

        let filter_value = filter
            .map(|f| serde_json::from_str::<Value>(&f))
            .transpose()
            .map_err(|e| format!("Invalid filter JSON: {}", e))?;

        let sort = if let Some(order) = &order {
            if sort_by.is_some() || sort_order.is_some() {
                return Err("order cannot be combined with sortBy or sortOrder".into());
            }
            Some(Sort {
                field: &order.field,
                direction: match order.direction {
                    SortDirection::Asc => Direction::Ascending,
                    SortDirection::Desc => Direction::Descending,
                },
            })
        } else {
            sort_by.as_deref().map(|field| Sort {
                field,
                direction: if sort_order
                    .as_deref()
                    .unwrap_or("asc")
                    .eq_ignore_ascii_case("asc")
                {
                    Direction::Ascending
                } else {
                    Direction::Descending
                },
            })
        };
        let predicates: Vec<_> = predicates
            .unwrap_or_default()
            .into_iter()
            .map(|input| Predicate {
                field: input.field,
                operator: match input.operator {
                    PredicateOperator::Equal => Operator::Equal,
                    PredicateOperator::Contains => Operator::Contains,
                },
                value: input.value,
            })
            .collect();

        let records = service
            .query_published(
                &record_type,
                PublishedQuery {
                    legacy_filter: filter_value.as_ref(),
                    predicates: &predicates,
                    locale: locale.as_deref(),
                    references_id: references_id.as_deref(),
                    sort,
                    limit: limit as usize,
                    offset: offset as usize,
                },
            )
            .await
            .map(|list| {
                list.into_iter()
                    .map(|r| service.public_resolved_view(r))
                    .collect::<Vec<_>>()
            })
            .map_err(|error| error.to_string())?;

        Ok(records.into_iter().map(Document::from).collect())
    }
}

pub struct MutationRoot;

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
pub enum ReviewDecisionInput {
    Approve,
    Reject,
}

#[derive(Clone, Copy)]
pub struct MutationAccess(pub bool);

#[derive(Clone)]
pub struct AuthenticatedRole {
    pub user_id: Option<String>,
    pub role: Role,
}

impl AuthenticatedRole {
    pub fn for_user(user_id: String, role: Role) -> Self {
        Self {
            user_id: Some(user_id),
            role,
        }
    }
}

fn require_action(ctx: &Context<'_>, action: Action) -> Result<()> {
    if let Some(actor) = ctx.data_opt::<AuthenticatedRole>() {
        return if actor.role.can(action) {
            Ok(())
        } else {
            Err(format!("Role '{}' does not permit this action", actor.role.as_str()).into())
        };
    }
    if ctx
        .data_opt::<MutationAccess>()
        .is_some_and(|access| access.0)
    {
        Ok(())
    } else {
        Err("Bearer token with content write access required".into())
    }
}

async fn resolve_graphql_policy(
    ctx: &Context<'_>,
    service: &ContentService,
    record_type: &str,
    action: Action,
) -> Result<(Option<String>, Option<application::TypePolicy>)> {
    if let Some(actor) = ctx.data_opt::<AuthenticatedRole>() {
        let policy = service.resolve_policy(record_type, &actor.role).await;
        if !policy.scope_for(action).allows_any() {
            return Err(format!(
                "Role '{}' does not permit this action on '{}'",
                actor.role.as_str(),
                record_type
            )
            .into());
        }
        return Ok((actor.user_id.clone(), Some(policy)));
    }
    if ctx
        .data_opt::<MutationAccess>()
        .is_some_and(|access| access.0)
    {
        Ok((None, None))
    } else {
        Err("Bearer token with content write access required".into())
    }
}

/// Enforces the type policy and record ownership for a mutation on the record
/// `id`. Returns the policy to filter responses with, or `None` for a bearer
/// token that carries no actor.
async fn record_policy(
    ctx: &Context<'_>,
    service: &ContentService,
    id: &str,
    action: Action,
) -> Result<Option<application::TypePolicy>> {
    let existing = service
        .preview(id)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("Record '{id}' was not found"))?;
    let (actor_id, policy) =
        resolve_graphql_policy(ctx, service, &existing.record_type, action).await?;
    if let Some(ref policy) = policy {
        if !policy.allows_record(action, actor_id.as_deref(), existing.created_by.as_deref()) {
            return Err(format!("Your role may only {action:?} its own records").into());
        }
    }
    Ok(policy)
}

#[Object]
impl MutationRoot {
    async fn create_document(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "type")] record_type: String,
        data: Value,
        locale: Option<String>,
        base_id: Option<String>,
        publish: Option<bool>,
    ) -> Result<Document> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let (actor_id, policy) =
            resolve_graphql_policy(ctx, service, &record_type, Action::Create).await?;
        if publish.unwrap_or(false) {
            if let Some(ref policy) = policy {
                if !policy.scope_for(Action::Publish).allows_any() {
                    return Err("Your role does not permit publishing this content type".into());
                }
            }
        }
        if let Some(ref policy) = policy {
            if let Err(fields) = policy.check_write_data(&data, None) {
                return Err(format!(
                    "Your role cannot modify restricted field(s): {}",
                    fields.join(", ")
                )
                .into());
            }
        }
        let record = service
            .create_draft_localized_by(&record_type, data, locale, base_id, actor_id)
            .await
            .map_err(|error| error.to_string())?;
        if publish.unwrap_or(false) {
            publish_after_save(service, &record).await?;
        }
        let mut resolved = service
            .resolve_record(record)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(ref policy) = policy {
            resolved.record = policy.filter_read_record(resolved.record);
        }
        Ok(resolved.into())
    }

    /// Updates a draft. Pass `expectedRevision` (read from the record) to refuse the
    /// update when the draft has changed since it was read.
    async fn update_document(
        &self,
        ctx: &Context<'_>,
        id: String,
        data: Value,
        publish: Option<bool>,
        expected_revision: Option<i64>,
    ) -> Result<Document> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let existing = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Record '{id}' not found"))?;
        let (actor_id, policy) =
            resolve_graphql_policy(ctx, service, &existing.record_type, Action::Update).await?;
        if let Some(ref policy) = policy {
            if !policy.allows_record(
                Action::Update,
                actor_id.as_deref(),
                existing.created_by.as_deref(),
            ) {
                return Err("Your role may only update its own records".into());
            }
            if publish.unwrap_or(false)
                && !policy.allows_record(
                    Action::Publish,
                    actor_id.as_deref(),
                    existing.created_by.as_deref(),
                )
            {
                return Err("Your role does not permit publishing this record".into());
            }
            if let Err(fields) = policy.check_write_data(&data, Some(&existing.data)) {
                return Err(format!(
                    "Your role cannot modify restricted field(s): {}",
                    fields.join(", ")
                )
                .into());
            }
        }
        let incoming = application::policy::merge_record_data(&existing.data, &data);
        let data = match &policy {
            Some(policy) => policy.preserve_unwritable_fields(&incoming, Some(&existing.data)),
            None => incoming,
        };
        let record = service
            .update_draft_checked(&id, data, expected_revision)
            .await
            .map_err(|error| error.to_string())?;
        if publish.unwrap_or(false) {
            publish_after_save(service, &record).await?;
        }
        let mut resolved = service
            .resolve_record(record)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(ref policy) = policy {
            resolved.record = policy.filter_read_record(resolved.record);
        }
        Ok(resolved.into())
    }

    /// Sends the current draft to editorial review (ADR 0085). Needs a request-review
    /// grant on the record; the review is bound to the draft's current revision.
    async fn request_review(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let existing = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Record '{id}' not found"))?;
        let (actor_id, policy) =
            resolve_graphql_policy(ctx, service, &existing.record_type, Action::RequestReview)
                .await?;
        if let Some(ref policy) = policy {
            if !policy.allows_record(
                Action::RequestReview,
                actor_id.as_deref(),
                existing.created_by.as_deref(),
            ) {
                return Err("Your role may only request review for its own records".into());
            }
        }
        let requester = actor_id.ok_or("Requesting review needs a signed-in user")?;
        service
            .request_review(&id, &requester)
            .await
            .map_err(|error| error.to_string())?;
        Ok(true)
    }

    /// Approves or rejects the pending review of a draft. Reviewers cannot decide on
    /// their own request, and approving a publish-on-approve type also needs Publish.
    async fn decide_review(
        &self,
        ctx: &Context<'_>,
        id: String,
        decision: ReviewDecisionInput,
        note: Option<String>,
    ) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let existing = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Record '{id}' not found"))?;
        let (actor_id, policy) =
            resolve_graphql_policy(ctx, service, &existing.record_type, Action::Approve).await?;
        let author = existing.created_by.as_deref();
        if let Some(ref policy) = policy {
            if !policy.allows_record(Action::Approve, actor_id.as_deref(), author) {
                return Err("Your role may only decide reviews on its own records".into());
            }
            if decision == ReviewDecisionInput::Approve
                && service.publishes_on_approve(&existing.record_type)
                && !policy.allows_record(Action::Publish, actor_id.as_deref(), author)
            {
                return Err("Your role does not permit publishing on approval".into());
            }
        }
        let decided_by = actor_id.ok_or("Deciding a review needs a signed-in user")?;
        let decision = match decision {
            ReviewDecisionInput::Approve => application::ReviewDecision::Approve,
            ReviewDecisionInput::Reject => application::ReviewDecision::Reject,
        };
        service
            .decide_review(&id, decision, &decided_by, note)
            .await
            .map_err(|error| error.to_string())?;
        Ok(true)
    }

    /// Unpublishes a record. Needs the same Publish grant, on the same record, as
    /// REST `POST /content/{type}/{id}/unpublish`.
    async fn unpublish_document(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let existing = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Record '{id}' not found"))?;
        let (actor_id, policy) =
            resolve_graphql_policy(ctx, service, &existing.record_type, Action::Publish).await?;
        if let Some(ref policy) = policy {
            if !policy.allows_record(
                Action::Publish,
                actor_id.as_deref(),
                existing.created_by.as_deref(),
            ) {
                return Err("Your role may only unpublish its own records".into());
            }
        }
        service
            .unpublish(&id)
            .await
            .map_err(|error| error.to_string().into())
    }

    async fn delete_document(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        if let Some(existing) = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
        {
            let (actor_id, policy) =
                resolve_graphql_policy(ctx, service, &existing.record_type, Action::Delete).await?;
            if let Some(ref policy) = policy {
                if !policy.allows_record(
                    Action::Delete,
                    actor_id.as_deref(),
                    existing.created_by.as_deref(),
                ) {
                    return Err("Your role may only delete its own records".into());
                }
            }
        } else {
            require_action(ctx, Action::Delete)?;
        }
        service
            .delete_draft(&id)
            .await
            .map_err(|error| error.to_string().into())
    }

    /// Publishes the current draft. Pass `expectedRevision` (the revision the client
    /// read or got back from a save) to refuse publishing if the draft has moved on.
    async fn publish_document(
        &self,
        ctx: &Context<'_>,
        id: String,
        expected_revision: Option<i64>,
    ) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        if let Some(existing) = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
        {
            let (actor_id, policy) =
                resolve_graphql_policy(ctx, service, &existing.record_type, Action::Publish)
                    .await?;
            if let Some(ref policy) = policy {
                if !policy.allows_record(
                    Action::Publish,
                    actor_id.as_deref(),
                    existing.created_by.as_deref(),
                ) {
                    return Err("Your role may only publish its own records".into());
                }
            }
        } else {
            require_action(ctx, Action::Publish)?;
        }
        let outcome = match expected_revision {
            Some(revision) => service.publish_expected(&id, revision).await,
            None => service.publish(&id).await,
        };
        outcome.map_err(|error| error.to_string().into())
    }

    /// Sets or clears the publication schedule of a draft (ADR 0085 approval rules apply).
    /// Pass the `revision` and `version` read from `publicationSchedule`.
    async fn set_publication_schedule(
        &self,
        ctx: &Context<'_>,
        id: String,
        input: PublicationScheduleInput,
    ) -> Result<PublicationSchedule> {
        let service = ctx.data::<Arc<ContentService>>()?;
        record_policy(ctx, service, &id, Action::Publish).await?;
        let change = storage::ScheduleChange {
            version: schedule_number(&input.version, "version")?,
            revision: schedule_number(&input.revision, "revision")?,
            publish_at: schedule_deadline(input.publish_at)?,
            unpublish_at: schedule_deadline(input.unpublish_at)?,
        };
        service
            .change_schedule(&id, change, unix_now())
            .await
            .map_err(|error| error.to_string())?;
        let state = publication(ctx, &id)
            .await?
            .ok_or_else(|| format!("Record '{id}' was not found"))?;
        Ok(schedule_view(&state))
    }

    /// Saves a non-default locale overlay (`fields` mode) or edition (`document` mode).
    async fn save_translation(
        &self,
        ctx: &Context<'_>,
        id: String,
        locale: String,
        data: Value,
        publish: Option<bool>,
    ) -> Result<Document> {
        let service = ctx.data::<Arc<ContentService>>()?;
        let policy = record_policy(ctx, service, &id, Action::Update).await?;
        if publish.unwrap_or(false) {
            record_policy(ctx, service, &id, Action::Publish).await?;
        }
        let existing = service
            .preview(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Record '{id}' was not found"))?;
        if let Some(ref policy) = policy {
            if let Err(fields) = policy.check_write_data(&data, Some(&existing.data)) {
                return Err(format!(
                    "Your role cannot modify restricted field(s): {}",
                    fields.join(", ")
                )
                .into());
            }
        }
        match &policy {
            Some(policy) => {
                service
                    .save_translation_as(&id, &locale, data, policy)
                    .await
            }
            None => service.save_translation(&id, &locale, data).await,
        }
        .map_err(|error| error.to_string())?;
        if publish.unwrap_or(false) {
            service
                .publish_translation(&id, &locale)
                .await
                .map_err(|error| error.to_string())?;
        }
        let resolved = service
            .preview_record_view_localized(&id, Some(&locale))
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Document '{id}' not found"))?;
        let mut resolved = resolved;
        if let Some(policy) = policy {
            resolved.record = policy.filter_read_record(resolved.record);
        }
        Ok(resolved.into())
    }

    async fn publish_translation(
        &self,
        ctx: &Context<'_>,
        id: String,
        locale: String,
    ) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        record_policy(ctx, service, &id, Action::Publish).await?;
        service
            .publish_translation(&id, &locale)
            .await
            .map_err(|error| error.to_string().into())
    }

    async fn unpublish_translation(
        &self,
        ctx: &Context<'_>,
        id: String,
        locale: String,
    ) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        record_policy(ctx, service, &id, Action::Publish).await?;
        service
            .unpublish_translation(&id, &locale)
            .await
            .map_err(|error| error.to_string().into())
    }

    async fn delete_translation(
        &self,
        ctx: &Context<'_>,
        id: String,
        locale: String,
    ) -> Result<bool> {
        let service = ctx.data::<Arc<ContentService>>()?;
        record_policy(ctx, service, &id, Action::Delete).await?;
        service
            .delete_translation(&id, &locale)
            .await
            .map_err(|error| error.to_string().into())
    }
}

/// A grid position: the source cell at `table.content[row].content[cell]`.
#[derive(SimpleObject)]
struct TableSlot {
    row: usize,
    cell: usize,
    /// Whether this is the cell's top-left position.
    origin: bool,
    header: bool,
}

#[derive(SimpleObject)]
struct PublicationSchedule {
    publish_at: Option<String>,
    unpublish_at: Option<String>,
    revision: Option<String>,
    /// Current draft revision. Pass it back as the input `revision` when changing the schedule.
    draft_revision: String,
    /// Pass back as `version` when changing the schedule.
    version: String,
    error: Option<String>,
}

/// Input for `setPublicationSchedule`. Times are RFC 3339 in UTC; omit both to clear.
#[derive(InputObject)]
struct PublicationScheduleInput {
    /// Draft revision read from `publicationSchedule.draftRevision`.
    revision: String,
    /// Schedule version read from `publicationSchedule`; a stale value is refused.
    version: String,
    publish_at: Option<String>,
    unpublish_at: Option<String>,
}

fn schedule_view(state: &application::Publication) -> PublicationSchedule {
    PublicationSchedule {
        publish_at: schedule_timestamp(state.schedule.publish_at),
        unpublish_at: schedule_timestamp(state.schedule.unpublish_at),
        revision: state.schedule.revision.map(|revision| revision.to_string()),
        draft_revision: state.draft_revision.to_string(),
        version: state.schedule.version.to_string(),
        error: state.schedule.error.clone(),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn schedule_timestamp(time: Option<i64>) -> Option<String> {
    time.and_then(|time| schema::value::rfc3339_from_unix(&time.to_string()))
}

fn schedule_deadline(value: Option<String>) -> Result<Option<i64>> {
    match value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        None => Ok(None),
        Some(text) => schema::value::unix_from_datetime(text)
            .map(Some)
            .ok_or_else(|| {
                "Schedule times must be RFC 3339 in UTC, for example 2026-12-18T09:00:00Z.".into()
            }),
    }
}

fn schedule_number(value: &str, field: &str) -> Result<i64> {
    value
        .parse()
        .map_err(|_| format!("{field} must be an integer.").into())
}

#[derive(SimpleObject)]
pub struct DocumentAlternate {
    pub locale: String,
    pub slug: Option<String>,
    pub is_default: bool,
}

#[derive(SimpleObject)]
#[graphql(complex)]
pub struct Document {
    pub id: String,
    /// Draft revision. Pass it back as `expectedRevision` to refuse a stale write or publish.
    pub revision: i64,
    #[graphql(name = "type")]
    pub record_type: String,
    pub data: Value,
    pub derived_fields: Vec<String>,
    pub seo_overridden_fields: Vec<&'static str>,
    pub created_at: String,
    pub updated_at: String,
    pub locale: Option<String>,
    pub base_id: Option<String>,
    pub requested_locale: Option<String>,
    pub resolved_locale: Option<String>,
    pub field_locales: Value,
    pub alternates: Vec<DocumentAlternate>,
    pub constants: Value,
}

#[ComplexObject]
impl Document {
    /// Published media that this document references, with delivery URLs
    /// and alternative text (ADR 0050).
    /// Each document resolves its media separately, so it costs more than a scalar field.
    #[graphql(complexity = "10 + child_complexity")]
    async fn assets(&self, ctx: &Context<'_>) -> Result<Vec<Value>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        Ok(service
            .referenced_media(
                &self.record_type,
                &self.data,
                application::RenderMode::Published,
            )
            .await
            .map_err(|error| error.to_string())?
            .into_values()
            .collect())
    }

    /// Path of the original file for a media record, or null (ADR 0049).
    async fn media_url(&self) -> Option<String> {
        if self.record_type != schema::MEDIA_TYPE {
            return None;
        }
        let kind = self.data["mime"]
            .as_str()
            .and_then(application::media::MediaKind::from_mime)?;
        Some(format!("/media/{}/original.{}", self.id, kind.extension))
    }

    /// When the record was first published, in RFC 3339 UTC (ADR 0043).
    async fn first_published_at(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        Ok(publication(ctx, &self.id)
            .await?
            .and_then(|state| state.first_published_at)
            .and_then(|time| schema::value::rfc3339_from_unix(&time)))
    }

    /// When the record was last published, in RFC 3339 UTC.
    async fn last_published_at(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        Ok(publication(ctx, &self.id)
            .await?
            .and_then(|state| state.last_published_at)
            .and_then(|time| schema::value::rfc3339_from_unix(&time)))
    }

    /// `draft`, `published` or `changed`. Only callers who can read the draft get it: `changed`
    /// reveals unpublished work, so everyone else gets `null`.
    async fn status(&self, ctx: &Context<'_>) -> Result<Option<&'static str>> {
        let service = ctx.data::<Arc<ContentService>>()?;
        if record_policy(ctx, service, &self.id, Action::Read)
            .await
            .is_err()
        {
            return Ok(None);
        }
        Ok(publication(ctx, &self.id)
            .await?
            .map(|state| match state.status {
                storage::PublicationStatus::Draft => "draft",
                storage::PublicationStatus::Published => "published",
                storage::PublicationStatus::Changed => "changed",
            }))
    }
}

// ponytail: one lookup per document and field; batch with a DataLoader if
// list queries that select these fields become slow.
async fn publication(ctx: &Context<'_>, id: &str) -> Result<Option<application::Publication>> {
    let service = ctx.data::<Arc<ContentService>>()?;
    Ok(service
        .publication(&[id.to_string()])
        .await
        .map_err(|error| error.to_string())?
        .remove(id))
}

impl From<ResolvedRecord> for Document {
    fn from(
        ResolvedRecord {
            record,
            derived_fields,
            seo_overridden_fields,
            requested_locale,
            resolved_locale,
            field_locales,
            alternates,
            constants,
        }: ResolvedRecord,
    ) -> Self {
        let field_locales = Value::Object(
            field_locales
                .into_iter()
                .map(|(k, v)| (k, Value::String(v)))
                .collect(),
        );
        let constants = Value::Object(constants.into_iter().collect());
        Self {
            revision: record.revision,
            id: record.id,
            record_type: record.record_type,
            data: record.data,
            derived_fields,
            seo_overridden_fields,
            created_at: record.created_at,
            updated_at: record.updated_at,
            locale: record.locale,
            base_id: record.base_id,
            requested_locale,
            resolved_locale,
            field_locales,
            alternates: alternates
                .into_iter()
                .map(|item| DocumentAlternate {
                    locale: item.locale,
                    slug: item.slug,
                    is_default: item.is_default,
                })
                .collect(),
            constants,
        }
    }
}

#[derive(SimpleObject)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<FieldError>,
}

#[derive(SimpleObject, InputObject)]
#[graphql(input_name = "FieldErrorInput")]
pub struct FieldError {
    pub path: String,
    pub message: String,
}

/// Publishes a draft that was just saved. The save already happened, so a failure
/// reports the saved revision and the way to retry, instead of a bare error.
async fn publish_after_save(service: &ContentService, record: &storage::Record) -> Result<()> {
    service.publish_snapshot(record).await.map_err(|error| {
        format!(
            "Draft saved as revision {rev}, but publishing failed: {error}. Retry with \
         publishDocument(id: \"{id}\", expectedRevision: {rev}).",
            rev = record.revision,
            id = record.id,
        )
        .into()
    })
}

/// Compatibility window: `createDocument` and `updateDocument` publish when `publish`
/// is omitted, unlike REST and MCP. The default flips to "do not publish" in the next
/// minor release. Until then the response says so, so clients can pass `publish`.
/// Depth and complexity limits for every GraphQL schema. Complexity counts aliased
/// fields too, so repeating an expensive list query under many aliases is refused
/// before it runs.
pub const MAX_QUERY_DEPTH: usize = 12;
pub const MAX_QUERY_COMPLEXITY: usize = 2_000;

pub fn limited_schema_builder(
) -> async_graphql::SchemaBuilder<QueryRoot, MutationRoot, async_graphql::EmptySubscription> {
    async_graphql::Schema::build(QueryRoot, MutationRoot, async_graphql::EmptySubscription)
        .limit_depth(MAX_QUERY_DEPTH)
        .limit_complexity(MAX_QUERY_COMPLEXITY)
}
