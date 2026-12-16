+++
title = "Accounts, roles, and permissions"
description = "Manage personal API tokens, user accounts, custom roles, own-record conditions, and field-level access."
weight = 6
+++

Seder separates personal account settings from administrator user and role governance.

## My account (`/admin/account`)

Available to every signed-in user regardless of role:

- **Change password:** rotate your own password; all other active sessions are signed out automatically while keeping your current session active.
- **Personal API tokens:** mint and revoke `Bearer` tokens for REST, GraphQL, and MCP integrations. Tokens inherit your exact role permissions and are shown once upon creation.

## Users & access (`/admin/settings/users`)

Available to administrators:

- Create accounts via the **Add user** drawer and assign any built-in (`Administrator`, `Editor`, `Viewer`) or custom role.
- Open **Manage** on any user to change their role, deactivate their account (revoking sessions immediately), or reset their password.
- Seder prevents disabling or demoting the last active administrator.

## Roles & permissions (`/admin/settings/roles`)

Available to administrators. Click **Add role** to create a custom role (for example `copywriter` or `seo_manager`), then click **Configure permissions →** to set its matrix per content type:

| Setting | Options | Effect |
| --- | --- | --- |
| **Action scope** (`Create`, `Read`, `Update`, `Delete`, `Publish`) | `All records` · `Own records` · `No access` | `Own records` restricts reads and mutations strictly to records created by the signed-in user. |
| **Field access** (per field) | `Editable` · `Read-only` · `Hidden` | `Hidden` strips the field from APIs and omits it in the editor; `Read-only` locks it in the editor and rejects API mutations with `403 Forbidden`. |

{% notice() %}
The built-in `admin` role always retains unrestricted access across all content types and fields and cannot be deleted or locked out. Custom roles start with deny-by-default permissions until you grant access.
{% end %}
