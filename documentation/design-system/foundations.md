# Foundations

## Colour

### Principles

Colour establishes structure and state, not decoration. Warm neutrals and a
restrained ochre accent connect the admin with the Guttenbergovitz visual
language. Large surfaces remain quiet so that editorial content stays primary.

- Use semantic tokens in components, not theme-specific hex values.
- Use `--text-strong` for primary reading and headings, `--text` for ordinary
  content and `--muted` for secondary information.
- Reserve the accent for primary actions, active navigation, links and selected
  or current states. Do not colour whole sections to make them noticeable.
- Never communicate status through colour alone. Pair it with text, an icon,
  position or another visible cue.
- Keep borders low-contrast by default; strengthen them on hover or focus only
  when that communicates interaction.
- Light and dark themes define their own surfaces and semantic values. Do not
  derive dark mode by inverting the page with a filter.

### Light theme

| Token | Value | Role |
| --- | --- | --- |
| `--bg` | `#f5f3f0` | Application background |
| `--surface` | `#faf9f7` | Cards, panels and top-level controls |
| `--surface-raised` | `#ffffff` | Inputs, rows and nested interactive surfaces |
| `--surface-muted` | `#eae8e5` | Sidebar and table headings |
| `--text` | `#5a4a3a` | Body text and standard labels |
| `--text-strong` | `#3d332b` | Headings, values and important titles |
| `--muted` | `#7d7063` | Secondary text, metadata and inactive icons |
| `--border` | `#d9d3cc` | Dividers and default component outlines |
| `--border-strong` | `#c8c0b7` | Input outlines and stronger interaction boundaries |
| `--accent` | `#b8784c` | Primary accent and selected details |
| `--accent-hover` | `#9d623c` | Accent text and inline-link hover state |
| `--accent-action` | `#9d623c` | Primary button fill |
| `--accent-action-hover` | `#855234` | Primary button hover fill |
| `--accent-soft` | `#f0e3d8` | Selected backgrounds, focus halo and icon wells |
| `--on-accent` | `#faf9f7` | Warm ivory content placed on action fills and brand marks |
| `--success` | `#6b8860` | Positive or connected state |
| `--success-soft` | `#e5ebe1` | Positive-state background |
| `--danger` | `#8b4c4a` | Errors and destructive actions |
| `--danger-soft` | `#f2e3e1` | Error surface |
| `--info` | `#5e7ea5` | Keyboard focus indicator |

### Dark theme

| Token | Value | Role |
| --- | --- | --- |
| `--bg` | `#232326` | Application background |
| `--surface` | `#28282c` | Cards, panels and top-level controls |
| `--surface-raised` | `#2d2d31` | Inputs, rows and nested interactive surfaces |
| `--surface-muted` | `#1d1d20` | Sidebar and table headings |
| `--text` | `#d4be98` | Body text and standard labels |
| `--text-strong` | `#e2cda9` | Headings, values and important titles |
| `--muted` | `#aa9c85` | Secondary text, metadata and inactive icons |
| `--border` | `#424249` | Dividers and default component outlines |
| `--border-strong` | `#55555e` | Input outlines and stronger interaction boundaries |
| `--accent` | `#d79969` | Primary accent and selected details |
| `--accent-hover` | `#e2aa80` | Accent text and inline-link hover state |
| `--accent-action` | `#d79969` | Primary button fill |
| `--accent-action-hover` | `#e2aa80` | Primary button hover fill |
| `--accent-soft` | `#44382f` | Selected backgrounds, focus halo and icon wells |
| `--on-accent` | `#3d332b` | Warm dark-brown content placed on action fills and brand marks |
| `--success` | `#89a87d` | Positive or connected state |
| `--success-soft` | `#303b2e` | Positive-state background |
| `--danger` | `#a96b69` | Errors and destructive actions |
| `--danger-soft` | `#423133` | Error surface |
| `--info` | `#7a9ec2` | Keyboard focus indicator |

`color-scheme` matches the active theme so native controls and scrollbars can
follow it. Both themes also expose `--shadow`; its current values are recorded
under [Elevation](#elevation).

### Contrast

Normal text must target WCAG 2.2 AA contrast of at least 4.5:1. Large text and
meaningful non-text indicators must target at least 3:1. Test actual foreground
and background token combinations, including muted text, accent buttons,
placeholders, disabled states and focus indicators. Primary buttons pair warm
ivory with `#9d623c` in the light theme (4.70:1) and warm dark brown with
`#d79969` in the dark theme (5.07:1). A palette's origin is not evidence of
conformance.

## Typography

### Families

| Token | Family and fallback | Use |
| --- | --- | --- |
| `--font-display` | `'DM Serif Text', Georgia, serif` | Page headings, section titles and brand expression |
| `--font-ui` | `'DM Sans', sans-serif` | Body copy, navigation, labels, controls and dense data |
| `--font-mono` | `'DM Mono', monospace` | Metadata, eyebrows, table headings, identifiers and code-like input |

DM Serif Text is used at **400 only**. Its lighter texture is intentional: do
not synthesise bold display headings. Letter spacing is slightly negative on
large headings and returns to normal at smaller sizes.

DM Sans is self-hosted as a variable font with a declared 100–900 range. Current
usage is deliberately narrow: ordinary body copy, medium navigation, semibold
record titles and 650-weight actions or labels. Avoid introducing many nearby
weights without a clear hierarchy benefit.

DM Mono provides structure rather than emphasis through size. Uppercase mono
labels use modest letter spacing and should remain short. Long prose, error
messages and form help must use DM Sans.

Latin and Latin Extended subsets are self-hosted with `font-display: swap`.
Keep Polish and other Latin Extended characters in the same visual family.
Fallbacks must remain usable while fonts load or if a font request fails.

### Body and UI scale

These sizes are stable across viewports unless a component has a documented
responsive rule. The interface should not shrink ordinary controls merely
because the screen is narrow.

| Role | Current size | Line height or treatment |
| --- | --- | --- |
| Introductory copy | 16px | Regular UI or muted prose |
| Body | 15px | 1.55 |
| Navigation and record titles | 14px | Medium or semibold as required |
| Buttons and compact links | 13px | 650 weight for actions |
| Field labels and compact metadata | 12px | 650 for labels; regular for supporting text |
| Eyebrows and table metadata | 10–11px | Mono, uppercase, letter spacing where useful |

Textareas use 1.65 line height for comfortable multiline editing. Code-like
inputs use DM Mono at 12px. Inputs and textareas must not inherit display type.

### Heading scale — Target

The agreed direction is a **breakpoint scale**, not fluid interpolation. Define
shared custom properties for the roles below and use them for global headings
and component heading overrides. The table records intended values; the current
stylesheet still uses fluid `h1` and fixed component values until this target is
implemented.

| Token | Above 1050px | Up to 1050px | Up to 800px | Up to 560px | Primary use |
| --- | ---: | ---: | ---: | ---: | --- |
| `--type-h1` | 56px | 50px | 46px | 42px | Main page heading |
| `--type-login-title` | 44px | 42px | 40px | 36px | Focused login heading |
| `--type-h2` | 29px | 28px | 27px | 25px | Major sections |
| `--type-section-title` | 26px | 25px | 24px | 23px | Form sections and publishing heading |
| `--type-card-title` | 23px | 22px | 22px | 21px | Panel and compact card headings |
| `--type-h3` | 22px | 22px | 22px | 20px | Collection cards and empty states |

Heading line heights remain approximately 1.04 for `h1`, 1.15 for `h2` and 1.2
for `h3`. Local headings should use the nearest semantic role instead of adding
new pixel values. Text sizes for controls and body copy do not participate in
this breakpoint scale.

## Spacing and whitespace

Use a **4px base rhythm**. The most common steps are:

| Proposed token | Value | Typical use |
| --- | ---: | --- |
| `--space-1` | 4px | Optical adjustments and tightly paired metadata |
| `--space-2` | 8px | Icon-to-label, label-to-control and compact gaps |
| `--space-3` | 12px | Control padding and related inline items |
| `--space-4` | 16px | Mobile gutters and ordinary component gaps |
| `--space-5` | 20px | Compact panel padding and grouped actions |
| `--space-6` | 24px | Standard card padding and section separation |
| `--space-7` | 32px | Page introductions and major group spacing |
| `--space-8` | 40px | Desktop page padding and generous separation |
| `--space-9` | 48px | Desktop content gutters |
| `--space-10` | 64px | Bottom page breathing room |

These are target semantic aliases for new work, not a requirement to rewrite
every existing optical value immediately. Existing 2–3px optical adjustments,
7px icon gaps and 9px radii are acceptable when they refine a component rather
than establish a new layout rhythm.

Whitespace is the first grouping mechanism:

- Keep labels close to their controls and titles close to their descriptions.
- Put more space between unrelated groups than within a group.
- Use a divider only when spacing alone cannot express the boundary.
- Preserve comfortable line lengths: introductory copy is generally limited to
  570–610px and dashboard headings to roughly 650px.
- Let empty areas remain empty. Do not fill them with ornamental cards or extra
  metadata.

## Shape

| Role | Current radius | Guidance |
| --- | ---: | --- |
| Small icon action | 8px | Compact controls and dense tables |
| Buttons, inputs and navigation | 9px | Standard interactive shape |
| Icon wells and small status surfaces | 9–10px | Nested elements should not look heavier than their parent |
| Nested collection items and alerts | 11px | Secondary containers |
| Cards, panels and editor surfaces | 14px | Primary content grouping |
| Login card | 17px | Singular, focused entry surface |
| Status dots | 50% | Reserved for small circular indicators |

Avoid mixing sharp and fully rounded containers arbitrarily. Seder is soft and
approachable, but not pill-shaped by default.

## Elevation

Use borders for most separation and shadows sparingly. The current theme tokens
are:

```css
:root {
  --shadow: 0 12px 32px rgba(70, 52, 38, 0.055);
}

:root[data-theme='dark'] {
  --shadow: 0 14px 38px rgba(0, 0, 0, 0.16);
}
```

Cards, panels and editor surfaces may use this subtle shadow. Nested controls
and every table row should not. Additional component-specific shadows on the
brand mark and primary button are intentionally restrained.

## Motion

Standard UI transitions are **150ms with easing**. Appropriate properties are
colour, background, border, opacity, shadow and small transforms.

- Collection cards may rise by 2px on hover.
- Pressed buttons may move down by 1px.
- Navigation chevrons may fade in on hover or selection.
- Motion must not delay editing, conceal content or be required to understand
  state.
- A future `prefers-reduced-motion` rule should remove non-essential transforms
  and transitions; until implemented, treat this as an accessibility gap rather
  than a completed feature.

## Iconography

### Construction

Icons use the Lucide visual language and are embedded as inline SVG through
`Icon` in `crates/api/src/admin/ui.rs`.

- View box: `0 0 24 24`.
- Fill: `none`.
- Stroke: `currentColor`.
- Stroke width: `1.8`.
- Line caps and joins: round.
- Default rendered size: 18 × 18 CSS pixels.
- Compact navigation, table and breadcrumb icons: 14–16px.
- Preserve the original geometry rather than redrawing similar symbols with a
  different visual weight.

The current set contains alert, arrow left/up/down, check, chevron right, edit,
eye, file, folder, layout, log out, moon, plus, save, sun and trash. Add an icon
only when it clarifies an action or object; do not use icons as general page
decoration.

### Accessibility and placement

Inline icons are `aria-hidden="true"`. Therefore the surrounding link, button
or visible text must provide the accessible name. Icon-only controls require an
explicit `aria-label`; a `title` may supplement it but is not a substitute.
Theme toggling uses both a label and a title.

Icons normally precede action labels. Directional icons communicate navigation
or reordering. Destructive icons use the danger colour on emphasis or hover and
must retain a clear accessible action name.

Use `currentColor` so hover, active, disabled and theme states remain coherent.
Do not hard-code stroke colours or load icons from a remote service. Retain the
Lucide licence alongside the assets when adding or updating icon artwork.
