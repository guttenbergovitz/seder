+++
title = "MCP agent server"
description = "Connect AI agents and layout builders to Seder's native Streamable HTTP MCP endpoint."
weight = 5
+++

Seder includes a native **Model Context Protocol (MCP)** server at `POST /mcp` (Streamable HTTP, JSON-RPC 2.0, zero external SDK dependencies). It lets AI agents inspect your live content schema, validate generated JSON documents against real database constraints, search drafts, and optionally author drafts.

## MCP Resources

In addition to tools, `/mcp` exposes read-only resources via `resources/list`, `resources/templates/list`, and `resources/read`:

| URI / Template | MIME type | Description |
| --- | --- | --- |
| `seder://schema` | `application/json` | Complete YAML-derived content registry. |
| `seder://schema/{type}` | `application/json` | Field schema and block variants for one content type. |
| `seder://llms.txt` | `text/markdown` | Canonical published content index for LLM discovery. |
| `seder://content/{type}/{slug_or_id}` | `text/markdown` | Deterministic Markdown + YAML frontmatter with `_meta` provenance (`revision`, `updated_at`, `published_at`, `locale`, `content_hash`). Append `?locale=<code>` for a specific locale. |

## Authentication and policy

Every request to `POST /mcp` requires a personal API bearer token (`Authorization: Bearer <token>`). Access is governed by both the user's role/field permissions and the global workspace policy under **Settings → Agent access (MCP)** (`/admin/settings/mcp`):

| Mode | Permitted operations |
| --- | --- |
| `disabled` | Rejects all MCP requests. |
| `read_only` *(default)* | Schema introspection, live dry-run validation, search, read, and preview. |
| `draft_write` | All read-only tools plus `create_draft` and `update_draft`. **MCP never auto-publishes.** |

You can override the database setting in production via `MCP_MODE=disabled|read_only|draft_write`.

## Available tools

| Tool | Description |
| --- | --- |
| `list_content_types` | Lists declared collections, singletons, components, and vocabularies. |
| `describe_content_type` | Returns the exact field definitions, limits, and block variants for one type. |
| `validate_document` | Runs live dry-run validation (schema, typed blocks, rich-text AST, image & relation targets, slug uniqueness) without writing to the database. |
| `search_records` | Searches draft records (supports optional `type`, `q`, `locale`, and `limit`). |
| `get_record` | Reads one draft record (respecting `own` ownership and stripping `hidden` fields). |
| `preview_document` | Returns resolved draft data including derived fallbacks and SEO fields. |
| `create_draft` / `update_draft` | Available in `draft_write` mode only; stamps `created_by`, enforces field permissions, and records audit events. |

## Example: live dry-run validation

```sh
curl -X POST http://127.0.0.1:3000/mcp \
  -H "Authorization: Bearer $SEDER_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "tools/call",
    "params": {
      "name": "validate_document",
      "arguments": {
        "type": "articles",
        "data": { "title": "Generated draft" }
      }
    }
  }'
```
