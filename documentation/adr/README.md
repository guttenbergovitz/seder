# Architecture Decision Records

ADRs explain decisions that affect system structure or impose lasting costs.
Use them for system boundaries, dependencies, storage and data modelling, API
contracts, security posture, and operational requirements. Routine
implementation details do not need an ADR.

## Process

1. Search existing ADRs for the same decision or relevant constraints.
2. Copy `0000-template.md` to the next four-digit number and a short kebab-case
   title. Update this index when the record is accepted.
3. Record the context, forces, options, decision, consequences, and status.
   Include links to relevant research and implementation when useful.
4. Mark a new proposal `Proposed`. Discuss it before implementation. Once
   accepted, change its status to `Accepted` and implement against it.
5. Do not erase decision history. When a decision changes, mark the old ADR
   `Superseded by ADR NNNN` and add a new record.

ADRs describe decisions, not project progress. Track implementation status in
`STATUS.md` and `ROADMAP.md`.

## Records

| Number | Title | Status |
| --- | --- | --- |
| 0001 | Rust as the implementation language | Accepted |
| 0002 | Headless-first architecture | Accepted with delivery scope updated by 0057 |
| 0003 | Multi-database storage | Accepted |
| 0004 | Content types defined in YAML | Accepted |
| 0005 | GraphQL-only API | Superseded by 0057 |
| 0006 | API standards and sane defaults | Accepted |
| 0007 | Unified record engine with three kinds | Superseded in part by 0061 |
| 0008 | Localisation model | Accepted |
| 0009 | Versioning model | Accepted |
| 0010 | Forms and submissions | Accepted |
| 0011 | Navigation menus | Superseded by 0104 |
| 0012 | Media library | Superseded in part by 0048 |
| 0013 | Localisation storage: overlay documents | Accepted |
| 0014 | Private storage for form uploads | Accepted |
| 0015 | Derivative generation under concurrency | Superseded by 0048 |
| 0016 | Schema evolution and data migration | Superseded in part by 0055 |
| 0017 | Authentication and authorisation | Accepted |
| 0018 | Webhooks | Accepted |
| 0019 | Full-text search | Accepted |
| 0020 | Performance requirements | Accepted |
| 0021 | Development and deployment setup | Accepted |
| 0022 | Richtext field type | Accepted |
| 0023 | Pin the Rust toolchain | Accepted |
| 0024 | Shared application services and template rendering | Superseded in part by 0057 |
| 0025 | Standalone default deployment | Proposed |
| 0026 | Headless capability with template-rendered sites | Superseded by 0057 |
| 0027 | GraphQL content API with a forms exception | Superseded by 0057 |
| 0028 | Group GraphQL list query options | Accepted |
| 0029 | Slice 1 authentication and lifecycle bootstrap | Accepted |
| 0030 | Repeatable collection field | Accepted |
| 0031 | Textarea and select fields | Accepted |
| 0032 | Publishing scalar fields | Accepted |
| 0033 | [Typed block field](0033-typed-block-field.md) | Accepted |
| 0034 | Development component catalogue | Accepted |
| 0035 | [Shared admin UI primitives](0035-shared-admin-ui-primitives.md) | Accepted |
| 0036 | [Validated text and multiple choices](0036-validated-text-and-multiple-choices.md) | Accepted |
| 0037 | [Localisation policy per content type](0037-localisation-policy-per-content-type.md) | Proposed |
| 0038 | [Reusable content components](0038-reusable-content-components.md) | Accepted |
| 0039 | [Declared relation targets](0039-declared-relation-targets.md) | Accepted |
| 0040 | [Restrict deletion of referenced records](0040-restrict-deletion-of-referenced-records.md) | Accepted |
| 0041 | [Text-only rich text](0041-text-only-rich-text.md) | Accepted |
| 0042 | [Record labels and reference pickers](0042-record-labels-and-reference-pickers.md) | Accepted |
| 0043 | [System publication metadata](0043-system-publication-metadata.md) | Accepted |
| 0044 | [Field placement and derived defaults](0044-field-placement-and-derived-defaults.md) | Accepted |
| 0045 | [SEO preset](0045-seo-preset.md) | Accepted |
| 0046 | [Browser tests for editorial workflows](0046-editor-browser-tests.md) | Accepted |
| 0047 | [Scheduled publication and expiry](0047-scheduled-publication.md) | Accepted |
| 0048 | [Image delivery through embedded Murklet](0048-image-delivery-through-embedded-murklet.md) | Superseded in part by 0052 |
| 0049 | [Media uploads and original delivery](0049-media-uploads-and-original-delivery.md) | Accepted |
| 0050 | [File and image fields](0050-file-and-image-fields.md) | Accepted |
| 0051 | [Images in rich text](0051-images-in-rich-text.md) | Accepted |
| 0052 | [Media derivative URLs and presets](0052-media-derivative-urls-and-presets.md) | Accepted |
| 0053 | [Tables in rich text and the table field](0053-tables-in-rich-text-and-the-table-field.md) | Accepted |
| 0054 | [Field labels, help and editor visibility](0054-field-labels-help-and-editor-visibility.md) | Accepted |
| 0055 | [Semantic schema change checks](0055-semantic-schema-change-checks.md) | Accepted |
| 0056 | [Video field and rich text embeds](0056-video-field-and-rich-text-embeds.md) | Accepted |
| 0057 | [Headless content delivery through GraphQL and REST](0057-headless-content-delivery.md) | Accepted |
| 0058 | [Shared typed public content queries](0058-shared-typed-content-queries.md) | Accepted |
| 0059 | [Query public content by inverse reference](0059-inverse-content-references.md) | Accepted |
| 0060 | [Optional vocabulary hierarchy](0060-optional-vocabulary-hierarchy.md) | Accepted |
| 0061 | [Taxonomy assignments use content relations](0061-taxonomy-assignments-as-relations.md) | Accepted |
| 0062 | [Filter editorial record choices](0062-filtered-record-choices.md) | Accepted |
| 0063 | [Opt-in development schema editing](0063-development-schema-editor.md) | Superseded in part by 0064 |
| 0064 | [Modular content schema files](0064-modular-schema-files.md) | Accepted |
| 0065 | [Singleton records and project settings](0065-singleton-records.md) | Accepted |
| 0066 | [Persisted admin identities and role authorisation](0066-persistent-admin-identities.md) | Accepted |
| 0067 | [Inline media upload and picker in editorial fields](0067-inline-media-upload-and-picker.md) | Accepted |
| 0068 | [Inline creation and editing of related records](0068-inline-related-record-editing.md) | Accepted |
| 0069 | [REST content delivery API](0069-rest-content-api.md) | Accepted |
| 0070 | [Slug uniqueness and content API lookup](0070-slug-uniqueness-and-lookup.md) | Accepted |
| 0071 | [Transition and deprecation policy for built-in public HTML routes](0071-public-html-transition.md) | Accepted |
| 0072 | [Editorial maturity: revisions, optimistic concurrency, permissions and audit log](0072-editorial-maturity.md) | Accepted |
| 0073 | [Bounded JSON field and read-only content-type constants](0073-integration-data-and-constants.md) | Accepted |
| 0074 | [Geographic location field and geocoding](0074-location-field.md) | Accepted |
| 0075 | [Keep structured rich text as the canonical rich-text model](0075-markdown-evaluation.md) | Accepted |
| 0076 | [Allowlisted Mastodon post embeds](0076-mastodon-embeds.md) | Accepted |
| 0077 | [Native MCP server for schema introspection, dry-run validation and draft authoring](0077-mcp-agent-server.md) | Accepted |
| 0078 | [Custom roles, record-level conditions, and field-level permissions](0078-custom-roles-and-field-permissions.md) | Accepted |
| 0079 | [Signed consumer draft-preview URLs for decoupled frontends](0079-signed-consumer-draft-preview.md) | Accepted |
| 0080 | [Non-destructive media crop box and built-in LQIP preset](0080-media-crop-box-and-lqip-presets.md) | Accepted |
| 0081 | [Frugal cloud architecture, optional Git/S3 layers, and LLM-native editorial workflows](0081-frugal-cloud-git-s3-and-llm-native-cms.md) | Accepted |
| 0082 | [OpenAPI 3.1 specification, TypeScript codegen, and REST relation expansion](0082-openapi-typescript-codegen-and-rest-expand.md) | Accepted |
| 0083 | [Soft delete (Trash) and retention lifecycle](0083-soft-delete-trash-and-retention.md) | Accepted |
| 0084 | [Optional OpenID Connect single sign-on](0084-oidc-single-sign-on.md) | Accepted |
| 0085 | [Editorial approval and scheduled revisions](0085-editorial-approval-and-scheduled-revisions.md) | Accepted |
| 0086 | [Downloadable documents](0086-downloadable-documents.md) | Proposed |
| 0087 | [Password reset by e-mail, and TOTP sign-in](0087-password-reset-and-totp.md) | Accepted |
| 0088 | [Explicit publish contract, partial updates and field visibility](0088-explicit-publish-partial-update-and-field-visibility.md) | Accepted |
| 0089 | [Slug claims enforced by storage](0089-slug-claims.md) | Accepted |
| 0090 | [List paging reports `has_next`](0090-list-paging-has-next.md) | Accepted |
| 0091 | [Webhook delivery history for administrators](0091-webhook-delivery-history.md) | Accepted | Administrators see status, attempts and errors of recent deliveries. Bodies, signatures and URLs are never shown; no API yet. |
| 0092 | [Compiler-enforced lint policy and architecture test](0092-compiler-enforced-lint-policy.md) | Accepted | Clean lints are denied workspace-wide; `missing_docs` and pedantic are ratcheted per crate. Architecture test guards layering and storage parity. |
| 0093 | [Content Engineering contract and verifiable system guarantees](0093-content-engineering-guarantees-contract.md) | Accepted | Prioritises verifiable guarantees (`Plan → Validate → Apply → Verify → Rollback`), failure/concurrency testing, and promotion discipline over new feature checklists. |
| 0094 | [API contract hardening, idempotency, GraphQL pagination/codes, and OpenAPI 3.1 parity](0094-api-contract-idempotency-and-standards-alignment.md) | Accepted | Body-hash ETags for lists and drafts, `Idempotency-Key` persistence, strict query/locale/write parity, GraphQL `extensions.code`/`*Page`/batching, and OpenAPI 3.1 contract tests. |
| 0095 | [Standalone JSON Schema 2020-12, GraphQL SDL export, and incremental SSG manifest](0095-json-schema-graphql-sdl-and-incremental-manifest.md) | Accepted | Adds `seder codegen json-schema|config-schema|graphql`, live `GET /api/v1/schema.json`, and `GET /api/v1/manifest` with `content_hash`, `references`, and `304` ETags for incremental builds. |
| 0096 | [Production observability, structured logging, metrics, and OpenTelemetry](0096-production-observability-and-opentelemetry.md) | Accepted | Structured `tracing` (`LOG_FORMAT=text\|json`), W3C `traceparent`/`X-Request-Id`, opt-in OpenMetrics `/metrics` (`METRICS_ENABLED`/`METRICS_BEARER_TOKEN`/`METRICS_BIND`), and opt-in OTLP/HTTP OpenTelemetry export (`rustls`, no gRPC). |
| 0097 | [Native SSG integrations (`seder pull` for Zola/Hugo and Astro Content Loader)](0097-native-ssg-integrations-and-incremental-pull.md) | Accepted | Adds HTTP-only incremental `seder pull --target zola\|hugo` with `304` ETag, `content_hash` diff, and `references` invalidation, plus a strict TypeScript Astro 5+ Content Layer loader under `integrations/astro/`. |
| 0098 | [Replace the file of a media record](0098-replace-a-media-file.md) | Accepted | A replacement is a draft change: files are stored by checksum, the published file stays until publication, and the public address is unchanged. |
| 0099 | [Dates for events: range filters, precision, order and time zones](0099-dates-for-events.md) | Accepted | Range predicates, a `not_before` rule between two fields, month and year precision, and a time zone per `datetime` field; no range type, recurrence or booking. |
| 0100 | [Total matches in content lists, on request](0100-total-matches-on-request.md) | Accepted | `?total=true` in REST and `total` on GraphQL pages; counted only when asked, with the same rules as the list. |
| 0101 | [Rebuild the search index without delaying start-up](0101-search-index-without-delaying-startup.md) | Accepted | Listen first and rebuild in the background; SQLite rows replaced by derived rowid. |
| 0102 | [External sources, copied or searched live](0102-external-sources.md) | Accepted | Sources declared in YAML with a mode, a frequency and a field map; items become ordinary records and content stores relations. |
| 0103 | [Record cards in rich text](0103-record-cards-in-rich-text.md) | Accepted |
| 0104 | [Navigation menus as one tree](0104-navigation-menus.md) | Accepted | A `menu` field holds the whole tree: links to records, own addresses and headings, with translated labels and exceptions for single languages. |
| 0105 | [Former slugs keep leading to their record](0105-former-slugs.md) | Accepted | A published slug that is replaced stays with its record: lookup by slug redirects to the current one, and a list serves static sites. |
| 0106 | [API tokens with an expiry date and narrower rights](0106-limited-api-tokens.md) | Accepted | A token may be limited to a role and get an expiry; it never exceeds its owner, and older releases refuse limited tokens. |
