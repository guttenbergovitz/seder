+++
title = "MCP agent server"
description = "Connect AI agents to Seder through the Model Context Protocol: modes, authentication, tools, resources and what an agent is never allowed to do."
weight = 5
+++

Seder serves the Model Context Protocol at `POST /mcp`. An agent uses it to read the
content schema, look up records, check a candidate document against the schema, and, if
you allow it, save a draft. An agent never publishes.

The server speaks JSON-RPC 2.0 over Streamable HTTP, protocol version `2025-03-26`. It
has no external SDK dependency.

## Modes

The mode decides what an agent can do. It is set in **Settings → Agent access (MCP)**,
or by the `MCP_MODE` environment variable. The environment variable overrides the
setting.

| Mode | Accepted values | Tools available |
| --- | --- | --- |
| `disabled` | `disabled`, `off` | None. The endpoint refuses every request. |
| `read_only` | `read_only`, `readonly`, `read` | Read and validate. **Default.** |
| `draft_write` | `draft_write`, `drafts`, `write` | Read, validate, and create or update drafts. |


## Authentication

Every request needs a personal API token in the header:

```http
POST /mcp
Authorization: Bearer seder_…
Content-Type: application/json
```

Create the token under **My account**, as described in [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).
The token acts as its owner, so the owner's role and field rules apply to everything the
agent reads and writes, and the role that the token is limited to applies as well. A request without a token returns JSON-RPC error `-32001` with
the message `Authorization: Bearer <personal-api-token> is required.`

Limit the token of an agent to the least role it needs. Give the agent its own account if the
audit log should tell its changes from yours. A `viewer` token can read the
schema and drafts. An `editor` token can create drafts, and cannot publish.

## Session

```sh
curl -s http://127.0.0.1:3000/mcp \
  -H "Authorization: Bearer $SEDER_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}'
```

The `initialize` response carries `serverInfo` with the name `seder-mcp`, the version and
the current mode. Then call `tools/list`, `tools/call`, `resources/list` and
`resources/read` as usual.

## Tools

### Available in every mode that reads

| Tool | Arguments | Purpose |
| --- | --- | --- |
| `list_content_types` | none | Every collection, singleton, vocabulary and component, with field counts and localisation mode. |
| `describe_content_type` | `type` (required) | Field schema for one type: block variants, required fields and localisation policy. |
| `validate_document` | `type` (required), `data` (required), `locale`, `exclude_id` | Dry run. Checks a candidate document against the schema and returns errors. Writes nothing. Layout payloads are accepted. |
| `search_records` | `type` (required), `q`, `limit` | Searches **draft** records by title or ID. Use it to find a real record, component, vocabulary term or media item to reference. |
| `get_record` | `id` (required) | One record by ID, with its current revision and publication status. Returns the draft. |
| `preview_document` | `id` (required) | The resolved draft: derived fallbacks, SEO values and publication state. |

### Added in `draft_write`

| Tool | Arguments | Purpose |
| --- | --- | --- |
| `create_draft` | `type` (required), `data` (required) | Validates and saves a new draft as revision 1. The tool description states that it never publishes. |
| `update_draft` | `id` (required), `data` (required), `expected_revision` | Validates and saves a new draft revision. `expected_revision` gives optimistic concurrency, as in the REST API. |

Each write creates an audit event under the token's owner.

## Resources

Resources are read-only, and are listed with `resources/list`.

| URI | Contents |
| --- | --- |
| `seder://schema` | The content schema, without operator settings (see below). |
| `seder://schema/{key}` | The schema of one type, without operator settings (see below). |
| `seder://llms.txt` | The published content index, in the same form as `/llms.txt`. |
| `seder://content/{type}/{slug_or_id}` | One record, by slug or ID. |

The schema views are the same for every token, whatever its role. They leave out webhook
secrets and target URLs, form notification recipients and webhook URLs, constants,
permissions (including `hidden_from_public`) and preview URL templates. Field definitions
stay. Read these settings from the server configuration, not from MCP.

`resources/templates/list` returns the URI templates.

## What an agent cannot do

- **Publish or unpublish.** No tool does either. A person publishes in the admin.
- **Delete.** No tool moves a record to the Trash.
- **Change the schema.** The schema is read-only through MCP.
- **Read beyond its owner's role.** Field and record scope rules apply to every call.

When an agent asks for a write in `read_only` mode, Seder returns:

```text
MCP server is in read-only mode. Enable Draft authoring in Settings -> Agent access (MCP) to allow draft creation.
```

## Recommended setup

1. Keep `read_only` until the agent's behaviour is understood.
2. Create a dedicated token for the agent, limited to *Editor* or to a custom role for the types
   it needs, with an expiry date.
3. Switch to `draft_write` only for the duration of a job, then switch back.
4. Review the audit log for agent writes. See [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

For the public, read-only route to the same content, use `/llms.txt` and the Markdown view
of a record. See [REST API: Markdown](@/developer-guide/rest-api.md#markdown).
