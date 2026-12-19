# ADR 0089: Slug claims enforced by storage

- **Status:** Accepted. Records are claimed on create, update, publish, restore and discard. Translation slugs still use the application check (see Consequences).
- **Date:** 2026-12-19

## Context
Slug uniqueness was a check-then-act sequence in the application layer. The check read every record of the type, then the write happened in a separate transaction. Two concurrent creates or updates, or a restore racing a create, could both pass the check and store the same slug. Nothing in the database prevented it, and each check scanned the whole type.

## Decision
Storage keeps a `slug_claims` table keyed by `(record_type, locale, field, value, source, record_id)`. `source` is `draft` for the current draft and `published` for the live revision. The application computes a record's claims from its slug fields and passes them to the write.

Each claim-carrying write runs the same steps in its transaction:
1. Replace this record's claims for that source.
2. For each claim, refuse the write with `SlugConflict` if another record holds the same type, locale, field and value in any source.

Postgres takes `SHARE ROW EXCLUSIVE` on the claims table first, so concurrent claim writers serialise. SQLite's immediate transactions already do.

Trashing and hard-deleting a record release all its claims. Discarding a draft copies the published claims to the draft source. Migrations that rewrite stored data clear the rewritten record's claims. Startup backfill (`ContentService::backfill_slug_claims`) restores them and reports any duplicate it cannot claim.

The application's up-front check stays. It produces the same validation message earlier, and the claim is the backstop for races.

## Consequences
- A write that loses a race returns the same validation error as a clash found by the check.
- Records written outside the claim path, such as `Repository::create` with `None`, hold no claims until the next startup backfill.
- Startup now scans every record once. Duplicate slugs left by earlier races are logged as warnings and stay unclaimed until an editor renames one.
- Translation slugs are not yet claimed. They still rely on the check. Moving them onto this table is the next step.
