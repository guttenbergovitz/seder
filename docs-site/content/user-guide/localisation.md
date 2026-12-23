+++
title = "Localisation"
description = "How localisation works in Seder, how to configure locales in contenttypes.yaml, and how editors manage translations."
weight = 6
+++

Seder's localisation model lets one record carry versions in several locales, with a configurable fallback chain when a translation is missing. The full architectural design is in [Localisation architecture](@/developer-guide/localisation-architecture.md).

## Configuring locales

Declare the top-level `locales:` section in `contenttypes.yaml` (or an imported schema file) with a default locale, the list of supported locales, and the fallback strategy (`default`, `chain`, or `none`). Then set `localisation:` (`shared`, `fields`, or `document`) on each content type.

## Working with translations

- **Editor workflow:** localised records show locale tabs and translation completeness indicators in the Admin editor. Each locale can be saved and published independently.
- **Storage & slugs:** translations are stored alongside the base record (`record_translations`), with per-locale slug uniqueness enforced by `slug_claims`.
- **REST & GraphQL APIs:** REST exposes `?locale=` resolution and dedicated translation endpoints (see [REST API: translations](@/developer-guide/rest-api.md#translations)); GraphQL exposes `getLocalizedDocument`, `listDocuments(locale: ...)`, and translation mutations.

## Planning

Decide early which fields are shared across languages, such as images and identifiers, and which are translated, such as titles and body text. Changing a field's localisation mode after content exists requires a data migration. See [Upgrading and migrations](@/getting-started/upgrading.md#data-migrations).
