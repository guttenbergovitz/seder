# Findings: Grav

Scope: Grav core, verified against `custody/grav`. Relevant as the flat-file
reference and for its object framework.

## Content model — two of them

- **Pages**: the primary content kind. A page is a directory; its content is
  a Markdown file with YAML frontmatter; the page type is chosen by the
  template filename, whose **blueprint** defines the editable fields.
- **Flex Objects** (`system/src/Grav/Framework/Flex/`): a generic
  record framework — `FlexDirectory` (a type), `FlexObject` (a record),
  `FlexCollection`, pluggable `Storage/` backends (file, folder, database
  via simple storage). Types are declared in blueprints of type
  `flex-objects` (`system/blueprints/flex/accounts.yaml:3`). Used in core
  for user accounts; the intended answer to "custom entity types".

## Blueprints

- YAML form/schema definitions under `system/blueprints/` (pages, config,
  flex, user). Fields are primarily *form* fields (Grav's Form plugin
  heritage), so presentation options and data options are interleaved —
  a consequence of not being headless.
- Structural fields exist as form field types (`list` for repeatable groups)
  rather than as data-model concepts.

## Localisation and versioning

- Multi-language via per-language file variants (`page.en.md`, `page.pl.md`)
  with fallback to the default language. Per-record copies, like Wagtail's
  translated-copies model, minus the linking metadata.
- **No versioning in core.** Left to plugins (e.g. git-based workflows).
  For a flat-file system this is a coherent position — the filesystem and
  git are the history — but it does not transfer to a database-backed CMS.

## Worth taking

- Flex directory + pluggable storage backend is conceptually our
  `schema` + `storage` split: type definitions on one side, a storage
  driver interface on the other.
- Nothing else of first order. Grav's strengths (flat-file, page tree,
  Twig theming) belong to the rendered-site world we explicitly left.

## Deliberately not taking

- Blueprints as form definitions — our YAML defines data; admin
  presentation is derived, not declared.
- Two parallel content kinds (pages vs flex). One record engine, as
  concluded from Drupal/Directus.
- Filesystem-as-database.
