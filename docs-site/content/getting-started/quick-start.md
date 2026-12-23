+++
title = "Quick start"
description = "Run Seder locally on SQLite in a few minutes, or on PostgreSQL with Docker Compose, and sign in for the first time."
weight = 3
+++

Seder is one binary with no external services. This page gets you to a working
workspace on your own machine, from the source tree. For a release binary or Docker, see
[Install](@/getting-started/install.md). Production advice is in the
[deployment guide](@/developer-guide/deployment.md).

## Run on SQLite

You need a Rust toolchain. The version is pinned in `rust-toolchain.toml`, and
`rustup` installs it for you.

**1. Build the binary and scaffold a project directory.** Running `seder init` inside a
fresh directory writes a starter `contenttypes.yaml`, `.env.example`, and `README.md`
without clashing with files in the source repository:

```sh
cargo build --locked --bin seder
./target/debug/seder init ./my-site
cd ./my-site
cp .env.example .env
```

**2. Set an administrator and start the server.** `seder` reads configuration from the
process environment (it does not load `.env` automatically). `ADMIN_USERNAME` and
`ADMIN_PASSWORD` create the first administrator while the user table is empty. Use a
strong password, then change it under **My account** after you sign in.

```sh
set -a; . ./.env; set +a
ADMIN_USERNAME=admin ADMIN_PASSWORD='choose-a-strong-one' COOKIE_SECURE=0 \
  ../target/debug/seder
```

`COOKIE_SECURE=0` lets the session cookie work over plain HTTP on your machine.
Leave it out in any shared or public environment.

**3. Open the workspace.** Go to `http://127.0.0.1:3000/`. The welcome page shows
live counts from your schema and links to:

- **Open Admin:** `/admin/dashboard`
- **GraphQL Playground:** `/graphql`
- **Design system:** `/design-system`, when `ENABLE_COMPONENT_CATALOGUE=1`

The database is created at `./data/seder.db` unless you set `DATABASE_URL`.

{{ screenshot(src="dashboard.png", alt="The Overview page after the first sign-in, with counts, items that need attention and collections") }}

## Run with Docker Compose and PostgreSQL

With [Task](https://taskfile.dev) and a Docker-compatible runtime installed:

```sh
task dev
```

This starts PostgreSQL and Seder on `http://127.0.0.1:3000`, with the component
catalogue enabled at `/design-system`. Use `task --list` to see the other tasks.

## Next steps

- Model your content in [`contenttypes.yaml`](@/developer-guide/content-modelling.md).
- Learn the workspace in the [user guide](@/user-guide/_index.md).
- Look up any variable in the [configuration reference](@/getting-started/configuration.md).

## Useful commands

| Command | Purpose |
| --- | --- |
| `seder init [dir] [--force]` | Scaffold a starter schema and `.env.example`. `--force` overwrites existing files. |
| `seder schema-plan` | Report what the next start does with schema changes. Changes nothing. |
| `seder migrate` | Run explicit data migrations for renames, type conversions and localisation toggles. |
| `seder verify [--json]` | Verify records, slugs, relations, media and search index strictly read-only. |
| `RECOVERY_PASSWORD=… seder reset-admin <user>` | Set a new administrator password from the server, if you are locked out. |
