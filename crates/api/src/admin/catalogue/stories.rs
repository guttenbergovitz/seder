use super::{Control, Story};
use crate::admin::{
    relation_datalist_id, render_block_editor, render_collection_editor, render_editor_field,
    render_publish_panel,
    ui::{
        badge, button, data_table, icon, icon_action, identity, inline_form, json_tree,
        link_button, media_card, notice, panel_start, secret_banner, setting_section, stat_grid,
        validation_alert, BadgeTone, ButtonVariant, Icon,
    },
    EditorField,
};
use schema::{BlockVariant, BlockVariants, Field, FieldMap, FieldOptions};
use serde_json::{json, Value};
use std::fmt::Write as _;

const DISABLED: Control = Control::new("Disabled", "disabled", &[]);
const CHECKED: Control = Control::new("Checked", "checked", &[]);
const REQUIRED: Control = Control::new("Required", "required", &[]);
const GAP: Control = Control::new(
    "Gap",
    "class",
    &[
        ("", "Default"),
        ("u-gap-small", "Small"),
        ("u-gap-large", "Large"),
    ],
);
const TONE: Control = Control::new(
    "Tone",
    "class",
    &[
        ("", "Neutral"),
        ("badge--accent", "Accent"),
        ("badge--success", "Success"),
        ("badge--danger", "Danger"),
    ],
);

macro_rules! story {
    ($id:literal, $name:literal, $purpose:literal, $origin:literal, $markup:expr $(, $control:expr)* $(,)?) => {{
        const CONTROLS: &[Control] = &[$($control),*];
        Story {
            id: $id,
            name: $name,
            purpose: $purpose,
            origin: $origin,
            markup: ($markup).into(),
            controls: CONTROLS,
        }
    }};
}

pub(super) fn groups() -> [(&'static str, Vec<Story>); 7] {
    [
        ("Foundations", foundations()),
        ("Atoms", atoms()),
        ("Molecules", molecules()),
        ("Organisms", organisms()),
        ("Layout primitives", layouts()),
        ("Templates", templates()),
        ("Pages", pages()),
    ]
}

fn foundations() -> Vec<Story> {
    vec![
        story!("color", "Colour tokens", "Complete semantic palette for surfaces, text, borders, accents and status feedback across light and dark themes.", "CSS tokens",
            color_tokens_markup()),
        story!("typography", "Typography scale", "Major Third (1.25) modular typographic scale pairing DM Serif Text (Display), DM Sans (UI) and DM Mono (metadata).", "Shared CSS",
            typography_scale_markup()),
        story!("type-roles", "Font families", "Switch between UI prose, Display serif and Monospace metadata roles.", "Shared CSS",
            "<p class='type-sample'>A quiet place for thoughtful content.</p>",
            Control::new("Role", "class", &[("", "UI (DM Sans)"), ("type-sample--display", "Display (DM Serif Text)"), ("type-sample--mono", "Mono (DM Mono)")])),
        story!("spacing", "Spacing & shape", "Typographic vertical rhythm (24px baseline / --rhythm), spacing scale (--space-1 to --space-8), and surface radii.", "CSS tokens",
            spacing_scale_markup()),
    ]
}

fn atoms() -> Vec<Story> {
    vec![
        story!("button", "Button", "A labelled action with a clear hierarchy, size and disabled state.", "Shared renderer",
            button(ButtonVariant::Primary, "Save draft", Some(Icon::Save), false, false),
            Control::new("Variant", "class", &[("button-primary", "Primary"), ("button-secondary", "Secondary"), ("button-danger", "Danger")]),
            Control::new("Size", "class", &[("", "Default"), ("button-small", "Small"), ("button--large", "Large")]),
            Control::new("Label", "label", &[]), DISABLED),
        story!("icon-button", "Icon button", "A compact action with an accessible text label.", "Shared renderer",
            icon_action(Icon::Eye, "Preview", "", ""), DISABLED),
        story!("link", "Link", "Navigate to another section or resource.", "Shared CSS",
            "<a class='ui-link' href='#button'>Read about buttons</a>"),
        story!("icon", "Icon", "All 26 shared vector symbols used across navigation, controls and status cues.", "Shared renderer",
            all_icons_markup()),
        story!("kbd", "Keyboard shortcut", "Monospace keycap hint for command palette and keyboard actions.", "CSS primitive",
            "<div class='ui-cluster'><kbd class='ui-kbd'>⌘K</kbd><kbd class='ui-kbd'>↑</kbd><kbd class='ui-kbd'>↓</kbd><kbd class='ui-kbd'>Enter</kbd><kbd class='ui-kbd'>Esc</kbd></div>", GAP),
        story!("readonly-field", "Read-only field", "Displays locked or role-restricted field values without an editable input (ADRs 0054 and 0078).", "Shared CSS",
            "<div class='field field-readonly'><span class='field-label'>Slug</span><p class='readonly-value'>harbour-notes-2026</p><p class='field-note'>Read-only for this role; preserved on save.</p></div>"),
        story!("badge", "Badge & tag", "Short text that identifies a state or category.", "CSS primitive",
            "<span class='badge'>Draft</span>", TONE),
        story!("avatar", "Avatar", "A compact identity marker with an initials fallback.", "CSS primitive",
            "<span class='avatar' role='img' aria-label='Alex Morgan'>AM</span>",
            Control::new("Size", "class", &[("", "Default"), ("avatar--small", "Small"), ("avatar--large", "Large")])),
        story!("divider", "Divider", "Separate adjacent groups visually or semantically.", "CSS primitive",
            "<div class='ui-cluster'>Before<hr class='ui-divider' data-sample>After</div>",
            Control::new("Orientation", "class", &[("", "Horizontal"), ("ui-divider--vertical", "Vertical")])),
        story!("input", "Input", "Native text, numeric, date, time and file inputs share the same control surface.", "Native input",
            "<label class='field'><span class='field-label'>Value</span><input class='ui-input' type='text' data-sample></label>",
            Control::new("Type", "type", &[("text", "Text"), ("email", "Email"), ("search", "Search"), ("url", "URL"), ("tel", "Telephone"), ("password", "Password"), ("number", "Number"), ("date", "Date"), ("datetime-local", "Datetime"), ("time", "Time"), ("file", "File"), ("color", "Colour")]),
            DISABLED, REQUIRED),
        story!("textarea", "Textarea", "Edit longer text in a multiline control.", "Shared renderer",
            field_markup("notes", &Field::Textarea { required: false, localized: false, searchable: false, admin: None, fallback: None, max_length: Some(500), default: None }, Some(&Value::from("Notes from the workshop."))),
            DISABLED, REQUIRED),
        story!("rich-text", "Rich text", "Edit structured text with a limited set of formatting.", "Shared renderer",
            field_markup("body", &Field::Richtext { required: false, localized: false, searchable: false, admin: None, records: vec!["articles".into()] }, Some(&json!({"type": "doc", "content": [{"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Opening"}]}, {"type": "paragraph", "content": [{"type": "text", "text": "Plain and "}, {"type": "text", "text": "bold", "marks": [{"type": "bold"}]}, {"type": "text", "text": " text."}]}]}))),
            DISABLED, REQUIRED),
        story!("menu-field", "Menu field", "Edit a tree of links and headings, one item at a time.", "Shared renderer",
            field_markup("items", &Field::Menu(schema::menu::MenuField {
                required: false, admin: None, records: vec!["articles".into()], max_depth: 3,
            }), Some(&json!([
                {"label": "Timetable", "url": "/timetable"},
                {"label": "Company", "children": [
                    {"label": "Careers", "url": "https://jobs.example.com", "new_tab": true},
                    {"label": "Contact", "url": "mailto:harbour@example.com"}]}])))),
        story!("table-field", "Table field", "Edit one table with the header, size and cell kinds the field allows.", "Shared renderer",
            field_markup("prices", &Field::Table(schema::TableField {
                required: false, localized: false, admin: None,
                cells: vec![schema::TableCellKind::Text, schema::TableCellKind::Link],
                header: schema::rich_text::HeaderCells::Row,
                max_rows: Some(10), max_columns: Some(3), caption: true,
            }), Some(&json!({"type": "table", "attrs": {"caption": "Fares"}, "content": [
                {"type": "tableRow", "content": [
                    {"type": "tableHeader", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Route"}]}]},
                    {"type": "tableHeader", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Adult"}]}]}]},
                {"type": "tableRow", "content": [
                    {"type": "tableCell", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Hel"}]}]},
                    {"type": "tableCell", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "40 zł"}]}]}]}]}))),
            DISABLED, REQUIRED),
        story!("select", "Select", "Choose from a declared set of options.", "Shared renderer",
            field_markup("category", &Field::Select {
                required: false, localized: false, admin: None,
                fallback: None,
                options: FieldOptions::from([("news".into(), "News".into()), ("guide".into(), "Guide".into())]),
                default: Some("guide".into()),
                multiple: false,
                limit: None,
            }, None), DISABLED, REQUIRED),
        story!("multiple-select", "Multiple select", "Choose and reorder values from a declared set of options.", "Shared renderer",
            field_markup("topics", &Field::Select {
                required: false, localized: false, admin: None,
                fallback: None,
                options: FieldOptions::from([("news".into(), "News".into()), ("guide".into(), "Guide".into()), ("notes".into(), "Notes".into())]),
                default: Some(json!(["guide", "news"])),
                multiple: true,
                limit: Some(3),
            }, None)),
        story!("checkbox", "Checkbox", "Make an independent true or false choice.", "Native input",
            "<label class='ui-choice'><input type='checkbox' data-sample> Featured article</label>", CHECKED, DISABLED),
        story!("radio", "Radio", "Select one option within a mutually exclusive group.", "Native input",
            "<label class='ui-choice'><input type='radio' name='radio-demo' data-sample> Standard</label>", CHECKED, DISABLED),
        story!("switch", "Switch", "Toggle a setting with an immediate on or off state.", "CSS primitive",
            "<label class='ui-choice'><input class='ui-switch' type='checkbox' role='switch' data-sample> Show timestamps</label>", CHECKED, DISABLED),
        story!("slider", "Slider", "Choose a value within a bounded range.", "Native input",
            "<label class='field'><span class='field-label'>Density</span><input class='ui-range' type='range' min='0' max='100' value='40' data-sample></label>",
            Control::new("Value", "value", &[("40", "40"), ("0", "0"), ("75", "75"), ("100", "100")]), DISABLED),
        story!("progress", "Progress", "Show how far an operation has advanced.", "Native progress",
            "<progress class='ui-progress' aria-label='Upload' max='100' value='45'></progress>",
            Control::new("Value", "value", &[("45", "45%"), ("0", "0%"), ("75", "75%"), ("100", "100%")])),
        story!("spinner", "Spinner", "Show work with no known completion percentage.", "CSS primitive",
            "<span class='ui-spinner' role='status' aria-label='Loading'></span>",
            Control::new("Size", "class", &[("", "Default"), ("ui-spinner--small", "Small"), ("ui-spinner--large", "Large")])),
        story!("skeleton", "Skeleton", "Reserve the space a piece of content will occupy while it loads.", "CSS primitive",
            "<div class='ui-skeleton' role='status' aria-label='Loading'></div>",
            Control::new("Shape", "class", &[("", "Line"), ("ui-skeleton--block", "Block"), ("ui-skeleton--circle", "Circle")])),
    ]
}

fn molecules() -> Vec<Story> {
    vec![
        story!("button-group", "Button group", "Group actions that belong to the same decision.", "Shared renderer",
            format!("<div class='ui-cluster' role='group' aria-label='Draft actions'>{}{}</div>",
                button(ButtonVariant::Primary, "Save draft", Some(Icon::Save), false, false),
                button(ButtonVariant::Secondary, "Preview", Some(Icon::Eye), false, false)), GAP),
        story!("inline-form", "Inline action form", "Run one row action, such as Restore or Delete permanently, with the session token and an optional confirmation.", "Shared renderer",
            // Specimen only: rendered as divs so the example never submits.
            format!("<div class='ui-stack'>{}{}</div>",
                inline_form("#restore", "sample-token", "", &button(ButtonVariant::Secondary, "Restore", Some(Icon::ArrowUp), true, false)),
                inline_form("#delete", "sample-token", "<label class='field-note'><input type='checkbox' name='confirm' value='yes'> This cannot be undone</label>", &button(ButtonVariant::Danger, "Delete permanently", Some(Icon::Trash), true, false)))
                .replace("<form", "<div")
                .replace("</form>", "</div>"),
            Control::new("Gap", "class", &[("", "Default"), ("u-gap-small", "Small")])),
        story!("link-button", "Link button", "Navigate to another page with the button styling, for example Sign in with SSO. Use a form instead when the action changes data.", "Shared renderer",
            format!("<div class='ui-cluster'>{}{}</div>",
                link_button(ButtonVariant::Primary, "Sign in with SSO", "#sso"),
                link_button(ButtonVariant::Secondary, "Open settings", "#settings")),
            GAP),
        story!("field", "Field feedback", "Show help and server validation next to their control.", "Shared renderer",
            field_feedback_markup(),
            Control::new("State", "variant", &[("help", "Help"), ("invalid", "Validation error")])),
        story!("radio-group", "Radio group", "Give a set of radio choices one shared question.", "Native fieldset",
            "<fieldset class='ui-choice-group' data-sample><legend>Visibility</legend><label class='ui-choice'><input type='radio' name='visibility' checked> Public</label><label class='ui-choice'><input type='radio' name='visibility'> Private</label></fieldset>", DISABLED),
        story!("alert", "Validation alert", "Collect form errors in one place while the entered values remain available.", "Shared renderer",
            validation_alert(&["Title is required.", "Choose one category."])),
        story!("card", "Card", "Group related information in a bordered surface.", "Shared renderer",
            format!("{}<div class='ui-panel-body'><p>Local notes from the editorial team.</p><span class='badge'>Draft</span></div></section>",
                panel_start("sample-card-title", "Field notes", Some("Article"))),
            Control::new("Elevation", "class", &[("", "Raised"), ("panel--flat", "Flat")])),
        story!("details", "Details & accordion", "Progressively reveal related content.", "Native details",
            "<div class='ui-stack'><details class='ui-details' name='examples'><summary>Content</summary><p>Fields for this record type.</p></details><details class='ui-details' name='examples'><summary>Publication</summary><p>Preview and publish settings.</p></details></div>", GAP),
        story!("breadcrumbs", "Breadcrumbs", "Show the path from a broader section to the current view.", "HTML composition",
            "<nav aria-label='Breadcrumb' class='ui-breadcrumb'><a class='ui-link' href='#record-editor'>Content</a><span aria-hidden='true'>/</span><a class='ui-link' href='#table'>Articles</a><span aria-hidden='true'>/</span><span aria-current='page'>Field notes</span></nav>"),
        story!("pagination", "Pagination", "Move through a larger set of records one page at a time.", "HTML composition",
            "<nav aria-label='Pagination' class='ui-cluster ui-pagination'><button class='button button-secondary button-small' type='button' data-page='1' aria-current='page'>1</button><button class='button button-secondary button-small' type='button' data-page='2'>2</button><button class='button button-secondary button-small' type='button' data-page='3'>3</button><output aria-live='polite'>Page 1 of 3</output></nav>"),
        story!("tabs", "Tabs", "Switch between related views of the same content.", "Interactive example",
            "<div data-tabs><div role='tablist' aria-label='Article details' class='ui-tabs'><button id='story-tab-content' type='button' role='tab' aria-selected='true' aria-controls='story-content'>Content</button><button id='story-tab-meta' type='button' role='tab' aria-selected='false' aria-controls='story-meta' tabindex='-1'>Metadata</button></div><div class='ui-panel-body' id='story-content' role='tabpanel' aria-labelledby='story-tab-content' tabindex='0'>Article body</div><div class='ui-panel-body' id='story-meta' role='tabpanel' aria-labelledby='story-tab-meta' tabindex='0' hidden>Publication date</div></div>"),
        story!("tooltip", "Tooltip", "Supply a short clarification on hover or keyboard focus.", "CSS primitive",
            "<span class='ui-tip'><button class='button button-secondary' type='button' aria-describedby='story-tip'>Slug</button><span id='story-tip' role='tooltip'>A short identifier for the article.</span></span>"),
        story!("floating-tooltip", "Floating tooltip", "Fixed-layer hover/focus tooltip used by the collapsed sidebar icon rail so scroll containers never clip labels.", "Shared CSS",
            "<div class='ui-cluster ui-cluster--center'><span class='nav-pane__icon-btn' aria-hidden='true'>{}</span><span class='ui-tooltip ui-tooltip--demo' role='tooltip'>Roles &amp; permissions</span></div>".replace("{}", &icon(Icon::Key))),
        story!("editor-section", "Editor section", "Group related editor fields into collapsible or static titled sections via `admin.section`.", "Shared CSS",
            "<div class='ui-stack'><details class='ui-details editor-section' open><summary>Publication metadata</summary><div class='ui-stack editor-section__body'><label class='field'><span class='field-label'>Author note</span><input class='ui-input' type='text' value='Reviewed by editorial desk'></label></div></details><fieldset class='editor-section-group'><legend class='editor-section-group__title'>Static section</legend><div class='ui-stack'><label class='field'><span class='field-label'>Summary</span><input class='ui-input' type='text' value='Concise lead paragraph'></label></div></fieldset></div>", GAP),
        story!("menu", "Disclosure menu", "Reveal a short list of destinations.", "Native details",
            "<details class='ui-menu'><summary class='button button-secondary'>Browse content</summary><div class='ui-menu__items'><a class='ui-link' href='#record-editor'>Articles</a><a class='ui-link' href='#collection-editor'>Sections</a></div></details>"),
    ]
}

fn organisms() -> Vec<Story> {
    vec![
        story!("publish-panel", "Publishing panel", "Show publication status and the actions that fit it.", "Shared renderer",
            publish_panel_markup(),
            Control::new("Status", "variant", &[("draft", "Draft"), ("published", "Published"), ("changed", "Changed")])),
        story!("json-tree", "JSON viewer", "Read an API response with folding and syntax colours.", "Shared renderer",
            json_tree(&json!({"data": {"getDocument": {"id": "8da8f724", "type": "articles", "data": {"title": "Gdańsk harbour", "views": 42, "published": false, "tags": ["news", "guide"]}, "locale": null}}}), 6)),
        story!("collection-editor", "Editable collection", "Add, remove and reorder items with the same controls used in the editor.", "Shared renderer",
            collection_markup(),
            Control::new("Initial items", "list", &[("filled", "Two items"), ("empty", "Empty")])),
        story!("collection-table", "Collection grid", "Edit a collection of single-value fields as rows with `admin: {display: table}`.", "Shared renderer",
            collection_markup_grid(),
            Control::new("Initial items", "list", &[("filled", "Two items"), ("empty", "Empty")])),
        story!("block-editor", "Typed blocks", "Mix inline entries and reusable components in one ordered list.", "Shared renderer",
            block_markup(), Control::new("Initial blocks", "list", &[("filled", "Two blocks"), ("empty", "Empty")])),
        story!("relation-editor", "Ordered references", "Add and reorder eligible terms from a vocabulary.", "Shared renderer",
            relation_markup()),
        story!("table", "Data table", "Compare records, revisions, or audit events across consistent columns. Stacks into labelled cards on narrow screens.", "Shared renderer",
            "<div class='ui-box ui-box--flush'><div class='ui-table-scroll'><table class='ui-table ui-table--stacked'><caption class='sr-only'>Editorial records</caption><thead><tr><th scope='col'>Title</th><th scope='col'>Status</th><th scope='col'>Edited</th><th scope='col'>Action</th></tr></thead><tbody><tr><th scope='row' data-label='Title'>Field notes</th><td data-label='Status'><span class='badge'>Draft</span></td><td class='ui-table__cell--mono' data-label='Edited'>12 Dec 2026 · 14:20 UTC</td><td class='ui-table__cell--actions' data-label='Action'><button class='button button-secondary button-small' type='button'>Restore</button></td></tr><tr><th scope='row' data-label='Title'>Studio guide</th><td data-label='Status'><span class='badge badge--success'>Published</span></td><td class='ui-table__cell--mono' data-label='Edited'>11 Dec 2026 · 09:05 UTC</td><td class='ui-table__cell--actions' data-label='Action'><span class='field-note'>Active draft</span></td></tr></tbody></table></div></div>",
            Control::new("Density", "class", &[("", "Default"), ("ui-table-scroll--compact", "Compact"), ("ui-table-scroll--stacked", "Mobile cards")])),
        story!("dialog", "Dialog", "Ask for a decision in a focused layer, with escape and focus return.", "Native dialog",
            overlay_markup("dialog", "Preview settings", "Choose how this entry appears in the preview.")),
        story!("drawer", "Drawer", "Show supporting controls in a side panel.", "Native dialog",
            overlay_markup("drawer", "Filters", "Refine the records shown in this view.")),
        story!("toast", "Toast", "Report a completed action without interrupting the current view.", "Interactive example",
            "<div class='ui-stack' data-notice><button class='button button-secondary' type='button' data-toast>Show message</button><div class='ui-toast' role='status' hidden><span>Draft saved.</span><button class='button button-secondary button-small' type='button' data-dismiss-toast>Dismiss</button></div></div>"),
        story!("stat-grid", "Stat grid", "Summarise key workspace or directory metrics in a quiet typographic strip.", "Shared renderer",
            stat_grid("Workspace summary", &[("Total users", "12".into(), None), ("Administrators", "2".into(), None), ("Active", "11".into(), None), ("Disabled", "1".into(), None)])),
        story!("identity", "Identity", "Pair an avatar monogram with a person's name, role badge, and concise metadata.", "Shared renderer",
            identity("Ada Lovelace", "Updated 15 Dec 2026 · 14:20 UTC", &badge("Administrator", BadgeTone::Accent), false)),
        story!("secret-banner", "Secret banner", "Reveal a newly minted API token once with one-click copy.", "Shared renderer",
            secret_banner("New personal API token", "Copy this token now — for security, it will not be shown again.", "seder_tok_8f3a19c4d2e7b601")),
        story!("notice", "Inline notice", "Confirm a completed account or settings action calmly.", "Shared renderer",
            notice("Password updated. Other active sessions have been signed out.")),
        story!("radio-cards", "Radio cards", "Present mutually exclusive choices such as roles with plain-English descriptions.", "Shared CSS",
            "<fieldset class='ui-radio-cards'><legend class='sr-only'>Role</legend><label class='ui-radio-card'><input type='radio' name='demo_role' value='editor' checked><span class='ui-radio-card__body'><span class='ui-radio-card__title'>Editor</span><span class='ui-radio-card__desc'>Create, edit, and publish content across collections.</span></span></label><label class='ui-radio-card'><input type='radio' name='demo_role' value='viewer'><span class='ui-radio-card__body'><span class='ui-radio-card__title'>Viewer</span><span class='ui-radio-card__desc'>Read-only access to drafts and the admin workspace.</span></span></label></fieldset>"),
        story!("setting-section", "Setting section", "Separate calm guidance on the left from focused controls on the right.", "Shared renderer",
            setting_section("demo-setting", "Profile", "Your account identity across revisions and audit logs.", "<div class='ui-box'><p class='field-note'>Focused settings form content.</p></div>")),
        story!("media-grid", "Media grid", "Browse uploaded images and files as thumbnail cards.", "Shared renderer",
            format!("<div class='ui-box ui-box--flush'><div class='ui-media-grid'>{}{}</div></div>",
                media_card("#", &icon(Icon::File), "harbour-sunset.webp", "image/webp", &badge("Published", BadgeTone::Success)),
                media_card("#", &icon(Icon::File), "editorial-brief.pdf", "application/pdf", &badge("Draft", BadgeTone::Neutral)))),
        story!("dropzone", "Upload dropzone", "Accept drag-and-drop or click-to-select file uploads.", "Shared CSS",
            "<label class='ui-dropzone' data-dropzone><strong>Drop a file here or click to upload</strong><small>JPEG, PNG, GIF, WebP, AVIF, SVG or PDF</small><input class='sr-only' type='file'></label>"),
        story!("filter-bar", "Filter bar", "Combine search and select filters cleanly at the top of a panel.", "Shared CSS",
            "<div class='ui-box ui-box--flush'><div class='ui-filter-bar'><input class='ui-input ui-filter-bar__search' type='search' placeholder='Search entries…'><select class='ui-select ui-filter-bar__select'><option>All statuses</option><option>Published</option><option>Draft</option></select><button type='button' class='button button-secondary'>Filter</button></div></div>"),
        story!("command-palette", "Command palette", "Jump to any workspace page or record with Command+K.", "Shared renderer",
            command_palette_markup()),
        story!("role-matrix", "Permission matrix", "Configure per-content-type record ownership scopes (All / Own / None) and per-field access (Editable / Read-only / Hidden) (ADR 0078).", "Shared CSS",
            role_matrix_markup()),
    ]
}

fn layouts() -> Vec<Story> {
    let tiles = "<div class='ui-box'>First region</div><div class='ui-box'>Second region</div><div class='ui-box'>Third region</div>";
    vec![
        story!("box", "Box", "A padded wrapper with optional border and surface treatments.", "CSS layout primitive",
            "<div class='ui-box'>Content region</div>",
            Control::new("Surface", "class", &[("", "Default"), ("ui-box--raised", "Raised"), ("ui-box--flat", "Unbordered")])),
        story!("container", "Container", "Centre content and limit the measure without fixing the viewport width.", "CSS layout primitive",
            "<div class='ui-container'><div class='ui-box'>Centred content</div></div>",
            Control::new("Measure", "class", &[("", "Default"), ("ui-container--narrow", "Narrow"), ("ui-container--wide", "Wide")])),
        story!("stack", "Stack", "Lay out a vertical sequence with a consistent gap.", "CSS layout primitive",
            format!("<div class='ui-stack'>{tiles}</div>"), GAP),
        story!("cluster", "Cluster", "Lay out inline items that wrap when space runs out.", "CSS layout primitive",
            format!("<div class='ui-cluster'>{tiles}</div>"), GAP,
            Control::new("Alignment", "class", &[("", "Start"), ("ui-cluster--center", "Centre"), ("ui-cluster--spread", "Spread")])),
        story!("grid", "Grid", "Arrange repeated regions in responsive columns.", "CSS layout primitive",
            format!("<div class='ui-grid'>{tiles}</div>"), GAP,
            Control::new("Columns", "class", &[("", "Automatic"), ("ui-grid--two", "Up to two"), ("ui-grid--three", "Up to three")])),
        story!("sidebar-layout", "Sidebar layout", "Pair a compact side region with a flexible content region.", "CSS layout primitive",
            "<div class='ui-sidebar'><aside class='ui-box ui-box--raised'>Navigation</aside><div class='ui-box'>Main content</div></div>", GAP,
            Control::new("Sidebar", "class", &[("", "Left"), ("ui-sidebar--end", "Right")])),
    ]
}

fn templates() -> Vec<Story> {
    let panel = panel_start("sample-template-title", "Content", None);
    vec![
        story!("editor-layout", "Editor layout", "Compose an editor from a content panel and a separate publishing region.", "Layout composition",
            format!("<div class='ui-sidebar ui-sidebar--end'><aside class='ui-box ui-box--raised'><h3>Publishing</h3></aside>{panel}<div class='ui-panel-body'>Main form region</div></section></div>"), GAP),
        story!("directory-layout", "Directory & inbox layout", "Shared page blueprint used by Users, Roles, Forms Inbox, and Audit log: KPI stat strip, filter bar, and flush data table.", "Layout composition",
            directory_template_markup()),
    ]
}

fn pages() -> Vec<Story> {
    let field = field_markup(
        "name",
        &text_field(),
        Some(&Value::from("Maritime history")),
    );
    vec![story!("record-editor", "Record editor", "A vocabulary term uses the same content fields and publishing region as other records.", "Shared renderer composition",
        format!("<div class='ui-sidebar ui-sidebar--end'><aside class='ui-box ui-box--raised'><h3>Publishing</h3><span class='badge'>Draft</span></aside>{}<div class='ui-panel-body'>{field}{}</div></section></div>",
            panel_start("sample-editor-title", "Edit topic", None),
            button(ButtonVariant::Primary, "Save draft", Some(Icon::Save), false, false)))]
}

fn field_feedback_markup() -> String {
    use super::super::ui::{labelled_field, FieldFeedback};

    let mut markup = String::new();
    for (state, value, errors, hidden) in [
        ("help", "Editorial team", &[][..], ""),
        ("invalid", "", &["Enter a display name."][..], " hidden"),
    ] {
        let id = format!("display-name-{state}");
        let feedback = FieldFeedback::new(
            &id,
            Some("This name appears on published articles."),
            errors.iter().copied(),
        );
        let _ = write!(markup, "<div data-variant='{state}'{hidden}>{}<input id='{id}' type='text' value='{value}'{}>{}</div></div>",
            labelled_field(&id, "Display name", "", ""), feedback.attributes, feedback.markup,
        );
    }
    markup
}

fn text_field() -> Field {
    Field::Text {
        required: true,
        localized: false,
        searchable: false,
        admin: None,
        fallback: None,
        max_length: Some(100),
        default: None,
    }
}

fn field_markup(name: &str, field: &Field, value: Option<&Value>) -> String {
    let mut markup = String::new();
    render_editor_field(&mut markup, name, field, value, None, &[]);
    markup
}

fn collection_markup() -> String {
    let fields = FieldMap::from([("heading".into(), text_field())]);
    let entries = json!([{"heading":"Introduction"},{"heading":"Reading notes"}]);
    let mut markup = String::new();
    render_collection_editor(
        &mut markup,
        &EditorField::with_feedback("sections", "Sections", None, &[], false),
        &fields,
        3,
        Some(&entries),
        false,
    );
    markup
}

fn collection_markup_grid() -> String {
    let fields = FieldMap::from([
        ("port".into(), text_field()),
        (
            "minutes".into(),
            Field::Integer {
                required: false,
                localized: false,
                admin: None,
                fallback: None,
                min: Some(0),
                max: None,
                default: None,
            },
        ),
    ]);
    let entries = json!([{"port": "Hel", "minutes": 0}, {"port": "Jastarnia", "minutes": 25}]);
    let mut markup = String::new();
    render_collection_editor(
        &mut markup,
        &EditorField::with_feedback("stops", "Stops", None, &[], false),
        &fields,
        5,
        Some(&entries),
        true,
    );
    markup
}

fn block_markup() -> String {
    let content = || Field::Textarea {
        required: true,
        localized: false,
        searchable: false,
        admin: None,
        fallback: None,
        max_length: None,
        default: None,
    };
    let blocks = BlockVariants::from([
        (
            "text".into(),
            BlockVariant::Inline {
                fields: FieldMap::from([("content".into(), content())]),
            },
        ),
        (
            "quote".into(),
            BlockVariant::Inline {
                fields: FieldMap::from([
                    ("content".into(), content()),
                    ("attribution".into(), text_field()),
                ]),
            },
        ),
        (
            "cta".into(),
            BlockVariant::Reference {
                component: "catalogue_ctas".into(),
            },
        ),
    ]);
    let entries = json!([
        {"type": "text", "data": {"content": "The walk began at the harbour."}},
        {"type": "quote", "data": {"content": "Keep going.", "attribution": "Ada"}}
    ]);
    let mut markup = format!(
        "<datalist id='{}'><option value='signup-cta'>Workshop sign-up</option></datalist>",
        relation_datalist_id("catalogue_ctas")
    );
    render_block_editor(
        &mut markup,
        &EditorField::with_feedback("body_blocks", "Body blocks", None, &[], false),
        &blocks,
        3,
        Some(&entries),
    );
    markup
}

fn relation_markup() -> String {
    let target = "catalogue_topics";
    let filter = [("editorial".to_owned(), Value::Bool(true))]
        .into_iter()
        .collect();
    let source = super::super::ReferenceSource::from_relation(target, &filter);
    let list_id = source.datalist_id();
    let field = Field::Relation {
        required: false,
        localized: false,
        admin: Some(schema::FieldAdmin {
            label: Some("Topics".into()),
            tab: Some("Classification".into()),
            ..schema::FieldAdmin::default()
        }),
        to: target.into(),
        multiple: true,
        filter,
    };
    let records = json!(["maritime-history", "architecture"]);
    let mut markup = format!(
        "<datalist id='{list_id}'><option value='maritime-history'>Maritime history</option><option value='architecture'>Architecture</option><option value='ecology'>Ecology</option></datalist>"
    );
    render_editor_field(&mut markup, "topics", &field, Some(&records), None, &[]);
    markup
}

fn overlay_markup(kind: &str, title: &str, content: &str) -> String {
    use super::super::ui::{action, dialog, drawer, escape_html, ButtonVariant};
    let id = format!("{kind}-example");
    let heading = format!("{kind}-heading");
    let trigger = action(
        ButtonVariant::Secondary,
        &format!("Open {kind}"),
        None,
        false,
        "",
        &format!(" data-open-dialog='{id}'"),
    );
    let overlay = if kind == "drawer" {
        drawer(
            &id,
            &heading,
            title,
            Some("Slide-over editor and picker container."),
            "",
            &format!("<p>{}</p>", escape_html(content)),
        )
    } else {
        let close = action(
            ButtonVariant::Secondary,
            "Close",
            None,
            false,
            "",
            " data-close-dialog",
        );
        dialog(
            &id,
            &format!(" ui-dialog--{kind}"),
            &heading,
            "",
            &format!(
                "<div class='ui-dialog__body'><h3 id='{heading}'>{}</h3><p>{}</p>{close}</div>",
                escape_html(title),
                escape_html(content),
            ),
        )
    };
    format!("<div class='ui-stack'>{trigger}{overlay}</div>")
}

fn publish_panel_markup() -> String {
    use application::{Publication, PublicationStatus};
    [
        ("draft", PublicationStatus::Draft, None),
        (
            "published",
            PublicationStatus::Published,
            Some("1797183061"),
        ),
        ("changed", PublicationStatus::Changed, Some("1797183061")),
    ]
    .into_iter()
    .fold(String::new(), |mut out, (key, status, time)| {
        let time = time.map(str::to_string);
        let state = Publication {
            status,
            draft_revision: 1,
            schedule: application::Schedule::default(),
            first_published_at: time.clone(),
            last_published_at: time,
        };
        let (panel, dialogs) = render_publish_panel(Some(key), Some(&state), "csrf", None, None);
        // Confirmation examples open but do not submit.
        let dialogs = dialogs
            .replace("<form", "<div")
            .replace("</form>", "</div>")
            .replace("confirm-", &format!("{key}-confirm-"));
        let panel = panel
            .replace(
                "data-open-dialog='confirm-",
                &format!("data-open-dialog='{key}-confirm-"),
            )
            .replace("id='publishing'", &format!("id='{key}-publishing'"))
            .replace("publishing-title", &format!("{key}-publishing-title"));
        let _ = write!(
            out,
            "<div data-variant='{key}'{}>{panel}{dialogs}</div>",
            if key == "draft" { "" } else { " hidden" },
        );
        out
    })
}

fn color_tokens_markup() -> String {
    let swatches = [
        ("swatch--bg", "Canvas", "--bg"),
        ("swatch--surface", "Surface", "--surface"),
        (
            "swatch--surface-raised",
            "Raised surface",
            "--surface-raised",
        ),
        ("swatch--surface-muted", "Muted surface", "--surface-muted"),
        ("swatch--text-strong", "Strong text", "--text-strong"),
        ("swatch--text", "Body text", "--text"),
        ("swatch--muted", "Muted text", "--muted"),
        ("swatch--border", "Border", "--border"),
        ("swatch--border-strong", "Strong border", "--border-strong"),
        ("swatch--accent", "Accent", "--accent"),
        ("swatch--accent-action", "Action accent", "--accent-action"),
        ("swatch--accent-soft", "Soft accent", "--accent-soft"),
        ("swatch--success", "Success", "--success"),
        ("swatch--success-soft", "Soft success", "--success-soft"),
        ("swatch--danger", "Danger", "--danger"),
        ("swatch--danger-soft", "Soft danger", "--danger-soft"),
        ("swatch--info", "Focus / info", "--info"),
    ];
    let mut html = String::from("<div class='palette'>");
    for (class, label, token) in swatches {
        let _ = write!(html, "<div class='swatch'><div class='swatch__chip {class}'></div><div class='swatch__meta'><strong>{label}</strong><code>{token}</code></div></div>"
        );
    }
    html.push_str("</div>");
    html
}

fn typography_scale_markup() -> String {
    let steps = [
        ("--type-h1", "36px · DM Serif Text", "type-scale__h1", "Editorial workspace"),
        ("--type-h2", "24px · DM Sans", "type-scale__h2", "Content collections & schemas"),
        ("--type-section-title", "20px · DM Sans", "type-scale__section", "Publishing schedule"),
        ("--type-card-title", "18px · DM Sans", "type-scale__card", "Recent editorial activity"),
        ("--type-h3", "17px · DM Sans", "type-scale__h3", "Field-level access rules"),
        ("--type-lead", "16px · DM Sans", "type-scale__lead", "A calm, humanist interface for thoughtful content."),
        ("--type-body", "15px / 1.6 · DM Sans", "type-scale__body", "Body copy follows a 24px vertical rhythm (--rhythm: 1.5rem) for comfortable long-form reading."),
        ("--type-ui", "14px · DM Sans", "type-scale__ui", "Navigation links, form labels, and table cells"),
        ("--type-sm", "13px · DM Sans", "type-scale__sm", "Helper text, subtle timestamps, and secondary metadata"),
        ("--type-xs", "12px · DM Mono", "type-scale__xs", "SLUG · REVISION #4 · 16 DEC 2026 · 08:30 UTC"),
    ];
    let mut html = String::from("<div class='type-scale'>");
    for (token, meta, class, sample) in steps {
        let _ = write!(html, "<div class='type-scale__row'><div class='type-scale__meta'><code>{token}</code><span>{meta}</span></div><p class='type-scale__sample {class}'>{sample}</p></div>"
        );
    }
    html.push_str("</div>");
    html
}

fn spacing_scale_markup() -> String {
    let steps = [
        ("--space-1", "4px", "space-bar--1"),
        ("--space-2", "8px", "space-bar--2"),
        ("--space-3", "12px", "space-bar--3"),
        ("--space-4", "16px", "space-bar--4"),
        ("--space-5", "24px (1× rhythm)", "space-bar--5"),
        ("--space-6", "32px", "space-bar--6"),
        ("--space-7", "48px (2× rhythm)", "space-bar--7"),
        ("--space-8", "72px (3× rhythm)", "space-bar--8"),
    ];
    let mut html =
        String::from("<div class='ui-stack'><div class='ui-box'><div class='space-scale'>");
    for (token, size, bar) in steps {
        let _ = write!(html, "<div class='space-scale__row'><code>{token}</code><span>{size}</span><div class='space-scale__bar {bar}'></div></div>"
        );
    }
    html.push_str("</div></div><div class='ui-cluster'><div class='ui-box'><code>--radius-control</code> (9px)</div><div class='ui-box ui-box--raised'><code>--radius-panel</code> (14px)</div></div></div>");
    html
}

fn all_icons_markup() -> String {
    let all = [
        ("Alert", Icon::Alert),
        ("ArrowLeft", Icon::ArrowLeft),
        ("ArrowUp", Icon::ArrowUp),
        ("ArrowDown", Icon::ArrowDown),
        ("Check", Icon::Check),
        ("ChevronRight", Icon::ChevronRight),
        ("Close", Icon::Close),
        ("Code", Icon::Code),
        ("Edit", Icon::Edit),
        ("Eye", Icon::Eye),
        ("File", Icon::File),
        ("Folder", Icon::Folder),
        ("Image", Icon::Image),
        ("Inbox", Icon::Inbox),
        ("Key", Icon::Key),
        ("Layers", Icon::Layers),
        ("Layout", Icon::Layout),
        ("LogOut", Icon::LogOut),
        ("Moon", Icon::Moon),
        ("Plus", Icon::Plus),
        ("Save", Icon::Save),
        ("Sliders", Icon::Sliders),
        ("Sun", Icon::Sun),
        ("Tag", Icon::Tag),
        ("Trash", Icon::Trash),
        ("User", Icon::User),
    ];
    let mut html = String::from("<div class='icon-gallery'>");
    for (name, symbol) in all {
        let _ = write!(
            html,
            "<div class='icon-tile'>{}<code>{name}</code></div>",
            icon(symbol),
        );
    }
    html.push_str("</div>");
    html
}

fn command_palette_markup() -> String {
    "<div class='ui-stack'>\
      <div class='ui-cluster'>\
        <button type='button' class='button button-secondary ui-command-trigger'><span>Search…</span><kbd class='ui-kbd'>⌘K</kbd></button>\
      </div>\
      <div class='ui-command-dialog ui-command-dialog--demo' role='region' aria-label='Command palette preview'>\
        <div class='ui-command-dialog__header'>\
          <input class='ui-command-dialog__input' type='search' value='articles' aria-label='Quick search preview' readonly>\
          <kbd class='ui-kbd'>Esc</kbd>\
        </div>\
        <div class='ui-command-dialog__results'>\
          <div class='ui-command-dialog__group'>Content &amp; actions</div>\
          <a class='ui-command-item' href='#command-palette' aria-selected='true'><span class='ui-command-item__title'>Articles</span><span class='ui-command-item__meta'>Collection</span></a>\
          <a class='ui-command-item' href='#command-palette'><span class='ui-command-item__title'>New Article</span><span class='ui-command-item__meta'>Create</span></a>\
          <div class='ui-command-dialog__group'>Matching records</div>\
          <a class='ui-command-item' href='#command-palette'><span class='ui-command-item__title'>Harbour notes 2026</span><span class='ui-command-item__meta'>Articles</span></a>\
        </div>\
        <div class='ui-command-dialog__footer'><span><kbd class='ui-kbd'>↑</kbd><kbd class='ui-kbd'>↓</kbd> Navigate</span><span><kbd class='ui-kbd'>Enter</kbd> Open</span><span><kbd class='ui-kbd'>Esc</kbd> Close</span></div>\
      </div>\
    </div>"
        .to_string()
}

fn role_matrix_markup() -> String {
    let rows = "<tr><td><strong>title</strong></td><td><code>text</code></td><td><select class='ui-input' aria-label='Access for title'><option selected>Editable</option><option>Read-only</option><option>Hidden</option></select></td></tr>\
        <tr><td><strong>slug</strong></td><td><code>slug</code></td><td><select class='ui-input' aria-label='Access for slug'><option>Editable</option><option selected>Read-only</option><option>Hidden</option></select></td></tr>\
        <tr><td><strong>internal_notes</strong></td><td><code>textarea</code></td><td><select class='ui-input' aria-label='Access for internal_notes'><option>Editable</option><option>Read-only</option><option selected>Hidden</option></select></td></tr>";
    format!(
        "<details class='ui-details' open>\
          <summary><span class='ui-cluster u-gap-small'><strong>Articles</strong><code>articles</code>{}</span></summary>\
          <div class='ui-stack role-matrix-form'>\
            <div class='role-actions-grid'>\
              <label class='field'><span class='field-label'>Create</span><select class='ui-input'><option>All records</option><option selected>Own records</option><option>No access</option></select></label>\
              <label class='field'><span class='field-label'>Read</span><select class='ui-input'><option>All records</option><option selected>Own records</option><option>No access</option></select></label>\
              <label class='field'><span class='field-label'>Update</span><select class='ui-input'><option>All records</option><option selected>Own records</option><option>No access</option></select></label>\
              <label class='field'><span class='field-label'>Delete</span><select class='ui-input'><option>All records</option><option>Own records</option><option selected>No access</option></select></label>\
              <label class='field'><span class='field-label'>Publish</span><select class='ui-input'><option>All records</option><option>Own records</option><option selected>No access</option></select></label>\
            </div>\
            {}\
          </div>\
        </details>",
        badge("Customised", BadgeTone::Accent),
        data_table("ui-table", &["Field", "Type", "Access"], rows),
    )
}

fn directory_template_markup() -> String {
    let rows = format!(
        "<tr><td>{}</td><td>{}</td><td class='ui-table__cell--mono'>16 Dec 2026 · 08:30 UTC</td><td class='ui-table__cell--actions'><button class='button button-secondary button-small' type='button'>View</button></td></tr>",
        identity("Ada Lovelace", "ada@example.com", "", true),
        badge("Unread", BadgeTone::Accent),
    );
    format!(
        "<div class='ui-stack'>\
          {}\
          <section class='ui-box ui-box--flush'>\
            <div class='ui-filter-bar'>\
              <input class='ui-input ui-filter-bar__search' type='search' placeholder='Filter entries…'>\
              <select class='ui-select ui-filter-bar__select'><option>All</option><option>Unread</option><option>Read</option></select>\
            </div>\
            {}\
          </section>\
        </div>",
        stat_grid(
            "Directory summary",
            &[
                ("Total", "24".into(), None),
                ("Unread", "3".into(), None),
                ("Read", "21".into(), None),
            ],
        ),
        data_table("ui-table", &["Sender", "Status", "Submitted", "Action"], &rows),
    )
}
