+++
title = "Deployment"
description = "Build and run Seder in production as a single binary or container with SQLite or PostgreSQL."
weight = 8
+++

Seder compiles to one self-contained `seder` binary with all admin assets, fonts, icons, and Murklet image processing embedded.

## Build a release binary

```sh
task build            # Native release binary (target/release/seder)
task build:musl       # Static x86_64-unknown-linux-musl binary (requires target)
```

## Production checklist

1. **Database:** use SQLite (`DATABASE_URL=sqlite:///var/lib/seder/seder.db`) for single-node deployments with persistent disk, or PostgreSQL (`DATABASE_URL=postgres://...`) for managed or multi-instance environments.
2. **TLS and cookies:** terminate HTTPS in front of Seder (Caddy, Nginx, Cloudflare, or a load balancer) and keep `COOKIE_SECURE=1` (the default).
3. **Disable deprecated public HTML routes:** set `ENABLE_PUBLIC_HTML=0` when your consuming frontend owns all public URLs.
4. **Keep development tools off:** leave `ENABLE_COMPONENT_CATALOGUE=0` and `ENABLE_SCHEMA_EDITOR=0` in production.
5. **Health & readiness probes:** point liveness checks at `GET /health` (`200 OK` with `ok`) and readiness checks at `GET /ready` (`200 OK` JSON verifying live database connectivity, or `503 Service Unavailable`).
6. **Online SQLite backups:** run `seder backup /var/backups/seder-$(date +%F).db` (uses `VACUUM INTO` for atomic, WAL-safe snapshots without stopping the server; pass `--force` to overwrite an existing file). For PostgreSQL, use `pg_dump`.

## Frugal cloud patterns (S3 media + Litestream or Git-only)

For low-cost or stateless cloud containers (Fly.io, Cloud Run, Railway, or a small VPS), Seder supports two zero-managed-database patterns:

### 1. Stateless media on S3-compatible object storage

Set `MEDIA_S3_BUCKET`, `MEDIA_S3_ENDPOINT`, `MEDIA_S3_ACCESS_KEY_ID`, and `MEDIA_S3_SECRET_ACCESS_KEY` (Cloudflare R2, Hetzner Object Storage, Backblaze B2, Tigris, MinIO, or AWS S3). Seder uploads originals to S3 and transparently hydrates them into `MEDIA_PATH` (which can point to ephemeral `/tmp/media`) whenever embedded Murklet renders a variant or serves a download.

```sh
MEDIA_PATH=/tmp/media \
MEDIA_S3_BUCKET=seder-media \
MEDIA_S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com \
MEDIA_S3_REGION=auto \
MEDIA_S3_ACCESS_KEY_ID=... \
MEDIA_S3_SECRET_ACCESS_KEY=... \
seder
```

### 2. SQLite + Litestream WAL replication to R2 / S3

Instead of provisioning a managed PostgreSQL instance for a single-node editorial workspace, run SQLite locally on `/tmp/seder.db` and stream WAL frames continuously to Cloudflare R2 or S3 with [Litestream](https://litestream.io):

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
# Container entrypoint: restore if missing, then run Seder under Litestream
litestream restore -if-replica-exists -config /etc/litestream.yml /tmp/seder.db
exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/seder"
```

### 3. Flat-file / Git-only mode

For read-heavy or developer-managed sites with zero database cost, bundle `contenttypes.yaml` and your exported `content/` directory in the container image and boot into ephemeral SQLite:

```sh
DATABASE_URL=:memory: CONTENT_DIR=./content ENABLE_PUBLIC_HTML=0 seder
```

Seder imports all canonical YAML/JSON records and translations into memory on startup, builds FTS5 indexes, and serves REST, GraphQL, MCP, and `/llms.txt` at full speed.

## Emergency admin recovery

If an administrator loses access or gets locked out, run the recovery command on the host with access to the database:

```sh
RECOVERY_PASSWORD="new-strong-password" \
DATABASE_URL="sqlite:///var/lib/seder/seder.db" \
seder reset-admin admin
```

This promotes or creates `admin` as an active administrator, resets the password, and revokes existing sessions.
