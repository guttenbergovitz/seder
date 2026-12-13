# Seder design system

**Status:** Living specification for the server-rendered administrator interface.
The current interface implements the colour, font, icon and component rules.
The breakpoint typography scale marked **Target** is an agreed design direction
and is not yet fully applied in `admin.css`.

## Purpose

Seder's admin is a quiet working environment for thoughtful content. The design
system exists to keep it coherent as content types, editing tools and workflows
grow. It is not a generic component gallery or a separate front-end product.

The system optimises for:

- **Editorial clarity.** Content and primary actions dominate; decoration does
  not compete with them.
- **Humanist expression.** Light serif headings give the interface character,
  while sans-serif controls remain direct and legible.
- **Calm density.** Information is grouped through spacing and alignment before
  borders, shadows or additional panels are introduced.
- **Durable implementation.** Semantic tokens, server-rendered HTML and small
  browser enhancements are preferred over one-off styles and client-side
  framework state.
- **Theme parity.** Light and dark themes are complete versions of the same
  interface, not a colour inversion or an afterthought.
- **Accessible progress.** New work must preserve keyboard operation, visible
  focus, semantic HTML, readable contrast and useful responsive behaviour.

## Documents

- [Foundations](foundations.md): colour, typography, design tokens, spacing,
  shape, elevation, motion and iconography.
- [Layout and responsiveness](layout.md): composition, whitespace, application
  shell, breakpoints, themes and accessibility.
- [Components](components.md): navigation, actions, content collections,
  forms, publishing, feedback and page-level patterns.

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

The colour direction comes from the
[Guttenbergovitz theme](https://github.com/guttenbergovitz/guttenbergovitz-theme).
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
