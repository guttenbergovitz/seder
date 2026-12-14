# Headless feature parity with Bolt CMS 5.2

**Assessed:** 2026-12-14. Seder 0.14.1 source at `1fa7ca7` with the
current admin component changes. Bolt 5.2 is the comparison baseline used in
the [earlier Bolt study](bolt-5.2.md). Drupal is the reference for fieldable
vocabularies. [ADR 0057](../adr/0057-headless-content-delivery.md) puts public
presentation in consuming applications, so Bolt's Twig themes and public
routing are outside the parity target.

| Area | Bolt CMS 5.2 | Seder today |
| --- | --- | --- |
| Content model and editing | YAML content types and generated editor forms. Bolt can also edit the YAML from its backend. [Content types](https://docs.boltcms.io/5.2/contenttypes/intro) | Comparable file-defined types and generated forms, with field tabs, help, read-only and hidden fields, repeating groups and typed blocks. Schema stays in YAML and changes are checked against saved content before start. [YAML reference](../reference/contenttypes-yaml.md), [status](../../STATUS.md) |
| Field coverage and reusable content | Rich text and several specialised field types and widgets, including record-sourced select choices. [Field index](https://docs.boltcms.io/5.2/fields), [select](https://docs.boltcms.io/5.2/fields/select) | Text and publishing scalars, structured rich text, tables, media, ordered static choices, and reusable component records. Record-sourced choices, general integration data/constants and Markdown remain open. [Status](../../STATUS.md), [roadmap](../ROADMAP.md) |
| Media | Fields for individual files and images and their lists. [Image list](https://docs.boltcms.io/5.2/fields/imagelist), [file list](https://docs.boltcms.io/5.2/fields/filelist) | Media library, ordered references, alternative text, focal points, named variants, and images in structured rich text. [GraphQL media](../reference/graphql-api.md#media), [status](../../STATUS.md) |
| Drafts and publication | Documented record editing and publication. Timed publication runs through a subscriber. [Editing](https://docs.boltcms.io/5.2/manual/edit-content), [subscriber source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Event/Subscriber/TimedPublishSubscriber.php#L36-L69) | Draft and published snapshots, scheduled publication and expiry, unpublish and discard changes are implemented. The admin can inspect the saved draft as JSON. A full history and restore UI is planned, as is a preview rendered by the consumer. [Admin architecture](../architecture/05-admin.md), [roadmap](../ROADMAP.md) |
| Relationships and classification | Content types have separate relationships and configured tags, categories or groupings. [Relationships](https://docs.boltcms.io/5.2/contenttypes/relationships), [taxonomies](https://docs.boltcms.io/5.2/contenttypes/taxonomies) | Typed single and ordered multiple references, record pickers and deletion protection. Fieldable taxonomy records work through GraphQL and can appear in the relation picker. Dedicated term management, hierarchy and inverse classification queries are missing. See the runtime findings below. [Status](../../STATUS.md) |
| Queries and content delivery | Template queries support filtering, sorting, limits and pagination. [Fetching content](https://docs.boltcms.io/5.2/templating/content-fetching) | Public GraphQL reads and authenticated writes. List queries support equality filters, sorting and offset pagination. Filtering and sorting operate on a bounded in-memory scan, and the locale filter currently runs after pagination. Typed queries and REST are tracked as `seder-aze.5` and `seder-aze.31`. [GraphQL contract](../reference/graphql-api.md#query) |
| Localisation | Configured locales and translatable content types and fields. [Localisation](https://docs.boltcms.io/5.2/localization), [common field options](https://docs.boltcms.io/5.2/fields/common) | GraphQL accepts locale metadata and can select a locale. An editorial workflow for translated fields, locale editions and fallback remains planned. [GraphQL contract](../reference/graphql-api.md#query), [roadmap](../ROADMAP.md) |
| Settings and access | Configuration menu gives access to YAML editing and user management. Roles and content permissions are documented. Environment-specific settings can remain in deployment files. [Setup](https://docs.boltcms.io/5.2/configuration/introduction), [backend menu source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Menu/BackendMenuBuilder.php#L143-L205), [users](https://docs.boltcms.io/5.2/manual/users), [permissions](https://docs.boltcms.io/5.2/configuration/permissions) | The dashboard links to collections, reusable components and the media library. Deployment and schema configuration come from the environment, YAML and media preset files. The single configured admin and the write bearer token are documented. There is no global Settings form, backend configuration editor or user and role management. [Configuration](../reference/configuration.md), [authentication](../reference/api-authentication.md) |

## Vocabularies and settings in Seder

Drupal gives each vocabulary a term schema. Terms can carry fields such as
an image and can be organised under parent terms. Content references terms
through fields, with either curated choices or inline tagging. Bolt's
taxonomy is a classification mechanism with behaviours for tags, categories
and grouping. Its fixed categories and groupings come from configured
options. The Bolt taxonomy entity has a fixed name, slug and sort order.
For record-valued descriptions or images, Bolt content types are a closer
comparison. [Drupal taxonomy guide](https://www.drupal.org/docs/user_guide/en/structure-taxonomy.html),
[Bolt taxonomies](https://docs.boltcms.io/5.2/contenttypes/taxonomies),
[Bolt taxonomy entity](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Entity/Taxonomy.php#L16-L61),
[Bolt content types](https://docs.boltcms.io/5.2/contenttypes/intro)

Seder's [ADR 0007](../adr/0007-unified-record-engine.md) calls for fieldable
taxonomy records, hierarchy and dedicated assignments, alongside true
single-record types. The registry already accepts `taxonomies` and
`singletons` using ordinary field definitions. The generic GraphQL write
and read paths use those definitions. The admin's record-editor entry
points currently admit collections and reusable components. The relation
picker can search records of a configured taxonomy because it uses the
shared record service. The content type's `taxonomies:` list does not by
itself provide assignment controls or a reverse lookup. Use an explicit
`relation` field for the assignment that works today.
[Registry](../../crates/schema/src/lib.rs),
[GraphQL](../../crates/api/src/graphql.rs),
[admin routes and type lookup](../../crates/api/src/admin.rs)

### Runtime check

Built with `cargo build --locked -p api` and ran the binary on loopback with
an isolated in-memory SQLite database, media directory and temporary YAML
fixture. The fixture declared a `topics` taxonomy with `name` and
`description`, an `articles` collection with a typed `topic` relation and a
`site_settings` singleton. Observed results:

- GraphQL created and listed a published topic with its description and
  accepted its ID in the article's ordinary `topic` relation.
- Signed-in `GET /admin/topics/options?q=Botany` returned the matching term.
  The topic list and new-term form returned 404.
- Signed-in `GET /admin/settings` and `GET /admin/site_settings` returned 404.
  GraphQL accepted two distinct records of the `site_settings` type, so the
  singleton name currently describes a declaration without cardinality
  enforcement.

## Next increment

`seder-aze.6.5` adds a vocabulary section to the admin and reuses the record
editor so an editor can create, edit, publish and select a term with custom
fields. This can be exercised through the existing relation picker and
GraphQL. Implementing hierarchy, assignment semantics and inverse queries
remains in `seder-aze.6`; the latter depends on the shared query work.

Bolt 5.2 also documents a singleton ContentType for site-wide content such
as social links and contact details. This updates the historical Bolt
comparison in ADR 0007. [Bolt singleton content types](https://docs.boltcms.io/5.2/contenttypes/intro#singleton-contenttypes)

Site-wide values owned by editors, such as a contact address or site name,
fit a real singleton with one-record enforcement and an admin editor. Server
configuration such as connection strings and credentials has a separate
deployment lifecycle. A Settings screen should identify which kind of
values it exposes before it enables editing.
