+++
title = "Quick start"
description = "Run Seder locally with SQLite or Docker Compose and sign in to the editorial workspace."
weight = 1
+++

Seder compiles to a single `seder` binary and runs on SQLite with zero external services. You can also run it against PostgreSQL using the included Docker Compose setup.

## Run with SQLite (fastest)

1. Scaffold a starter `contenttypes.yaml` in your project directory:

```sh
cargo run --locked --bin seder -- init
```

2. Start Seder with initial administrator credentials:

```sh
ADMIN_USERNAME=admin \
ADMIN_PASSWORD=change-me-please \
COOKIE_SECURE=0 \
cargo run --locked --bin seder
```

3. Open `http://127.0.0.1:3000/` in your browser. The welcome page shows live counts from your schema and links straight to **Open Admin** (`/admin/dashboard`), **GraphQL Playground** (`/graphql`), and **Design system** (`/design-system` when enabled).

{% notice() %}
`ADMIN_USERNAME` and `ADMIN_PASSWORD` bootstrap the first administrator only when the database has no users yet. After initial setup, manage accounts and passwords inside **Settings → Users & access** and **My account**.
{% end %}

## Run with Docker Compose and PostgreSQL

If you have [Task](https://taskfile.dev) and Docker installed:

```sh
task dev
```

This starts PostgreSQL and Seder on `http://127.0.0.1:3000` with the component catalogue enabled at `http://127.0.0.1:3000/design-system`.

## Useful CLI commands

| Command | Purpose |
| --- | --- |
| `seder init` | Scaffold a starter `contenttypes.yaml` (`--force` to overwrite). |
| `seder schema-plan` | Dry-run semantic schema checks against stored records. |
| `seder migrate` | Run explicit schema data migrations (renames, conversions, localisation toggles). |
| `RECOVERY_PASSWORD=... seder reset-admin <user>` | Recover or promote an administrator account directly from the server. |
