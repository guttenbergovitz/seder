+++
title = "Configuration"
description = "Every environment variable Seder reads, with its default and purpose, and the CLI commands that share the same configuration."
weight = 4
+++

Seder reads its configuration from environment variables and from nothing else.
There is no configuration file to keep in sync. Copy `.env.example` (written by
`seder init`) to `.env` and load it before you start the server:

```sh
set -a; . ./.env; set +a
seder
```

With Docker, pass the same file with `docker run --env-file .env`.

Variables marked **required** matter only when the feature they belong to is
switched on. Everything else has a sensible default.

## Server and database

| Variable | Default | Purpose |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | Address to bind. Use `127.0.0.1` to accept local connections only. |
| `PORT` | `3000` | Listen port. |
| `DATABASE_URL` | `./data/seder.db` | A `postgres://` or `postgresql://` URL selects PostgreSQL. Any other value is a SQLite file path. `:memory:` gives an ephemeral database. |
| `SEDER_POSTGRES_POOL_SIZE` | `4` | Connections the PostgreSQL pool keeps open (`1`–`128`). Invalid or out-of-range values stop startup. TCP keepalives are enabled, and closed or stale idle connections are replaced automatically on checkout. |
| `SEDER_POSTGRES_CONNECT_TIMEOUT_MS` | `10000` | TCP/TLS connect timeout per PostgreSQL connection in milliseconds (`100`–`120000`). Supports `sslmode=disable`, `prefer`, and `require` in `DATABASE_URL` via pure-Rust `rustls`. |
| `SEDER_POSTGRES_CA_CERT` | unset | Optional path to a PEM CA certificate bundle trusted in addition to WebPKI roots when connecting to PostgreSQL over TLS (`sslmode=prefer` or `require`). |
| `SEDER_POSTGRES_LOCK_TIMEOUT_MS` | `10000` | Session `lock_timeout` applied to each PostgreSQL connection in milliseconds (`50`–`600000`). |
| `SEDER_POSTGRES_STATEMENT_TIMEOUT_MS` | `30000` | Session `statement_timeout` applied to HTTP server PostgreSQL connections in milliseconds (`0`–`3600000`; `0` disables). Offline CLI commands (`migrate`, `verify`, `content`, `roles`, `reindex-search`) default to `0` unless this variable is set explicitly. |
| `SCHEMA_PATH` | `./contenttypes.yaml` | Root schema file. It may `imports:` other files. |
| `COOKIE_SECURE` | `1` | Adds `Secure` to the session cookie. Set `0` only for plain HTTP on a local machine. `0`, `false`, `no` and `off` turn it off; any other value stops startup. |
| `CORS_ALLOWED_ORIGINS` | unset | Comma-separated origins allowed to call `/api/v1`, `/graphql`, `/llms*.txt` and `/media` from a browser. `*` allows any origin. CORS never applies to `/admin`. |
| `PUBLIC_CACHE_MAX_AGE` | `60` | `max-age` in seconds for public REST responses. `stale-while-revalidate` is five times this value. Set `0` for `no-cache`. A content type can override it with `constants.cache_seconds`. |
| `ENABLE_PUBLIC_HTML` | `1` | Set `0` or `off` to turn off the deprecated server-rendered routes. Any other value stops startup. Use this when your frontend serves every public URL. |
| `TEMPLATE_PATH` | `./themes/default/templates/record.html` | Template for the deprecated HTML routes. Read only when `ENABLE_PUBLIC_HTML` is on. |
| `ENABLE_COMPONENT_CATALOGUE` | `0` | Set `1` to serve the component catalogue at `/design-system`. |
| `ENABLE_SCHEMA_EDITOR` | `0` | Set `1` to enable the development-only YAML editor under **Settings**. Do not enable it in production. |
| `ACCEPT_SCHEMA_CHANGE` | `0` | Set `1` to start despite a schema change that leaves removed fields or types in storage. Run `seder schema-plan` first. |
| `WEBHOOK_ALLOW_PRIVATE_HOSTS` | `0` | Set `1` to let webhooks reach loopback and private addresses, such as a receiver on the same machine. Off by default, so a webhook URL cannot reach internal services. |
| `TRASH_RETENTION_DAYS` | unset | Whole number of days, at least 1. An hourly sweep purges trashed records older than this. Unset keeps them until someone purges them by hand. |
| `REQUEST_TIMEOUT_SECS` | `30` | Time budget for one request. A request that runs longer gets `503` with `Retry-After`. Covers media uploads too, so raise it when large files arrive over slow links. |
| `GRAPHQL_TIMEOUT_SECS` | `15` | Execution time budget for one GraphQL request. Exceeding it returns a GraphQL error with `extensions.code = "REQUEST_TIMEOUT"`. |
| `MAX_CONCURRENT_READS` | `256` | Reads (`GET`, `HEAD`) in flight at once. Reads beyond this get `429` with `Retry-After`. Writes are counted separately. |
| `MAX_CONCURRENT_WRITES` | `128` | Non-`GET`/`HEAD` requests (`POST` including `/graphql` and `/mcp`, `PUT`, `PATCH`, `DELETE`) in flight at once. Requests beyond this get `429` with `Retry-After` without blocking reads. |
| `IDEMPOTENCY_RETENTION_SECS` | `86400` | Retention window in seconds for persisted `idempotency_keys` rows (default 24 hours). An hourly sweep purges older rows; set `0` to disable automatic purging. |

## Accounts and sign-in

| Variable | Default | Purpose |
| --- | --- | --- |
| `ADMIN_USERNAME`, `ADMIN_PASSWORD` | unset | Create the first administrator when the user table is empty. Set both. There is no default account. |
| `RECOVERY_PASSWORD` | unset | Used by `seder reset-admin` to set a new administrator password from the command line. |
| `PUBLIC_BASE_URL` | unset | Origin of this admin, such as `https://cms.example.org`, used in password reset links. Set it with SMTP to offer **Forgot your password?** on the sign-in page. Origin only: no path. |
| `OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`, `OIDC_REDIRECT_URL` | unset | Optional single sign-on through an OpenID Connect provider. Set all four or none. Local passwords keep working. |
| `OIDC_AUTO_PROVISION` | `false` | Create an account for a verified e-mail that has none yet. Off by default. |
| `TOTP_ENCRYPTION_KEY` | unset | 64 hex characters (32 bytes) that encrypt authenticator secrets. Without it, two-factor sign-in cannot be set up. Keep it apart from database backups: a lost key turns the authenticator off, and recovery codes still work. |
| `TRUSTED_PROXIES` | unset | Comma-separated IP addresses of reverse proxies. Only these peers may supply the client address through `X-Forwarded-For` or `X-Real-IP`, used for sign-in and form rate limits. Other peers are always identified by their socket address. |
| `OIDC_DEFAULT_ROLE` | unset | **Required** when `OIDC_AUTO_PROVISION` is on. The role given to new accounts. It cannot be `admin`. |
| `GRAPHQL_ADMIN_TOKEN` | unset | Legacy static token for GraphQL writes. Prefer personal API tokens from **My account**. |
| `MCP_MODE` | database setting (`read_only`) | Overrides **Settings → Agent access (MCP)**: `disabled`, `read_only` or `draft_write`. |

Single sign-on is covered in the [SSO guide](@/developer-guide/single-sign-on.md).
The complete variable reference is in
[`documentation/reference/configuration.md`](https://github.com/guttenbergovitz/seder/blob/main/documentation/reference/configuration.md).

## Media

| Variable | Default | Purpose |
| --- | --- | --- |
| `MEDIA_PATH` | `./data/media` | Directory for originals and cached derivatives. |
| `MEDIA_MAX_BYTES` | `20971520` (20 MiB) | Largest accepted upload. The hard cap is 100 MiB. |
| `MEDIA_SCAN` | unset | `clamd://host:port` of a ClamAV daemon. Every upload is scanned before it is stored. If the daemon cannot be reached, uploads are refused. |
| `MEDIA_PUBLIC_URL` | unset | Origin, such as `https://files.example.org`, from which published documents are linked. Images stay on this server's origin. The same instance must answer on that origin. |
| `MEDIA_PRESETS` | unset | TOML file of `[presets.<name>]` tables. Replaces the built-in `thumb`, `card`, `large` and `lqip` presets. |
| `MEDIA_CROP_CACHE_MAX_BYTES` | `268435456` (256 MiB) | Maximum total size retained under `originals/_crops/`. Oldest cropped source PNGs are evicted periodically once exceeded. |
| `MEDIA_S3_BUCKET` | unset | Turns on S3-compatible storage for originals. The other `MEDIA_S3_*` variables apply once it is set. An original fetched from S3 is served only if it matches the checksum recorded at upload. A permanent delete of a media item fails, and the item stays in the trash, if S3 refuses the delete. |
| `MEDIA_S3_ENDPOINT` | **required** with a bucket | API endpoint, for example `https://<account>.r2.cloudflarestorage.com`. Must use `https://`; `http://` is accepted for loopback hosts (`localhost`, `127.0.0.1`, `[::1]`) only. No credentials, query or fragment. Signed requests are never redirected. |
| `MEDIA_S3_ACCESS_KEY_ID`, `MEDIA_S3_SECRET_ACCESS_KEY` | **required** with a bucket | Credentials for the bucket. |
| `MEDIA_S3_REGION` | `auto` | Signing region. `auto` suits Cloudflare R2. |
| `MEDIA_S3_PREFIX` | empty | Key prefix inside the bucket, for example `prod`. |
| `MEDIA_S3_FORCE_PATH_STYLE` | `1` | Path-style URLs (`endpoint/bucket/key`). Accepts strict booleans (`1`/`0`, `true`/`false`, `yes`/`no`, `on`/`off`). |

## Signed draft previews

| Variable | Default | Purpose |
| --- | --- | --- |
| `PREVIEW_SECRET` | random per process | HMAC-SHA256 key for preview tokens. Set it explicitly when you run more than one instance or restart often. |
| `PREVIEW_TTL_SECONDS` | `900` | Token lifetime, clamped to 60 to 86 400 seconds. |
| `PREVIEW_URL_TEMPLATE` | unset | Fallback preview URL for content types without `preview_url`. Placeholders: `{token}`, `{type}`, `{id}`, `{slug}`, `{locale}`. |

## Retention

Expired browser sessions are purged automatically every hour (active sessions
are never removed). The remaining retention windows are configurable:

| Variable | Default | Purpose |
| --- | --- | --- |
| `TRASH_RETENTION_DAYS` | unset | Automatically purge trashed records after this many days. Unset keeps trashed records until purged by hand. |
| `IDEMPOTENCY_RETENTION_SECS` | `86400` | Age (seconds) after which completed REST `Idempotency-Key` rows are purged hourly (`0` disables). |
| `REVOKED_TOKEN_RETENTION_DAYS` | `30` | Age (days) after which revoked and expired personal API tokens are purged hourly (`0` disables; active tokens are never purged). |
| `AUDIT_RETENTION_DAYS` | `0` | Optional age (days) after which old `audit_events` rows are purged hourly (`0` retains indefinitely). |

## Mail (forms)

| Variable | Default | Purpose |
| --- | --- | --- |
| `SMTP_HOST` | unset | Mail server. The mailer stays off while this is unset. |
| `SMTP_PORT` | `587` | Port. Use `465` for implicit TLS and `1025` for a local Mailpit. |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | unset | Optional authentication. |
| `SMTP_FROM` | `Seder <noreply@localhost>` | Sender address. Set it to an address on your own domain. |
| `SMTP_TLS` | `starttls` | `starttls`, `tls` (also `smtps` or `implicit`) or `none` (also `plain` or `off`). |
| `SMTP_DEFAULT_TO` | unset | Comma-separated fallback recipients for forms that set no `notify.to`. |

If the mailer is off, submissions are still validated, stored and visible in
**Admin → Forms**. Only the e-mail is skipped.

## Git mirror and flat-file boot

| Variable | Default | Purpose |
| --- | --- | --- |
| `CONTENT_DIR` | unset | Load canonical YAML or JSON content from this directory at startup. Pairs well with `DATABASE_URL=:memory:`. |
| `GIT_MIRROR_DIR` | unset | Export published records to this directory in the background. Setting it turns the mirror on. |
| `GIT_MIRROR_MARKDOWN` | off | Set `1` to write Markdown files next to the YAML ones. |
| `GIT_AUTO_COMMIT` | off | Set `1` to commit each export. |
| `GIT_AUTO_PUSH` | off | Set `1` to push to `origin`. |
| `GIT_BRANCH` | current branch | Branch to push to. |

Flags accept `1`, `true` or `yes`. Any other value counts as off.

The mirror exports the whole store once at startup. After that, each publication (including
a scheduled one), unpublish and translation publish is exported too, whichever interface
made it. Only the
mirror directory is committed, so a project directory that holds other files is safe. A
failed push is retried up to four times with backoff. The commit stays local until a push
succeeds.

## AI assistant (optional)

Leave these unset to keep Seder from making any outbound AI request. The
assistant then stays *Disabled* in **Settings**. When `AI_PROVIDER` is set, the
settings panel is locked to the environment.

| Variable | Default | Purpose |
| --- | --- | --- |
| `AI_PROVIDER` | database setting (`disabled`) | `openai_compatible` (also OpenAI, OpenRouter, Ollama), `anthropic` or `gemini`. |
| `AI_ENDPOINT` | provider default | Base URL override, for example `http://127.0.0.1:11434/v1` for Ollama. The URL must use `https://`; plain `http://` is accepted only for `localhost`, `127.0.0.1` and `[::1]`. Redirects are not followed. |
| `AI_MODEL` | provider default | Model name. |
| `AI_API_KEY` | unset | Provider key. Optional for a local Ollama. It is never sent to the browser. |

## Observability and OpenTelemetry

See [Observability and OpenTelemetry](@/developer-guide/observability.md) for the
full metric catalogue and collector setup.

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOG_FORMAT` | `text` | Server log output format on `stderr`: `text` or `json`. |
| `RUST_LOG` | `seder=info,application=info,storage=info,warn` | `tracing` log level filter. |
| `METRICS_ENABLED` | `0` | Set `1`/`true` to expose Prometheus/OpenMetrics at `GET /metrics` on the main server. Off by default. |
| `METRICS_BEARER_TOKEN` | unset | Static Bearer token required on `GET /metrics` (checked in constant time). |
| `METRICS_BIND` | unset | Dedicated internal `host:port` listener serving only `/metrics` and `/health` (for example `127.0.0.1:9090`). |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | unset | Base OTLP/HTTP endpoint (for example `http://127.0.0.1:4318`). Setting this enables OpenTelemetry trace and metric export. |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` | unset | Signal-specific OTLP/HTTP endpoints overriding the base URL. |
| `OTEL_SERVICE_NAME` | `seder` | Service name attached to OpenTelemetry spans and metrics. |
| `OTEL_EXPORTER_OTLP_HEADERS` | unset | Comma-separated `key=value` headers sent to the OTLP collector. |
| `OTEL_TRACES_SAMPLER_ARG` | `1.0` | Parent-based trace sampling ratio between `0.0` and `1.0`. |

## Command-line subcommands

The `seder` binary runs the server and a set of operational commands. All of
them read the same environment.

| Command | Purpose |
| --- | --- |
| `seder` | Start the server. |
| `seder init [dir] [--force]` | Scaffold a starter schema and `.env.example`. |
| `seder schema-plan` | Show what the next start does with schema changes. Changes nothing. |
| `seder migrate [--dir <d>] [--dry-run]` | Run ordered YAML data migrations. |
| `seder content export [--dir ./content] [--format yaml\|json] [--published-only] [--with-markdown]` | Export canonical content files. |
| `seder content import [--dir ./content] [--dry-run]` | Import canonical content and rebuild the search index. |
| `seder roles export [--format yaml\|json] [--output <file>] [--include-system]` | Export custom roles and their permission matrices. |
| `seder roles import <file> [--dry-run]` | Import roles. The built-in `admin` role is protected. |
| `seder codegen ts --out <file>` or `seder codegen openapi --out <file>` | Generate TypeScript types or an OpenAPI 3.1 document. No database needed. |
| `seder backup <out.db> [--force]` | Take a consistent online copy of a SQLite database. |
| `RECOVERY_PASSWORD=… seder reset-admin <username>` | Set an administrator's password and sign out their sessions. |
| `seder reset-totp <username>` | Turn off two-factor sign-in for an account and delete its recovery codes. |
| `seder --version` | Print the version. |
