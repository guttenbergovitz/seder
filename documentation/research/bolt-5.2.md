# Bolt CMS 5.2 reference research

**Purpose:** Record observed Bolt 5 behaviour that informs the Seder product
mandate. This is comparative research, not a compatibility specification.

## Scope and evidence

The primary implementation inspected was Bolt Core 5.2.0 at commit
[`17d1ee1eba52d39b88010bbd728c1c4b8c910782`](https://github.com/bolt/core/tree/17d1ee1eba52d39b88010bbd728c1c4b8c910782).
The 5.2 documentation and relevant parser, query, controller, template
selection, preview, timed publishing and extension source were compared. Bolt
3.7 documentation was consulted for historical evolution. The project
skeleton and archived `bolt/bolt` repository were also inspected.

Bolt 5.2 describes observed product behaviour. It does not by itself prove
which decisions were made during Bob den Otter's maintainership. Historical
attribution should remain limited to sourced facts.

## Observed Bolt 5 behaviour

| Area | Observed behaviour | Primary sources |
| --- | --- | --- |
| Content model | Content types declare fields, taxonomies, relations, routes and templates; parser resolves configuration into runtime definitions. | [Content types](https://docs.boltcms.io/5.2/contenttypes/intro), [parser source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Configuration/Parser/ContentTypesParser.php#L145-L225) |
| Fields and forms | Field types carry their own configuration and are presented through generated backend editing forms. | [Field types](https://docs.boltcms.io/5.2/manual/fieldtypes), [backend editing](https://docs.boltcms.io/5.2/manual/edit-content) |
| Taxonomies | Taxonomy definitions provide classification choices and can be associated with content types. | [Taxonomies](https://docs.boltcms.io/5.2/contenttypes/taxonomies), [parser source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Configuration/Parser/TaxonomyParser.php#L20-L76) |
| Relations | Content can reference other records; this is distinct from taxonomy classification. | [Relationships](https://docs.boltcms.io/contenttypes/relationships) |
| Querying | Template-facing queries support filtering, ordering, limits and pagination. Frontend query scope defaults to published content. | [Content fetching](https://docs.boltcms.io/5.2/templating/content-fetching), [query scope source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Storage/FrontendQueryScope.php#L40-L82), [query source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Storage/Query.php#L47-L86) |
| Twig integration | Templates use Twig tags, output expressions, filters, functions, includes and inheritance blocks. | [Template guide](https://docs.boltcms.io/5.2/templating/building-templates) |
| Templates and routing | Template selection can be explicit or inferred by content type and request context. Routing connects URLs to content and its rendering template. | [Templates](https://docs.boltcms.io/5.2/templating/building-templates), [routing](https://docs.boltcms.io/5.2/routing), [chooser source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/TemplateChooser.php#L48-L121), [detail controller](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Controller/Frontend/DetailController.php#L27-L66) |
| Editorial lifecycle | Backend editing validates and saves records under backend permission and CSRF controls. The lifecycle includes draft, published, held and timed states. Preview has a separate controller path; timed publication is handled by a subscriber. | [Editing](https://docs.boltcms.io/5.2/manual/edit-content), [editor source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Controller/Backend/ContentEditController.php#L110-L225), [preview source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Controller/Frontend/PreviewController.php#L20-L55), [timed publish source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Event/Subscriber/TimedPublishSubscriber.php#L36-L69) |
| Localisation | Locales and translated content are first-class documented concepts. Exact persistence and fallback details must be checked against the selected workflow before adopting them. | [Localisation](https://docs.boltcms.io/5.2/localization), [locales](https://docs.boltcms.io/5.2/localization/locales) |
| Extensibility | Composer extensions can register services and participate through routes, listeners and template namespaces. This is more extensive than Seder's proposed initial configuration-and-theme focus. | [Extensions](https://docs.boltcms.io/5.2/extensions/extension), [project extensions](https://docs.boltcms.io/5.2/extensions/project), [registry source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Extension/ExtensionRegistry.php#L28-L50) |
| Project setup | The project skeleton uses Composer, supports SQLite as a default database, and includes frontend and backend entry points. | [Bolt project](https://github.com/bolt/project) |

Bolt 3.7 documentation shows an earlier model with configured content types,
field types, taxonomies, relations and URL-to-content routing. See [field
types](https://docs.boltcms.io/3.7/manual/fieldtypes), [relationships](https://docs.boltcms.io/3.7/contenttypes/relationships),
[taxonomies](https://docs.boltcms.io/3.7/contenttypes/taxonomies) and
[routing](https://docs.boltcms.io/3.7/configuration/routing). This supports
continuity of the declarative content approach, not source compatibility.

The legacy [`bolt/bolt` repository](https://github.com/bolt/bolt) is the
archived Bolt 3 PHP application and explicitly points new projects to Bolt 5.
It is useful historical material, not the Bolt 5 implementation contract.
The [`bolt/project` skeleton](https://github.com/bolt/project) is a separate
starter project.

## Inferred design principles

These are interpretations of observed behaviour, not claims about Bolt's
internal design goals:

- A content type is useful because one definition informs editing, validation,
  querying and rendering.
- Editor forms should expose content concepts and field guidance, not storage
  mechanics.
- Public visibility and privileged preview require distinct, explicit rules.
- Content queries are part of the template authoring experience.
- A usable starter project reduces the gap between installing a CMS and
  publishing a site.

## Seder-specific recommendations

- Make Seder's typed registry the validated source for forms, queries,
  navigation and API metadata.
- Keep business rules in shared application services so GraphQL, admin and
  templates do not drift.
- Use a small, explicit initial field set and add more field kinds only with
  their parsing, validation, persistence, query and editorial contracts.
- Keep schema changes non-destructive and provide a dry-run plan for changes
  that need data validation or migration.
- Treat draft preview as an authorised path and public reads as published-only
  by default.
- Resolve template data before synchronous template evaluation; do not make
  blocking database calls from template callbacks on async runtime workers.
- Keep configuration and themes ahead of a general plugin runtime.

## Rendering-engine note

MiniJinja is a Seder candidate, not an adopted dependency. Its current
[`Environment::new`](https://docs.rs/minijinja/latest/minijinja/struct.Environment.html)
documentation describes a default environment with auto-escape selection by
template file extension; the registered
[`add_function`](https://docs.rs/minijinja/latest/minijinja/struct.Environment.html#method.add_function)
API takes a synchronous callback. This supports evaluating data access before
rendering and passing an explicit context to template evaluation. It does not
settle the safe handling of trusted rich text, template permissions, version
selection or dependency budget. Those remain Seder design work.

These recommendations are proposals for Seder, not features verified in the
current implementation. See [the capability assessment](../product/assessment.md)
and [ADR 0024](../adr/0024-application-services-and-rendering.md).
