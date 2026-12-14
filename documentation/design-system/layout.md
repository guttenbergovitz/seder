# Layout and responsiveness

## Composition principles

The admin uses an editorial workspace rather than a dashboard of competing
widgets. Each page should answer three questions in order: where am I, what can
I do here, and what needs my attention?

1. **Establish one primary heading.** The page title and introductory text set
   context. Avoid multiple equally prominent display headings.
2. **Expose the primary action.** Place creation and save actions near the page
   heading or form completion point. Secondary actions remain visually quieter.
3. **Group by editorial task.** Content fields belong together; publishing and
   lifecycle actions form a separate supporting group.
4. **Align before decorating.** Shared edges, consistent gutters and spacing
   create most of the structure. Borders and shadows support that structure.
5. **Keep content readable.** Constrain prose measures, truncate only dense
   list metadata and never truncate validation guidance.

Use asymmetry deliberately: a fixed navigation rail supports a flexible working
area, and the editor's main column carries more weight than its publishing rail.
Cards should not be used solely to make every section look important.

## Application shell

### Desktop

The shell is a two-column grid:

- a **248px sticky sidebar** with full viewport height;
- a flexible workspace using `minmax(0, 1fr)` to prevent intrinsic content from
  forcing horizontal overflow.

The sidebar uses the muted surface and a right border. Its brand sits above
navigation; session and workspace actions remain at the bottom. Navigation is
registry-driven. Content, components, vocabularies, library and settings use
collapsible groups. Settings contains the schema editor and configured
singletons. The current item's group opens on navigation, and other groups
restore their last open or closed state in browser storage. Native disclosure
controls remain usable by keyboard and without JavaScript. Selecting a content
type opens a second navigation layer containing its draft records; selecting a
record opens the full editor workspace. The record layer is restored for the
current editor record and highlights it, while the back control returns to the
type list. The selected type is kept in the current browser tab so browser
history can restore the same layer when returning to the workspace.

The top bar is 76px high with 44px horizontal padding. It contains a quiet
editorial statement and the theme control. It is not a second navigation menu.

The main content area has a maximum width of 1400px, is centred and uses
`42px 48px 64px` padding. Page headers align their title group and actions at
the baseline. The usual gap between heading and action groups is 28px, followed
by 34px before the main content.

### Editor composition

The record editor uses a flexible content column and a **275px publishing
column**, separated by 22px. The publishing card is sticky on wide screens
when it is the only item in the rail. Fields configured for the sidebar are
shown in a Details section below it, and the rail then scrolls with the page.
Use the shared tabs component for named groups in the main column. Keep one
record form across the main column and the rail.

Form sections use vertical spacing and a divider. Fields use full-width controls
and a clear label-to-input relationship. Do not split simple text fields into
multiple dashboard-like columns merely to use available width.

### Login composition

Login is a focused, centred card with a maximum width of 430px. A subtle radial
accent provides atmosphere without adding imagery. The theme control remains
available in the upper-right corner. On small screens the card shrinks to the
available width and retains comfortable internal padding.

## Whitespace model

Use the [4px spacing rhythm](foundations.md#spacing-and-whitespace) with three
levels of separation:

- **Local:** icon to text, label to input, title to supporting metadata.
- **Component:** card padding, table cell padding, action groups and collection
  item internals.
- **Page:** heading to content, major sections, editor columns and outer gutters.

The space between groups must be greater than the space within them. For
example, a label sits 8px above its input while fields sit approximately 21px
apart. A form section has substantially more top separation than its fields.

Prefer vertical rhythm over nested containers. A new panel is justified when
it changes the task or interaction boundary, not when two elements merely need
space between them.

## Responsive breakpoints

On narrow screens the navigation itself is a disclosure above the workspace.
The group disclosures remain available inside it.

The existing layout uses max-width breakpoints at **1050px**, **800px** and
**560px**. These are content-driven layout transitions, not device categories.

### Up to 1050px

- Sidebar reduces to 215px.
- Sidebar horizontal padding reduces to 14px.
- Main and top-bar horizontal padding reduce to 30px.
- Publishing column reduces to 240px.
- Heading sizes move to the corresponding step in the target type scale.

This tier preserves the two-column workspace while reducing optional space.

### Up to 800px

- The shell becomes a single column.
- The sidebar becomes a static horizontal navigation region.
- Brand, navigation and session controls fit into a compact grid.
- Secondary brand copy, navigation labels, workspace note and chevrons disappear.
- Navigation may scroll horizontally within its own region; the page itself must
  not overflow horizontally.
- Top-bar height becomes 62px and main content uses 22px gutters.
- Editor and publishing cards stack; the publishing card is no longer sticky.

Navigation simplification must not remove access to content types or sign-out.
The mobile brand remains available in the top bar.

### Up to 560px

- Outer page gutters reduce to 16px.
- Header actions stack below the heading and available buttons share width.
- Form cards use 17px horizontal padding.
- The brand wordmark and optional table columns disappear.
- Record metadata is constrained and action controls remain reachable.
- Collection grids become one column.
- Login padding reduces without reducing form control usability.
- Heading sizes use their mobile step; ordinary UI text remains stable.

Do not remove primary actions or validation information to make a page fit.
Prefer stacking, wrapping, truncation of secondary identifiers and local
scrolling regions.

## Content resilience

Layouts must accommodate:

- collection names and record titles longer than the design examples;
- an empty registry and empty content collections;
- many repeatable collection items;
- validation messages containing multiple errors;
- browser text zoom and user font fallback;
- both short and tall viewports;
- mobile safe minimum width of 320px.

Use `minmax(0, 1fr)`, `min-width: 0`, wrapping and intentional ellipsis where
appropriate. Never solve overflow by globally hiding horizontal content.

## Theme behaviour

The active theme is stored on the root element as `data-theme`. An explicit
choice is saved in `localStorage` under `seder-theme`; otherwise the interface
follows `prefers-color-scheme`. A small head script applies the saved or system
choice before the stylesheet renders the page, limiting a theme flash.

Changing the operating-system preference updates the interface only when the
user has not made an explicit choice. Storage failures fall back safely and do
not prevent editing.

Every new component must be reviewed in both themes. Check surfaces, text,
borders, icon wells, focus, validation, disabled states and shadows rather than
only the page background.

## Accessibility

### Semantics and keyboard use

- Keep one `main` region and a labelled administration navigation landmark.
- Use real links for navigation and buttons for actions.
- Retain explicit form labels and the semantic collection `fieldset`/`legend`.
- Provide visible focus with the info token, a 3px outline and a 3px offset.
- Do not remove focus outlines without an equally visible replacement.
- Ensure icon-only controls have accessible names.
- Keep add, remove and reorder controls keyboard-operable; pointer-only drag
  interactions are not a substitute.

### Reading and feedback

- Maintain meaningful heading order even when visual sizes vary.
- Do not rely on colour, icon shape or hover alone to communicate status.
- Preserve submitted values after validation errors.
- Place errors near the editing task and explain corrective action in text.
- Keep touch targets comfortable; the current 35px compact icon controls are a
  density compromise and should be reassessed against WCAG 2.2 target-size
  requirements when expanding the mobile UI.
- Test contrast against the actual token pairs; no comprehensive contrast or
  assistive-technology certification is implied by this specification.

## Verification viewports

Use at least 390 × 844, 768 × 1024, 1024 × 768 and 1440 × 1000 CSS pixels for
visual checks. Exercise login, dashboard, a populated record list, a validation
state and the record editor. Verify both themes, keyboard focus, saved theme
persistence and the absence of page-level horizontal overflow.
