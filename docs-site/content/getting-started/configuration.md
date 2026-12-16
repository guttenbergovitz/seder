+++
title = "Configuration"
description = "Environment variables for database storage, authentication, SMTP mail delivery, and MCP access."
weight = 2
+++

Seder reads configuration exclusively from process environment variables. In local development, copy `.env.example` to `.env` and load it with `set -a; . ./.env; set +a` or `docker run --env-file .env`.

## Core runtime

| Variable | Default | Purpose |
| --- | --- | --- |
| `HOST` | `127.0.0.1` | Bind address (`0.0.0.0` in containers). |
| `PORT` | `3000` | HTTP listen port. |
| `DATABASE_URL` | `sqlite://seder.db` | SQLite path (`sqlite://...`) or PostgreSQL URI (`postgres://...`). |
| `SCHEMA_PATH` | `contenttypes.yaml` | Path to the root YAML schema file. |
| `MEDIA_PATH` | `./data/media` | Directory for uploaded media originals and cached derivatives. |
| `COOKIE_SECURE` | `1` | Set to `0` only for plain HTTP local development. |

## Authentication and optional features

| Variable | Default | Purpose |
| --- | --- | --- |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | unset | Bootstraps the first administrator on an empty user table. |
| `MCP_MODE` | DB setting (`read_only`) | Overrides the admin MCP setting: `disabled`, `read_only`, or `draft_write`. |
| `ENABLE_COMPONENT_CATALOGUE` | `0` | Set to `1` to expose the live `/design-system` catalogue. |
| `ENABLE_SCHEMA_EDITOR` | `0` | Set to `1` to enable the development YAML editor under Settings. |
| `ENABLE_PUBLIC_HTML` | `1` | Set to `0` to disable deprecated built-in HTML routes (`/{type}/{id}`). |

## SMTP mailer (forms notifications)

Configure these variables to enable non-blocking email delivery for YAML forms:

| Variable | Default | Purpose |
| --- | --- | --- |
| `SMTP_HOST` | unset | Mail server hostname. Mailer stays inactive when unset. |
| `SMTP_PORT` | `587` | SMTP port (`587` for STARTTLS, `465` for implicit TLS, `1025` for local Mailpit/MailHog). |
| `SMTP_USERNAME` / `SMTP_PASSWORD` | unset | Optional SMTP authentication credentials. |
| `SMTP_FROM` | required with host | Sender address (for example `Seder <no-reply@example.com>`). |
| `SMTP_DEFAULT_TO` | unset | Fallback recipient when a form's `notify.to` is omitted. |
| `SMTP_TLS` | `starttls` | Transport security: `starttls`, `tls`, or `none`. |

## Signed draft preview

Configure these variables to enable **Live preview** links from the Admin editor to a decoupled frontend (Next.js, Astro, SvelteKit, etc.):

| Variable | Default | Purpose |
| --- | --- | --- |
| `PREVIEW_SECRET` | ephemeral random 32-byte key | HMAC-SHA256 signing secret for preview tokens. Set an explicit secret in multi-instance or persistent deployments. |
| `PREVIEW_TTL_SECONDS` | `900` (15 minutes) | Lifetime of each signed preview token in seconds (clamped to `60..=86400`). |
| `PREVIEW_URL_TEMPLATE` | unset | Fallback consumer URL template when a content type omits `preview_url:` in YAML. Placeholders: `{token}`, `{type}`, `{id}`, `{slug}`, `{locale}`. |
