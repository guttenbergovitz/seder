+++
title = "Deployment"
description = "Build Seder, choose a database, put it behind TLS, back it up, and recover it. Covers single-node, PostgreSQL and low-cost stateless setups."
weight = 8
+++

Seder ships as one self-contained binary. Admin assets, fonts, icons and the
Murklet image engine are compiled in, so the server needs nothing beside its
configuration and its data directory.

## Build

```sh
task build          # release binary for this host: target/release/seder
task build:musl    # static x86_64 Linux binary (needs the musl target installed)
```

## Choose a database

| Setup | When it fits | `DATABASE_URL` |
| --- | --- | --- |
| **SQLite** on a persistent disk | One node, modest traffic, simple backups | `/var/lib/seder/seder.db` |
| **PostgreSQL** | Managed database, several instances, larger teams | `postgres://user:pass@host/seder` |
| **In-memory SQLite**, content from files | Read-heavy sites that rebuild from Git | `:memory:` with `CONTENT_DIR` |

A plain path opens SQLite. Only a `postgres://` or `postgresql://` URL selects
PostgreSQL. Seder creates the parent directory of a SQLite file if it is missing.

## Production checklist

1. **Keep the defaults that protect you.** `COOKIE_SECURE` stays at `1`. Terminate
   TLS in front of Seder with Caddy, Nginx, a cloud load balancer or similar.
2. **Bind carefully.** `HOST` defaults to `0.0.0.0`. Keep that behind a reverse
   proxy, or set `HOST=127.0.0.1` when the proxy runs on the same machine.
3. **Turn off what you do not use.** Set `ENABLE_PUBLIC_HTML=0` when your frontend
   serves every public page. Leave `ENABLE_COMPONENT_CATALOGUE` and
   `ENABLE_SCHEMA_EDITOR` at `0`.
4. **Set an explicit preview secret** if you run more than one instance:
   `PREVIEW_SECRET`. Otherwise each process signs with its own random key, and a
   preview link minted by one instance will not verify on another.
5. **Probe the service.** Use `GET /health` for liveness (`200 OK`). Use
   `GET /ready` for readiness. It checks the database and returns `503` when it
   cannot reach it.
6. **Back up.** See [Backups](#backups) below.
7. **Set your mail sender.** Give `SMTP_FROM` a real address on your domain if
   you use forms.
8. **Plan recovery.** Set `RECOVERY_PASSWORD` in your secret store, and keep one
   local administrator even if you use single sign-on.

## Backups

For SQLite, use the built-in command. It takes a consistent snapshot with
`VACUUM INTO`, so it works while the server runs:

```sh
seder backup /var/backups/seder-$(date +%F).db
```

Pass `--force` to overwrite a file that already exists. For PostgreSQL, use
`pg_dump` as you would for any other database.

Also keep the schema and the content files. Set `GIT_MIRROR_DIR` to export
published records as canonical YAML, or run `seder content export` on a schedule.

## Emergency admin recovery

If nobody can sign in, run the recovery command on the host, with access to the
same database:

```sh
RECOVERY_PASSWORD="new-strong-password" \
DATABASE_URL=/var/lib/seder/seder.db \
seder reset-admin admin
```

The command creates or promotes `admin`, sets the password and revokes that
user's sessions. It works the same way with PostgreSQL.

## Running more than one instance

### SQLite single-writer model vs PostgreSQL

Seder's SQLite backend uses an explicit **single-writer WAL model**: one
process holds a serialised write connection (`PRAGMA journal_mode = WAL`,
`busy_timeout = 5000ms`, `foreign_keys = ON`) while offline read-only commands
(`seder verify`, `seder schema-plan`, `seder backup`, `--dry-run`) open
separate read-only connections without mutating the database. This gives
sub-millisecond local reads and zero operational overhead for single-instance
deployments. Move to PostgreSQL when you run more than one server instance or
expect heavy concurrent write traffic.

Most state lives in the database. Three things do not, and you should plan for
them:

- **Preview tokens** are verified with `PREVIEW_SECRET`. Set it explicitly and
  give every instance the same value.
- **Pending single sign-on attempts** are held in memory. Use sticky sessions, or
  run one instance, while a sign-in is in progress. See the
  [SSO guide](@/developer-guide/single-sign-on.md#operating-notes).
- **Media files** are on local disk unless you enable S3. Shared storage or S3 is
  required for every instance to see the same uploads.

## Low-cost and stateless patterns

These patterns suit small sites on containers such as Fly.io, Cloud Run, Railway
or a small VPS.

### Stateless media on S3-compatible storage

Set `MEDIA_S3_BUCKET`, `MEDIA_S3_ENDPOINT`, `MEDIA_S3_ACCESS_KEY_ID` and
`MEDIA_S3_SECRET_ACCESS_KEY`. Cloudflare R2, Backblaze B2, Hetzner Object Storage,
Tigris, MinIO and AWS S3 all work. Seder uploads originals to the bucket and
fetches them into `MEDIA_PATH` on demand, so that path can point at ephemeral
storage.

```sh
MEDIA_PATH=/tmp/media \
MEDIA_S3_BUCKET=seder-media \
MEDIA_S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com \
MEDIA_S3_REGION=auto \
MEDIA_S3_ACCESS_KEY_ID=… \
MEDIA_S3_SECRET_ACCESS_KEY=… \
seder
```

### SQLite with Litestream replication

Run SQLite on local disk and stream its write-ahead log to object storage with
[Litestream](https://litestream.io). Restore the database when the container
starts, then run Seder under Litestream:

```yaml
# litestream.yml
dbs:
  - path: /tmp/seder.db
    replicas:
      - type: s3
        bucket: seder-backups
        path: seder.db
        endpoint: https://<account-id>.r2.cloudflarestorage.com
        region: auto
        force-path-style: true
```

```sh
# Container entrypoint
litestream restore -if-replica-exists -config /etc/litestream.yml /tmp/seder.db
exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/seder"
```

Set `DATABASE_URL=/tmp/seder.db` for this setup.

### Git-only, read-heavy sites

Bundle `contenttypes.yaml` and an exported `content/` directory in the image, and
boot from memory:

```sh
DATABASE_URL=:memory: CONTENT_DIR=./content ENABLE_PUBLIC_HTML=0 seder
```

Seder loads every canonical record and translation at startup and builds the
full-text indexes. REST, GraphQL, MCP and `/llms.txt` then serve from memory.
Anything written through the API is lost on restart, so treat Git as the source of
truth and re-export before you redeploy.
