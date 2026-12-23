+++
title = "Accounts, roles, and permissions"
description = "Manage personal API tokens, user accounts, custom roles, own-record conditions, and field-level access with practical examples."
weight = 6
+++

Seder separates personal account settings from administrator user and role governance. Every permission rule is evaluated by one central policy engine (`TypePolicy`) so Admin, REST, GraphQL, and MCP enforce the exact same boundaries.

## My account (`/admin/account`)

Available to every signed-in user regardless of role:

- **Change password:** rotate your own password; all other active sessions are signed out automatically while keeping your current session active.
- **Personal API tokens:** mint and revoke `Bearer` tokens for REST, GraphQL, and MCP integrations. Tokens inherit your exact role permissions and are shown once upon creation.

## Users & access (`/admin/settings/users`)

Available to administrators:

- Create accounts via the **Add user** drawer and assign any built-in (`Administrator`, `Editor`, `Viewer`) or custom role.
- Give each account an **Email** address. It is optional, but single sign-on needs it to match a person to an account. See [Sign-in with SSO](#sign-in-with-sso).
- Open **Manage** on any user to change their role, deactivate their account (revoking sessions immediately), or reset their password.
- Seder prevents disabling or demoting the last active administrator.
- If an operator loses administrator access, reset the password from the CLI with `RECOVERY_PASSWORD=... seder reset-admin <username>`.

## Two-factor sign-in

Any account can add an authenticator app (TOTP) under **My account → Password & security**.
Scan or enter the secret, then type a code from the app to confirm. Seder then shows ten
recovery codes once. Store them somewhere safe.

- Sign-in with a password then asks for a six-digit code, or one recovery code.
- Each recovery code works once. Each app code works once for its 30-second step.
- Turning it off needs your current password and a code.
- Two-factor applies to password sign-in. Single sign-on relies on your identity provider.
- Personal API tokens are not affected.
- If you lose the app and the recovery codes, an operator runs
  `seder reset-totp <username>` on the server.

## Forgot your password

When the server has e-mail and `PUBLIC_BASE_URL` set, the sign-in page shows
**Forgot your password?**. Enter your username or e-mail address. If an active account
matches and has an address on file, Seder sends a link:

- The link opens a page where you choose a new password. It works once and expires after
  30 minutes. A newer request makes earlier links unusable.
- Changing the password signs out every session for that account.
- The page gives the same answer whether or not the account exists.

The link is only as safe as the mailbox it is sent to. Accounts without an e-mail address
cannot use this, so an administrator resets them as above.

## Sign-in with SSO

If your instance uses single sign-on, the login page shows **Sign in with SSO**
above the password form. Choose it to sign in with your organisation's account.
Seder matches you to an account by the e-mail your provider has verified, so the
address stored on your account must be the same one. If no account matches, ask an
administrator to create one, or to check the address on your account. Your
password still works, so keep it safe.

The setup is covered in the [SSO guide](@/developer-guide/single-sign-on.md).

## Roles & permissions (`/admin/settings/roles`)

Available to administrators. Click **Add role** to create a custom role, then click **Configure permissions →** to configure its matrix per content type:

| Setting | Options | Effect |
| --- | --- | --- |
| **Action scope** (`Create`, `Read`, `Update`, `Delete`, `Publish`) | `All records` · `Own records` · `No access` | `Own records` restricts reads and mutations strictly to records where `created_by` matches the signed-in user. |
| **Field access** (per field) | `Editable` · `Read-only` · `Hidden` | `Hidden` strips the field from API responses and omits it from the editor; `Read-only` displays the value locked in Admin and rejects API writes to that field with `403 Forbidden`. |

## Practical role examples

### 1. External contributor (`contributor`)

An external writer who can draft their own articles, cannot see or edit other authors' drafts, cannot publish, and cannot toggle homepage prominence:

| Dimension | Configuration on `articles` |
| --- | --- |
| **Create** | `All records` |
| **Read / Update** | `Own records` |
| **Delete / Publish** | `No access` |
| **Editable fields** | `title`, `summary`, `body`, `cover_image` |
| **Read-only fields** | `slug` (visible for reference, managed by editors) |
| **Hidden fields** | `featured`, `internal_notes` |

**Result across interfaces:** in Admin, the contributor sees only their own articles, has no **Publish** or **Delete** controls, and never sees `featured` or `internal_notes`. If they call `PUT /api/v1/content/articles/{other_id}` with their personal API token, Seder returns `403 Forbidden`; if they include `"slug": "override"` in a payload for their own draft, Seder rejects the write with `403 Forbidden`.

### 2. SEO specialist (`seo_manager`)

A specialist who optimises metadata across all articles without altering editorial body copy or deleting records:

| Dimension | Configuration on `articles` |
| --- | --- |
| **Read / Update** | `All records` |
| **Create / Delete / Publish** | `No access` |
| **Editable fields** | `slug`, `summary`, `seo` |
| **Read-only fields** | `title`, `body`, `cover_image` |
| **Hidden fields** | `internal_notes` |

**Result across interfaces:** the SEO specialist can read full articles for context and update `slug`, `summary`, and `seo` metadata in Admin or via REST/GraphQL, while `title` and `body` remain locked against accidental edits.

### 3. Publisher / Reviewer (`publisher`)

An editorial lead who reviews and publishes drafts across the whole workspace without needing full system administrator privileges:

| Dimension | Configuration on `articles` |
| --- | --- |
| **Create / Read / Update / Publish** | `All records` |
| **Delete** | `Own records` (or `No access`) |
| **Fields** | All fields `Editable` |

## Promoting roles across environments (CLI)

To copy custom roles and field-level permission matrices from staging to production, export them to YAML or JSON and import them on the target instance:

```sh
# Export custom roles from staging
DATABASE_URL=./staging.db seder roles export --output roles.yaml

# Dry-run and apply on production
DATABASE_URL=postgres://... seder roles import roles.yaml --dry-run
DATABASE_URL=postgres://... seder roles import roles.yaml
```

## Interaction with YAML `permissions:`

Content types in `contenttypes.yaml` may also declare static role lists under `permissions:` (see [Content modelling](@/developer-guide/content-modelling.md#permissions)). When a database-managed role policy exists in **Settings → Roles & permissions**, it governs record scopes (`all` / `own` / `none`) and field rules (`editable` / `readonly` / `hidden`) across all surfaces.

### Role field rule `hidden` vs YAML `hidden_from_public`

| Setting | Where it lives | Who it affects |
| --- | --- | --- |
| Field access **`Hidden`** | **Settings → Roles & permissions** (database) | Hides the field from **signed-in users holding that role** across Admin, REST, GraphQL, and MCP. Does not change anonymous public responses on its own. |
| `permissions.hidden_from_public` | `contenttypes.yaml` (schema) | Strips the field from **anonymous public surfaces** (public REST/GraphQL, published search, `/llms.txt`, webhooks, and published-only exports), while signed-in editors can still view and edit it according to their role. |

{% notice() %}
The built-in `admin` role always retains unrestricted access across all content types and fields and cannot be deleted or locked out. Custom roles start with deny-by-default permissions until you grant access.
{% end %}
