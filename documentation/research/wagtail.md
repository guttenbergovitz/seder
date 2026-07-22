# Findings: Wagtail

Scope: Wagtail 2.x–6.x, as the reference for editorial experience and
revision handling in a code-defined CMS (Django, models in Python).

## Content model

- Two kinds of content: **pages** (hierarchical tree, URL-routed) and
  **snippets** (non-hierarchical, registered models for reusable content).
  The tree is central: pages are nodes with materialised-path ordering.
- Content types are **Django models in code**; panels declaratively configure
  the editor. Schema change = code change + migration. Code-defined in the
  same sense we want, with recompile cost we avoid via YAML.
- **StreamField**: an ordered list of typed blocks, block types declared in
  Python, arbitrarily nestable (StreamBlock inside StreamBlock). Stored as
  JSON with a `type` discriminator per block — the same storage shape we
  specified. Wagtail demonstrates both the power and the cost of unlimited
  nesting: migrations inside StreamField JSON are notoriously painful.

## Localisation

- Since 2.11: **locales with translated copies**. A translation is a *separate
  page* linked to its source. Verified: `wagtail/models/i18n.py:178-190` —
  `translation_key` (UUID) + `locale`, unique together. Aliases allow synced
  copies.
- Simpler to reason about than Drupal's per-field model, but duplicates
  record identity per language and shares nothing structural — every
  non-translatable change must be repeated or aliased.

## Versioning and workflow

- **Every save creates a revision.** Publishing points the live page at a
  revision. Verified: `wagtail/models/revisions.py:89-115` — a generic
  `Revision` model (content type + object id), `content` as a JSON snapshot,
  `approved_go_live_at` for scheduled publishing. Drafts, revert, diff view —
  all first-class, on pages and (since 4.x, via snippets overhaul) on
  snippets.
- **Moderation workflow** (since 2.10): tasks and states (e.g. "In review"),
  assignable per content type.
- Scheduled publishing (`go_live_at` / `expire_at`) built in.
- The implementation is admirably small: one revisions table, JSON payload,
  a pointer on the live record. Proof that full versioning does not require
  Drupal's schema complexity.

## Media

- Images with **renditions**: named size/filter presets generated on demand —
  the same idea as our image presets.

## Worth taking

- Revisions-as-JSON-snapshots with a live pointer: full versioning without
  schema gymnastics. Directly applicable to our JSON document storage.
- Scheduled publishing fields.
- Rendition-style image presets (already in our plan).

## Deliberately not taking

- The page tree with URL routing — a headless system leaves routing to
  consumers. We keep one flat collection model; hierarchy, where needed, is
  an ordinary self-relation.
- Snippets as a second content kind — one record engine suffices (see
  `research/drupal.md`, entity/bundle split).
- Unlimited StreamField nesting — we cap structural nesting at one level.
- Locale-as-copied-record localisation — Drupal's per-field model is
  strictly better for a document store.
