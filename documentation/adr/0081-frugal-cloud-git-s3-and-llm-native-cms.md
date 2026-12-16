# 81. Frugal cloud architecture, optional Git/S3 layers, and LLM-native editorial workflows

- **Status:** Proposed
- **Date:** 2026-12-16
- **Relates to:** [ADR 0048](0048-image-delivery-through-embedded-murklet.md), [ADR 0052](0052-media-derivative-urls-and-presets.md), [ADR 0077](0077-mcp-agent-server.md), [ADR 0080](0080-media-crop-box-and-lqip-presets.md)

## Context

Seder's single-binary Rust architecture (`rusqlite` bundled + PostgreSQL parity +
embedded Murklet + native `/mcp`) already runs comfortably on minimal hardware.
Two converging needs motivate the next phase of evolution:

1. **Ultra-frugal cloud operation & bit-versioned canonical content:** teams
   deploying Seder on low-cost or scale-to-zero cloud runtimes (Fly.io, Cloud
   Run, small VPSes) want to avoid paying for managed databases or persistent
   disk volumes when content volume is modest, while preserving a clean upgrade
   path to SQLite + Litestream or PostgreSQL as teams grow. Simultaneously,
   storing canonical content snapshots in Git provides cryptographic
   bit-versioning, clean diffs, and native consumption by coding/research
   agents.
2. **Optional LLM-centric CMS workflows (delivery + editorial authoring):**
   - Consuming AI agents benefit from token-efficient, deterministic Markdown
     projections (`/llms.txt`, `Accept: text/markdown`, MCP Resources with
     revision provenance) rather than verbose ProseMirror JSON.
   - Editorial teams increasingly expect an opt-in **AI editorial assistant**
     inside Admin (bring-your-own-key: configure provider, model, and API key)
     to draft structured content from a prompt directly into schema-validated
     fields — while keeping humans in full control of review and publication.

## Proposed Decision

Adopt four composable, strictly **opt-in** (*progressive enhancement*) layers
built on top of Seder's existing `Repository` trait and `ContentService`
without breaking the default SQLite/PostgreSQL experience or adding mandatory
external dependencies:

### 1. LLM-friendly canonical delivery
- Serve an optional `/llms.txt` index (and per-record `Accept: text/markdown`
  or `.md` projection on `/api/v1/content/...`) rendered deterministically from
  published snapshots (YAML frontmatter + Markdown body converted from
  ProseMirror AST).
- Extend `/mcp` with MCP **Resources** (`seder://schema`,
  `seder://content/{type}/{slug}`) carrying explicit provenance (`revision`,
  `updated_at`, `locale`, `content_hash`) and tag MCP-authored drafts so
  editors can filter and review agent proposals in Admin.

### 2. Canonical Git export/import & frugal Git-only boot
- Add deterministic CLI commands `seder content export` and
  `seder content import` writing lossless, key-sorted YAML/JSON files under
  `content/<type>/<slug-or-id>.yaml` (plus optional read-only Markdown views)
  for clean, noise-free Git diffs.
- Support a **frugal Git-only boot mode** (`DATABASE_URL=:memory:` +
  `CONTENT_DIR=./content`) that loads canonical files into ephemeral SQLite on
  startup, builds FTS5 indexes in milliseconds, and exposes the full REST,
  GraphQL, MCP, and search APIs with zero persistent database cost.
- Support an optional **one-way post-publish Git mirror** (serialised `git` CLI
  worker queue or GitHub/GitLab REST API) that commits published changes back
  to a repository without two-way merge-conflict complexity.
- Upgrading from Git-only to full DB mode requires only setting `DATABASE_URL`
  and running `seder content import`.

### 3. S3-compatible media storage & Litestream frugal-cloud pattern
- Add an optional S3-compatible storage backend for `MediaStore` (`MEDIA_S3_*`,
  targeting Cloudflare R2, Hetzner Object Storage, Backblaze B2, Tigris, AWS S3,
  and MinIO) paired with Murklet's S3 origin so Seder containers remain 100%
  stateless for media uploads and derivatives.
- Document the **Frugal Cloud** deployment pattern combining SQLite +
  Litestream WAL replication to R2/S3 (or Git-only mode) with S3 media and a
  CDN.
- Explicitly reject DynamoDB and DocumentDB as `Repository` targets due to
  missing ad-hoc filtering, full-text search, item size limits, and cost. Keep
  `rusqlite` (WAL) + PostgreSQL as the primary storage engines, with `libsql`
  (Turso) noted only as a future optional adapter if edge replicas are needed.

### 4. Optional BYOK AI editorial assistant in Admin
- Add an opt-in **Settings → AI assistant** panel (disabled by default; zero
  outbound network calls unless configured) allowing administrators to configure
  a provider (OpenAI-compatible endpoint, Anthropic, Gemini, or local Ollama),
  model name, and API key (stored encrypted/redacted or supplied via env vars).
- Expose a **Draft with AI** action in the Admin record editor that sends the
  content type's YAML field schema and the editor's prompt to the configured
  model, validates the returned structured payload through Seder's existing
  `schema` validator, and populates the editor form as an **unsaved draft**
  (never auto-saving or auto-publishing).

## Consequences

- Default Seder installations remain 100% self-contained, offline-capable, and
  free of AI or cloud vendor lock-in.
- Teams can adopt each layer independently: frugal Git-only hosting, S3 media,
  LLM-ready `/llms.txt` & MCP Resources, or BYOK prompt-to-draft authoring.
- Each pillar will be implemented as a separate tracked slice in Beads with its
  own tests, documentation, and acceptance ADR updates when accepted.
