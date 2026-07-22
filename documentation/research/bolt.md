# Findings: Bolt

Scope: Bolt 5 (Symfony, Doctrine ORM), verified against the source in
`custody/bolt`. Our primary conceptual reference.

## Content model

- Content types declared in `config/bolt/contenttypes.yaml`, parsed and
  defaulted by `src/Configuration/Parser/ContentTypesParser.php`. Unknown
  keys are defaulted, not rejected — our strict-fail approach differs
  deliberately.
- Fields are per-type in a `fields:` map; `group` assigns admin tabs;
  `default_status` sets the initial record status
  (`src/Entity/Content.php:200`).
- One kind of record (`Content` entity). No singletons, no bundles.

## Fields

Complete field type list, one Doctrine entity class per type
(`src/Entity/Field/*.php`):

`text`, `textarea`, `slug`, `number`, `select`, `checkbox`, `date`, `email`,
`embed`, `file`, `filelist`, `image`, `imagelist`, `markdown`, `html`,
`hidden`, `data`, `templateselect`, plus the structural three: `set`,
`collection` (the repeater), `block`.

Structural fields:

- `set` — fixed group of fields, stored as one JSON object.
- `collection` — ordered list of one field group (our `repeater`).
- `block` — ordered list of named blocks (`src/Entity/Field/BlockField.php`,
  type constant `block`). The value is stored as JSON; each entry carries its
  block name. Nesting blocks inside blocks is not supported in the admin.

## Relations

- Not a field type. Declared in a separate `relations:` section of the
  content type config; stored in a dedicated join table
  (`src/Entity/Relation.php`) with `from`/`to` content references.
- No referential protection: deleting a referenced record leaves dangling
  relation rows. Our reject-on-delete rule is a deliberate improvement.

## Taxonomies

- Declared in `taxonomies.yaml`; `behaves_like: tags | categories | grouping`
  (`src/Configuration/Parser/TaxonomyParser.php:57-97`), optional fixed
  `options`, `multiple`, `tagcloud`.
- Terms are not fieldable records — a taxonomy is a name plus slug,
  stored via a join table. Lighter than Drupal, less capable.

## Localisation

- Per-field: `localize: true` on a field, default `false`
  (`ContentTypesParser.php:337-339`), plus `default_locale`.
- Implemented via a translation table on the field entity
  (`src/Entity/Field.php`, `FieldTranslation` via a Translatable trait):
  only fields marked `localize` get translated rows; everything else is
  shared. Same model as Drupal's per-field translation, confirming that
  design choice independently.

## Versioning and workflow

- **No content revisions.** The only "version" in `src/` is a Doctrine DBAL
  platform helper (`src/Storage/FieldQueryUtils.php:34`).
- Statuses: `draft`, `published`, `held`, `timed`
  (`src/Enum/Statuses.php:12-13`); `publishedAt` set on transition to
  published (`src/Entity/Content.php:371`). No moderation, no scheduling
  beyond the manual `timed` status.

## Storage — the cautionary part

- **EAV via Doctrine**: every field value is a row in `bolt_field` with a
  discriminator column (`src/Entity/Field.php:43`), the record itself in
  `bolt_content`. Reading one record means joining/assembling dozens of
  rows; querying inside JSON values needs platform-specific casting
  (`src/Storage/FieldQueryUtils.php`).
- This is Bolt's heaviest legacy cost and the direct justification for our
  single-JSON-document storage.

## Worth taking

- The overall YAML grammar shape (already adopted).
- `localize` per field with a shared-record model (already decided; now
  verified against two implementations).
- `default_status` per content type. Cheap, useful.

## Deliberately not taking

- EAV storage.
- `behaves_like` taxonomy modes — hierarchy as an ordinary self-relation
  covers categories/grouping without special behaviour flags.
- Relations outside the field system — ours are a field type, which keeps
  validation, API and admin uniform.
