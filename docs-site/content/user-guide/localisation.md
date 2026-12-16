+++
title = "Localisation and translations"
description = "Translate records across configured languages, monitor completeness, and publish per locale."
weight = 4
+++

When your workspace has `locales` configured in `contenttypes.yaml`, localised content types display a **Locale switcher** at the top of the editor.

## Translation states

Each locale tab shows its translation completeness and publication state:

- **Translated:** this field has an explicit value saved for the active locale.
- **Inherited from `<locale>`:** no value is saved yet; readers fall back to the parent locale in the fallback chain.
- **Untranslated:** the field has no value in either the active locale or its fallback chain.
- **Shared (`<default>`):** the field is marked non-localised (`localized: false`) and is edited on the default locale only.

## Independent publication

Each locale has its own publication lifecycle. You can publish the English edition immediately while keeping the Polish or German translation in **Draft** until review is complete.
