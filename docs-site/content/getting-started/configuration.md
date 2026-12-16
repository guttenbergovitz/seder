+++
title = "Configuration"
description = "Complete reference of environment variables, media settings, authentication, SMTP, preview tokens, and CLI subcommands."
weight = 2
+++

Seder reads runtime configuration from process environment variables. In local development, copy `.env.example` to `.env` and load it with `set -a; . ./.env; set +a` or `docker run --env-file .env`.

## Core server and storage

| Variable | Default | Purpose |
| --- | --- | --- |
| `HOST` | `127.0.0.1` | Bind address (`0.0.0.0` in Docker/containers). |
| `PORT` | `3000` | HTTP listen port. |
| `DATABASE_URL` | `./data/seder.db` | A `postgres://` or `postgresql://` URI selects PostgreSQL; any other path opens SQLite. |
| `SCHEMA_PATH` | `./contenttypes.yaml` | Path to the root YAML schema file (which may `imports:` additional files). |
| `TEMPLATE_PATH` | `./themes/default/templates/record.html` | Template path for legacy built-in HTML routes (only used when `ENABLE_PUBLIC_HTML=1`). |
| `COOKIE_SECURE` | `1` | Sets the `Secure` attribute on session cookies. Set to `0` **only** for plain HTTP local development. |
| `PUBLIC_CACHE_MAX_AGE` | `60` | Default `max-age` (seconds) for public REST `Cache-Control` (`stale-while-revalidate` is `5×`). Override per content type with `constants.cache_seconds`; set `0` for `public, no-cache`. |
| `TRASH_RETENTION_DAYS` | unset | Whole number of days (at least 1) after which trashed records are purged permanently by an hourly sweep. Unset keeps them until purged by hand. |
| `OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`, `OIDC_REDIRECT_URL` | unset | Optional single sign-on through an OpenID Connect provider. Set all four together. Local passwords keep working. See the [configuration reference](https://github.com/guttenbergovitz/seder/blob/main/documentation/reference/configuration.md). |
| `OIDC_AUTO_PROVISION`, `OIDC_DEFAULT_ROLE` | `false`, unset | Create accounts for verified emails that have none yet, with the given non-admin role. Off by default. |
| `CORS_ALLOWED_ORIGINS` | unset | Comma-separated origins allowed for headless endpoints (`/api/v1`, `/graphql`, `/llms*.txt`, `/media`), or `*` for wildcard public access. Never applies to `/admin`. |

## Media library

| Variable | Default | Purpose |
| --- | --- | --- |
| `MEDIA_PATH` | `./data/media` | Directory for uploaded media originals and cached Murklet image derivatives. |
| `MEDIA_MAX_BYTES` | `20971520` (20 MiB) | Maximum upload size in bytes (hard cap: `104857600` / 100 MiB). |
| `MEDIA_PRESETS` | unset | Path to a TOML file of `[presets.<name>]` tables replacing the built-in `thumb`, `card`, `large`, and `lqip` image variants. |
| `MEDIA_S3_BUCKET` | unset | Enables S3-compatible durable media storage (R2, Hetzner, B2, MinIO, AWS S3) when set. |
| `MEDIA_S3_ENDPOINT` | required with bucket | S3 API endpoint URL (for example `https://<account>.r2.cloudflarestorage.com`). |
| `MEDIA_S3_REGION` | `auto` | Signing region (`auto` for Cloudflare R2, `eu-central-1`, etc.). |
| `MEDIA_S3_ACCESS_KEY_ID` / `MEDIA_S3_SECRET_ACCESS_KEY` | required with bucket | AWS SigV4 access credentials for the media bucket. |
| `MEDIA_S3_PREFIX` | empty | Optional key prefix inside the bucket (for example `prod`). |
| `MEDIA_S3_FORCE_PATH_STYLE` | `1` | Uses path-style URLs (`endpoint/bucket/key`); set `0` for virtual-hosted style. |

## Authentication, APIs, and feature flags

| Variable | Default | Purpose |
| --- | --- | --- |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | unset | Set both to bootstrap the first administrator account on an empty user table. There is no default account. |
| `RECOVERY_PASSWORD` | unset | Used with `seder reset-admin <username>` to reset an administrator password from the CLI. |
| `GRAPHQL_ADMIN_TOKEN` | unset | Optional static bearer token for GraphQL mutations (personal API tokens from **My account** are preferred). |
| `MCP_MODE` | DB setting (`read_only`) | Overrides the database MCP policy on `/mcp`: `disabled`, `read_only`, or `draft_write`. |
| `ACCEPT_SCHEMA_CHANGE` | `0` | Set to `1` to acknowledge a schema change that leaves removed fields or types dormant in storage. Run `seder schema-plan` first. |
| `ENABLE_PUBLIC_HTML` | `1` | Set to `0` to disable deprecated public HTML routes (`/{type}/{id}`) for pure headless deployments. |
| `ENABLE_COMPONENT_CATALOGUE` | `0` | Set to `1` to expose the live Atomic Design catalogue at `/design-system`. |
| `ENABLE_SCHEMA_EDITOR` | `0` | Set to `1` to enable the development-only YAML schema editor under **Admin → Settings**. |

## SMTP mailer (forms notifications)

Configure these variables to enable non-blocking email delivery for YAML `forms:`:

| Variable | Default | Purpose |
| --- | --- | --- |
| `SMTP_HOST` | unset | Mail server hostname. Mailer stays inactive when unset. |
| `SMTP_PORT` | `587` | SMTP port (`587` for STARTTLS, `465` for implicit TLS, `1025` for local Mailpit/MailHog). |
| `SMTP_USERNAME` / `SMTP_PASSWORD` | unset | Optional SMTP authentication credentials. |
| `SMTP_FROM` | required with host | Sender address (for example `Seder <no-reply@example.com>`). |
| `SMTP_DEFAULT_TO` | unset | Fallback recipient when a form omits `notify.to`. |
| `SMTP_TLS` | `starttls` | Transport security mode: `starttls`, `tls`, or `none`. |

## Signed draft preview

Configure these variables to enable **Live preview ↗** links from the Admin editor to a decoupled frontend (Next.js, Astro, SvelteKit, Nuxt, etc.):

| Variable | Default | Purpose |
| --- | --- | --- |
| `PREVIEW_SECRET` | ephemeral random 32-byte key | HMAC-SHA256 signing secret for preview tokens. Set an explicit secret in multi-instance or persistent deployments. |
| `PREVIEW_TTL_SECONDS` | `900` (15 minutes) | Lifetime of each signed preview token in seconds (clamped to `60..=86400`). |
| `PREVIEW_URL_TEMPLATE` | unset | Fallback consumer URL template when a content type omits `preview_url:` in YAML. Placeholders: `{token}`, `{type}`, `{id}`, `{slug}`, `{locale}`. |

## Flat-file boot and optional Git mirror

| Variable | Default | Purpose |
| --- | --- | --- |
| `CONTENT_DIR` | unset | Loads canonical YAML/JSON files from this directory on startup (pairs with `DATABASE_URL=:memory:` for a frugal Git-only deployment). |
| `GIT_MIRROR_DIR` | unset | Enables a serialised one-way background mirror exporting published records to this directory on every publish. |
| `GIT_MIRROR_MARKDOWN` | `0` | Set to `1` to also write `.md` projections alongside canonical `.yaml` files in `GIT_MIRROR_DIR`. |
| `GIT_AUTO_COMMIT` | `0` | Set to `1` to run `git add -A && git commit` in `GIT_MIRROR_DIR` after each publish. |
| `GIT_AUTO_PUSH` | `0` | Set to `1` to push mirror commits to `origin` (`GIT_BRANCH` when set). |
| `GIT_BRANCH` | current branch | Target branch name for `GIT_AUTO_PUSH=1`. |

## Optional BYOK AI editorial assistant

Leave these unset (and **Settings → AI assistant** set to `Disabled`) for zero outbound AI requests. Setting `AI_PROVIDER` locks the settings panel to environment configuration:

| Variable | Default | Purpose |
| --- | --- | --- |
| `AI_PROVIDER` | DB setting (`disabled`) | Provider: `disabled`, `openai_compatible` (OpenAI, OpenRouter, Ollama, Groq), `anthropic`, or `gemini`. |
| `AI_ENDPOINT` | provider default | Optional base URL override (for example `http://127.0.0.1:11434/v1` for local Ollama). |
| `AI_MODEL` | provider default | Model identifier (for example `gpt-4o-mini`, `claude-3-5-sonnet-latest`, `gemini-2.5-flash`, `llama3.2`). |
| `AI_API_KEY` | unset | Provider API key (optional for local Ollama). Never exposed back to the browser. |

## CLI subcommands

The single `seder` binary includes operational subcommands alongside the HTTP server:

| Command | Purpose |
| --- | --- |
| `seder` | Starts the HTTP server using the environment variables above. |
| `seder init` | Scaffolds a starter `contenttypes.yaml` and `.env.example` in the current directory. |
| `seder schema-plan` | Compares the current YAML schema against stored drafts and published snapshots without modifying data. |
| `seder migrate` | Executes explicit data migrations for field renames, type conversions, and `localized` toggles. |
| `seder content export [--dir ./content] [--format yaml\|json] [--published-only] [--with-markdown]` | Exports deterministic, key-sorted canonical content files (plus optional Markdown views) for Git versioning or backup. |
| `seder content import [--dir ./content] [--dry-run]` | Imports canonical content files (and translations) into the configured database and rebuilds full-text search indexes. |
| `seder roles export [--format yaml\|json] [--output <file>] [--include-system]` | Exports custom roles and field-level permission matrices to YAML or JSON. |
| `seder roles import <file> [--dry-run]` | Validates and upserts roles and permission matrices into the target database (protects built-in `admin`). |
| `RECOVERY_PASSWORD=... seder reset-admin <username>` | Resets an administrator account password and revokes active sessions. |
