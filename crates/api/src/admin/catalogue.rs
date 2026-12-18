mod stories;

use super::ui::{escape_html, icon, styled_document, theme_toggle, Icon};
use axum::response::Html;
use std::fmt::Write as _;

struct Control {
    label: &'static str,
    action: &'static str,
    options: &'static [(&'static str, &'static str)],
}

impl Control {
    const fn new(
        label: &'static str,
        action: &'static str,
        options: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            label,
            action,
            options,
        }
    }

    fn render(&self, out: &mut String) {
        let Self {
            label,
            action,
            options,
        } = self;
        if *action == "label" {
            let _ = write!(out, "<label class='studio-option'><span>{label}</span><input type='text' value='Save draft' maxlength='45' data-control='{action}'></label>");
            return;
        }
        if options.is_empty() {
            let _ = write!(out, "<label class='studio-option'><span>{label}</span><input type='checkbox' data-control='{action}'></label>");
            return;
        }
        let _ = write!(
            out,
            "<label class='studio-option'><span>{label}</span><select data-control='{action}'>"
        );
        for (value, name) in *options {
            let _ = write!(out, "<option value='{value}'>{name}</option>");
        }
        out.push_str("</select></label>");
    }
}

struct Story {
    id: &'static str,
    name: &'static str,
    purpose: &'static str,
    origin: &'static str,
    markup: String,
    controls: &'static [Control],
}

impl Story {
    fn render(&self, group: &str, out: &mut String) {
        let Self {
            id,
            name,
            purpose,
            origin,
            markup,
            controls,
        } = self;
        let _ = write!(out,
            "<article class='studio-story' id='{id}' data-story>
                <header class='studio-story__header'>
                    <p class='studio-kicker'>{group}</p>
                    <div class='studio-story__title'><h1 tabindex='-1'>{name}</h1><span>{origin}</span></div>
                    <p>{purpose}</p>
                </header>
                <div class='studio-workbench'>
                    <section class='studio-preview' aria-label='Live preview'>
                        <div class='studio-bar'>
                            <h2>Preview</h2>
                            <div class='studio-width' role='group' aria-label='Preview width'>
                                <button type='button' data-width='full' aria-pressed='true'>Full</button>
                                <button type='button' data-width='compact' aria-pressed='false'>Compact</button>
                            </div>
                        </div>
                        <div class='studio-stage'>
                            <div class='studio-specimen' data-specimen>{markup}</div>
                        </div>
                    </section>
                    <section class='studio-controls' aria-label='Controls'>
                        <div class='studio-bar'><h2>Controls</h2><button class='studio-text-action' type='button' data-reset>Reset</button></div>
                        <div class='studio-controls__body'>");
        if controls.is_empty() {
            out.push_str("<p>Use the preview to inspect this example.</p>");
        }
        for control in *controls {
            control.render(out);
        }
        let _ = write!(out,
            "</div></section></div>
             <section class='studio-source' aria-label='HTML source'>
                 <div class='studio-bar'><h2>HTML</h2><button class='studio-text-action' type='button' data-copy>Copy HTML</button></div>
                 <pre tabindex='0'><code data-source>{}</code></pre>
                 <span class='sr-only' role='status' data-copy-status></span>
             </section>
            </article>", escape_html(markup));
    }
}

pub(super) async fn page() -> Html<String> {
    let groups = stories::groups();
    let mut navigation = String::new();
    let mut pages = String::new();
    for (group, entries) in groups {
        let open = if matches!(group, "Foundations" | "Atoms") {
            " open"
        } else {
            ""
        };
        let count = entries.len();
        let _ = write!(
            navigation,
            "<details class='studio-nav__group' data-story-group{open}><summary><span data-group-name>{group}</span><span class='studio-nav__count'>{count}</span></summary><ul>"
        );
        for story in entries {
            let _ = write!(
                navigation,
                "<li><a href='#{}' data-story-link>{}</a></li>",
                story.id, story.name
            );
            story.render(group, &mut pages);
        }
        navigation.push_str("</ul></details>");
    }
    let body = format!(
        "<div class='studio' data-studio>
            <header class='studio-topbar'>
                <a class='studio-brand' href='/design-system'><span class='brand-mark' aria-hidden='true'><svg viewBox='0 0 128 128' fill='currentColor' aria-hidden='true'><path fill-rule='evenodd' d='M19 18Q29 31 49 31H85C99 31 106 48 106 64C106 93 88 111 64 111C27 111 11 69 36 48C22 46 25 35 19 18ZM60 47H53C43 47 36 55 36 65C36 81 49 93 66 93C83 93 93 82 93 67C93 55 85 47 73 47V69L66.5 62.5 60 69Z'/></svg></span><strong>Seder</strong></a>
                <span class='studio-topbar__name'>Component catalogue</span>
                <div class='studio-topbar__tools'>
                    <button class='studio-text-action studio-topbar__menu' type='button' aria-controls='studio-navigation' aria-expanded='false' data-menu>{} Browse</button>
                    {}
                </div>
            </header>
            <div class='studio-layout'>
                <aside class='studio-sidebar'>
                    <nav id='studio-navigation' class='studio-nav' aria-label='Component catalogue'>
                        <label class='studio-search'><span class='sr-only'>Find a component</span><input type='search' placeholder='Find a component' autocomplete='off' data-filter></label>
                        {navigation}
                        <p class='studio-nav__empty' data-no-results hidden>No matching components.</p>
                    </nav>
                </aside>
                <main class='studio-main' id='main-content'>{pages}</main>
            </div>
        </div>",
        icon(Icon::Layout),
        theme_toggle()
    );
    Html(styled_document(
        "Component catalogue",
        &body,
        &format!("<link rel='stylesheet' href='/admin/assets/catalogue.css?v=2'><script src='/admin/assets/catalogue.js?v=2' defer></script>{}", super::RICH_TEXT_ASSET),
        "seder-catalogue-theme",
    ))
}
