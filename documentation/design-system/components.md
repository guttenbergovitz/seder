# Components

This document describes visual and interaction rules for the existing admin
components. It does not replace their server-rendered markup or form contracts.
Reuse the shared layout and classes before adding page-specific variants.

The live catalogue uses the shared button, panel heading, field, validation
alert and collection renderers. In addition to the theme colours and fonts,
`--radius-control` overrides button and input rounding, `--radius-panel`
applies to panels, and `--radius-list-item` and `--gap-list` style editable
lists. A stylesheet loaded after the base styles can override these properties.

For layout, compose `.ui-box`, `.ui-container`, `.ui-stack`,
`.ui-cluster`, `.ui-grid` and `.ui-sidebar`. Apply `.u-gap-small` or
`.u-gap-large` where a layout needs a different gap. These classes use
the shared spacing and surface properties in `components.css`.

## Brand and navigation

### Brand

The brand combines a warm accent monogram with the DM Serif Text wordmark and
the short line “A little order.” It identifies the workspace without behaving
like a large marketing header.

- Link the brand to the dashboard.
- Keep the monogram at 38 × 38px on desktop and 34 × 34px on narrow screens.
- Hide optional wordmark elements at the documented mobile breakpoints rather
  than compressing navigation.

### Sidebar navigation

Navigation links pair an 18px icon with a 14px DM Sans label. Standard links
use muted text; hover raises the text and surface emphasis. The active link uses
`--accent-soft` and `--accent-hover`, with a 650 weight.

- Active state must be visually stronger than hover.
- Chevron indicators are secondary and may appear on hover or active state.
- Content type labels come from the registry and must be HTML-escaped.
- Keep sign-out in the sidebar footer, separate from content navigation.
- On narrow layouts, preserve all destinations in the horizontal navigation
  region and allow that region to scroll if needed.

Do not add badges, counts or status indicators unless they convey actionable
editorial information.

### Top bar and theme control

The top bar is intentionally quiet. Its editorial statement is secondary to the
page heading. The theme button is a bordered 38px square containing sun and moon
icons; only one icon is visible for the active theme state.

The button requires an accessible name and works without changing page content
or losing form state. Theme choice persists as described in
[Layout and responsiveness](layout.md#theme-behaviour).

## Page headers and orientation

A standard page header contains:

1. an optional back link, breadcrumbs or mono eyebrow;
2. one display heading;
3. concise supporting copy;
4. a primary or compact action group.

Back links and breadcrumbs use smaller UI text and 14px directional icons. They
should orient the editor without competing with the title.

Actions align at the bottom of the heading group on wide screens and move below
it on phones. Use one visually primary action. If every action is primary, the
hierarchy is not working.

## Buttons and icon actions

| Variant | Purpose | Treatment |
| --- | --- | --- |
| Primary | Create, save or publish | Action-token fill, warm on-accent label, subtle shadow |
| Secondary | Preview, cancel or supporting action | Surface fill and standard border |
| Danger | Delete or destructive operation | Transparent background, danger border and text |
| Small | Dense or local action | 35px minimum height and 12px label |
| Icon-only | Edit, view, reorder or remove | Compact square with an accessible name |

Standard buttons have a 42px minimum height, 9px radius, 13px label and 650
weight. Icons and labels are separated by 8px. Pressed buttons move down 1px;
this is feedback, not an essential state indicator.

Disabled controls use reduced opacity and a not-allowed cursor. A disabled add
button at a collection limit should be accompanied by enough context to make
the limit understandable. Never use disabled styling to hide an unavailable
primary workflow without explanation.

Danger styling is reserved for genuinely destructive operations. Reordering or
closing a non-destructive disclosure is not a danger action.

## Inline action forms

Use the shared inline action form (`ui::inline_form`, `.ui-inline-form`) for a
single server action on one table row, such as Restore or Delete permanently.
It posts with the session CSRF token and keeps any confirmation control on the
same line as its button. Secondary emphasis suits a reversible action such as
Restore. Use the Danger variant only for a permanent delete, and require the
confirmation checkbox before that button submits. The row wraps on narrow
screens rather than overflowing the table.

## Link buttons

Use `ui::link_button` for navigation that changes no data, such as starting
single sign-on. It renders an anchor with the same `.button` classes as
`ui::button`, so the two look identical side by side. Use a form when the
action writes something, because a link carries no CSRF token.

## Collection cards

Dashboard collection cards introduce a content type and provide a clear route
into it. They use a 14px radius, subtle border and shadow, 25px internal padding
and an accent-soft icon well.

- Keep the collection name in display type and descriptive text in DM Sans.
- Use one clear text link with an arrow for entry.
- Cards may rise 2px on hover, but the whole layout must remain stable.
- The grid fills with 260–360px cards rather than stretching every card across
  the workspace.

Do not turn collection cards into analytics tiles. Their purpose is orientation
and access to editorial content.

## Panels and record tables

Panels group a titled content set with a single outer boundary. The header uses
18px vertical and 22px horizontal padding, a compact display title and optional
mono metadata.

Record tables use fixed layout to protect the page from uncontrolled content.
Table headings are small uppercase DM Mono; record titles are DM Sans semibold.
Identifiers and dates are secondary mono metadata.

- Use 17px vertical and 22px horizontal cell padding on desktop.
- Truncate long record titles and secondary identifiers within their intended
  columns, not the entire page.
- Row hover may raise the surface, but navigation must not depend on hover.
- Use a labelled icon button to edit a record. Preview is available from the editor.
- Hide optional columns only at the mobile breakpoint; preserve the record
  title and available actions.
- Shared `.ui-table` data tables (users, roles, revisions, Forms Inbox, audit
  log, and documentation reference tables) hydrate `data-label` from `thead th`
  and stack into labelled cards below `720px` via `.ui-table--stacked`, falling
  back to `.ui-table-scroll` horizontal scroll when JavaScript is disabled.

Dates should remain understandable and include the UTC marker where rendered.
Do not use colour to substitute for a publication status label.

## Empty states

An empty state belongs inside its collection panel. It contains a small icon
well, an `h3`, concise explanatory copy and an action when creating content is
the expected next step.

Use generous vertical padding, currently 58px, but avoid an oversized marketing
illustration. Explain what will appear and how to begin. An empty collection is
not an error and must not use danger styling.

## Forms

### Field anatomy

The standard field order is:

1. visible label;
2. required marker where applicable;
3. input, textarea or select;
4. supporting or validation content when available.

Labels are 12px DM Sans at 650 weight and sit 8px above the control. Standard
controls have a 45px minimum height, 9px radius, strong border and raised
surface. Input text is 14px and uses the strong text token.

Required markers use the danger token and remain associated with the label. A
field wrapper links the label to the control by ID. Grouped inputs use a
fieldset and legend. Links between controls and their help or error text
follow the item when it is added or reordered.

### Focus and input types

Keyboard focus uses an accent border and a 3px accent-soft halo. General links
and buttons retain the global info-coloured `:focus-visible` outline. These two
patterns must remain visible in both themes.

- Textareas have a 128px minimum height and vertical resizing.
- Code-like values use DM Mono and preserve their input semantics.
- Checkboxes use the accent as native `accent-color`, with labels aligned to the
  control.
- Boolean and collection markup must remain understandable when browser
  JavaScript is unavailable, even if enhanced controls become limited.

### Form sections and completion

Separate major field groups with whitespace and a top divider. Form section
titles use display type but remain subordinate to the page heading.

Completion actions align right on wide screens and are separated from fields by
a divider. The principal completion action is primary; preview and other
supporting actions are secondary. Preserve values after server-side validation
failures.

## Repeatable collection fields

Collection fields use a semantic `fieldset` and `legend`. Each item is a nested
raised surface with an 11px radius, 19px padding and a labelled item header.

- The item title uses compact mono text and its ordinal position.
- Move up, move down and remove controls remain together.
- Reordering changes item order and must produce correctly reindexed form names
  on submit.
- Add appends a new item from the local template until the configured limit.
- Remove deletes only the selected item.
- Controls must have accessible names that identify their action.
- Disabled add state reflects the configured item limit.

Nested collection items should be quieter than the main form card. Avoid adding
another heavy shadow for every item. Validation must retain the submitted order
and identify indexed nested fields clearly.

The typed block editor uses the same item shell and controls. A labelled
variant select chooses a local template for the next entry. The entry
header includes the variant alongside the position. The catalogue shows
the same block editor with populated and empty fixtures.

The ordered reference editor also uses the shared item shell. Each row has a
record ID field with native suggestions. A matching suggestion supplies a
label below the input. When an ordered editor is inside a collection item
or block, the form renumbers its rows before renumbering the parent rows.

## Publishing rail

Use the shared box, stack, badge, buttons, disclosure and dialog to
compose the Publishing panel. Keep the saved status visible when unsaved
edits or a pending write are announced below it. Use one Save draft action
and give Publish now or Publish changes primary emphasis when available.
Place Discard changes and Unpublish inside Manage publication. Confirm
their effects in a dialog before submitting the action.

On desktop the panel is sticky beside the fields. At 800px and below it
stacks after the form. The page header links to it on narrow screens.
The editor header offers one secondary Preview action. Use the shared
dialog for the formatted API response and link to the rendered draft page
from the dialog.

## Alerts and validation

Validation alerts use the danger border and danger-soft surface. The title is
14px DM Sans bold rather than a large display heading; the message list is 13px
and remains readable.

- Place the alert before the affected editing content.
- Summarise what needs attention and preserve entered values.
- Use an alert icon as supporting decoration; it remains hidden from assistive
  technology because the text supplies the meaning.
- Keep messages specific and actionable.
- Do not use an error alert for neutral empty states or ordinary status.

Place field-specific messages beneath the affected control or fieldset.
Use `aria-invalid` on the control or group and link the messages and any help
with `aria-describedby`, listing the error first. The inline error surface
uses `--danger-soft`, the border uses `--danger`, and the message uses
`--text-strong`. The form summary remains visible for general errors and for
finding errors in other parts of the form.

## Login

Login is a focused card rather than the full application shell. Its display
heading uses the login-specific type step, and the sign-in button spans the card
width.

The username and password fields use the standard field anatomy. Login errors
are compact and explicit; they must not reveal whether an individual account
exists. The theme control remains available before authentication.

Keep the footer quiet and short. Do not add registration, password recovery or
other actions until the corresponding server workflow exists.

## Future component additions

Before introducing a component, confirm that an existing pattern cannot express
the hierarchy. New work should document:

- purpose and editorial use case;
- anatomy and semantic HTML;
- token dependencies;
- default, hover, focus, active, disabled and error states as relevant;
- light and dark appearance;
- narrow and wide layout behaviour;
- keyboard and screen-reader naming;
- empty, long-content and failure behaviour.

A visually isolated component that bypasses tokens or the shared layout is not
part of the design system.
