# Seder design system

**Status:** Living specification for the server-rendered administrator interface.
The current interface implements the colour, font, icon, Major Third (`1.25`)
breakpoint typography scale, `1.5rem` (24px) baseline vertical rhythm, reduced
motion, and component rules in `admin.css` and `components.css`.

## Purpose

The design system defines the shared styles and components for Seder's admin.
Use semantic tokens and server-rendered components across both themes.

## Documents

- [Foundations](foundations.md): colour, typography, design tokens, spacing,
  shape, elevation, motion and iconography.
- [Layout and responsiveness](layout.md): composition, whitespace, application
  shell, breakpoints, themes and accessibility.
- [Components](components.md): navigation, actions, content collections,
  forms, publishing, feedback and page-level patterns.
- [Component catalogue](catalogue.md): run the catalogue, inspect variants
  and update examples when a shared component changes.

## Source of truth

The specification and implementation must evolve together.

| Concern | Implementation source |
| --- | --- |
| Global tokens and visual rules | `crates/api/src/admin/assets/admin.css` |
| Theme behaviour and local collection controls | `crates/api/src/admin/assets/admin.js` |
| Shared document, navigation and inline icons | `crates/api/src/admin/ui.rs` |
| Pages and form composition | `crates/api/src/admin.rs` |
| Self-hosted fonts and licences | `crates/api/src/admin/assets/fonts/` |
| Lucide licence | `crates/api/src/admin/assets/LUCIDE-LICENSE.txt` |
| Shared layout, style and interaction primitives | `crates/api/src/admin/assets/components.css` and `components.js` |
| Catalogue structure and examples | `crates/api/src/admin/catalogue.rs` and `crates/api/src/admin/catalogue/stories.rs` |
| Catalogue navigation, controls and HTML display | `crates/api/src/admin/assets/catalogue.css` and `catalogue.js` |

The built-in theme serves the admin and its development catalogue. Its
colour palette draws from the
[Guttenbergovitz theme](https://github.com/guttenbergovitz/guttenbergovitz-theme).
Consuming applications own their public presentation under
[ADR 0057](../adr/0057-headless-content-delivery.md).
The type families are DM Serif Text, DM Sans and DM Mono. Icons are inline
Lucide-style SVGs. Fonts and icons are served locally; the admin has no runtime
CDN or front-end framework dependency.

## Using the system

When adding or changing an interface:

1. Start with existing semantic tokens and components.
2. Choose hierarchy and spacing before adding decoration.
3. Reuse the shared layout rather than creating a page-specific shell.
4. Keep text, icon and control behaviour meaningful without JavaScript unless
   the interaction genuinely requires local browser state.
5. Add a new token only when the value expresses a reusable role. A one-off
   layout measurement may remain local to its component.
6. Do not introduce raw colour values into component rules when a semantic
   token already represents the role.
7. Update this specification when an intentional visual rule changes.

Avoid creating utility-class permutations for every spacing or type value.
The stylesheet is the design-system implementation; token names should make
the intended role clearer, not merely rename every pixel value.

## Design review checklist

A visual change is ready for verification when:

- it uses semantic colour tokens and works in both themes;
- display, UI and metadata typography use the intended family and weight;
- spacing follows the rhythm and related elements are visibly grouped;
- the primary action is unambiguous and destructive actions are restrained;
- controls have hover, active, disabled and keyboard-focus behaviour where
  applicable;
- icons have consistent geometry and accessible text alternatives;
- validation preserves entered content and explains how to recover;
- layouts work at 390, 768, 1024 and 1440 CSS pixels without horizontal page
  overflow;
- browser zoom, longer labels and empty collections do not break the layout;
- the change works with local assets and no runtime CDN;
- relevant design-system documentation has been updated.

These are review requirements, not a claim that every item has already been
audited across every page. Verification evidence belongs in `STATUS.md` and the
capability assessment.
