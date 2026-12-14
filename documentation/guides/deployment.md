# Deployment

This guide runs one Seder instance in production with Docker or as a plain
binary. Every setting is listed in the
[configuration reference](../reference/configuration.md).

## What an installation needs

- **The binary.** `docker/Dockerfile` builds it; admin assets are compiled
  in.
- **Your content types**, a `contenttypes.yaml` file
  ([grammar](../reference/contenttypes-yaml.md)).
- **A record template.** Start from `themes/default/templates/record.html`.
- **Persistent storage** for the database and `MEDIA_PATH`.
- **HTTPS** in front of Seder, normally a reverse proxy.

The image contains the binary only. Mount the schema and template from the
project, or build a derived image that copies them in.

## Docker

Build the image from the repository root:

```sh
docker build -f docker/Dockerfile -t seder .
```

The image sets `DATABASE_URL=/data/seder.db` and runs `/api` from `/`, so
`MEDIA_PATH` defaults to `/data/media`. Keep `/data` on a volume:

```sh
docker run -d --name seder --restart unless-stopped \
  -p 127.0.0.1:3000:3000 \
  -v seder-data:/data \
  -v "$PWD/contenttypes.yaml:/config/contenttypes.yaml:ro" \
  -v "$PWD/themes:/themes:ro" \
  -e SCHEMA_PATH=/config/contenttypes.yaml \
  -e TEMPLATE_PATH=/themes/default/templates/record.html \
  -e ADMIN_USERNAME=editor \
  -e ADMIN_PASSWORD='<private password>' \
  -e GRAPHQL_ADMIN_TOKEN='<separate private token>' \
  seder
```

Pass secrets with `--env-file` or your platform's secret store instead of
the command line where possible. For PostgreSQL, set
`DATABASE_URL=postgresql://user:password@host:5432/database`; only URLs
with a `postgres://` or `postgresql://` scheme select PostgreSQL.

`GET /health` returns `ok` when the server is listening; use it for
container health checks.

## Plain binary

```sh
cargo build --release --locked --bin api
```

Copy `target/release/api` with your `contenttypes.yaml` and template, set
the same variables, and run it under a service manager such as systemd.
TLS root certificates for oEmbed lookups are built in.

## HTTPS and cookies

Terminate TLS in a reverse proxy and forward to Seder on loopback, for
example `HOST=127.0.0.1`. Leave `COOKIE_SECURE` unset in production: the
session cookie is `Secure`, `HttpOnly` and `SameSite=Strict`. Admin sessions
live in process memory, so a restart signs editors out and only one
instance should serve a database.

Seder requests oEmbed endpoints over HTTPS when editors paste video or post
links. Allow outbound HTTPS to YouTube, Vimeo, Dailymotion, X and Bluesky,
or accept that those links are saved without titles and thumbnails.

## Backups

Back up the database and `MEDIA_PATH` together; media records refer to
files by ID. `MEDIA_PATH/cache` holds rebuildable image variants and can be
skipped.

- **SQLite:** copy the database file while Seder is stopped, or use
  `sqlite3 /data/seder.db ".backup /backup/seder.db"` while it runs.
- **PostgreSQL:** use `pg_dump`.

## Changing content types

Seder compares a changed `contenttypes.yaml` with the stored schema at start
and validates every stored record against it
([ADR 0055](../adr/0055-semantic-schema-change-checks.md)). Run the dry run
with the new file before restarting:

```sh
docker run --rm -v seder-data:/data \
  -v "$PWD/contenttypes.yaml:/config/contenttypes.yaml:ro" \
  -e SCHEMA_PATH=/config/contenttypes.yaml \
  seder /api schema-plan
```

- Exit code 0: restart normally.
- Exit code 2: values of removed fields or types remain. Restart once with
  `ACCEPT_SCHEMA_CHANGE=1` to keep them in storage, or restore the
  definitions.
- Exit code 1: stored content does not fit. Fix the schema or the content
  first; the report lists each record and field.

Back up before any change that removes fields or changes field types.
Renaming a field is reported as a removal and an addition; migration files
are not available yet.

## Upgrading Seder

Read the [changelog](../../CHANGELOG.md) upgrade notes for every version
you skip, back up, replace the image or binary, and start it. Storage
tables are created and updated on start.
