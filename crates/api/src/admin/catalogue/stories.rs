use super::{Control, Story};
use crate::admin::{
    relation_datalist_id, render_block_editor, render_collection_editor, render_editor_field,
    render_publish_panel,
    ui::{
        badge, button, icon, icon_action, identity, json_tree, media_card, notice, panel_start,
        secret_banner, setting_section, stat_grid, validation_alert, BadgeTone, ButtonVariant,
        Icon,
    },
    EditorField,
};
use schema::{BlockVariant, BlockVariants, Field, FieldMap, FieldOptions};
use serde_json::{json, Value};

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
        story!("color", "Colour tokens", "Semantic colours for backgrounds, text, borders, actions and feedback.", "CSS tokens",
            "<div class='palette'>
                <div class='palette__surface'><code>--surface</code></div>
                <div class='palette__accent'><code>--accent-action</code></div>
                <div class='palette__success'><code>--success-soft</code></div>
                <div class='palette__danger'><code>--danger-soft</code></div>
            </div>"),
        story!("spacing", "Spacing & shape", "Space, corners and surfaces are composed from shared CSS custom properties.", "CSS tokens",
            "<div class='ui-cluster'><div class='ui-box'><code>--radius-panel</code></div><div class='ui-box ui-box--raised'><code>--gap-list</code></div></div>", GAP),
        story!("typography", "Typography", "Display for headings, interface text for prose and mono for metadata.", "Shared CSS",
            "<p class='type-sample'>A place for thoughtful content.</p>",
            Control::new("Role", "class", &[("", "Body"), ("type-sample--display", "Display"), ("type-sample--mono", "Mono")])),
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
        story!("icon", "Icon", "The shared vector symbols used in labels and controls.", "Shared renderer",
            format!("<div class='ui-cluster'>{}{}{}{}{}</div>", icon(Icon::File), icon(Icon::Folder), icon(Icon::Edit), icon(Icon::Check), icon(Icon::Trash)), GAP),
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
            field_markup("body", &Field::Richtext { required: false, localized: false, searchable: false, admin: None }, Some(&json!({"type": "doc", "content": [{"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Opening"}]}, {"type": "paragraph", "content": [{"type": "text", "text": "Plain and "}, {"type": "text", "text": "bold", "marks": [{"type": "bold"}]}, {"type": "text", "text": " text."}]}]}))),
            DISABLED, REQUIRED),
        story!("table", "Table", "Edit one table with the header, size and cell kinds the field allows.", "Shared renderer",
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
        story!("table", "Data table", "Compare records, revisions, or audit events across consistent columns.", "Shared renderer",
            "<div class='ui-box ui-box--flush'><div class='ui-table-scroll'><table class='ui-table'><caption class='sr-only'>Editorial records</caption><thead><tr><th scope='col'>Title</th><th scope='col'>Status</th><th scope='col'>Edited</th><th scope='col'>Action</th></tr></thead><tbody><tr><th scope='row'>Field notes</th><td><span class='badge'>Draft</span></td><td class='ui-table__cell--mono'>12 Dec 2026 · 14:20 UTC</td><td class='ui-table__cell--actions'><button class='button button-secondary button-small' type='button'>Restore</button></td></tr><tr><th scope='row'>Studio guide</th><td><span class='badge badge--success'>Published</span></td><td class='ui-table__cell--mono'>11 Dec 2026 · 09:05 UTC</td><td class='ui-table__cell--actions'><span class='field-note'>Active draft</span></td></tr></tbody></table></div></div>",
            Control::new("Density", "class", &[("", "Default"), ("ui-table-scroll--compact", "Compact")])),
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
            "<button type='button' class='button button-secondary ui-command-trigger'><span>Search…</span><kbd class='ui-kbd'>⌘K</kbd></button>"),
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
    vec![story!("editor-layout", "Editor layout", "Compose an editor from a content panel and a separate publishing region.", "Layout composition",
        format!("<div class='ui-sidebar ui-sidebar--end'><aside class='ui-box ui-box--raised'><h3>Publishing</h3></aside>{panel}<div class='ui-panel-body'>Main form region</div></section></div>"), GAP)]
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
        markup.push_str(&format!(
            "<div data-variant='{state}'{hidden}>{}<input id='{id}' type='text' value='{value}'{}>{}</div></div>",
            labelled_field(&id, "Display name", "", ""), feedback.attributes, feedback.markup,
        ));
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
        "<datalist id='{}'><option value='maritime-history'>Maritime history</option><option value='architecture'>Architecture</option><option value='ecology'>Ecology</option></datalist>",
        list_id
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
    .map(|(key, status, time)| {
        let time = time.map(str::to_string);
        let state = Publication {
            status,
            draft_revision: 1,
            schedule: Default::default(),
            first_published_at: time.clone(),
            last_published_at: time,
        };
        let (panel, dialogs) = render_publish_panel(Some(key), Some(&state), "csrf", None);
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
        format!(
            "<div data-variant='{key}'{}>{panel}{dialogs}</div>",
            if key == "draft" { "" } else { " hidden" },
        )
    })
    .collect()
}
