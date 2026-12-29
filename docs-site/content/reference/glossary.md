+++
title = "Glossary"
description = "The terms Seder uses, in the sense the product uses them: content model, editorial states, delivery, access and operations."
weight = 4
+++

Each entry gives the meaning in Seder. Where a term has a decision record, it is linked at the end.

## Content model

**Collection.** A record type that holds many records, declared under `collections:` in
`contenttypes.yaml`. Its fields are shared by every record of the type.

**Singleton.** A record type that holds one record, such as a site's settings. Read at
`/api/v1/singletons/{type}`.

**Taxonomy.** A controlled vocabulary of terms, declared under `taxonomies:`. Its records
are the terms. A taxonomy can be flat or hierarchical. See [Content modelling](@/developer-guide/content-modelling.md#taxonomies).

**Component.** A reusable record type that a `block` field can place. Declared under
`components:`. See [Content modelling](@/developer-guide/content-modelling.md#components).

**Field.** A typed value on a record. Seder has 23 field types. See [Field types](@/developer-guide/field-types.md).

**Collection field.** A field with `type: collection`. Its value is an ordered list of
entries that share the same sub-fields, such as repeatable page sections.

**Set field.** A field with `type: set`. Its value is one object with a fixed group of
sub-fields. Unlike a collection field, it does not repeat.

**Block field.** A field with `type: block`. Its value is an ordered list of entries, each
of which picks a variant and stores that variant's fields. See [Content modelling: blocks](@/developer-guide/content-modelling.md#blocks).

**Record label.** The name an editor sees when choosing a record, for example in a relation
field. Set by the type's `label`, otherwise the `title` or `name` value, otherwise the
record ID. [ADR 0042](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0042-record-labels-and-reference-pickers.md).

**Constant.** A value declared in the schema, returned with every record and never
editable. See [Content modelling: constants](@/developer-guide/content-modelling.md#constants).

**Slug.** A short identifier of lowercase ASCII letters, digits and hyphens. An editor can
set it, or Seder can derive it from a source field. A slug does not by itself make a URL.
[ADR 0070](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0070-slug-uniqueness-and-lookup.md).

**Media item.** A record of the built-in `media` type: an uploaded original with its title,
alt text, focal point and file facts. [ADR 0049](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0049-media-uploads-and-original-delivery.md).

## Editorial states

**Draft.** The current editable version of a record. A record with no published version is
a draft.

**Revision.** An immutable snapshot of a record, created on every save. Revisions are never
overwritten. You can restore an older revision as a new draft.

**Published.** The version the public API serves. A published record's draft is its
published revision.

**Changed.** A published record that has draft changes newer than its published revision.
[ADR 0043](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0043-system-publication-metadata.md).

**Scheduled publication.** A publish or expiry time set on a saved revision, in UTC. Seder
checks the schedule every five seconds.

**Trash.** Where a deleted record waits before it is purged. A record in the Trash is not
public and does not appear in search. [ADR 0083](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0083-soft-delete-trash-and-retention.md). See [Trash and recovery](@/user-guide/trash.md).

**Purge.** Permanent removal of a trashed record, with its revisions, translations and
media files. It cannot be undone.

**Preview.** A view of a draft through a signed, expiring token, given to your frontend
without an API credential.

## Localisation

**Locale.** The language and region a record is written in, such as `en-GB`.

**Translation.** A record's content in another locale, linked to the base record by its base
ID.

**Localisation mode.** The policy that decides how a type's values differ across locales.
See [Localisation architecture](@/developer-guide/localisation-architecture.md).

## Access

**Role.** A named set of permissions. Seder has three built-in roles, `admin`, `editor` and
`viewer`, and custom roles. See [Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

**Personal API token.** A credential created by a user, shown once, and stored as a digest.
It acts as its owner, can be limited to a role, and can expire. The form is `seder_` followed by 64 hexadecimal characters.

**Session.** A signed-in admin browser, identified by the `seder_session` cookie. Revocable.

**Single sign-on.** Sign-in through an external OpenID Connect provider. [ADR 0084](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0084-oidc-single-sign-on.md).

## Delivery

**Headless.** The content is served as data, and your application renders the pages.

**External source.** Another system, such as a PIM, whose items Seder copies into a collection.
See [External sources](@/developer-guide/external-sources.md).

**Webhook.** An outbound HTTP notification for a content event or a form submission. See
[Webhooks](@/developer-guide/webhooks.md).

**Form submission.** A record of a public form entry, kept for the inbox. It is not content and
is never returned by the content endpoints.

## Agents

**MCP.** The Model Context Protocol. Seder exposes it at `/mcp` so that agents can read the
schema and content, and, if allowed, save drafts. See [MCP agent server](@/developer-guide/mcp-agent-server.md).

**Agent access mode.** The MCP mode: `disabled`, `read_only` (the default) or `draft_write`.

## Operations

**Schema check.** The comparison Seder makes on start between the schema file and the stored
data. See [Upgrading and migrations](@/getting-started/upgrading.md).

**Data migration.** An ordered YAML file that changes stored values. See [Upgrading and migrations](@/getting-started/upgrading.md#data-migrations).

**Audit log.** A record of sign-ins, changes and publication events. Read-only.
