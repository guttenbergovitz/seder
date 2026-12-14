# Component catalogue

Run `task dev` and open [the catalogue](http://127.0.0.1:3000/design-system).
For a direct server run, set `ENABLE_COMPONENT_CATALOGUE=1`. The route
uses fixture data and requires no admin session. Example actions change
only the browser state. See [ADR 0034](../adr/0034-development-component-catalogue.md).

## Inspect an example

Use the sidebar or search to select a component. The sidebar groups examples
by their role, from foundations and atoms through composed pages, with a
separate group for layout primitives. Each entry identifies whether it uses a
shared renderer, shared CSS, native HTML or an example composition.

Use the available controls to change the example's variant, state or layout.
The Full and Compact buttons change the preview width. The theme button changes
the catalogue's light or dark preference independently of the admin. Copy HTML
copies the current specimen markup. Include the relevant shared styles and
scripts when reusing an example.

The Field feedback example shows help and a validation error using the same
field renderer as the editor. The Editable collection example supports adding,
removing and reordering fixture rows with the keyboard.

## Update an example

1. Reuse an existing renderer or primitive when it fits. The
   [source map](README.md#source-of-truth) identifies the implementation files.
2. Keep the specimen in `crates/api/src/admin/catalogue/stories.rs`. Call
   the real renderer for shared controls and use fixture data. Add a control
   for each variant or state that the entry is intended to demonstrate.
3. Keep styles in shared CSS when they belong to the component. Keep
   catalogue navigation and preview controls in the catalogue assets.
   The boundary is recorded in [ADR 0035](../adr/0035-shared-admin-ui-primitives.md).
4. Open the example and the affected admin view. Check both themes,
   narrow and wide layouts, and keyboard and error states that the change
   affects. For changed catalogue controls, compare Copy HTML with the
   rendered specimen after changing a value.
