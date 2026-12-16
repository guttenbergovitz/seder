# Configuration reference

Seder is configured with environment variables and a few files. It reads
environment variables at start. The record template is read for each rendered
page. The content schema is loaded at start and can be reloaded explicitly in
development. Environment variable paths resolve against the working directory of the
process. Schema imports resolve against the file declaring the import.

## Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Address to listen on. Use `127.0.0.1` behind a local reverse proxy. |
| `PORT` | `3000` | Port to listen on. |
| `DATABASE_URL` | `./data/seder.db` | A `postgres://` or `postgresql://` URL selects PostgreSQL; anything else is a SQLite file path. The parent directory of a SQLite file is created if missing. |
| `SCHEMA_PATH` | `./contenttypes.yaml` | The content type definitions ([grammar](contenttypes-yaml.md)). An invalid file stops the start with the failing paths. |
| `TEMPLATE_PATH` | `./themes/default/templates/record.html` | Deprecated ([ADR 0071](../adr/0071-public-html-transition.md)). MiniJinja template for legacy public HTML pages and themed draft previews. Edits apply without a restart. |
| `ENABLE_PUBLIC_HTML` | enabled | `0`, `false` or `no` disable the deprecated public HTML route (`GET /{type}/{id}`) while keeping `/admin`, `/graphql`, `/api/v1` and `/media` active ([ADR 0071](../adr/0071-public-html-transition.md)). |
| `ADMIN_USERNAME`, `ADMIN_PASSWORD` | unset | Enable the single administrator login. Set both or neither; one alone stops the start. No default account exists ([authentication](api-authentication.md)). |
| `GRAPHQL_ADMIN_TOKEN` | unset | Enables GraphQL mutations for requests with `Authorization: Bearer <token>`. Unset or empty disables them. |
| `COOKIE_SECURE` | enabled | `0`, `false` or `no` drop the `Secure` flag from the session cookie, for local plain HTTP only. |
| `MEDIA_PATH` | `./data/media` | Uploaded originals; image variants are cached in its `cache` directory ([ADR 0049](../adr/0049-media-uploads-and-original-delivery.md)). |
| `MEDIA_MAX_BYTES` | `20971520` (20 MiB) | Largest accepted upload, from 1 byte to 104857600 (100 MiB). |
| `MEDIA_PRESETS` | built-in | A TOML file of image variant presets that replaces the defaults (see below). |
| `ACCEPT_SCHEMA_CHANGE` | unset | `1` acknowledges a schema change that leaves values of removed fields or types in storage ([ADR 0055](../adr/0055-semantic-schema-change-checks.md)). It does not accept invalid content. |
| `TRASH_RETENTION_DAYS` | unset | Whole number of days, at least 1. Records in the Trash for that long are purged permanently by an hourly sweep ([ADR 0083](../adr/0083-soft-delete-trash-and-retention.md)). Unset keeps trashed records until an administrator or editor purges them. |
| `OIDC_ISSUER_URL` | unset | Identity provider issuer, for example `https://idp.example.com`. Enables single sign-on with the other `OIDC_*` variables ([ADR 0084](../adr/0084-oidc-single-sign-on.md)). Use `https`; `http` only for `localhost`. |
| `OIDC_CLIENT_ID` | unset | Client ID registered with the provider. Required with `OIDC_ISSUER_URL`. |
| `OIDC_CLIENT_SECRET` | unset | Client secret for the confidential client. Required with `OIDC_ISSUER_URL`. |
| `OIDC_REDIRECT_URL` | unset | Callback URL registered with the provider, ending in `/admin/oidc/callback`. Required with `OIDC_ISSUER_URL`. |
| `OIDC_AUTO_PROVISION` | `false` | `true` creates an account for a verified email that has no account yet. Requires `OIDC_DEFAULT_ROLE`. A provider claim never grants `admin`. |
| `OIDC_DEFAULT_ROLE` | unset | Role for accounts created by `OIDC_AUTO_PROVISION`, for example `editor`. Must not be `admin`. |
| `ENABLE_SCHEMA_EDITOR` | unset | `1` enables the YAML editor in authenticated admin Settings. Use with a single development process. |
| `ENABLE_COMPONENT_CATALOGUE` | unset | `1` serves the admin component catalogue at `/design-system`. Intended for development. |

`TEST_POSTGRES` is read only by the ignored PostgreSQL tests.

## Edit the development schema

With admin credentials set, start the server with
`ENABLE_SCHEMA_EDITOR=1 cargo run --locked -p api` or
`ENABLE_SCHEMA_EDITOR=1 task dev`. Sign in and open **Settings** →
**Content schema**. The editor shows the configured `SCHEMA_PATH` file and its imported files.
Choose a file to edit. Submitted changes can be up to 256 KiB.

- **Check YAML** validates the editor contents against the current schema
  and stored records without saving.
- **Save and reload** checks compatibility, saves the selected file and activates
  the new schema in admin forms and GraphQL. Open Settings again to review
  changes saved from another tab or outside Seder. A change to any imported
  file invalidates an open form.
- **Reload from disk** discards the editor contents and tries to activate
  the current entry file and its imports.

Saving uses a temporary file and an atomic rename, so the server needs write
access to the schema file's parent directory. Rejected changes leave the
active schema available. Use the start-up workflow for changes that require
`ACCEPT_SCHEMA_CHANGE`. See [ADR 0063](../adr/0063-development-schema-editor.md) and
[ADR 0064](../adr/0064-modular-schema-files.md).

## Image variant presets

Variants are served at `/media/{id}/{preset}.{webp|jpg|jpeg|png}` and cropped at
the media item's focal point ([ADR 0052](../adr/0052-media-derivative-urls-and-presets.md)).
`MEDIA_PRESETS` replaces the whole set; these are the defaults:

```toml
[presets.thumb]
width = 320
height = 320
fit = "cover"
quality = 80

[presets.card]
width = 800
height = 600
fit = "cover"
quality = 80

[presets.large]
width = 1600
fit = "scale-down"
quality = 82
```

The default theme and rich text images use `large` when it exists.

## Commands

| Command | Purpose |
| --- | --- |
| `api` | Start the server. |
| `api schema-plan` | Report what the next start does with the current `SCHEMA_PATH`, without writing. Exit code 0: the start proceeds; 2: it needs `ACCEPT_SCHEMA_CHANGE=1`; 1: it is refused. |

From a checkout, run them with `cargo run --locked -p api` and
`cargo run --locked -p api -- schema-plan`.

## Network access

Seder listens on `HOST:PORT` and serves the admin, REST at `/api/v1`,
GraphQL at `/graphql`, media, `/health`, and optional legacy public HTML
pages (`ENABLE_PUBLIC_HTML`). When an editor pastes a video or post link,
the server requests the provider's oEmbed endpoint over HTTPS (YouTube,
Vimeo, Dailymotion, X, Bluesky, and any Mastodon host listed in
`MASTODON_INSTANCES`, [ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md),
[ADR 0076](../adr/0076-mastodon-embeds.md)) with a 5-second limit. Location
geocoding queries `PHOTON_URL` (default `https://photon.komoot.io`,
[ADR 0074](../adr/0074-location-field.md)) with a 15-minute in-memory cache.
Without outbound access, links are saved without metadata.

## State

| Data | Location | Notes |
| --- | --- | --- |
| Records, revisions, translations, schedules, users, sessions, tokens, audit log, migrations | `DATABASE_URL` | Back up with the media directory. |
| Uploaded originals | `MEDIA_PATH` | Back up with the database. |
| Image variant cache | `MEDIA_PATH/cache` | Rebuilt on demand; no backup needed. |
