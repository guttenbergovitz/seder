+++
title = "Workspace"
description = "A tour of the admin interface: the sidebar, records and editor panes, the publishing panel, search, themes and settings pages."
weight = 1
+++

The admin is the editor's workspace. It is server-rendered, so it works without a build
step, and it keeps the same rules as the API.

## Layout

- **Sidebar.** Overview, one entry per collection, singleton and form, Media, and Settings.
  **Collapse sidebar** hides it.
- **Records pane.** The list of records for the type you are viewing. It has a filter, sorting,
  pagination and bulk selection. **Collapse records pane** and **Show records pane** toggle it.
- **Editor.** The fields of the record, grouped by tab or section as the schema declares.
- **Publishing panel.** Status, publishing actions, schedule and revision history. **Collapse
  publishing panel** hides it.

You can resize the sidebar and the records pane by dragging their edges.

## Searching

**Quick search** (Ctrl+K, or ⌘K) opens a search across records and pages. The records pane has its
own **Filter records** box for the current type. Media and submissions have their own search boxes.

## Settings

Settings contains the pages that change how Seder runs, and who may use it.

| Page | Purpose |
| --- | --- |
| **Users & access** | Accounts, passwords and personal tokens. See [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md). |
| **Roles & permissions** | Custom roles and the permission matrix per type. |
| **Audit log** | Filterable record of sign-ins, changes and publication. |
| **External sources** | The last run of each source, its errors and a button to run it. Shown when the schema declares a source. See [External sources](@/developer-guide/external-sources.md). |
| **Trash** | Restore or purge deleted records. See [Trash and recovery](@/user-guide/trash.md). |
| **Agent access (MCP)** | Sets the mode for AI agents. See [MCP agent server](@/developer-guide/mcp-agent-server.md). |
| **AI assistant** | Configures the drafting assistant. |
| **Site** | Editing of singleton records, such as site settings. |
| **Content schema** | Shows the loaded schema. Read-only unless the server was started with `ENABLE_SCHEMA_EDITOR=1`. |

Pages you cannot use do not appear in the sidebar.

## Themes and display

The interface offers **Light**, **Dark** and **Royal** themes under **Colour theme**. The
choice is stored in your browser, so each browser keeps its own.

## Keyboard

| Keys | Action |
| --- | --- |
| Ctrl+S, ⌘S | Save draft |
| Ctrl+Enter, ⌘Enter | Publish |
| Ctrl+K, ⌘K | Quick search |
| Escape | Close the open dialog, or the search list |

Shortcuts for saving and publishing do not fire while a dialog is open.
