+++
title = "Deployment"
description = "Build and run Seder in production as a single binary or container with SQLite or PostgreSQL."
weight = 6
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
5. **Health check:** point your load balancer or container probe at `GET /health` (returns `200 OK` with `ok`).

## Emergency admin recovery

If an administrator loses access or gets locked out, run the recovery command on the host with access to the database:

```sh
RECOVERY_PASSWORD="new-strong-password" \
DATABASE_URL="sqlite:///var/lib/seder/seder.db" \
seder reset-admin admin
```

This promotes or creates `admin` as an active administrator, resets the password, and revokes existing sessions.
