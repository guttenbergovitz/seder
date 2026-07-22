# Findings: Drupal

Scope: Drupal 8–11 entity and field system, as the reference for a
code-friendly but complete content architecture.

## Content model

- Everything is an **entity**. Entity types divide into *content entities*
  (nodes, taxonomy terms, users, media, custom entities) and *config
  entities* (node types, vocabularies, field definitions themselves).
- **Bundles** are named variants of an entity type: a node type ("Article")
  is a bundle of the node entity; a vocabulary is a bundle of the taxonomy
  term entity. Fields attach to bundles, not to entity types.
- **Custom entity types** can be declared entirely in code (annotations or
  attributes), with fields, revisions and translations generated from the
  declaration. This is the closest existing analogue to our YAML registry:
  declaration in, storage and API out.
- Taxonomy is not special: a vocabulary is just a bundle of a fieldable
  entity type, which is why terms can carry images, descriptions and
  references. Hierarchy is a self-referencing parent field.

## Fields

- Fields are **typed, multi-value or single-value, and attached per bundle**,
  with three separate configurations: storage (per entity type), field
  instance (per bundle), widget (form) and formatter (display). The
  widget/formatter split is powerful but is presentation machinery a headless
  system does not need.
- Entity reference is a field type; targets may be any entity type. No
  referential protection by default — deleted targets leave dangling
  references unless a module intervenes.

## Localisation

- **Content translation is per-field.** Each field on a bundle is marked
  translatable or not; a node has one ID across languages with per-language
  field values and a language-neutral fallback. Non-translatable fields
  (e.g. a photo) are shared across translations.
- This is the strongest localisation design among the systems reviewed:
  one record identity, partial translation, explicit fallback.

## Versioning and workflow

- Entities are **revisionable**: every save can create a revision; revisions
  are first-class, diffable and revertible. Drafts are forward revisions of a
  published default revision.
- **Content moderation** adds arbitrary workflows (states and transitions,
  e.g. draft → review → published) on top of revisions, per bundle.
- Cost: the storage schema (data + revision tables per entity and field) is
  the main source of Drupal's legendary complexity.

## Worth taking

- Entity/bundle split: one record engine, many type families (content types,
  taxonomy terms, future custom types) sharing fields, revisions and
  translation. Our `content_types` and `taxonomies` are two bundles of one
  concept.
- Per-field translatability with fallback.
- Revisions as first-class, with drafts as unpublished revisions.
- Hierarchical taxonomy as an ordinary self-relation, not a special case.

## Deliberately not taking

- Config entities and the config sync system — YAML already covers our case.
- Widget/formatter/view-mode layer — presentation machinery, meaningless in
  headless.
- Per-field database tables — we store JSON documents; Drupal shows where
  the relational-per-field road leads.
