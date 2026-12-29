//! Native Streamable HTTP Model Context Protocol (MCP) server (ADR 0077).
//!
//! Exposes schema introspection, dry-run validation (`validate_document`),
//! record lookup/preview, and optional draft authoring (`create_draft`,
//! `update_draft`) over JSON-RPC 2.0 at `POST /mcp`, authenticated via
//! persisted personal API bearer tokens (ADR 0066).

use crate::{
    admin::AppState,
    auth::{self, TokenCheck},
};
use application::{Action, ApiActor, ApplicationError, PublicationStatus};
use axum::{
    extract::Extension,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
#[cfg(test)]
use storage::{Repository, User};

pub const MCP_MODE_METADATA_KEY: &str = "mcp_mode";
const PROTOCOL_VERSION: &str = "2025-03-26";

/// Controls what capabilities MCP agents are allowed to invoke (ADR 0077).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpMode {
    Disabled,
    ReadOnly,
    DraftWrite,
}

impl McpMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "disabled" | "off" => Some(Self::Disabled),
            "read_only" | "readonly" | "read" => Some(Self::ReadOnly),
            "draft_write" | "drafts" | "write" => Some(Self::DraftWrite),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::ReadOnly => "read_only",
            Self::DraftWrite => "draft_write",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::ReadOnly => "Read & validate only",
            Self::DraftWrite => "Draft authoring",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Disabled => "The /mcp endpoint is turned off and returns 404 Not Found.",
            Self::ReadOnly => {
                "Agents can inspect the schema, search and read records, preview drafts, and run dry-run validation. Creating or editing records is blocked."
            }
            Self::DraftWrite => {
                "Agents can read, validate, and create or update drafts (subject to their token role and permissions). Publication always remains a human action."
            }
        }
    }

    pub fn allows_draft_writes(self) -> bool {
        matches!(self, Self::DraftWrite)
    }
}

/// Optional infrastructure-level override from the `MCP_MODE` environment variable.
pub fn env_override() -> Option<McpMode> {
    std::env::var("MCP_MODE")
        .ok()
        .and_then(|value| McpMode::parse(&value))
}

/// Returns `(effective_mode, locked_by_env)`. Defaults to `McpMode::ReadOnly`.
pub async fn current_mode_for_service(service: &application::ContentService) -> (McpMode, bool) {
    if let Some(mode) = env_override() {
        return (mode, true);
    }
    let stored = service
        .metadata(MCP_MODE_METADATA_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|value| McpMode::parse(&value));
    (stored.unwrap_or(McpMode::ReadOnly), false)
}

pub async fn save_mode_for_service(
    service: &application::ContentService,
    mode: McpMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    service
        .set_metadata(MCP_MODE_METADATA_KEY, mode.as_str())
        .await
        .map_err(Into::into)
}

#[cfg(test)]
pub async fn save_mode(
    repository: &dyn Repository,
    mode: McpMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    repository
        .set_metadata(MCP_MODE_METADATA_KEY, mode.as_str())
        .await
        .map_err(Into::into)
}

/// Lists the tools exposed by the server for the given mode (for both MCP and Settings UI).
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub fn tool_catalogue(include_writes: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "list_content_types",
            "description": "List all configured collections, components, vocabularies, and singletons with field counts and localisation mode.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "describe_content_type",
            "description": "Return the field schema, block variants, required constraints and localisation policy for one content type. Constants, permissions and preview URL templates are not included.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "description": "Content type key, e.g. 'articles'." }
                },
                "required": ["type"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "validate_document",
            "description": "Dry-run validate a candidate document or layout payload against the content schema, block variants, rich-text AST, relation targets, and slug uniqueness without writing to the database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "description": "Content type key." },
                    "data": { "type": "object", "description": "Candidate field values." },
                    "locale": { "type": "string", "description": "Optional locale code." },
                    "exclude_id": { "type": "string", "description": "Optional existing record ID to exclude from slug uniqueness checks." }
                },
                "required": ["type", "data"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "search_records",
            "description": "Search draft records of a content type by title or ID to discover real record, component, taxonomy, or media IDs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "description": "Content type key (e.g. 'articles', 'media', 'calls_to_action')." },
                    "q": { "type": "string", "description": "Optional case-insensitive substring filter." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum records to return (default 20)." }
                },
                "required": ["type"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_record",
            "description": "Fetch a single draft record by ID including its current revision and publication status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Record ID." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "preview_document",
            "description": "Return the resolved draft preview (including derived fallbacks, SEO, and publication state) for a record ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Record ID." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
    ];

    if include_writes {
        tools.push(json!({
            "name": "create_draft",
            "description": "Validate and save a new draft record. Never auto-publishes; human editors review and publish in the admin.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "description": "Content type key." },
                    "data": { "type": "object", "description": "Field values for the new draft." }
                },
                "required": ["type", "data"],
                "additionalProperties": false
            }
        }));
        tools.push(json!({
            "name": "update_draft",
            "description": "Validate and update an existing draft record with optional optimistic concurrency (`expected_revision`). Creates a new revision and audit entry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Record ID." },
                    "data": { "type": "object", "description": "Updated field values." },
                    "expected_revision": { "type": "integer", "description": "Optional optimistic concurrency revision check." }
                },
                "required": ["id", "data"],
                "additionalProperties": false
            }
        }));
    }
    tools
}

pub fn router() -> Router {
    Router::new().route("/mcp", post(handle_mcp))
}

#[derive(Deserialize)]
struct JsonRpcRequest {
    #[serde(default)]
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
fn rpc_ok(id: Option<Value>, result: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result,
    }))
    .into_response()
}

fn rpc_error(id: Option<Value>, code: i64, message: &str) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message,
        },
    }))
    .into_response()
}

fn publication_status_str(status: PublicationStatus) -> &'static str {
    match status {
        PublicationStatus::Published => "published",
        PublicationStatus::Changed => "changed",
        PublicationStatus::Draft => "draft",
    }
}

/// Reads an optional integer argument. Absent or null is `None`; any other type is an error,
/// so `"3"` cannot silently drop a precondition.
fn optional_integer_arg(args: &Value, name: &str) -> Result<Option<i64>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("'{name}' must be an integer.")),
    }
}

#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
fn tool_result(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": payload,
        "isError": is_error,
    })
}

async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<ApiActor, Box<Response>> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty());
    let Some(token) = bearer else {
        return Err(Box::new((
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": "Authorization: Bearer <personal-api-token> is required." }
            })),
        )
            .into_response()));
    };
    let refused = match auth::authenticate_bearer_token(state.service.identity(), token).await {
        Ok(TokenCheck::Valid(actor)) => return Ok(actor),
        Ok(TokenCheck::Expired) => "The API bearer token has expired.",
        Ok(TokenCheck::Unknown) => "Invalid or revoked API bearer token.",
        Err(error) => {
            tracing::error!(error = %error, "MCP bearer authentication lookup failed");
            return Err(Box::new(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32603, "message": "Could not verify credentials." }
                    })),
                )
                    .into_response(),
            ));
        }
    };
    Err(Box::new(
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": refused }
            })),
        )
            .into_response(),
    ))
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn handle_mcp(
    Extension(state): Extension<AppState>,
    headers: HeaderMap,
    Json(request): Json<JsonRpcRequest>,
) -> Response {
    let (mode, _) = current_mode_for_service(&state.service).await;
    if mode == McpMode::Disabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let user = match authenticate(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return *response,
    };
    if !request.jsonrpc.is_empty() && request.jsonrpc != "2.0" {
        return rpc_error(
            request.id,
            -32600,
            "Invalid JSON-RPC version; expected 2.0.",
        );
    }

    match request.method.as_str() {
        "initialize" => rpc_ok(
            request.id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {},
                    "resources": {}
                },
                "serverInfo": {
                    "name": "seder-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                    "mode": mode.as_str(),
                }
            }),
        ),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "ping" => rpc_ok(request.id, json!({})),
        "resources/list" => {
            let mut resources = vec![
                json!({
                    "uri": "seder://schema",
                    "name": "Seder content schema",
                    "description": "Complete content type registry including collections, components, vocabularies, singletons, and locales.",
                    "mimeType": "application/json"
                }),
                json!({
                    "uri": "seder://llms.txt",
                    "name": "Published content index (llms.txt)",
                    "description": "Token-efficient Markdown index of all published records across collections, taxonomies, and singletons.",
                    "mimeType": "text/markdown"
                }),
            ];
            for (key, def) in state.registry.all_types() {
                resources.push(json!({
                    "uri": format!("seder://schema/{key}"),
                    "name": def.name,
                    "description": format!("Field schema and block variants for '{key}'."),
                    "mimeType": "application/json"
                }));
            }
            rpc_ok(request.id, json!({ "resources": resources }))
        }
        "resources/templates/list" => rpc_ok(
            request.id,
            json!({
                "resourceTemplates": [{
                    "uriTemplate": "seder://content/{type}/{slug_or_id}",
                    "name": "Canonical Markdown record",
                    "description": "Deterministic Markdown + YAML frontmatter with revision, updated_at, locale, and SHA-256 content_hash provenance. Append ?locale=<code> for a specific locale.",
                    "mimeType": "text/markdown"
                }]
            }),
        ),
        "resources/read" => {
            let Some(uri) = request.params.get("uri").and_then(Value::as_str) else {
                return rpc_error(request.id, -32602, "Missing required 'uri' parameter.");
            };
            if uri == "seder://llms.txt" {
                return match crate::llms::build_llms_index(&state).await {
                    Ok(text) => rpc_ok(
                        request.id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "text/markdown",
                                "text": text
                            }]
                        }),
                    ),
                    Err(error) => rpc_error(request.id, -32603, &error),
                };
            }
            if let Some(rest) = uri.strip_prefix("seder://content/") {
                let (path_part, query_part) = match rest.split_once('?') {
                    Some((p, q)) => (p, Some(q)),
                    None => (rest, None),
                };
                let Some((record_type, slug_or_id)) = path_part.split_once('/') else {
                    return rpc_error(
                        request.id,
                        -32602,
                        "Expected URI format: seder://content/{type}/{slug_or_id}",
                    );
                };
                if state.registry.get_type(record_type).is_none() {
                    return rpc_error(
                        request.id,
                        -32002,
                        &format!("Unknown content type '{record_type}'."),
                    );
                }
                let policy = user.policy(&state.service, record_type).await;
                let locale = query_part.and_then(|qs| {
                    qs.split('&')
                        .find_map(|pair| pair.strip_prefix("locale="))
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                });
                let found = match state
                    .service
                    .public_record_by_slug(record_type, slug_or_id, locale)
                    .await
                    .map(|found| found.map(|r| state.service.public_resolved_view(r)))
                {
                    Ok(Some(resolved)) => Ok(Some(resolved)),
                    Ok(None) => state
                        .service
                        .public_record_view_localized(slug_or_id, locale)
                        .await
                        .map(|found| found.map(|r| state.service.public_resolved_view(r)))
                        .map(|opt| opt.filter(|r| r.record.record_type == record_type)),
                    Err(error) => Err(error),
                };
                return match found {
                    Ok(Some(mut resolved)) => {
                        if !policy.allows_record(
                            Action::Read,
                            Some(&user.id),
                            resolved.record.created_by.as_deref(),
                        ) {
                            return rpc_error(
                                request.id,
                                -32003,
                                "Insufficient permissions to read this record.",
                            );
                        }
                        resolved.record = policy.filter_read_record(resolved.record);
                        let rendered = crate::llms::render_record_markdown(
                            &state.service,
                            &state.content_registry,
                            &resolved,
                        )
                        .await;
                        let (text, content_hash) = match rendered {
                            Ok(rendered) => rendered,
                            Err(error) => {
                                tracing::error!(%error, "MCP resource read failed");
                                return rpc_error(request.id, -32603, "Internal error.");
                            }
                        };
                        rpc_ok(
                            request.id,
                            json!({
                                "contents": [{
                                    "uri": uri,
                                    "mimeType": "text/markdown",
                                    "text": text,
                                    "_meta": {
                                        "revision": resolved.record.revision,
                                        "updated_at": resolved.record.updated_at,
                                        "locale": resolved.resolved_locale,
                                        "content_hash": content_hash
                                    }
                                }]
                            }),
                        )
                    }
                    Ok(None) => rpc_error(
                        request.id,
                        -32002,
                        &format!("Published record '{slug_or_id}' not found in '{record_type}'."),
                    ),
                    Err(error) => rpc_error(request.id, -32603, &error.to_string()),
                };
            }
            let payload = if uri == "seder://schema" {
                schema_for_clients(state.registry.as_ref())
            } else if let Some(type_key) = uri.strip_prefix("seder://schema/") {
                match state.registry.get_type(type_key) {
                    Some(def) => {
                        let mut value = serde_json::to_value(def).unwrap_or(Value::Null);
                        redact_record_type(&mut value);
                        value
                    }
                    None => {
                        return rpc_error(
                            request.id,
                            -32002,
                            &format!("Unknown content type '{type_key}'."),
                        )
                    }
                }
            } else {
                return rpc_error(request.id, -32002, "Unknown resource URI.");
            };
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
            rpc_ok(
                request.id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": text
                    }]
                }),
            )
        }
        "tools/list" => {
            let include_writes = mode.allows_draft_writes()
                && (user.can_anywhere(&state.service, Action::Create).await
                    || user.can_anywhere(&state.service, Action::Update).await);
            rpc_ok(
                request.id,
                json!({ "tools": tool_catalogue(include_writes) }),
            )
        }
        "tools/call" => {
            let Some(name) = request.params.get("name").and_then(Value::as_str) else {
                return rpc_error(request.id, -32602, "Missing tool 'name'.");
            };
            let args = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = dispatch_tool(&state, &user, mode, name, args).await;
            rpc_ok(request.id, result)
        }
        _ => rpc_error(request.id, -32601, "Method not found."),
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
async fn dispatch_tool(
    state: &AppState,
    user: &ApiActor,
    mode: McpMode,
    name: &str,
    args: Value,
) -> Value {
    match name {
        "list_content_types" => {
            let mut types = Vec::new();
            for (kind, map) in [
                ("collection", &state.registry.collections),
                ("component", &state.registry.components),
                ("taxonomy", &state.registry.taxonomies),
                ("singleton", &state.registry.singletons),
            ] {
                for (key, def) in map {
                    types.push(json!({
                        "key": key,
                        "kind": kind,
                        "name": def.name,
                        "singular_name": def.singular_name,
                        "fields": def.fields.len(),
                        "seo": def.seo_preset().is_some(),
                        "localisation": def.localisation_policy(),
                    }));
                }
            }
            tool_result(
                json!({
                    "mode": mode.as_str(),
                    "locales": state.registry.locales,
                    "types": types,
                }),
                false,
            )
        }
        "describe_content_type" => {
            let Some(record_type) = args.get("type").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'type' argument." }), true);
            };
            let Some(def) = state.registry.get_type(record_type) else {
                return tool_result(
                    json!({ "error": format!("Unknown content type '{record_type}'.") }),
                    true,
                );
            };
            let mut serialized = serde_json::to_value(def).unwrap_or(Value::Null);
            redact_record_type(&mut serialized);
            tool_result(
                json!({
                    "type": record_type,
                    "definition": serialized,
                }),
                false,
            )
        }
        "validate_document" => {
            let Some(record_type) = args.get("type").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'type' argument." }), true);
            };
            let Some(data) = args.get("data").cloned() else {
                return tool_result(json!({ "error": "Missing 'data' argument." }), true);
            };
            let locale = args.get("locale").and_then(Value::as_str);
            let exclude_id = args.get("exclude_id").and_then(Value::as_str);
            // Uniqueness and relation errors name other records, so validation is a
            // write-side tool: it needs a write grant on the type, and an exclude_id
            // must be a record the caller could update.
            let policy = user.policy(&state.service, record_type).await;
            if !policy.scope_for(Action::Create).allows_any()
                && !policy.scope_for(Action::Update).allows_any()
            {
                return tool_result(
                    json!({ "error": format!("{} does not permit validating this content type.", user.your_role()) }),
                    true,
                );
            }
            if let Some(id) = exclude_id {
                match state.service.preview(id).await {
                    Ok(Some(existing)) if existing.record_type == record_type => {
                        if !policy.allows_record(
                            Action::Update,
                            Some(&user.id),
                            existing.created_by.as_deref(),
                        ) {
                            return tool_result(
                                json!({ "error": format!("{} may not validate against this record.", user.your_role()) }),
                                true,
                            );
                        }
                    }
                    _ => {
                        return tool_result(json!({ "error": "Record not found." }), true);
                    }
                }
            }
            match state
                .service
                .validate_draft_dry_run(record_type, data, locale, exclude_id)
                .await
            {
                Ok(prepared) => tool_result(
                    json!({
                        "valid": true,
                        "errors": [],
                        "prepared_data": prepared,
                    }),
                    false,
                ),
                Err(ApplicationError::Validation(errors)) => {
                    let list: Vec<Value> = errors
                        .into_iter()
                        .map(|e| json!({ "path": e.path, "message": e.message }))
                        .collect();
                    tool_result(
                        json!({
                            "valid": false,
                            "errors": list,
                        }),
                        false,
                    )
                }
                Err(error) => tool_result(
                    json!({
                        "valid": false,
                        "errors": [{ "path": "", "message": error.to_string() }],
                    }),
                    true,
                ),
            }
        }
        "search_records" => {
            let Some(record_type) = args.get("type").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'type' argument." }), true);
            };
            let policy = user.policy(&state.service, record_type).await;
            if !policy.scope_for(Action::Read).allows_any() {
                return tool_result(
                    json!({ "error": format!("{} does not permit reading this content type.", user.your_role()) }),
                    true,
                );
            }
            let q = args
                .get("q")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            let limit = match optional_integer_arg(&args, "limit") {
                Ok(Some(n)) if (1..=50).contains(&n) => usize::try_from(n).unwrap_or(1),
                Ok(None) => 20,
                Ok(Some(_)) => {
                    return tool_result(
                        json!({ "error": "'limit' must be between 1 and 50." }),
                        true,
                    )
                }
                Err(message) => return tool_result(json!({ "error": message }), true),
            };
            let locale = args
                .get("locale")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let own_only = policy.scope_for(Action::Read) == application::AccessScope::Own;
            if q.is_empty() {
                match state.service.draft_records(record_type, limit, 0).await {
                    Ok(records) => {
                        let items: Vec<Value> = records
                            .into_iter()
                            .filter(|rec| {
                                policy.allows_record(
                                    Action::Read,
                                    Some(&user.id),
                                    rec.created_by.as_deref(),
                                )
                            })
                            .map(|rec| {
                                let label = state.service.record_label(&rec);
                                json!({
                                    "id": rec.id,
                                    "type": rec.record_type,
                                    "label": label,
                                    "revision": rec.revision,
                                    "updated_at": rec.updated_at,
                                })
                            })
                            .collect();
                        tool_result(json!({ "items": items }), false)
                    }
                    Err(error) => tool_result(json!({ "error": error.to_string() }), true),
                }
            } else {
                match state
                    .service
                    .search(
                        q,
                        Some(record_type),
                        locale,
                        application::SearchScope::Draft,
                        true,
                        if own_only {
                            limit.saturating_mul(3)
                        } else {
                            limit
                        },
                    )
                    .await
                {
                    Ok(hits) => {
                        let mut items = Vec::new();
                        for hit in hits {
                            if own_only {
                                let allowed = state
                                    .service
                                    .preview(&hit.id)
                                    .await
                                    .ok()
                                    .flatten()
                                    .is_some_and(|rec| {
                                        policy.allows_record(
                                            Action::Read,
                                            Some(&user.id),
                                            rec.created_by.as_deref(),
                                        )
                                    });
                                if !allowed {
                                    continue;
                                }
                            }
                            items.push(json!({
                                "id": hit.id,
                                "type": hit.record_type,
                                "locale": hit.locale,
                                "label": hit.title,
                                "slug": hit.slug,
                                "rank": hit.rank,
                                "snippet": hit.snippet,
                            }));
                            if items.len() >= limit {
                                break;
                            }
                        }
                        tool_result(json!({ "items": items }), false)
                    }
                    Err(error) => tool_result(json!({ "error": error.to_string() }), true),
                }
            }
        }
        "get_record" => {
            let Some(id) = args.get("id").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'id' argument." }), true);
            };
            match state.service.preview(id).await {
                Ok(Some(record)) => {
                    let policy = user.policy(&state.service, &record.record_type).await;
                    if !policy.allows_record(
                        Action::Read,
                        Some(&user.id),
                        record.created_by.as_deref(),
                    ) {
                        return tool_result(
                            json!({ "error": format!("{} does not permit reading this record.", user.your_role()) }),
                            true,
                        );
                    }
                    let publication = state
                        .service
                        .publication(std::slice::from_ref(&record.id))
                        .await
                        .ok()
                        .and_then(|mut map| map.remove(&record.id));
                    let filtered_data = policy.filter_read_data(&record.data);
                    tool_result(
                        json!({
                            "id": record.id,
                            "type": record.record_type,
                            "revision": record.revision,
                            "updated_at": record.updated_at,
                            "data": filtered_data,
                            "publication": publication.map(|p| publication_status_str(p.status)),
                        }),
                        false,
                    )
                }
                Ok(None) => tool_result(json!({ "error": "Record not found." }), true),
                Err(error) => tool_result(json!({ "error": error.to_string() }), true),
            }
        }
        "preview_document" => {
            let Some(id) = args.get("id").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'id' argument." }), true);
            };
            match state.service.preview(id).await {
                Ok(Some(record)) => {
                    let policy = user.policy(&state.service, &record.record_type).await;
                    if !policy.allows_record(
                        Action::Read,
                        Some(&user.id),
                        record.created_by.as_deref(),
                    ) {
                        return tool_result(
                            json!({ "error": format!("{} does not permit reading this record.", user.your_role()) }),
                            true,
                        );
                    }
                    let publication = state
                        .service
                        .publication(std::slice::from_ref(&record.id))
                        .await
                        .ok()
                        .and_then(|mut map| map.remove(&record.id));
                    let mut resolved = state
                        .service
                        .resolve_with_publication(record, publication.as_ref());
                    resolved.record = policy.filter_read_record(resolved.record);
                    tool_result(
                        json!({
                            "id": resolved.record.id,
                            "type": resolved.record.record_type,
                            "revision": resolved.record.revision,
                            "data": resolved.record.data,
                            "derived_fields": resolved.derived_fields,
                            "seo_overridden_fields": resolved.seo_overridden_fields,
                            "publication": publication.map(|p| publication_status_str(p.status)),
                        }),
                        false,
                    )
                }
                Ok(None) => tool_result(json!({ "error": "Record not found." }), true),
                Err(error) => tool_result(json!({ "error": error.to_string() }), true),
            }
        }
        "create_draft" => {
            if !mode.allows_draft_writes() {
                return tool_result(
                    json!({
                        "error": "MCP server is in read-only mode. Enable Draft authoring in Settings -> Agent access (MCP) to allow draft creation."
                    }),
                    true,
                );
            }
            let Some(record_type) = args.get("type").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'type' argument." }), true);
            };
            let Some(data) = args.get("data").cloned() else {
                return tool_result(json!({ "error": "Missing 'data' argument." }), true);
            };
            let policy = user.policy(&state.service, record_type).await;
            if !policy.scope_for(Action::Create).allows_any() {
                return tool_result(
                    json!({ "error": format!("{} does not permit creating drafts of this type.", user.your_role()) }),
                    true,
                );
            }
            if let Err(fields) = policy.check_write_data(&data, None) {
                return tool_result(
                    json!({
                        "error": format!("{} cannot modify restricted field(s): {}.", user.your_role(), fields.join(", "))
                    }),
                    true,
                );
            }
            let audit = match state.service.build_audit_event(
                Some(&user.id),
                &user.username,
                "mcp_create",
                record_type,
                "",
                json!({ "revision": 1 }),
            ) {
                Ok(event) => event,
                Err(error) => return tool_result(json!({ "error": error.to_string() }), true),
            };
            match state
                .service
                .create_draft_audited(record_type, data, None, None, Some(user.id.clone()), &audit)
                .await
            {
                Ok(record) => {
                    let filtered_data = policy.filter_read_data(&record.data);
                    tool_result(
                        json!({
                            "id": record.id,
                            "type": record.record_type,
                            "revision": record.revision,
                            "data": filtered_data,
                        }),
                        false,
                    )
                }
                Err(ApplicationError::Validation(errors)) => {
                    let list: Vec<Value> = errors
                        .into_iter()
                        .map(|e| json!({ "path": e.path, "message": e.message }))
                        .collect();
                    tool_result(json!({ "valid": false, "errors": list }), true)
                }
                Err(error) => tool_result(json!({ "error": error.to_string() }), true),
            }
        }
        "update_draft" => {
            if !mode.allows_draft_writes() {
                return tool_result(
                    json!({
                        "error": "MCP server is in read-only mode. Enable Draft authoring in Settings -> Agent access (MCP) to allow draft updates."
                    }),
                    true,
                );
            }
            let Some(id) = args.get("id").and_then(Value::as_str) else {
                return tool_result(json!({ "error": "Missing 'id' argument." }), true);
            };
            let Some(data) = args.get("data").cloned() else {
                return tool_result(json!({ "error": "Missing 'data' argument." }), true);
            };
            let expected_revision = match optional_integer_arg(&args, "expected_revision") {
                Ok(value) => value,
                Err(message) => return tool_result(json!({ "error": message }), true),
            };
            let existing = match state.service.preview(id).await {
                Ok(Some(rec)) => rec,
                Ok(None) => return tool_result(json!({ "error": "Record not found." }), true),
                Err(error) => return tool_result(json!({ "error": error.to_string() }), true),
            };
            let policy = user.policy(&state.service, &existing.record_type).await;
            if !policy.allows_record(
                Action::Update,
                Some(&user.id),
                existing.created_by.as_deref(),
            ) {
                return tool_result(
                    json!({ "error": format!("{} does not permit updating this draft.", user.your_role()) }),
                    true,
                );
            }
            if let Err(fields) = policy.check_write_data(&data, Some(&existing.data)) {
                return tool_result(
                    json!({
                        "error": format!("{} cannot modify restricted field(s): {}.", user.your_role(), fields.join(", "))
                    }),
                    true,
                );
            }
            let incoming = application::policy::merge_record_data(&existing.data, &data);
            let merged_data = policy.preserve_unwritable_fields(&incoming, Some(&existing.data));
            let audit = match state.service.build_audit_event(
                Some(&user.id),
                &user.username,
                "mcp_update",
                &existing.record_type,
                id,
                json!({ "revision": null }),
            ) {
                Ok(event) => event,
                Err(error) => return tool_result(json!({ "error": error.to_string() }), true),
            };
            match state
                .service
                .update_draft_audited(id, merged_data, expected_revision, &audit)
                .await
            {
                Ok(record) => {
                    let filtered_data = policy.filter_read_data(&record.data);
                    tool_result(
                        json!({
                            "id": record.id,
                            "type": record.record_type,
                            "revision": record.revision,
                            "data": filtered_data,
                        }),
                        false,
                    )
                }
                Err(ApplicationError::Validation(errors)) => {
                    let list: Vec<Value> = errors
                        .into_iter()
                        .map(|e| json!({ "path": e.path, "message": e.message }))
                        .collect();
                    tool_result(json!({ "valid": false, "errors": list }), true)
                }
                Err(error) => tool_result(json!({ "error": error.to_string() }), true),
            }
        }
        _ => tool_result(json!({ "error": format!("Unknown tool '{name}'.") }), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MutationRoot, QueryRoot};
    use application::{ContentService, Role};
    use async_graphql::{EmptySubscription, Schema};
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use schema::Registry;
    use std::path::PathBuf;
    use std::sync::Arc;
    use storage::prelude::*;
    use storage::sqlite::SqliteRepository;
    use tower::ServiceExt;

    async fn test_app() -> (Router, Arc<SqliteRepository>, String, String) {
        test_app_with(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, max_length: 80}
      slug: {type: slug, uses: title}
      views: {type: integer, min: 0}
"#,
        )
        .await
    }

    async fn test_app_with(yaml: &str) -> (Router, Arc<SqliteRepository>, String, String) {
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let repo = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
        let service = Arc::new(ContentService::new(
            Arc::clone(&registry),
            Arc::<SqliteRepository>::clone(&repo),
        ));
        let now = auth::now_timestamp();
        let hash = auth::hash_password("password123".to_string())
            .await
            .unwrap();
        let editor = User {
            email: None,
            id: "u-editor".into(),
            username: "alice".into(),
            password_hash: hash.clone(),
            role: Role::Editor,
            active: true,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let viewer = User {
            email: None,
            id: "u-viewer".into(),
            username: "bob".into(),
            password_hash: hash,
            role: Role::Viewer,
            active: true,
            created_at: now.clone(),
            updated_at: now,
        };
        repo.create_user(&editor).await.unwrap();
        repo.create_user(&viewer).await.unwrap();
        let (_, editor_token) =
            auth::create_user_api_token(repo.as_ref(), "u-editor", "agent", None, None)
                .await
                .unwrap();
        let (_, viewer_token) =
            auth::create_user_api_token(repo.as_ref(), "u-viewer", "reader", None, None)
                .await
                .unwrap();
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            service,
            Arc::clone(&registry),
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        );
        let app = router().layer(Extension(state));
        (app, repo, editor_token, viewer_token)
    }

    /// A custom role with no grants must be refused by every MCP read and write tool and
    /// resource, even with draft writes switched on, and never see the draft's title.
    /// Tools that read or change records on the caller's behalf: a role without grants is
    /// refused on each, and the deny-all test below exercises it.
    const MCP_RECORD_TOOLS: &[&str] = &[
        "search_records",
        "get_record",
        "preview_document",
        "create_draft",
        "update_draft",
    ];
    /// Tools that answer every valid bearer by design: the schema views are redacted for
    /// all of them, and validation reads no stored content.
    const MCP_OPEN_TOOLS: &[&str] = &[
        "list_content_types",
        "describe_content_type",
        "validate_document",
    ];

    /// Every tool in the catalogue is classified above, and no classified name is missing
    /// from the catalogue. A new tool fails here until someone decides its policy.
    #[test]
    fn every_mcp_tool_is_classified_for_policy() {
        let catalogue = tool_catalogue(true);
        let served: Vec<&str> = catalogue
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let classified: Vec<&str> = MCP_RECORD_TOOLS
            .iter()
            .chain(MCP_OPEN_TOOLS.iter())
            .copied()
            .collect();
        let unclassified: Vec<&&str> = served
            .iter()
            .filter(|name| !classified.contains(name))
            .collect();
        assert!(
            unclassified.is_empty(),
            "tools without a policy decision: {unclassified:?}"
        );
        let missing: Vec<&&str> = classified
            .iter()
            .filter(|name| !served.contains(name))
            .collect();
        assert!(
            missing.is_empty(),
            "classified tools not in the catalogue: {missing:?}"
        );
    }

    #[tokio::test]
    async fn deny_all_role_is_refused_by_every_mcp_tool_and_resource() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#;
        let (app, repo, _editor, _viewer) = test_app_with(yaml).await;
        save_mode(repo.as_ref(), McpMode::DraftWrite).await.unwrap();
        let service = application::ContentService::new(
            Arc::new(Registry::from_yaml(yaml).unwrap()),
            Arc::<SqliteRepository>::clone(&repo),
        );
        let record = service
            .create_draft("articles", json!({"title": "Secret Title"}))
            .await
            .unwrap();
        repo.upsert_role(storage::RoleDefinition {
            slug: "outsider".into(),
            name: "Outsider".into(),
            description: "No grants at all.".into(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        repo.create_user(&User {
            email: None,
            id: "u-outsider".into(),
            username: "outsider".into(),
            password_hash: "unused".into(),
            role: Role::Custom("outsider".into()),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        let (_, token) =
            auth::create_user_api_token(repo.as_ref(), "u-outsider", "agent", None, None)
                .await
                .unwrap();

        let calls = [
            json!({"name": "search_records", "arguments": {"type": "articles", "q": "Secret"}}),
            json!({"name": "get_record", "arguments": {"id": record.id}}),
            json!({"name": "preview_document", "arguments": {"id": record.id}}),
            json!({"name": "create_draft", "arguments": {"type": "articles", "data": {"title": "Injected"}}}),
            json!({"name": "update_draft", "arguments": {"id": record.id, "data": {"title": "Injected"}}}),
        ];
        let mut failures = Vec::new();
        for (index, params) in calls.into_iter().enumerate() {
            let (_, body) = mcp_call(
                &app,
                &token,
                json!({"jsonrpc": "2.0", "id": index + 1, "method": "tools/call", "params": params}),
            )
            .await;
            let text = body.to_string();
            let refused = body["result"]["isError"] == json!(true);
            if !refused || text.contains("Secret Title") {
                failures.push(format!("{} -> {text}", params["name"]));
            }
        }
        let uri = format!("seder://content/articles/{}", record.id);
        let (_, body) = mcp_call(
            &app,
            &token,
            json!({"jsonrpc": "2.0", "id": 9, "method": "resources/read", "params": {"uri": uri}}),
        )
        .await;
        if body.to_string().contains("Secret Title") {
            failures.push(format!("resources/read {uri} -> {body}"));
        }
        assert!(
            failures.is_empty(),
            "deny-all role reached:\n{}",
            failures.join("\n")
        );
    }

    /// An own-only role reads and changes only its own drafts over MCP: another user of the
    /// same role is refused on Alice's draft by every tool and by the record resource.
    #[tokio::test]
    async fn own_only_role_is_refused_on_other_users_drafts_over_mcp() {
        use storage::{AccessScope, RolePermission};
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#;
        let (app, repo, _editor, _viewer) = test_app_with(yaml).await;
        save_mode(repo.as_ref(), McpMode::DraftWrite).await.unwrap();
        let service = application::ContentService::new(
            Arc::new(Registry::from_yaml(yaml).unwrap()),
            Arc::<SqliteRepository>::clone(&repo),
        );
        let record = service
            .create_draft_by(
                "articles",
                json!({"title": "Secret Title"}),
                Some("u-alice".into()),
            )
            .await
            .unwrap();
        repo.upsert_role(storage::RoleDefinition {
            slug: "copywriter".into(),
            name: "Copywriter".into(),
            description: "Own drafts only.".into(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        repo.upsert_role_permission(RolePermission {
            role_slug: "copywriter".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::Own,
            read_scope: AccessScope::Own,
            update_scope: AccessScope::Own,
            delete_scope: AccessScope::Own,
            publish_scope: AccessScope::Own,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: Default::default(),
        })
        .await
        .unwrap();
        repo.create_user(&User {
            email: None,
            id: "u-bob".into(),
            username: "carol".into(),
            password_hash: "unused".into(),
            role: Role::Custom("copywriter".into()),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-bob", "agent", None, None)
            .await
            .unwrap();

        // Search filters other users' drafts out, so it answers an empty list, not an error.
        let calls = [
            (
                "search_records",
                json!({"name": "search_records", "arguments": {"type": "articles", "q": "Secret"}}),
            ),
            (
                "get_record",
                json!({"name": "get_record", "arguments": {"id": record.id}}),
            ),
            (
                "preview_document",
                json!({"name": "preview_document", "arguments": {"id": record.id}}),
            ),
            (
                "update_draft",
                json!({"name": "update_draft", "arguments": {"id": record.id, "data": {"title": "Injected"}}}),
            ),
        ];
        let mut failures = Vec::new();
        for (index, (name, params)) in calls.into_iter().enumerate() {
            let (_, body) = mcp_call(
                &app,
                &token,
                json!({"jsonrpc": "2.0", "id": index + 1, "method": "tools/call", "params": params}),
            )
            .await;
            let text = body.to_string();
            let refused = body["result"]["isError"] == json!(true);
            let filtered_empty = name == "search_records"
                && body["result"]["structuredContent"]["items"] == json!([]);
            if !(refused || filtered_empty) || text.contains("Secret Title") {
                failures.push(format!("{name} -> {text}"));
            }
        }
        let uri = format!("seder://content/articles/{}", record.id);
        let (_, body) = mcp_call(
            &app,
            &token,
            json!({"jsonrpc": "2.0", "id": 9, "method": "resources/read", "params": {"uri": uri}}),
        )
        .await;
        if body.to_string().contains("Secret Title") {
            failures.push(format!("resources/read {uri} -> {body}"));
        }
        let stored = service.preview(&record.id).await.unwrap().unwrap();
        assert_eq!(stored.data["title"], "Secret Title", "the draft changed");
        assert!(
            failures.is_empty(),
            "own-only role reached Alice's draft:\n{}",
            failures.join("\n")
        );
    }

    #[tokio::test]
    async fn schema_reads_never_expose_operator_settings_to_a_viewer() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    constants: {footer_note: "visible constant"}
    permissions:
      hidden_from_public: [internal_notes]
    preview_url: "https://site.example.test/preview?token=preview-secret"
    fields:
      title: {type: text, required: true}
      internal_notes: {type: text}
forms:
  contact:
    name: Contact
    notify: {to: ["ops@example.test"]}
    webhook_url: "https://hooks.example/?token=abc"
    fields:
      email: {type: text}
webhooks:
  - name: deploy
    url: "https://hooks.example/deploy"
    events: [record.published]
    secret: "hmac-secret-value"
"#;
        let (app, _repo, _editor, viewer) = test_app_with(yaml).await;
        let mut texts = Vec::new();
        for uri in ["seder://schema", "seder://schema/articles"] {
            let (status, body) = mcp_call(
                &app,
                &viewer,
                json!({"jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": {"uri": uri}}),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            texts.push(body.to_string());
        }
        let (status, body) = mcp_call(
            &app,
            &viewer,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                   "params": {"name": "describe_content_type", "arguments": {"type": "articles"}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        texts.push(body.to_string());
        for text in &texts {
            for leaked in [
                "hmac-secret-value",
                "hooks.example",
                "ops@example.test",
                "preview-secret",
                "visible constant",
                "hidden_from_public",
            ] {
                assert!(!text.contains(leaked), "leaked {leaked}: {text}");
            }
            assert!(
                text.contains("internal_notes"),
                "field schema must stay: {text}"
            );
        }
    }

    #[tokio::test]
    async fn mcp_published_reads_leave_out_hidden_fields() {
        const SECRET: &str = "mcp-matrix-secret";
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      internal_notes: {type: text, searchable: true}
    permissions:
      hidden_from_public: [internal_notes]
"#;
        let (app, repo, _editor, viewer) = test_app_with(yaml).await;
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let service = ContentService::new(registry, Arc::<SqliteRepository>::clone(&repo));
        let article = service
            .create_draft(
                "articles",
                json!({"title": "MCP Title", "slug": "mcp-title", "internal_notes": SECRET}),
            )
            .await
            .unwrap();
        assert!(service.publish(&article.id).await.unwrap());

        let (status, body) = mcp_call(
            &app,
            &viewer,
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read",
                   "params": {"uri": format!("seder://content/articles/{}", article.id)}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let text = body.to_string();
        assert!(text.contains("MCP Title"), "{text}");
        assert!(!text.contains(SECRET), "MCP published read leaked: {text}");
    }

    /// A role that may read articles but not one field must not get that field's value from
    /// `get_record` or find the record by it in `search_records`. An editor sees both.
    #[tokio::test]
    async fn hidden_field_value_stays_out_of_mcp_record_tools_for_a_reader() {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      internal_notes: {type: text}
"#;
        let (app, repo, editor_token, _viewer) = test_app_with(yaml).await;
        save_mode(repo.as_ref(), McpMode::DraftWrite).await.unwrap();
        let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
        let service =
            application::ContentService::new(registry, Arc::<SqliteRepository>::clone(&repo));
        let record = service
            .create_draft(
                "articles",
                json!({"title": "Probe Title", "internal_notes": "Secret Note"}),
            )
            .await
            .unwrap();

        repo.upsert_role(storage::RoleDefinition {
            slug: "reader".into(),
            name: "Reader".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        let mut field_rules = std::collections::BTreeMap::new();
        field_rules.insert("internal_notes".to_string(), storage::FieldAccess::Hidden);
        repo.upsert_role_permission(storage::RolePermission {
            role_slug: "reader".into(),
            record_type: "articles".into(),
            create_scope: storage::AccessScope::None,
            read_scope: storage::AccessScope::All,
            update_scope: storage::AccessScope::None,
            delete_scope: storage::AccessScope::None,
            publish_scope: storage::AccessScope::None,
            approve_scope: storage::AccessScope::None,
            request_review_scope: storage::AccessScope::None,
            field_rules,
        })
        .await
        .unwrap();
        repo.create_user(&User {
            email: None,
            id: "u-reader".into(),
            username: "reader".into(),
            password_hash: "unused".into(),
            role: Role::Custom("reader".into()),
            active: true,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
        let (_, reader_token) =
            auth::create_user_api_token(repo.as_ref(), "u-reader", "agent", None, None)
                .await
                .unwrap();

        let get = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "get_record", "arguments": {"id": record.id}}});
        let search = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "search_records", "arguments": {"type": "articles", "q": "Secret Note"}}});

        let (_, reader_get) = mcp_call(&app, &reader_token, get.clone()).await;
        let reader_get = reader_get.to_string();
        assert!(
            reader_get.contains("Probe Title"),
            "reader lost the title: {reader_get}"
        );
        assert!(
            !reader_get.contains("Secret Note"),
            "hidden value via get_record: {reader_get}"
        );

        let (_, reader_search) = mcp_call(&app, &reader_token, search.clone()).await;
        assert!(
            !reader_search.to_string().contains(&record.id),
            "search matched a hidden value: {reader_search}"
        );

        // Control: the editor sees the value through the same tool.
        let (_, editor_get) = mcp_call(&app, &editor_token, get).await;
        assert!(
            editor_get.to_string().contains("Secret Note"),
            "editor control: {editor_get}"
        );
    }

    async fn mcp_call(app: &Router, token: &str, body: Value) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json)
    }

    #[tokio::test]
    async fn validate_document_needs_a_write_grant_so_it_is_no_slug_oracle() {
        let (app, _repo, _editor_token, viewer_token) = test_app().await;
        let (_, reply) = mcp_call(
            &app,
            &viewer_token,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "validate_document",
                    "arguments": { "type": "articles", "data": { "title": "x" } }
                }
            }),
        )
        .await;
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert!(
            reply.to_string().contains("does not permit validating"),
            "{reply}"
        );
    }

    #[tokio::test]
    async fn typed_arguments_are_refused_rather_than_dropped() {
        let (app, repo, editor_token, _) = test_app().await;
        save_mode(repo.as_ref(), McpMode::DraftWrite).await.unwrap();
        let service = application::ContentService::new(
            Arc::new(Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
            ).unwrap()),
            Arc::<SqliteRepository>::clone(&repo),
        );
        let record = service
            .create_draft("articles", json!({"title": "One"}))
            .await
            .unwrap();
        let update = |expected: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "update_draft",
                    "arguments": {"id": record.id, "data": {"title": "Two"}, "expected_revision": expected}
                }
            })
        };

        // A string revision is not a precondition. It must be refused, not treated as absent.
        let (_, refused) = mcp_call(&app, &editor_token, update(json!("3"))).await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_eq!(
            refused["result"]["structuredContent"]["error"],
            "'expected_revision' must be an integer."
        );
        let stored = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(
            stored.data["title"], "One",
            "the refused write changed nothing"
        );

        // An integer or null is accepted as before.
        let (_, ok) = mcp_call(&app, &editor_token, update(json!(stored.revision))).await;
        assert_ne!(ok["result"]["isError"], true, "{ok}");

        // Search limit is a number in 1 to 50; a string or an out-of-range value is refused.
        let search = |limit: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "search_records", "arguments": {"type": "articles", "q": "One", "limit": limit}}
            })
        };
        let (_, bad_type) = mcp_call(&app, &editor_token, search(json!("5"))).await;
        assert_eq!(bad_type["result"]["isError"], true, "{bad_type}");
        let (_, too_big) = mcp_call(&app, &editor_token, search(json!(51))).await;
        assert_eq!(too_big["result"]["isError"], true, "{too_big}");
    }

    #[tokio::test]
    async fn mcp_defaults_to_read_only_validates_dry_run_and_gates_writes() {
        let (app, repo, editor_token, viewer_token) = test_app().await;

        // 1. Default mode is ReadOnly: initialize & tools/list omit write tools.
        let (status, init) = mcp_call(
            &app,
            &editor_token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(init["result"]["serverInfo"]["mode"], "read_only");

        let (_, tools) = mcp_call(
            &app,
            &editor_token,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .await;
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"validate_document"));
        assert!(!names.contains(&"create_draft"));

        // 2. Dry-run validate_document reports field errors and writes nothing to DB.
        let (_, invalid) = mcp_call(
            &app,
            &editor_token,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "validate_document",
                    "arguments": { "type": "articles", "data": { "views": -5 } }
                }
            }),
        )
        .await;
        assert_eq!(invalid["result"]["structuredContent"]["valid"], false);
        assert!(
            invalid["result"]["structuredContent"]["errors"]
                .as_array()
                .unwrap()
                .len()
                >= 2
        );

        let (_, valid) = mcp_call(
            &app,
            &editor_token,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "validate_document",
                    "arguments": { "type": "articles", "data": { "title": "Hello layout", "views": 3 } }
                }
            }),
        )
        .await;
        assert_eq!(valid["result"]["structuredContent"]["valid"], true);
        assert_eq!(
            valid["result"]["structuredContent"]["prepared_data"]["slug"],
            "hello-layout"
        );
        assert!(repo.list("articles", 10, 0).await.unwrap().is_empty());

        // 3. create_draft is blocked in read_only mode.
        let (_, blocked) = mcp_call(
            &app,
            &editor_token,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "create_draft",
                    "arguments": { "type": "articles", "data": { "title": "Blocked" } }
                }
            }),
        )
        .await;
        assert_eq!(blocked["result"]["isError"], true);

        // 4. Switching to DraftWrite allows editor to create & update drafts,
        //    while still blocking viewer tokens!
        save_mode(repo.as_ref(), McpMode::DraftWrite).await.unwrap();
        let (_, created) = mcp_call(
            &app,
            &editor_token,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "create_draft",
                    "arguments": { "type": "articles", "data": { "title": "Agent draft" } }
                }
            }),
        )
        .await;
        assert_eq!(created["result"]["isError"], false);
        let id = created["result"]["structuredContent"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let (_, viewer_denied) = mcp_call(
            &app,
            &viewer_token,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "create_draft",
                    "arguments": { "type": "articles", "data": { "title": "Nope" } }
                }
            }),
        )
        .await;
        assert_eq!(viewer_denied["result"]["isError"], true);

        // 5. Disabled mode returns 404.
        save_mode(repo.as_ref(), McpMode::Disabled).await.unwrap();
        let (disabled_status, _) = mcp_call(
            &app,
            &editor_token,
            json!({"jsonrpc": "2.0", "id": 8, "method": "ping"}),
        )
        .await;
        assert_eq!(disabled_status, StatusCode::NOT_FOUND);
        assert!(!id.is_empty());
    }
}

/// The registry as MCP clients may read it: the full schema without secret
/// material. Webhook signing secrets and form notification targets are
/// configuration, not schema, and never leave the server.
/// The schema as MCP clients may read it. Every bearer gets this view, whatever its role:
/// webhook secrets and target URLs, form notification targets and webhook URLs, constants,
/// permissions and preview URL templates are removed. The removal is by location, not by key
/// name, so a field called `secret` in a type's own fields is still described.
fn schema_for_clients(registry: &schema::Registry) -> Value {
    let mut value = serde_json::to_value(registry).unwrap_or(Value::Null);
    redact_registry(&mut value);
    value
}

/// Keys of the registry an MCP client may read. Anything not listed is withheld, so a
/// key added to the schema later stays private until it is reviewed and listed here.
const REGISTRY_KEYS: &[&str] = &[
    "locales",
    "collections",
    "singletons",
    "taxonomies",
    "components",
    "forms",
    "webhooks",
];
/// Keys of a content type an MCP client may read. Constants, permissions and preview
/// URLs are withheld: they can carry hidden values, tokens or internal addresses.
const CONTENT_TYPE_KEYS: &[&str] = &[
    "name",
    "singular_name",
    "fields",
    "taxonomies",
    "versioning",
    "hierarchical",
    "seo",
    "label",
    "localisation",
    "workflow",
    "publish_on_approve",
];
/// Keys of a form an MCP client may read. Notification addresses, endpoint URLs and
/// inbox roles are withheld.
const FORM_KEYS: &[&str] = &[
    "name",
    "description",
    "submit_label",
    "confirmation",
    "honeypot",
    "retention_days",
    "fields",
];
/// Keys of a webhook an MCP client may read. Its URL and signing secret are withheld.
const WEBHOOK_KEYS: &[&str] = &["name", "events", "types"];

/// Keeps only the listed keys of a JSON object; other values are left as they are.
fn keep_keys(value: &mut Value, keys: &[&str]) {
    if let Some(map) = value.as_object_mut() {
        map.retain(|key, _| keys.contains(&key.as_str()));
    }
}

fn redact_registry(value: &mut Value) {
    keep_keys(value, REGISTRY_KEYS);
    for section in ["collections", "singletons", "taxonomies", "components"] {
        if let Some(types) = value.get_mut(section).and_then(Value::as_object_mut) {
            types.values_mut().for_each(redact_record_type);
        }
    }
    if let Some(forms) = value.get_mut("forms").and_then(Value::as_object_mut) {
        for form in forms.values_mut() {
            keep_keys(form, FORM_KEYS);
            if let Some(fields) = form.get_mut("fields") {
                redact_field_map(fields);
            }
        }
    }
    if let Some(hooks) = value.get_mut("webhooks").and_then(Value::as_array_mut) {
        for hook in hooks {
            keep_keys(hook, WEBHOOK_KEYS);
        }
    }
}

fn redact_record_type(value: &mut Value) {
    keep_keys(value, CONTENT_TYPE_KEYS);
    if let Some(fields) = value.get_mut("fields") {
        redact_field_map(fields);
    }
    if let Some(localisation) = value.get_mut("localisation") {
        keep_keys(localisation, LOCALISATION_KEYS);
    }
}

/// Keys of a field definition an MCP client may read, across every field type. Nested
/// fields, blocks and admin layout are checked the same way, so a key added to a field
/// later is withheld until it is listed here.
const FIELD_KEYS: &[&str] = &[
    "type",
    "required",
    "localized",
    "searchable",
    "admin",
    "fallback",
    "max_length",
    "default",
    "uses",
    "min",
    "max",
    "options",
    "multiple",
    "limit",
    "fields",
    "blocks",
    "to",
    "filter",
    "shape",
    "write",
    "max_bytes",
    "max_depth",
    "cells",
    "header",
    "max_rows",
    "max_columns",
    "caption",
    "accept",
    "folder",
];
/// Keys of a field's admin layout an MCP client may read.
const FIELD_ADMIN_KEYS: &[&str] = &[
    "placement",
    "tab",
    "section",
    "collapsible",
    "collapsed",
    "display",
    "label",
    "help",
    "hidden",
    "readonly",
];
/// Keys of one block variant an MCP client may read.
const BLOCK_VARIANT_KEYS: &[&str] = &["fields", "component"];
/// Keys of a localisation policy an MCP client may read.
const LOCALISATION_KEYS: &[&str] = &["mode", "fallback", "public_fallback"];

/// Redacts a map of field definitions (a type's fields, a set's or collection's fields,
/// an inline block's fields).
fn redact_field_map(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        fields.values_mut().for_each(redact_field);
    }
}

fn redact_field(value: &mut Value) {
    keep_keys(value, FIELD_KEYS);
    if let Some(admin) = value.get_mut("admin") {
        keep_keys(admin, FIELD_ADMIN_KEYS);
    }
    if let Some(nested) = value.get_mut("fields") {
        redact_field_map(nested);
    }
    if let Some(blocks) = value.get_mut("blocks").and_then(Value::as_object_mut) {
        for variant in blocks.values_mut() {
            keep_keys(variant, BLOCK_VARIANT_KEYS);
            if let Some(fields) = variant.get_mut("fields") {
                redact_field_map(fields);
            }
        }
    }
}

#[cfg(test)]
mod schema_redaction_tests {
    use super::*;

    const SECRET: &str = "hmac-secret-value";
    const NOTIFY: &str = "ops@example.test";
    const HOOK: &str = "https://hooks.example/?token=abc";

    fn registry() -> schema::Registry {
        schema::Registry::from_yaml(&format!(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    constants: {{ footer_note: "visible constant" }}
    permissions:
      hidden_from_public: [internal_notes]
    preview_url: "https://site.example.test/preview?token=preview-secret"
    fields:
      title: {{type: text, required: true}}
      internal_notes: {{type: text}}
      secret: {{type: text}}
forms:
  contact:
    name: Contact
    notify:
      to: ["{NOTIFY}"]
    webhook_url: "{HOOK}"
    fields:
      email: {{type: text}}
webhooks:
  - name: deploy
    url: "{HOOK}"
    events: [record.published]
    secret: "{SECRET}"
"#
        ))
        .unwrap()
    }

    fn assert_no_leaks(text: &str) {
        for leaked in [
            SECRET,
            NOTIFY,
            HOOK,
            "preview-secret",
            "visible constant",
            "hidden_from_public",
        ] {
            assert!(!text.contains(leaked), "leaked {leaked}: {text}");
        }
    }

    #[test]
    fn schema_resource_drops_operator_settings_but_keeps_field_schema() {
        let value = schema_for_clients(&registry());
        let text = value.to_string();
        assert_no_leaks(&text);
        assert_eq!(value["webhooks"][0]["name"], "deploy");
        // A field named `secret` is part of the type schema, not a redacted setting.
        assert!(value["collections"]["articles"]["fields"]["secret"].is_object());
        assert_eq!(value["collections"]["articles"]["name"], "Articles");
    }

    /// Every key name that the schema views may return. A key that appears in a view
    /// without being listed here fails this test: a new operator setting has to be
    /// decided (kept, redacted, or allowed here) before it can reach MCP clients.
    const ALLOWED_VIEW_KEYS: &[&str] = &[
        "locales",
        "collections",
        "singletons",
        "taxonomies",
        "components",
        "forms",
        "webhooks",
        "name",
        "singular_name",
        "fields",
        "label",
        "localisation",
        "versioning",
        "admin",
        "requires_review",
        "workflow",
        "hierarchy",
        "description",
        "seo",
        "default",
        "required",
        "localized",
        "searchable",
        "max_length",
        "min",
        "max",
        "uses",
        "to",
        "options",
        "items",
        "blocks",
        "variants",
        "limit",
        "many",
        "kind",
        "type",
        "default_locale",
        "supported",
        "fallback",
        "public_fallback",
        "mode",
        "events",
        "types",
        "submit_label",
        "confirmation",
        "honeypot",
        "retention_days",
        "key",
    ];

    #[test]
    fn schema_views_expose_only_allowed_keys() {
        // Names chosen by the operator (type keys, field names, form keys) are data, not
        // structure, so they are not checked; the keys of the settings around them are.
        const OPERATOR_NAMED: &[&str] = &[
            "collections",
            "singletons",
            "taxonomies",
            "components",
            "forms",
            "fields",
            "variants",
        ];
        fn collect(
            value: &Value,
            parent: Option<&str>,
            keys: &mut std::collections::BTreeSet<String>,
        ) {
            match value {
                Value::Object(map) => {
                    let named = parent.is_some_and(|p| OPERATOR_NAMED.contains(&p));
                    for (key, child) in map {
                        if !named {
                            keys.insert(key.clone());
                        }
                        collect(child, Some(key), keys);
                    }
                }
                Value::Array(items) => {
                    items.iter().for_each(|item| collect(item, parent, keys));
                }
                _ => {}
            }
        }
        let value = schema_for_clients(&registry());
        let mut keys = std::collections::BTreeSet::new();
        collect(&value, None, &mut keys);
        let unexpected: Vec<&String> = keys
            .iter()
            .filter(|key| !ALLOWED_VIEW_KEYS.contains(&key.as_str()))
            .collect();
        assert!(
            unexpected.is_empty(),
            "undecided keys reach MCP: {unexpected:?}"
        );
    }

    /// A key an operator never meant to expose, planted at every depth a field can nest.
    /// Each one must be withheld: a key that is not listed is removed, however deep.
    #[test]
    fn unlisted_keys_are_withheld_at_every_field_depth() {
        let mut value = serde_json::json!({
            "name": "Articles",
            "singular_name": "Article",
            "api_key": "planted-field-level",
            "localisation": {"mode": "shared", "internal_hook": "planted-localisation"},
            "fields": {
                "title": {"type": "text", "internal_hook": "planted-field", "admin": {"label": "Title", "internal_hook": "planted-admin"}},
                "parts": {
                    "type": "set",
                    "internal_hook": "planted-set",
                    "fields": {"inner": {"type": "text", "internal_hook": "planted-nested-field"}}
                },
                "blocks": {
                    "type": "block",
                    "blocks": {
                        "hero": {"fields": {"deep": {"type": "text", "internal_hook": "planted-block-field"}}, "internal_hook": "planted-block"},
                        "ref": {"component": "promo", "internal_hook": "planted-reference"}
                    }
                }
            }
        });
        redact_record_type(&mut value);
        let text = value.to_string();
        for planted in [
            "planted-field-level",
            "planted-localisation",
            "planted-field",
            "planted-admin",
            "planted-set",
            "planted-nested-field",
            "planted-block-field",
            "planted-block",
            "planted-reference",
        ] {
            assert!(!text.contains(planted), "{planted} survived: {text}");
        }
        // The listed structure stays: types, labels and nested fields are still described.
        assert_eq!(value["fields"]["title"]["admin"]["label"], "Title");
        assert_eq!(value["fields"]["parts"]["fields"]["inner"]["type"], "text");
        assert_eq!(
            value["fields"]["blocks"]["blocks"]["hero"]["fields"]["deep"]["type"],
            "text"
        );
        assert_eq!(
            value["fields"]["blocks"]["blocks"]["ref"]["component"],
            "promo"
        );
    }

    #[test]
    fn single_type_view_matches_the_registry_view() {
        let registry = registry();
        let mut value = serde_json::to_value(registry.get_type("articles").unwrap()).unwrap();
        redact_record_type(&mut value);
        let text = value.to_string();
        assert_no_leaks(&text);
        assert!(value["fields"]["title"].is_object());
    }
}

#[cfg(test)]
mod schema_allowlist_tests {
    use super::*;

    /// A key added to the schema later is withheld until it is listed, not shown by default.
    #[test]
    fn unlisted_content_type_keys_are_withheld() {
        let mut value = json!({
            "name": "Articles",
            "fields": {"title": {"type": "text"}},
            "future_internal_setting": "do-not-expose"
        });
        redact_record_type(&mut value);
        assert!(value.get("future_internal_setting").is_none());
        assert_eq!(value["name"], "Articles");
        assert!(value.get("fields").is_some());
    }
}
