# ADR 0089: Slug claims enforced by storage

- **Status:** Accepted. Record and translation slugs are claimed on every write that changes them.
- **Date:** 2026-12-19

## Context
Slug uniqueness was a check-then-act sequence in the application layer. The check read every record of the type, then the write happened in a separate transaction. Two concurrent creates or updates, or a restore racing a create, could both pass the check and store the same slug. Nothing in the database prevented it, and each check scanned the whole type.

## Decision
Storage keeps a `slug_claims` table keyed by `(record_type, scope, locale, field, value, source, record_id)`. `scope` is `record` for a record's own fields or `translation` for one locale's translation, so the two never clash with each other. `source` is `draft` for the current draft and `published` for the live revision. The application computes claims from the slug fields and passes them to the write.

Each claim-carrying write runs the same steps in its transaction:
1. Replace this record's claims for that source.
2. For each claim, refuse the write with `SlugConflict` if another record holds the same type, locale, field and value in any source.

Postgres takes `SHARE ROW EXCLUSIVE` on the claims table first, so concurrent claim writers serialise. SQLite's immediate transactions already do.

Trashing a record releases its record claims and its published translation claims; translation drafts keep theirs, so a trashed record still holds its locale slugs. Hard-deleting releases everything. Publishing a translation copies its draft claims to the published source, unpublishing drops the published ones, and deleting a translation releases its claims. Discarding a draft copies the published claims to the draft source. Migrations that rewrite stored data clear the rewritten unit's claims. Startup backfill (`ContentService::backfill_slug_claims`) restores them and reports any duplicate it cannot claim.

The application's up-front check stays. It produces the same validation message earlier, and the claim is the backstop for races.

## Consequences
- A write that loses a race returns the same validation error as a clash found by the check.
- Records written outside the claim path, such as `Repository::create` with `None`, hold no claims until the next startup backfill.
- Startup now scans every record once. Duplicate slugs left by earlier races are logged as warnings and stay unclaimed until an editor renames one.
- The application's check stays in front of every write. It gives the editor a message before the write starts. The claim is the backstop.
