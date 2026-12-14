# Configuration reference

Seder is configured with environment variables and a few files. It reads
them once at start, except the record template, which is read for each
rendered page. Relative paths resolve against the working directory of the
process.

## Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Address to listen on. Use `127.0.0.1` behind a local reverse proxy. |
| `PORT` | `3000` | Port to listen on. |
| `DATABASE_URL` | `./data/seder.db` | A `postgres://` or `postgresql://` URL selects PostgreSQL; anything else is a SQLite file path. The parent directory of a SQLite file is created if missing. |
| `SCHEMA_PATH` | `./contenttypes.yaml` | The content type definitions ([grammar](contenttypes-yaml.md)). An invalid file stops the start with the failing paths. |
| `TEMPLATE_PATH` | `./themes/default/templates/record.html` | The MiniJinja template for public pages and draft previews. Edits apply without a restart. |
| `ADMIN_USERNAME`, `ADMIN_PASSWORD` | unset | Enable the single administrator login. Set both or neither; one alone stops the start. No default account exists ([authentication](api-authentication.md)). |
| `GRAPHQL_ADMIN_TOKEN` | unset | Enables GraphQL mutations for requests with `Authorization: Bearer <token>`. Unset or empty disables them. |
| `COOKIE_SECURE` | enabled | `0`, `false` or `no` drop the `Secure` flag from the session cookie, for local plain HTTP only. |
| `MEDIA_PATH` | `./data/media` | Uploaded originals; image variants are cached in its `cache` directory ([ADR 0049](../adr/0049-media-uploads-and-original-delivery.md)). |
| `MEDIA_MAX_BYTES` | `20971520` (20 MiB) | Largest accepted upload, from 1 byte to 104857600 (100 MiB). |
| `MEDIA_PRESETS` | built-in | A TOML file of image variant presets that replaces the defaults (see below). |
| `ACCEPT_SCHEMA_CHANGE` | unset | `1` acknowledges a schema change that leaves values of removed fields or types in storage ([ADR 0055](../adr/0055-semantic-schema-change-checks.md)). It does not accept invalid content. |
| `ENABLE_COMPONENT_CATALOGUE` | unset | `1` serves the admin component catalogue at `/design-system`. Intended for development. |

`TEST_POSTGRES` is read only by the ignored PostgreSQL tests.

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

Seder listens on `HOST:PORT` and serves the admin, GraphQL at `/graphql`,
public pages, media and `/health`. When an editor pastes a video or post
link, the server requests the provider's oEmbed endpoint over HTTPS
(YouTube, Vimeo, Dailymotion, X and Bluesky) with a 5-second limit
([ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md)). Without
outbound access, links are saved without titles and thumbnails. Seder makes
no other outbound requests.

## State

| Data | Location | Notes |
| --- | --- | --- |
| Records, revisions, schedules, stored schema | `DATABASE_URL` | Back up with the media directory. |
| Uploaded originals | `MEDIA_PATH` | Back up with the database. |
| Image variant cache | `MEDIA_PATH/cache` | Rebuilt on demand; no backup needed. |
| Admin sessions | process memory | A restart signs editors out. |

Because sessions live in one process, run a single Seder instance per
database.
