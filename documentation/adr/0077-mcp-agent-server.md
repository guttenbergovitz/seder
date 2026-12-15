# ADR 0077: Native MCP server for schema introspection, dry-run validation and draft authoring

- **Status:** Accepted
- **Date:** 2026-12-15
- **Supersedes:** None
- **Superseded by:** None

## Context

AI agents — including agentic layout builders that compose structured pages,
typed blocks, components and references — need a reliable contract to inspect
the configured content schema, look up existing media/component/record IDs, and
validate candidate payloads before saving.

Without a native validation loop, agents either hallucinate field names and
block shapes or write invalid records directly through generic REST/GraphQL
endpoints. Seder already has a strongly typed `schema::Registry`, a shared
validation pipeline in `application::ContentService`, persisted personal API
bearer tokens with role-based permissions (ADR 0066), optimistic concurrency,
revision history, and an audit log (ADR 0072).

## Decision

1. **Streamable HTTP MCP endpoint (`POST /mcp`):** Expose a native Model Context
   Protocol (JSON-RPC 2.0) server directly inside the `seder` Axum binary with
   zero external MCP SDK dependencies, implementing `initialize`,
   `notifications/initialized`, `ping`, `tools/list`, `tools/call`,
   `resources/list`, and `resources/read`.
2. **Bearer token authentication & RBAC:** Every `/mcp` request requires an
   `Authorization: Bearer <token>` header validated against persisted user API
   tokens (or the configured static `API_TOKEN` when present). Tool execution
   strictly enforces the token owner's role and per-type `permissions`
   overrides, and records mutations in `audit_events`.
3. **Explicit access modes with safe default:**
   - `disabled` — `/mcp` returns `404 Not Found`.
   - `read_only` (**default**) — exposes only read-only schema introspection,
     record lookup/search, preview, and dry-run `validate_document`. Write tools
     are omitted from `tools/list` and rejected if called.
   - `draft_write` — additionally exposes `create_draft` and `update_draft`
     (with optional `expected_revision` optimistic concurrency). Agents never
     auto-publish records through MCP; publication remains a human editorial
     decision.
4. **Persistence and operator override:** The active mode is stored in the
   repository metadata table (`mcp_mode`) and can be viewed and toggled by
   Administrators in **Settings → Agent access (MCP)** (`/admin/settings/mcp`).
   Setting the `MCP_MODE` environment variable (`disabled`, `read_only`, or
   `draft_write`) overrides and locks the mode at the infrastructure level, with
   the lock clearly indicated in Settings.
5. **Dry-run validation (`validate_document`):** Runs the same schema, block,
   rich-text, reference-target, and slug-uniqueness checks as draft creation
   without writing to storage, returning `{ valid, errors: [{ path, message }] }`
   so agents can self-correct before creating or updating a draft.

## Consequences

- Agentic layout builders and MCP clients (Claude, Cursor, Antigravity, custom
  pipelines) can inspect Seder's exact schema and validate complex block/layout
  payloads in a tight loop with zero database side effects.
- Administrators have unambiguous visibility in Settings over whether agents can
  create/edit drafts or only read and validate, while RBAC and revision history
  prevent unauthorised or irreversible changes.
- Because the protocol handler is pure JSON-RPC 2.0 over `serde_json`, a future
  `seder mcp` stdio command can reuse the exact same dispatcher.
