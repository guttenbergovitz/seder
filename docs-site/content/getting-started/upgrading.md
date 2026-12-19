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
| Needs acknowledgement | A field or type that holds values has been removed. The values stay in storage but are no longer editable. | Stops, unless `ACCEPT_SCHEMA_CHANGE=1` is set. |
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
