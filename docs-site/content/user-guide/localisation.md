+++
title = "Localisation"
description = "What localisation means in Seder, its current status, and what editors can and cannot do with translations today."
weight = 6
+++

Seder's localisation model lets one record have a version in several locales, with a fallback
when a translation is missing. The design is in [Localisation architecture](@/developer-guide/localisation-architecture.md).

{% notice() %}
**Status: not usable from configuration yet.** The schema loader rejects the top-level `locales:`
section that localised types depend on, so a schema cannot currently declare a localised type.
Until this is fixed, the translation controls and the translation endpoints in the API are
not available for your content. Tracked as a known issue. Use separate record types per language
if you need more than one language now.
{% end %}

## What exists

- Translations are stored as separate values of the same record, linked by a base record ID.
- The REST API has endpoints to save, publish, unpublish and delete a translation. See [REST API: translations](@/developer-guide/rest-api.md#translations).
- GraphQL has the matching mutations, and `getLocalizedDocument` reads a translation by base ID.

These operations depend on a localised type, so they cannot be used until the configuration
blocker is resolved.

## Planning

Decide early which fields are shared across languages, such as images and identifiers, and
which are translated, such as titles and body text. Once localisation is available, the
schema will mark each field. Changing it later needs a data migration. See [Upgrading and migrations](@/getting-started/upgrading.md#data-migrations).
