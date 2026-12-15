---
name: seder-design-style
description: Apply Seder's humanist enterprise design language, design-system-first workflow, typography, colour tokens, and multi-pane admin UI standards.
---

# Seder design style

Use this guidance whenever designing, implementing, or reviewing admin UI changes
in Seder. It complements `documentation/design-system/README.md`,
`foundations.md`, `layout.md`, `components.md`, and `catalogue.md`.

## Principles (humanist enterprise, no-nonsense)

- **Calm order over decoration:** The interface is a quiet editorial workbench
  (*"A little order"*), never a marketing dashboard. Content stays primary.
- **No decorative bloat or duplicated navigation grids:** Do not add repetitive
  collection-card walls that duplicate the sidebar, nor decorative gradients or
  placeholder filler copy.
- **Plain, human British English:** Labels, role descriptions, validation
  messages, and empty states must explain clearly what will happen and how to
  recover from errors.
- **Design-system-first:** Every new reusable UI pattern (tables, metric strips,
  banners, cards, drawers, filter bars, dropzones, dialogs) must be added first
  to the shared library before being used in an application view:
  1. `crates/api/src/admin/assets/components.css` (and `components.js` when
     browser interaction is required),
  2. `crates/api/src/admin/ui.rs` (shared server-side HTML renderer),
  3. `crates/api/src/admin/catalogue/stories.rs` (live specimen in
     `/design-system`).

## Colour and themes

- **Semantic tokens only:** Never hardcode hex colours in component rules. Use
  surface tokens (`--bg`, `--surface`, `--surface-raised`, `--surface-muted`),
  text tokens (`--text-strong`, `--text`, `--muted`), border tokens (`--border`,
  `--border-strong`), and state tokens (`--accent`, `--accent-action`,
  `--accent-soft`, `--success`, `--danger`, `--info`).
- **Restrained ochre accent:** Reserve `--accent` / `--accent-action` for the
  primary action, active navigation, links, and selected states. Do not tint
  whole sections for attention.
- **First-class Light and Dark themes:** Both themes define deliberate surface
  and contrast tokens (never `filter: invert`). Target WCAG 2.2 AA contrast
  (`>= 4.5:1` for normal text, `>= 3:1` for large text and controls).
- **Never colour alone:** Pair status colour with text, a badge, or an icon.

## Typography and vertical rhythm

- **Self-hosted families (zero CDN, full Latin Extended support):**
  - `--font-display` (`DM Serif Text`, **weight 400 only**, never synthetic
    bold): page titles (`h1`), KPI values, and brand expression.
  - `--font-ui` (`DM Sans`, restrained weights `400`–`500` for headings/cards/
    badges, `600` for active labels): body copy, controls, navigation, and dense
    UI.
  - `--font-mono` (`DM Mono`): short metadata, timestamps, IDs, table column
    headers, keycaps (`.ui-kbd`), and code inputs. Longer prose and errors must
    use `DM Sans`.
- **Scale and rhythm:** Follow the breakpoint-driven **Major Third (`1.25`)**
  modular scale in `rem` and the **`1.5rem` (24px) baseline vertical rhythm**
  (`--rhythm`, `--space-1`..`--space-8`).

## Layout, panes, and separation of concerns

- **User-controlled multi-pane workspace:**
  - Primary sidebar: generous `280px` default width, collapsible and
    drag-resizable (`.pane-resizer`), persisted in `localStorage`.
  - Second-level record navigation (`.nav-pane`): dedicated full-height,
    independently scrollable, searchable, collapsible, and resizable column —
    never an indented submenu inside the sidebar.
  - Editor Publishing rail: fluid width (`clamp(290px, 26%, 360px)`),
    collapsible so the form can expand to full width.
- **Zero overflow across viewports:** Every flex/grid child uses `min-width: 0`;
  tables sit inside `.ui-table-scroll`; panels prevent bleed with safe wrapping
  or ellipsis. Verify zero horizontal page overflow (`scrollWidth <= innerWidth`)
  at `390px`, `768px`, `1024px`, and `1440px`.
- **Clean UX boundaries:**
  - Keep personal account settings (`/admin/account`) separate from team
    administration (`/admin/settings/users`).
  - Place create/manage secondary forms in slide-over drawers (`ui::drawer` /
    native `<dialog>`) rather than cramming inputs into table cells or stacking
    permanent forms below lists.
  - Use the two-column `ui::setting_section` pattern (plain-English guidance on
    the left, focused controls on the right) for settings pages.

## Implementation discipline and verification

- **Zero JS frameworks, zero CDN, zero inline `style="..."`:** Server-rendered
  Rust HTML, semantic CSS, and minimal progressive Vanilla JS. Always bump asset
  cache-busting query versions (`?v=N`) in `ui.rs` when CSS or JS changes.
- **Progressive enhancement:** `<details>` disclosures, GET filters, and core
  forms must remain usable with JavaScript disabled.
- **Accessibility and keyboard support:** Clear `:focus-visible`, keyboard
  navigation (`⌘K` / `Ctrl+K`, arrow keys in tabs/palette/resizers, `Esc` in
  dialogs), semantic HTML (`scope="col"`, `aria-current`, `aria-expanded`,
  `role="status"`), inline Lucide-style SVGs (`ui::icon`), and
  `prefers-reduced-motion: reduce`.
- **Verification:** Run `task check` and Playwright browser tests
  (`npm --prefix crates/api/frontend run test:browser`) covering both Light
  (`1440px`) and Dark (`390px`) themes before handoff.
