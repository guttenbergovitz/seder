use schema::Registry;
use std::fmt::Write as _;

#[derive(Clone, Copy)]
pub enum Icon {
    Alert,
    ArrowLeft,
    ArrowUp,
    ArrowDown,
    Check,
    ChevronRight,
    Close,
    Code,
    Crown,
    Edit,
    Eye,
    File,
    Folder,
    Image,
    Inbox,
    Key,
    Layers,
    Layout,
    LogOut,
    Moon,
    Plus,
    Save,
    Sliders,
    Sun,
    Tag,
    Trash,
    User,
}

pub fn icon(icon: Icon) -> String {
    let (class, paths) = match icon {
        Icon::Alert => ("icon icon-alert", "<path d='M10.3 2.9 1.8 17a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 2.9a2 2 0 0 0-3.4 0z'/><path d='M12 9v4M12 17h.01'/>"),
        Icon::ArrowLeft => ("icon", "<path d='M19 12H5M12 19l-7-7 7-7'/>"),
        Icon::ArrowUp => ("icon icon-up", "<path d='m18 15-6-6-6 6'/>"),
        Icon::ArrowDown => ("icon icon-down", "<path d='m6 9 6 6 6-6'/>"),
        Icon::Check => ("icon", "<path d='m5 12 4 4L19 6'/>"),
        Icon::ChevronRight => ("icon nav-chevron", "<path d='m9 18 6-6-6-6'/>"),
        Icon::Close => ("icon", "<path d='M18 6 6 18M6 6l12 12'/>"),
        Icon::Code => ("icon", "<path d='m16 18 6-6-6-6M8 6l-6 6 6 6'/>"),
        Icon::Crown => ("icon icon-crown", "<path d='M11.562 3.266a.5.5 0 0 1 .876 0L15.39 8.87a1 1 0 0 0 1.516.294L21.183 5.5a.5.5 0 0 1 .798.519l-2.834 10.246a1 1 0 0 1-.956.734H5.81a1 1 0 0 1-.957-.734L2.02 6.02a.5.5 0 0 1 .798-.519l4.276 3.664a1 1 0 0 0 1.516-.294z'/><path d='M5 21h14'/>"),
        Icon::Edit => ("icon", "<path d='M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4z'/>"),
        Icon::Eye => ("icon", "<path d='M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12'/><circle cx='12' cy='12' r='3'/>"),
        Icon::File => ("icon", "<path d='M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z'/><path d='M14 2v6h6M8 13h8M8 17h5'/>"),
        Icon::Folder => ("icon", "<path d='M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>"),
        Icon::Image => ("icon", "<rect x='3' y='4' width='18' height='16' rx='2'/><circle cx='8.5' cy='9.5' r='1.5'/><path d='m21 15-5-5L5 20'/>"),
        Icon::Inbox => ("icon", "<path d='M4 4h16v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4z'/><path d='M4 13h4l2 3h4l2-3h4'/>"),
        Icon::Key => ("icon", "<circle cx='7.5' cy='15.5' r='4.5'/><path d='m21 2-9.6 9.6M15.5 7.5 19 11l2-2-3.5-3.5'/>"),
        Icon::Layers => ("icon", "<path d='m12 3 9 4.5-9 4.5-9-4.5L12 3z'/><path d='m3 12 9 4.5 9-4.5'/><path d='m3 16.5 9 4.5 9-4.5'/>"),
        Icon::Layout => ("icon", "<rect x='3' y='3' width='7' height='7' rx='1.5'/><rect x='14' y='3' width='7' height='7' rx='1.5'/><rect x='3' y='14' width='7' height='7' rx='1.5'/><rect x='14' y='14' width='7' height='7' rx='1.5'/>"),
        Icon::LogOut => ("icon", "<path d='M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9'/>"),
        Icon::Moon => ("icon icon-moon", "<path d='M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8z'/>"),
        Icon::Plus => ("icon", "<path d='M12 5v14M5 12h14'/>"),
        Icon::Save => ("icon", "<path d='M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z'/><path d='M17 21v-8H7v8M7 3v5h8'/>"),
        Icon::Sliders => ("icon", "<path d='M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6'/>"),
        Icon::Sun => ("icon icon-sun", "<circle cx='12' cy='12' r='4'/><path d='M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M19 5l-1.5 1.5m-11 11L5 19'/>"),
        Icon::Tag => ("icon", "<path d='M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L2 12V2h10l8.6 8.6a2 2 0 0 1 0 2.8z'/><circle cx='7' cy='7' r='1.5'/>"),
        Icon::Trash => ("icon", "<path d='M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v5M14 11v5'/>"),
        Icon::User => ("icon", "<path d='M20 21a8 8 0 0 0-16 0'/><circle cx='12' cy='8' r='4'/>"),
    };
    format!("<svg class='{class}' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='1.8' stroke-linecap='round' stroke-linejoin='round' aria-hidden='true'>{paths}</svg>")
}

pub fn document(title: &str, body: &str) -> String {
    styled_document(title, body, "", "seder-theme")
}

pub(super) fn styled_document(title: &str, body: &str, assets: &str, theme_key: &str) -> String {
    format!(
        "<!doctype html><html lang='en' data-theme-key='{theme_key}'><head><meta charset='utf-8'><meta name='viewport' content='width=device-width, initial-scale=1'><meta name='color-scheme' content='dark light'><title>{} · Seder</title><link rel='icon' href='/admin/assets/favicon.svg' type='image/svg+xml'><link rel='stylesheet' href='/admin/assets/admin.css?v=35'><link rel='stylesheet' href='/admin/assets/components.css?v=10'>{assets}<script>try{{document.documentElement.dataset.theme=localStorage.getItem(document.documentElement.dataset.themeKey)||'royal'}}catch{{document.documentElement.dataset.theme='royal'}}</script><script src='/admin/assets/admin.js?v=27' defer></script><script src='/admin/assets/components.js?v=7' defer></script></head><body>{body}</body></html>",
        escape_html(title)
    )
}

/// Collections the role may read. The sidebar lists only these, so a type the role cannot read
/// is not named to it. Computed before rendering, since the policy lookup is asynchronous.
pub(super) async fn readable_types(
    service: &application::ContentService,
    registry: &Registry,
    role: &storage::Role,
) -> std::collections::HashSet<String> {
    let mut readable = std::collections::HashSet::new();
    for key in registry.collections.keys() {
        let policy = service.resolve_policy(key, role).await;
        if policy.scope_for(application::Action::Read).allows_any() {
            readable.insert(key.clone());
        }
    }
    readable
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub fn admin_page(
    registry: &Registry,
    role: &storage::Role,
    readable: &std::collections::HashSet<String>,
    active: Option<&str>,
    title: &str,
    content: &str,
    csrf_token: &str,
) -> String {
    // The scripts offer no "New" for collections that only a source fills.
    let source_types: Vec<&str> = registry
        .sources
        .values()
        .map(|source| source.record_type.as_str())
        .collect();
    let mut body = format!(
        "<div class='admin-shell' data-source-types='{}'><aside class='admin-sidebar'><div class='sidebar-header'><a class='brand' href='/admin/dashboard' data-tooltip='Seder · Overview'><span class='brand-mark'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><span class='brand-text'><strong>Seder</strong><small>A little order.</small></span></a><button type='button' class='nav-pane__icon-btn sidebar-collapse-btn' data-sidebar-collapse aria-expanded='true' aria-label='Collapse sidebar' data-tooltip='Collapse sidebar'>{}</button></div><details class='admin-navigation' open><summary class='admin-navigation-toggle'>Menu</summary><nav aria-label='Administration'><p class='nav-label'>Workspace</p>",
        escape_html(&source_types.join(" ")),
        icon(Icon::ArrowLeft),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/dashboard' data-tooltip='Overview'>{}<span>Overview</span></a>",
        if active == Some("dashboard") {
            " active"
        } else {
            ""
        },
        icon(Icon::Layout)
    );
    let (library, content_types): (Vec<_>, Vec<_>) = registry
        .collections
        .iter()
        .filter(|(key, _)| readable.contains(key.as_str()))
        .partition(|(key, _)| key.as_str() == schema::MEDIA_TYPE);
    for (heading, item_icon, definitions) in [
        ("Content", Icon::File, content_types),
        (
            "Components",
            Icon::Layers,
            registry.components.iter().collect(),
        ),
        (
            "Vocabularies",
            Icon::Tag,
            super::editable_taxonomies(registry).collect(),
        ),
        ("Library", Icon::Image, library),
    ] {
        if definitions.is_empty() {
            continue;
        }
        let group_active = definitions
            .iter()
            .any(|(key, _)| active == Some(key.as_str()));
        let _ = write!(body, "<details class='nav-group' data-nav-group='{}'{} open><summary>{}<span>{}</span>{}</summary><div class='nav-group-items'>",
            heading.to_lowercase(),
            if group_active { " data-nav-active" } else { "" },
            icon(Icon::Folder),
            heading,
            icon(Icon::ChevronRight),
        );
        for (key, definition) in definitions {
            let escaped_name = escape_html(&definition.name);
            let _ = write!(body, "<a class='nav-link{}' href='/admin/{}' data-tooltip='{}'{}{}>{}<span>{}</span>{}</a>",
                if active == Some(key.as_str()) {
                    " active"
                } else {
                    ""
                },
                escape_html(key),
                escaped_name,
                if heading == "Content" && key.as_str() != schema::MEDIA_TYPE {
                    " data-nav-type"
                } else {
                    ""
                },
                if active == Some(key.as_str()) {
                    " aria-current='page'"
                } else {
                    ""
                },
                icon(item_icon),
                escaped_name,
                icon(Icon::ChevronRight)
            );
        }
        body.push_str("</div></details>");
    }
    if registry
        .forms
        .values()
        .any(|form| super::forms_inbox::may_read_inbox(form, role))
    {
        let forms_active = active.is_some_and(|key| key.starts_with("/forms/"));
        let _ = write!(body, "<details class='nav-group' data-nav-group='forms'{} open><summary>{}<span>Forms</span>{}</summary><div class='nav-group-items'>",
            if forms_active { " data-nav-active" } else { "" },
            icon(Icon::Inbox),
            icon(Icon::ChevronRight),
        );
        for (key, form) in registry
            .forms
            .iter()
            .filter(|(_, form)| super::forms_inbox::may_read_inbox(form, role))
        {
            let expected = format!("/forms/{key}");
            let is_active = active == Some(expected.as_str());
            let escaped_name = escape_html(&form.name);
            let _ = write!(body, "<a class='nav-link{}' href='/admin/forms/{}' data-tooltip='{}'{}>{}<span>{}</span>{}</a>",
                if is_active { " active" } else { "" },
                escape_html(key),
                escaped_name,
                if is_active {
                    " aria-current='page'"
                } else {
                    ""
                },
                icon(Icon::Inbox),
                escaped_name,
                icon(Icon::ChevronRight),
            );
        }
        body.push_str("</div></details>");
    }
    let settings_active = active == Some("/settings/schema")
        || active == Some("/settings/users")
        || active == Some("/settings/roles")
        || active == Some("/settings/audit")
        || active == Some("/settings/webhooks")
        || active == Some("/settings/sources")
        || active == Some("/settings/trash")
        || active == Some("/settings/mcp")
        || active == Some("/settings/ai")
        || active.is_some_and(|key| registry.singletons.contains_key(key));
    let _ = write!(body, "<details class='nav-group' data-nav-group='settings'{} open><summary>{}<span>Settings</span>{}</summary><div class='nav-group-items'>",
        if settings_active { " data-nav-active" } else { "" },
        icon(Icon::Sliders),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/users' data-tooltip='Users &amp; access'{}>{}<span>Users &amp; access</span>{}</a>",
        if active == Some("/settings/users") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/users") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::User),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/roles' data-tooltip='Roles &amp; permissions'{}>{}<span>Roles &amp; permissions</span>{}</a>",
        if active == Some("/settings/roles") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/roles") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Key),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/audit' data-tooltip='Audit log'{}>{}<span>Audit log</span>{}</a>",
        if active == Some("/settings/audit") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/audit") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Eye),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/webhooks' data-tooltip='Webhook deliveries'{}>{}<span>Webhook deliveries</span>{}</a>",
        if active == Some("/settings/webhooks") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/webhooks") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Eye),
        icon(Icon::ChevronRight),
    );
    if !registry.sources.is_empty() {
        let (class, current) = if active == Some("/settings/sources") {
            (" active", " aria-current='page'")
        } else {
            ("", "")
        };
        let _ = write!(body, "<a class='nav-link{class}' href='/admin/settings/sources' data-tooltip='External sources'{current}>{}<span>External sources</span>{}</a>",
            icon(Icon::Inbox),
            icon(Icon::ChevronRight),
        );
    }
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/trash' data-tooltip='Trash'{}>{}<span>Trash</span>{}</a>",
        if active == Some("/settings/trash") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/trash") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Trash),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/mcp' data-tooltip='Agent access (MCP)'{}>{}<span>Agent access (MCP)</span>{}</a>",
        if active == Some("/settings/mcp") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/mcp") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Code),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/ai' data-tooltip='AI assistant'{}>{}<span>AI assistant</span>{}</a>",
        if active == Some("/settings/ai") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/ai") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Edit),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/schema' data-tooltip='Content schema'{}>{}<span>Content schema</span>{}</a>",
        if active == Some("/settings/schema") {
            " active"
        } else {
            ""
        },
        if active == Some("/settings/schema") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::Sliders),
        icon(Icon::ChevronRight),
    );
    for (key, definition) in &registry.singletons {
        let escaped_name = escape_html(&definition.name);
        let _ = write!(body, "<a class='nav-link{}' href='/admin/settings/content/{}' data-tooltip='{}'{}>{}<span>{}</span>{}</a>",
            if active == Some(key.as_str()) {
                " active"
            } else {
                ""
            },
            escape_html(key),
            escaped_name,
            if active == Some(key.as_str()) {
                " aria-current='page'"
            } else {
                ""
            },
            icon(Icon::File),
            escaped_name,
            icon(Icon::ChevronRight)
        );
    }
    let _ = write!(body, "</div></details></nav></details><div class='sidebar-footer'><a class='nav-link{}' href='/admin/account' data-tooltip='My account'{}>{}<span>My account</span>{}</a>",
        if active == Some("/account") {
            " active"
        } else {
            ""
        },
        if active == Some("/account") {
            " aria-current='page'"
        } else {
            ""
        },
        icon(Icon::User),
        icon(Icon::ChevronRight),
    );
    let _ = write!(body, "<form method='post' action='/admin/logout'><input type='hidden' name='csrf_token' value='{}'><button class='sign-out' type='submit' data-tooltip='Sign out'>{}<span>Sign out</span></button></form></div><div class='pane-resizer' data-resize-target='sidebar' role='separator' aria-orientation='vertical' aria-label='Resize sidebar' title='Drag to resize · double-click to reset' tabindex='0'></div></aside><section class='nav-layer nav-pane' data-nav-layer='records' hidden aria-label='Records'><header class='nav-pane__header'><button type='button' class='nav-pane__icon-btn' data-nav-back aria-label='Close records pane' title='Close records pane'>{}</button><div class='nav-pane__heading'><strong data-nav-layer-title></strong><span class='nav-pane__count' data-nav-layer-count></span></div><div class='nav-pane__actions'><a class='nav-pane__icon-btn' data-nav-new href='#' aria-label='New record' title='New record'>{}</a><button type='button' class='nav-pane__icon-btn' data-nav-pane-collapse aria-label='Collapse records pane' title='Collapse records pane'>{}</button></div></header><div class='nav-pane__search'><input type='search' class='ui-input nav-pane__filter' data-nav-search placeholder='Filter records…' aria-label='Filter records' autocomplete='off'></div><div class='nav-pane__body' data-nav-records></div><footer class='nav-pane__footer'><a class='nav-pane__all-link' data-nav-all href='#'>Open full table →</a></footer><div class='pane-resizer' data-resize-target='nav-pane' role='separator' aria-orientation='vertical' aria-label='Resize records pane' title='Drag to resize · double-click to reset' tabindex='0'></div></section><div class='admin-workspace'><header class='admin-topbar'><a class='mobile-brand' href='/admin/dashboard'>Seder</a><button type='button' class='button button-secondary nav-pane-restore' data-nav-pane-expand hidden aria-label='Show records pane'>{}<span data-nav-pane-expand-label>Records</span></button><span class='topbar-note'>A quiet place for thoughtful content.</span><button type='button' class='button button-secondary ui-command-trigger' data-command-open aria-label='Quick search'><span>Search…</span><kbd class='ui-kbd'>⌘K</kbd></button>{}</header><main class='admin-main'>{}</main></div></div>{}",
        escape_html(csrf_token),
        icon(Icon::LogOut),
        icon(Icon::ArrowLeft),
        icon(Icon::Plus),
        icon(Icon::Close),
        icon(Icon::File),
        theme_toggle(),
        content,
        command_palette_dialog(),
    );
    document(title, &body)
}

pub fn theme_toggle() -> String {
    format!(
        "<span class='theme-controls' role='group' aria-label='Colour theme'><button class='theme-toggle' type='button' data-theme-choice='royal' aria-pressed='true' aria-label='Royal theme' title='Royal theme'>{}</button><button class='theme-toggle' type='button' data-theme-choice='dark' aria-pressed='false' aria-label='Dark theme' title='Dark theme'>{}</button><button class='theme-toggle' type='button' data-theme-choice='light' aria-pressed='false' aria-label='Light theme' title='Light theme'>{}</button></span>",
        icon(Icon::Crown),
        icon(Icon::Moon),
        icon(Icon::Sun)
    )
}

pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
}

pub fn button(
    variant: ButtonVariant,
    label: &str,
    symbol: Option<Icon>,
    submit: bool,
    disabled: bool,
) -> String {
    action(
        variant,
        label,
        symbol,
        submit,
        "",
        if disabled { " disabled" } else { "" },
    )
}

/// Link styled as a button, for navigation that needs no form or CSRF token.
#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
pub fn link_button(variant: ButtonVariant, label: &str, href: &str) -> String {
    let variant = match variant {
        ButtonVariant::Primary => "primary",
        ButtonVariant::Secondary => "secondary",
        ButtonVariant::Danger => "danger",
    };
    format!(
        "<a class='button button-{variant}' href='{}'><span>{}</span></a>",
        escape_html(href),
        escape_html(label)
    )
}

pub(super) fn form_action(variant: ButtonVariant, label: &str, intent: &str) -> String {
    action(
        variant,
        label,
        None,
        true,
        "",
        &format!(" name='intent' value='{}'", escape_html(intent)),
    )
}

/// Additional classes and attributes are trusted markup supplied by the caller.
#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
pub fn action(
    variant: ButtonVariant,
    label: &str,
    symbol: Option<Icon>,
    submit: bool,
    classes: &str,
    attributes: &str,
) -> String {
    let variant = match variant {
        ButtonVariant::Primary => "primary",
        ButtonVariant::Secondary => "secondary",
        ButtonVariant::Danger => "danger",
    };
    let kind = if submit { "submit" } else { "button" };
    let symbol = symbol.map_or_default(icon);
    let label = escape_html(label);
    format!(
        "<button class='button button-{variant}{classes}' type='{kind}'{attributes}>{symbol}<span>{label}</span></button>"
    )
}

/// Row-level POST action that keeps its controls on one line and carries the
/// session CSRF token. `leading` and `button` are trusted markup from the caller,
/// for example a confirmation checkbox followed by a button.
pub fn inline_form(action_url: &str, csrf_token: &str, leading: &str, button: &str) -> String {
    format!(
        "<form method='post' action='{}' class='ui-inline-form'><input type='hidden' name='csrf_token' value='{}'>{leading}{button}</form>",
        escape_html(action_url),
        escape_html(csrf_token),
    )
}

pub fn icon_action(symbol: Icon, label: &str, classes: &str, attributes: &str) -> String {
    let label = escape_html(label);
    format!(
        "<button class='icon-button{classes}' type='button' aria-label='{label}' title='{label}'{attributes}>{}</button>",
        icon(symbol)
    )
}

/// The ID, caption and extension attributes must already be escaped for HTML.
pub fn labelled_field(id: &str, caption: &str, classes: &str, attributes: &str) -> String {
    format!("<div class='field{classes}'{attributes}><label class='field-label' for='{id}'>{caption}</label>")
}

pub struct FieldFeedback {
    pub attributes: String,
    pub markup: String,
}

impl FieldFeedback {
    pub fn new<'a>(
        id: &str,
        help: Option<&str>,
        errors: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self::with_descriptions(id, help, errors, &[])
    }

    pub fn with_descriptions<'a>(
        id: &str,
        help: Option<&str>,
        errors: impl IntoIterator<Item = &'a str>,
        descriptions: &[&str],
    ) -> Self {
        use std::fmt::Write as _;

        let mut attributes = String::new();
        let mut markup = String::new();
        let mut errors = errors.into_iter().peekable();
        let invalid = errors.peek().is_some();
        let error_id = invalid.then(|| format!("{id}-error"));
        let help_id = help.map(|_| format!("{id}-help"));
        if invalid {
            attributes.push_str(" aria-invalid='true'");
        }
        let descriptions = error_id
            .iter()
            .chain(help_id.iter())
            .map(String::as_str)
            .chain(descriptions.iter().copied())
            .collect::<Vec<_>>();
        if !descriptions.is_empty() {
            let _ = write!(attributes, " aria-describedby='{}'", descriptions.join(" "));
        }
        if invalid {
            let _ = write!(markup, "<ul class='field__errors' id='{id}-error'>");
            for error in errors {
                let _ = write!(markup, "<li>{}</li>", escape_html(error));
            }
            markup.push_str("</ul>");
        }
        if let Some(help) = help {
            let _ = write!(
                markup,
                "<p class='field-note field-help' id='{id}-help'>{}</p>",
                escape_html(help)
            );
        }
        Self { attributes, markup }
    }
}

pub fn panel_start(id: &str, title: &str, metadata: Option<&str>) -> String {
    format!(
        "<section class='panel' aria-labelledby='{}'>{}",
        escape_html(id),
        panel_header(id, title, metadata),
    )
}

fn panel_header(id: &str, title: &str, metadata: Option<&str>) -> String {
    let metadata = metadata.map_or_default(|value| format!("<span>{}</span>", escape_html(value)));
    format!(
        "<div class='panel-header'><h2 id='{}'>{}</h2>{metadata}</div>",
        escape_html(id),
        escape_html(title)
    )
}

pub enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Danger,
}

#[expect(clippy::needless_pass_by_value, reason = "callers hand over ownership")]
pub fn badge(label: &str, tone: BadgeTone) -> String {
    let modifier = match tone {
        BadgeTone::Neutral => "",
        BadgeTone::Accent => " badge--accent",
        BadgeTone::Success => " badge--success",
        BadgeTone::Danger => " badge--danger",
    };
    format!(
        "<span class='badge{modifier}'>{}</span>",
        escape_html(label)
    )
}

pub fn alert(classes: &str, message: &str) -> String {
    format!(
        "<div class='alert{classes}' role='alert'>{}<p>{}</p></div>",
        icon(Icon::Alert),
        escape_html(message),
    )
}

pub fn validation_alert(errors: &[&str]) -> String {
    let items = errors.iter().fold(String::new(), |mut out, error| {
        let _ = write!(out, "<li>{}</li>", escape_html(error));
        out
    });
    format!(
        "<div class='alert' role='alert'>{}<div><h2>Please correct these errors</h2><ul>{items}</ul></div></div>",
        icon(Icon::Alert)
    )
}

/// The classes, attributes and body are trusted markup supplied by the caller.
pub fn dialog(id: &str, classes: &str, labelled_by: &str, attributes: &str, body: &str) -> String {
    format!(
        "<dialog class='ui-dialog{classes}' id='{}' aria-labelledby='{}'{attributes}>{body}</dialog>",
        escape_html(id),
        escape_html(labelled_by),
    )
}

/// Renders a slide-over drawer dialog with a sticky header and scrollable body.
pub fn drawer(
    id: &str,
    heading_id: &str,
    title: &str,
    subtitle: Option<&str>,
    attributes: &str,
    body: &str,
) -> String {
    let subtitle =
        subtitle.map_or_default(|text| format!("<p class='field-note'>{}</p>", escape_html(text)));
    let close = icon_action(Icon::Close, "Close", "", " data-close-dialog");
    let content = format!(
        "<div class='ui-drawer__header'><div><h2 id='{}'>{}</h2>{subtitle}</div>{close}</div><div class='ui-drawer__body'>{body}</div>",
        escape_html(heading_id),
        escape_html(title),
    );
    dialog(
        id,
        " ui-dialog--drawer ui-drawer",
        heading_id,
        attributes,
        &content,
    )
}

/// Renders a data table with trusted header and row cell markup.
pub fn data_table(class: &str, headers: &[&str], rows: &str) -> String {
    let head = headers.iter().fold(String::new(), |mut out, header| {
        let _ = write!(out, "<th scope='col'>{header}</th>");
        out
    });
    let table = format!(
        "<table class='{class}'><thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table>"
    );
    if class.split_whitespace().any(|name| name == "ui-table") {
        format!("<div class='ui-table-scroll'>{table}</div>")
    } else {
        table
    }
}

/// Renders a quiet typographic summary strip of key metrics.
pub fn stat_grid(aria_label: &str, items: &[(&str, String, Option<&str>)]) -> String {
    let mut html = format!(
        "<section class='ui-stat-grid' aria-label='{}'>",
        escape_html(aria_label)
    );
    for (label, value, note) in items {
        let note_html = note.map_or_default(|text| {
            format!("<span class='ui-stat__note'>{}</span>", escape_html(text))
        });
        let _ = write!(html, "<div class='ui-stat'><span class='ui-stat__label'>{}</span><strong class='ui-stat__value'>{}</strong>{note_html}</div>",
            escape_html(label),
            escape_html(value),
        );
    }
    html.push_str("</section>");
    html
}

/// Renders a user or actor identity with an avatar monogram, name, optional trusted badge markup, and metadata.
pub fn identity(name: &str, meta: &str, badges: &str, small: bool) -> String {
    let initial = name
        .chars()
        .find(|ch| ch.is_alphanumeric())
        .map_or_else(|| String::from("?"), |ch| ch.to_uppercase().to_string());
    let avatar_class = if small {
        "avatar avatar--small"
    } else {
        "avatar"
    };
    let meta_html = if meta.is_empty() {
        String::new()
    } else {
        format!(
            "<span class='ui-identity__meta'>{}</span>",
            escape_html(meta)
        )
    };
    format!(
        "<div class='ui-identity'><span class='{avatar_class}' aria-hidden='true'>{}</span><div class='ui-identity__body'><span class='ui-identity__name'><span>{}</span>{badges}</span>{meta_html}</div></div>",
        escape_html(&initial),
        escape_html(name),
    )
}

/// Renders a humanist two-column settings section (context on the left, controls on the right).
pub fn setting_section(id: &str, heading: &str, description: &str, body: &str) -> String {
    let heading_id = format!("{}-heading", escape_html(id));
    format!(
        "<section class='ui-setting-section' id='{}' aria-labelledby='{heading_id}'><div class='ui-setting-section__aside'><h2 id='{heading_id}'>{}</h2><p>{}</p></div><div class='ui-setting-section__body'>{body}</div></section>",
        escape_html(id),
        escape_html(heading),
        escape_html(description),
    )
}

/// Renders a one-time secret reveal banner with a click-to-copy button.
pub fn secret_banner(heading: &str, note: &str, secret: &str) -> String {
    let secret_html = escape_html(secret);
    format!(
        "<section class='ui-secret-banner' role='status'><div class='ui-secret-banner__header'><strong>{}</strong></div><p class='ui-secret-banner__note'>{}</p><div class='ui-secret-banner__value'><code>{secret_html}</code><button type='button' class='button button-secondary button-small' data-copy-value='{secret_html}'>Copy</button></div></section>",
        escape_html(heading),
        escape_html(note),
    )
}

/// Renders a calm inline status confirmation banner.
pub fn notice(message: &str) -> String {
    format!(
        "<div class='ui-notice' role='status'><p>{}</p></div>",
        escape_html(message),
    )
}

/// Renders a media thumbnail gallery card for `.ui-media-grid`.
pub fn media_card(
    href: &str,
    thumb_html: &str,
    title: &str,
    meta: &str,
    badge_html: &str,
) -> String {
    format!(
        "<a class='ui-media-card' href='{}'><div class='ui-media-card__thumb'>{thumb_html}</div><div class='ui-media-card__body'><span class='ui-media-card__title'>{}</span><div class='ui-media-card__meta'><span>{}</span>{badge_html}</div></div></a>",
        escape_html(href),
        escape_html(title),
        escape_html(meta),
    )
}

/// Renders the shared global command palette dialog (`#command-palette`).
pub fn command_palette_dialog() -> String {
    String::from(
        "<dialog class='ui-dialog ui-command-dialog' id='command-palette' aria-label='Quick search'><div class='ui-command-dialog__header'><input class='ui-command-dialog__input' type='search' placeholder='Jump to a page, content type, or record…' aria-label='Search workspace' autocomplete='off' data-command-input><kbd class='ui-kbd'>Esc</kbd></div><div class='ui-command-dialog__results' role='listbox' aria-label='Search results' data-command-results></div><div class='ui-command-dialog__footer'><span><kbd class='ui-kbd'>↑</kbd> <kbd class='ui-kbd'>↓</kbd> Navigate</span><span><kbd class='ui-kbd'>↵</kbd> Open</span><span><kbd class='ui-kbd'>Esc</kbd> Close</span></div></dialog>",
    )
}

pub fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Renders JSON as a foldable tree of `<details>` elements. Containers
/// deeper than `open_depth` start collapsed.
pub fn json_tree(value: &serde_json::Value, open_depth: usize) -> String {
    let mut html = String::from("<div class='json-tree' data-json-tree>");
    json_node(&mut html, None, value, true, 0, open_depth);
    html.push_str("</div>");
    html
}

fn json_node(
    html: &mut String,
    key: Option<&str>,
    value: &serde_json::Value,
    last: bool,
    depth: usize,
    open_depth: usize,
) {
    use serde_json::Value;
    let key = key.map_or_default(|key| {
        format!(
            "<span class='json-key'>{}</span><span class='json-punct'>: </span>",
            escape_html(&Value::from(key).to_string())
        )
    });
    let comma = if last {
        ""
    } else {
        "<span class='json-punct'>,</span>"
    };
    let (open, close, count, children): (_, _, _, Vec<(Option<&str>, &Value)>) = match value {
        Value::Object(map) if !map.is_empty() => (
            "{",
            "}",
            format!(
                "{} {}",
                map.len(),
                if map.len() == 1 { "key" } else { "keys" }
            ),
            map.iter()
                .map(|(key, value)| (Some(key.as_str()), value))
                .collect(),
        ),
        Value::Array(items) if !items.is_empty() => (
            "[",
            "]",
            format!(
                "{} {}",
                items.len(),
                if items.len() == 1 { "item" } else { "items" }
            ),
            items.iter().map(|value| (None, value)).collect(),
        ),
        _ => {
            let class = match value {
                Value::String(_) => "json-string",
                Value::Number(_) => "json-number",
                Value::Bool(_) => "json-boolean",
                Value::Null => "json-null",
                _ => "json-punct",
            };
            let _ = write!(
                html,
                "<div class='json-line'>{key}<span class='{class}'>{}</span>{comma}</div>",
                escape_html(&value.to_string())
            );
            return;
        }
    };
    let _ = write!(html, "<details class='json-node'{}><summary>{key}<span class='json-punct'>{open}</span><span class='json-folded'> <span class='json-count'>{count}</span> <span class='json-punct'>{close}</span>{comma}</span></summary><div class='json-children'>",
        if depth < open_depth { " open" } else { "" }
    );
    let total = children.len();
    for (index, (child_key, child)) in children.into_iter().enumerate() {
        json_node(
            html,
            child_key,
            child,
            index + 1 == total,
            depth + 1,
            open_depth,
        );
    }
    let _ = write!(html, "</div><div class='json-line json-close'><span class='json-punct'>{close}</span>{comma}</div></details>"
    );
}
