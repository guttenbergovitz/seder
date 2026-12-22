# ADR 0093: Content Engineering contract and verifiable system guarantees

- **Status:** Accepted
- **Date:** 2026-12-22

## Context

By `v0.51.0`, Seder already covers a wide functional surface for a single-binary
headless CMS: 22 field types, modular YAML schemas, localisation storage and
policies, native full-text search, custom roles with field-level rules, forms,
media derivatives, OIDC, TOTP, editorial approval, REST, GraphQL, MCP, and a
server-rendered Admin workspace with a component catalogue.

At the same time, recent releases (`v0.45.0`–`v0.51.0`, ADRs 0088–0092) have
focused on correctness invariants: explicit revision-pinned publishing,
database-enforced `slug_claims`, transactional migrations and outbox queues,
compare-and-swap schema checkpoints, verified SQLite `backup`/`restore`, and
compiler-enforced lint and architecture checks.

Continuing to compete mainly by adding more field types or admin features yields
diminishing returns and widens the maintenance surface. Another CMS can imitate
a new field widget or API endpoint cheaply; it is much harder to replicate a
documented, test-backed correctness contract across schema evolution, concurrent
writes, environment promotion, and failure recovery.

Seder already has most of the primitives needed for a disciplined **Content
Engineering** workflow, but they currently sit as separate commands with known
gaps between them (recorded in `STATUS.md`):

- `seder schema-plan` and `seder migrate --dry-run` exist, yet there is no
  standalone post-apply verification command (`seder verify`).
- `seder migrate` commits one transaction per migration file rather than
  providing an explicit multi-file boundary or pre-apply backup hook, and leaves
  `slug_claims` rebuilds until the next API startup.
- Promotion between `dev`, `staging`, and `prod` is assembled manually from
  `contenttypes.yaml`, `seder roles`, `seder content`, and `seder migrate`,
  without one documented end-to-end promotion contract.
- Operational and concurrency invariants are tested piecemeal rather than
  mapped to a formal guarantees contract backed by failure, migration, and
  concurrency suites across both SQLite and PostgreSQL.

## Options considered

### Option A: Continue feature-led expansion

Prioritise additional field types, editorial UI widgets, and generator-specific
frontend plugins (for example, dedicated Hugo, Zola, and Astro plugins).

- **Benefits:** visible release highlights and broader checklist coverage.
- **Costs and risks:** grows surface area faster than verification coverage;
  ties maintenance to external frontend ecosystems; leaves existing integrity
  and promotion gaps unresolved.

### Option B: Reframe Seder as an infrastructure-only CLI tool

Treat Seder purely as a developer/operator tool modelled strictly after
Terraform, deprioritising the editorial workspace.

- **Benefits:** sharp developer positioning.
- **Costs and risks:** breaks the [product charter](../product/charter.md)
  principle of serving both developers and editors; overlooks that correctness
  guarantees (draft isolation, revisions, Trash, non-destructive errors) protect
  editors as much as operators.

### Option C: Make verifiable guarantees and Content Engineering the primary differentiator

Adopt a formal **Content Engineering** contract as Seder's primary product
differentiator while keeping the Admin workspace calm and approachable for
editors. Treat content models and stored data with the same operational
discipline expected of infrastructure-as-code, centred on a five-step lifecycle:

1. **Plan** — inspect the exact effect of a schema, migration, role, or content
   bundle change without mutating storage (`seder schema-plan`,
   `--dry-run` modes, machine-readable exit codes).
2. **Validate** — detect every incompatible stored record, translation, slug,
   or reference before applying a change or serving traffic.
3. **Apply** — execute changes transactionally with explicit conflict detection
   and no silent data loss.
4. **Verify** — prove full store integrity after a change or restore via a
   dedicated command (`seder verify`) covering schema conformance,
   `slug_claims`, relation references, media references, and search index
   consistency.
5. **Rollback** — provide a clearly bounded recovery path: explicit
   classification of reversible versus destructive changes, pre-apply verified
   SQLite snapshots (`seder backup` / `seder restore`), and clear PostgreSQL
   backup boundaries rather than promising magical lossless `down` migrations.

## Decision

Choose **Option C**.

Seder prioritises **verifiable correctness guarantees** over new feature
checklists. New work is evaluated first by whether it strengthens, verifies, or
closes gaps in the following contract pillars:

1. **Closed-loop schema and migration safety (`Plan → Validate → Apply → Verify → Rollback`):**
   - Add `seder verify` to validate the entire store offline or before cutover
     (records and translations against `SCHEMA_PATH`, `slug_claims` parity,
     relation and media references, and search index consistency).
   - Close the known migration gaps in `STATUS.md`: rebuild `slug_claims` and
     reference indexes inside `seder migrate` rather than deferring to next
     startup, define explicit multi-file atomicity or checkpoint semantics, and
     support pre-apply verified snapshots on SQLite.
   - Document rollback guarantees honestly: destructive changes rely on verified
     pre-apply backups, never an implied lossless reverse transform.
2. **Documented guarantees backed by failure and concurrency tests:**
   - Maintain a public **System guarantees** reference in the handbook that
     states only verified behaviour and explicit non-guarantees.
   - Build a dedicated verification matrix covering concurrent writes (slug
     races, optimistic-concurrency conflicts, multi-instance scheduled publish and
     outbox claims), interrupted migrations, backup/restore round-trips, and
     SQLite/PostgreSQL parity.
   - Gate CI on dependency security checks (`task audit` once `seder-ykn.13` is
     resolved).
3. **Environment promotion (`dev → staging → prod`):**
   - Unify `contenttypes.yaml`, `seder schema-plan`, `seder migrate`,
     `seder roles export|import`, and `seder content export|import` into a
     documented, CI-friendly promotion workflow with deterministic diffs and
     exit codes.
4. **Stable API contracts and incremental consumer primitives (instead of SSG plugins):**
   - Keep REST OpenAPI 3.1, GraphQL schema, and TypeScript codegen contracts
     versioned and regression-tested.
   - Rather than maintaining generator-specific plugins for Hugo, Zola, or
     Astro, expose clean backend primitives (deterministic content hashes,
     change feeds / revision cursors, and relation dependency invalidation) that
     any static or hybrid consumer can use for incremental builds.
5. **Operational reliability and observability:**
   - Replace the fixed PostgreSQL connection pool with a health-checked pool
     that recovers from dropped connections without restart.
   - Add clear operational diagnostics and structured failure reporting without
     requiring external SaaS services.

New field types and discretionary Admin UI additions are paused unless required
to fix a correctness bug, close a guarantee gap, or preserve editorial safety.

## Consequences

- **Product clarity:** Seder differentiates on proof-backed reliability that is
  expensive for feature-driven CMS projects to retrofit.
- **Editorial alignment:** Editors benefit directly from stricter invariants
  (guaranteed draft isolation, reliable Trash/revisions, conflict protection,
  and clearer failure recovery) without turning Admin into a developer console.
- **Honest scope:** Every guarantee published in user-facing documentation must
  correspond to an automated test; unimplemented items in this ADR stay clearly
  marked as proposed or planned in `ROADMAP.md` and Beads until verified.
- **Follow-up work:** Each pillar above (`seder verify`, migration closure,
  concurrency/failure test suite, promotion workflow, health-checked PostgreSQL
  pool, and consumer delta primitives) will receive its own focused ADR or Beads
  issues before implementation.
