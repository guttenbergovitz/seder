+++
title = "Earlier upgrade notes"
description = "Upgrade notes for releases before 0.50.0. Read these only when you upgrade from an old version."
weight = 90
+++

These notes are kept for people upgrading from an older release. For the current procedure,
see [Upgrading](@/getting-started/upgrading.md).

## Upgrading to 0.49.0

Minor release. No schema change and no new environment variable. Some access rules are now
stricter, so check these if your roles, scripts or integrations depend on them:

- **Editor lookups.** The video, embed and map lookups need a role that may read content.
  Roles without read rights get 403.
- **Relation fields.** The options in a relation picker and datalist list only records the
  signed-in role may read.
- **New-record drawer.** Opening the new-record drawer needs create rights on the type.
- **SEO preview.** Passing a record id needs read rights on that record, and the record must
  belong to the type in the URL.
- **Singleton editor.** Needs read rights on the singleton.
- **Design-system page.** When `ENABLE_COMPONENT_CATALOGUE=1`, it needs a signed-in user.
- **MCP schema.** Only listed keys are returned at every depth. A key added to the schema later
  is withheld until it is listed, so agents may see less of the schema than before.
- **Form menu and inbox.** The admin menu and command search show a form only to roles that may
  read its inbox (see `inbox_roles`). `inbox_roles` values must be valid role slugs; startup
  warns about a listed role that does not exist.

New features:

- Administrators can see recent webhook and form-notification deliveries at Settings → Webhook
  deliveries (ADR 0091). Payloads, signatures and target URLs are not shown.
- `seder reindex-search` rebuilds the search index from stored data. It lists every row that
  fails to index and sends no webhooks.

## Upgrading to 0.48.2

Patch release with three fixes:

- A password reset through the emailed link, and admin recovery, now end the account's API tokens.
  Create new tokens for integrations after a reset.
- Form submissions can be marked read or deleted only by roles that may read that form's inbox
  (see `inbox_roles`). Editors and custom roles outside the list lose that ability.
- A list at the maximum page size of 100 reports `meta.has_next` correctly.

## Upgrading to 0.48.1

Patch release. The `roles`, `content`, `migrate`, `schema-plan`, `reset-admin` and `reset-totp`
commands were refused as unknown commands in 0.48.0. They run again, and no other behaviour
changes. Deployments on 0.48.0 that use these commands from scripts should upgrade.

## Upgrading to 0.48.0

Read these before you upgrade a deployment that has clients, scripts or integrations.

- **Each migration commits as one transaction.** A failed migration leaves the migrations
  before it applied and rolls itself back. Run `seder migrate --dry-run` first; a rerun
  resumes at the first migration not yet applied.
- **Imports validate before they write, and keep IDs.** An import checks every file, and every
  translation, before it writes any record. Records keep the ID they had in the export. A repeated
  or non-portable ID is refused, and a file larger than 16 MiB is refused.
- **Forms inbox access.** Viewers no longer read form submissions by default. Add their role to a
  form's `inbox_roles` to restore access. Administrators are unaffected.
- **Exports and pickers are complete.** The content export, the picker options and the forms
  CSV no longer stop at 10,000 records. A large export now takes longer.
- **Switch values are checked.** `ENABLE_PUBLIC_HTML` and `COOKIE_SECURE` accept `0`, `1`,
  `false`, `true`, `no`, `yes`, `off` and `on`. Any other value stops startup, so a misspelt
  `off` no longer turns the setting on.
- **Overwrite protection.** `seder init` refuses to replace an existing README, `.env.example`
  or schema without `--force`. `seder codegen --out` refuses an existing file without `--force`.
- **Repeated YAML keys are refused.** A file that repeats a key, such as two collections with the
  same name, fails to load. Before, the last one silently won. Fix the duplicates.
- **S3 endpoints.** `MEDIA_S3_ENDPOINT` must use `https://` (`http://` only for `localhost`) and
  must not carry credentials, a query or a fragment.
- **API tokens end with the account's password reset or deactivation.** Reactivating the user does
  not restore them. Create new tokens for integrations after an administrator resets a password.
- **Stored AI keys.** Changing the AI provider no longer carries the stored key to the new provider.
  Enter the key for the new provider.
- **Backup files are owner-only.** `seder backup` writes mode `0600`. Scripts that read backups as
  another user need a different mode or owner.
- **Webhook and form deliveries are queued with the change.** A refused change queues nothing. An
  applied change queues exactly its own deliveries. Receivers still get at-least-once delivery;
  deduplicate on `X-Seder-Delivery`.
- **PostgreSQL connections.** The server keeps a small pool. Set `SEDER_POSTGRES_POOL_SIZE` if you
  need more or fewer connections (default `4`).
- **Lists report `has_next`.** Content and audit list responses add `meta.has_next`. Page until it
  is `false`, or keep using `offset` and `count`.
- **MCP schema views keep only listed keys.** A key added to the schema later is withheld from MCP
  clients until it is listed in the server.

## Upgrading to 0.47.0

Read these before you upgrade a deployment that has clients or scripts.

- **Scheduled publish checks approval.** A scheduled revision of a type with an approval workflow
  goes live only while it is still approved. Re-approve the revision or reschedule it.
- **SQLite enforces foreign keys.** Writes that point at a missing user or role are refused.
  Existing orphan rows are not removed. Check for them before upgrading if you rely on them.
- **Webhook payloads leave out hidden fields.** Receivers that read `hidden_from_public` fields
  from payloads must read them from the API instead.
- **Schema copy without secrets.** The stored schema no longer keeps webhook signing secrets,
  webhook URLs, form notification targets or preview URL templates. Copies written before the
  upgrade keep them until the next schema checkpoint is written. Rotate any secret that may have
  been exposed.
- **MCP schema views are smaller.** Constants, permissions, preview URL templates, webhook URLs and
  form notification targets are no longer returned to MCP clients. Read them from the server
  configuration.

## Upgrading to 0.46.0

Read these before you upgrade a deployment that has clients or scripts.

- **GraphQL no longer publishes by default.** `createDocument` and `updateDocument` save a
  draft unless you send `publish: true`. Clients that relied on publish-on-save must add it.
  The `Warning` header that announced the change in 0.45.0 is gone.
- **Slug claims at startup.** The API gives every existing record and translation its slug
  claims when it starts. A duplicate slug left by an earlier race is logged as
  `Warning: slug claim not recorded: <id> (<scope>): ...`. The later record keeps its slug
  but cannot be claimed until it is renamed. Fix these before relying on slug lookups.
- **Migrations and claims.** A migration that rewrites data clears the claims of the records it
  rewrites. They come back on the next API start, so run the new server soon after `migrate`.

## Upgrading to 0.45.0

Read these before you upgrade a deployment that has clients or scripts.

- **Partial updates keep omitted fields.** `PUT /api/v1/content/{type}/{id}`, the GraphQL
  `updateDocument` mutation and the MCP update tool now merge the data you send into the
  draft. Before, a field you left out was cleared. To clear a field now, send `null` for it.
- **GraphQL publishes by default on save.** `createDocument` and `updateDocument` still
  publish when `publish` is omitted, which REST and MCP do not do. The response carries a
  `Warning` header while this applies. Pass `publish` explicitly in your clients. The
  default changes to "do not publish" in 0.46.0.
- **Hidden fields stay hidden.** Fields listed in `permissions.hidden_from_public` are
  removed from anonymous reads everywhere, including singletons, derived fallbacks, filters
  and sorting. If a field was readable publicly before, check whether it belongs on this list.
- **Migrations are stricter.** A `rename_field` onto an existing field is refused. A
  `toggle_localized` that does not match the schema is refused before any write. A rewrite
  that finds a newer revision stops and asks you to run the migration again.
- **Schema checkpoints.** If the stored schema definition cannot be read, the next start
  requires an acknowledgement before it applies changes.
- **Operator commands fail on typos.** Unknown commands and unknown `migrate` flags are
  errors, not no-ops. `ADMIN_USERNAME` and `ADMIN_PASSWORD` must not be empty. A busy port
  now stops the server before it touches the database.
- **Imports refuse duplicate IDs.** `content import` rejects a repeated ID, or one that
  belongs to another type, including in `--dry-run`.
- **Trash clears translation publication.** Trashing a record unpublishes its translations,
  and restoring it does not publish them again.
- **Large rasters are refused.** Images above 50 megapixels are rejected at upload.

