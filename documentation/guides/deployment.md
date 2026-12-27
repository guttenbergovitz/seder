# Deployment

This guide runs one Seder instance in production with Docker or as a plain
binary. Every setting is listed in the
[configuration reference](../reference/configuration.md).

## What an installation needs

- **The `seder` binary.** Download a release archive from GitHub Releases or
  build with `cargo build --release --locked --bin seder`. All admin CSS, SVG
  icons, fonts and JavaScript are compiled into the binary; Node.js and
  frontend build tooling are **optional** and only needed when modifying
  frontend source files.
- **Your content types**, a `contenttypes.yaml` file
  ([grammar](../reference/contenttypes-yaml.md)) — run `seder init` to scaffold
  a working starter project.
- **Persistent storage** for the database and `MEDIA_PATH`.
- **HTTPS** in front of Seder, normally a reverse proxy.
- **Optional legacy HTML template** only if `ENABLE_PUBLIC_HTML=1` (deprecated
  in favour of `/api/v1` and `/graphql`, see
  [ADR 0071](../adr/0071-public-html-transition.md)).

## Quick start with `seder init`

```sh
seder init ./my-site
cd my-site
cp .env.example .env
# Edit .env and set a strong ADMIN_PASSWORD
set -a; source .env; set +a
seder
```

Open `http://127.0.0.1:3000/admin` to sign in, create API bearer tokens under
**Settings → Users**, and query `/api/v1` or `/graphql`.

## Docker

Each release from 0.59.0 publishes an x86_64 and ARM64 image. Pull it, or build the
image from the repository root:

```sh
docker pull ghcr.io/guttenbergovitz/seder:latest && docker tag ghcr.io/guttenbergovitz/seder:latest seder
# or
docker build -f docker/Dockerfile -t seder .
```

The image sets `DATABASE_URL=/data/seder.db` and runs `seder` in `/data`, so
`MEDIA_PATH` defaults to `/data/data/media`. Keep `/data` on a volume:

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

Download a prebuilt archive from GitHub Releases (verified against
`SHA256SUMS`), or build from source:

```sh
cargo build --release --locked --bin seder
```

Copy `target/release/seder` with your `contenttypes.yaml`, set the environment
variables, and run it under a service manager such as systemd. TLS root
certificates for oEmbed lookups and all admin UI assets are built in.

## HTTPS and cookies

Terminate TLS in a reverse proxy and forward to Seder on loopback, for
example `HOST=127.0.0.1`. Leave `COOKIE_SECURE` unset in production: the
session cookie is `Secure`, `HttpOnly` and `SameSite=Strict`. Admin sessions
and API bearer tokens are persisted in SQLite or PostgreSQL
([ADR 0066](../adr/0066-persistent-admin-identities.md)) and survive restarts.

Seder requests oEmbed endpoints over HTTPS when editors paste video or post
links. Allow outbound HTTPS to YouTube, Vimeo, Dailymotion, X and Bluesky,
or accept that those links are saved without titles and thumbnails.

## Backups and restore

Back up the database and `MEDIA_PATH` together; media records refer to
files by ID. `MEDIA_PATH/cache` holds rebuildable image variants and can be
skipped.

### Backing up

- **SQLite (online):**
  ```sh
  sqlite3 ./data/seder.db ".backup ./backup/seder.db"
  tar --exclude='./data/media/cache' -czf ./backup/media.tar.gz ./data/media
  ```
- **PostgreSQL:**
  ```sh
  pg_dump --format=custom --file=./backup/seder.dump "$DATABASE_URL"
  tar --exclude='./data/media/cache' -czf ./backup/media.tar.gz ./data/media
  ```

### Restoring

1. Stop the running `seder` process.
2. Restore the database:
   - **SQLite:** replace `./data/seder.db` (and remove stale `-wal`/`-shm`
     files if present) with the backup file.
   - **PostgreSQL:** `pg_restore --clean --if-exists --dbname="$DATABASE_URL" ./backup/seder.dump`.
3. Extract `media.tar.gz` into `MEDIA_PATH`.
4. Run `seder schema-plan` to confirm the schema matches the restored data,
   then start `seder`.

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
To rename fields, convert field value types, or toggle `localized` without
orphaning data, add an ordered YAML migration file under `migrations/`
(or `MIGRATIONS_DIR`) and run:

```sh
seder migrate --dry-run
seder migrate
```

Applied migrations are recorded with SHA-256 checksums in `schema_migrations`,
and `seder migrate` verifies that the resulting data passes `seder schema-plan`
([ADR 0016](../adr/0016-schema-evolution.md)).

## Upgrading Seder

1. Read the [changelog](../../CHANGELOG.md) upgrade notes for every version
   you skip.
2. Back up both the database and `MEDIA_PATH` (see **Backups and restore**).
3. Run `seder schema-plan` with the new binary against a copy of your database
   (or before restart) to confirm schema compatibility.
4. Stop the old process, replace the binary or container image, and start the
   new version. Storage tables and columns are created/migrated automatically
   on start.
5. Verify `GET /health` returns `ok` and inspect `/admin/settings/audit`. If
   an upgrade fails, stop the new binary, restore the pre-upgrade database
   backup, and restart the previous binary.
