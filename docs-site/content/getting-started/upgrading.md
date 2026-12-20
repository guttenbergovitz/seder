+++
title = "Upgrading and migrations"
description = "How to upgrade Seder safely: the checks on start, how schema changes are classified, the ACCEPT_SCHEMA_CHANGE rule, and how to write and run data migrations."
weight = 5
+++

Upgrading Seder is three steps: take a backup, check the schema, then start the new
version. Seder checks the schema on every start, so a change that would lose or corrupt
data stops the server before it serves a single request.

## Procedure

1. **Back up.** For SQLite, run `seder backup ./backups/before-upgrade.db`. It is safe
   while the server runs. For PostgreSQL, take a database dump with your usual tools.
2. **Read the changelog.** The release notes list breaking changes, new settings and
   removed variables. See the [changelog](https://github.com/guttenbergovitz/seder/blob/main/CHANGELOG.md).
3. **Check the schema against the data.**

   ```sh
   seder schema-plan
   ```

   It reports what startup would do, and writes nothing.
4. **Apply data migrations**, if the release or your own change needs them. See
   [Data migrations](#data-migrations).
5. **Start the new version.** Watch the first lines of output. A refused start prints
   the reason and exits.

## What startup checks

On every start, Seder compares `SCHEMA_PATH` with the schema it stored last time, and
with the content in the database. The outcome is one of four:

| Outcome | What it means | Startup |
| --- | --- | --- |
| Unchanged | The schema matches. | Starts. |
| Accepted | Only compatible changes: new optional fields or types, labels, layout, help text. | Starts, and prints a report of the changes. |
| Needs acknowledgement | A field or type that holds values has been removed; a record type moved between collection, singleton, taxonomy and component; a locale was removed or the default locale changed; or a form changed. Removed values stay in storage but are no longer editable. | Stops, unless `ACCEPT_SCHEMA_CHANGE=1` is set. |
| Refused | Stored values do not fit the new rules, for example a field became required and some records are blank. | Stops. `ACCEPT_SCHEMA_CHANGE` does not override this. |

A first start, or a schema recorded before the current checking rules, is recorded
without a comparison.

```sh
ACCEPT_SCHEMA_CHANGE=1 seder
```

Use `ACCEPT_SCHEMA_CHANGE=1` only once you have decided to keep the removed values in
storage. Remove the variable afterwards. Seder records the new schema on successful start,
so the next start compares against it.

## Data migrations

A data migration changes stored values, which a schema change cannot do on its own. Use
one to rename a field, change the type of a field's values, or toggle localisation.

Migration files are YAML. Each file has a `description` and an ordered list of
`operations`. Each operation has an `op`:

```yaml
# migrations/0002-rename-subtitle.yaml
description: Rename subtitle to standfirst on articles
operations:
  - op: rename_field
    record_type: articles
    from: subtitle
    to: standfirst

  - op: convert_field
    record_type: articles
    field: rank
    to: integer
```

| Operation | Keys | Effect |
| --- | --- | --- |
| `rename_field` | `record_type`, `from`, `to` | Moves the stored value across drafts, published snapshots and translations. |
| `convert_field` | `record_type`, `field`, `to` | Converts stored values to `text`, `integer`, `number`, `boolean`, `string_list` or `single_string`. A value that cannot be converted stops the migration. |
| `toggle_localized` | `record_type`, `field`, `localized`, optional `prefer_locale` | Changes localisation for a field. When disabling it, `prefer_locale` chooses the locale copied into the base value if that is empty. |

Unknown keys are rejected. Files run in filename order, so prefix them with a number.

Run a migration first without writing:

```sh
seder migrate --dir ./migrations --dry-run
seder migrate --dir ./migrations
```

The `toggle_localized` operation depends on localisation, which is currently blocked by
the known issue described in [Localisation architecture](@/developer-guide/localisation-architecture.md).

## Upgrading to 0.51.0

Minor release. No new environment variable. Check these before you upgrade:

- **First start indexes relation references.** Revisions written before this release get their reference index filled once, at startup. A large store takes a little longer to start the first time. If the fill fails, startup stops with a message rather than serve partial results. The schema adds a `record_revision_references` table on its own.
- **Roles see fewer collections.** The sidebar and command search list only the collections a role may read. Roles with read access to a collection see no change.
- **Custom roles can upload media.** A custom role granted create on the media type may upload. Before, every custom role was refused.
- **New `seder restore` command.** `seder restore <backup.db> [--force]` restores a backup over `DATABASE_URL`. It checks the backup first, refuses to replace an existing database without `--force`, and clears the old database's WAL files. Stop the server before restoring.
- **Git mirror timeouts.** Each git command in the mirror is stopped after 120 seconds, and credential prompts are disabled. After a schema reload the mirror exports the new schema.

## Upgrading to 0.50.0

Minor release. No new environment variable. Check these before you upgrade:

- **Schema changes ask for acknowledgement more often.** A changed form, a removed locale, a changed default locale, or a record type that moved between collection, singleton, taxonomy and component now stops startup unless `ACCEPT_SCHEMA_CHANGE=1` is set. Rotating a form's notification address or webhook URL does not.
- **Two instances, one schema.** The schema checkpoint is written only if the stored one is the one the change was read against. An instance that starts or reloads a different schema after another instance recorded one stops with a message to reload or restart.
- **Command-line options.** `seder init` and `seder backup` refuse an unknown option with a usage error. A script that passed a misspelled option now fails.
- **Startup checks.** Bad settings, an unreadable schema or a half-set admin pair stop the server before it binds the port.
- **Content import.** Export format 2 keeps drafts and live snapshots apart. Format 1 files still import. `seder content import --prune` moves records absent from the bundle to the trash, and an unpublished bundle item is withdrawn. Run `--dry-run` first.
- **Migrations.** A migration is refused, and records nothing, if content was published, withdrawn, created or removed while it ran. Run it again.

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

## Rolling back

Stop the server and restore the backup:

```sh
cp ./backups/before-upgrade.db ./data/seder.db
```

Then start the previous version. Seder does not reverse migrations, so a restore is
the only way back. This is why the backup comes first.

## Upgrading several instances

Run `seder schema-plan` and `seder migrate` once, against one database, before starting
any instance. Then start the instances one at a time, with the same `SCHEMA_PATH`. See
[Deployment](@/developer-guide/deployment.md#running-more-than-one-instance).
