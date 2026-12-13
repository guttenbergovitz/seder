use crate::{validate::FieldError, value::is_valid_web_url};
use serde_json::{Map, Value};

const MAX_DEPTH: usize = 16;
const MAX_NODES: usize = 2_048;
const MAX_TEXT_LENGTH: usize = 100_000;
const MAX_LINK_LENGTH: usize = 2_048;
const MAX_ALT_LENGTH: usize = 1_000;
const MAX_CAPTION_LENGTH: usize = 500;

/// How an image node's media reference is delivered (ADR 0051).
pub struct ImageSource {
    pub url: String,
    /// The media item's own alternative text, used when the node has none.
    pub alt: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
}

/// Looks up how an image node's media ID is delivered.
pub type ImageResolver<'r> = &'r dyn Fn(&str) -> Option<ImageSource>;

pub fn validate(document: &Value, path: &str) -> Result<(), FieldError> {
    let mut writer = DocumentWriter::default();
    writer.node(document, path, Kind::Document, 0)
}

/// Renders escaped HTML. Image nodes are omitted; use [`render_html_with`]
/// to deliver them.
pub fn render_html(document: &Value, path: &str) -> Result<String, FieldError> {
    render_html_with(document, path, &|_| None)
}

/// Renders escaped HTML, delivering image nodes through `resolve`. A node
/// whose media item `resolve` does not return is omitted, so unpublished
/// media never appear.
pub fn render_html_with(
    document: &Value,
    path: &str,
    resolve: ImageResolver<'_>,
) -> Result<String, FieldError> {
    let mut writer = DocumentWriter {
        html: Some(String::new()),
        resolve: Some(resolve),
        ..DocumentWriter::default()
    };
    writer.node(document, path, Kind::Document, 0)?;
    Ok(writer.html.unwrap_or_default())
}

/// Media IDs referenced by image nodes, with the path of each `media`
/// attribute. Malformed nodes are skipped; validation reports them.
pub fn media_references(document: &Value, path: &str) -> Vec<(String, String)> {
    fn walk(value: &Value, path: &str, found: &mut Vec<(String, String)>) {
        let Some(object) = value.as_object() else {
            return;
        };
        if object.get("type").and_then(Value::as_str) == Some("image") {
            if let Some(id) = object
                .get("attrs")
                .and_then(|attrs| attrs.get("media"))
                .and_then(Value::as_str)
            {
                found.push((format!("{path}.attrs.media"), id.to_string()));
            }
            return;
        }
        if let Some(Value::Array(children)) = object.get("content") {
            for (index, child) in children.iter().enumerate() {
                walk(child, &format!("{path}.content[{index}]"), found);
            }
        }
    }
    let mut found = Vec::new();
    walk(document, path, &mut found);
    found
}

#[derive(Clone, Copy)]
enum Kind {
    Document,
    Block,
    Inline,
    ListItem,
    Paragraph,
}

impl Kind {
    fn allows(self, node: &str) -> bool {
        match self {
            Self::Document => node == "doc",
            Self::Block => matches!(
                node,
                "paragraph" | "heading" | "blockquote" | "bulletList" | "orderedList" | "image"
            ),
            Self::Inline => matches!(node, "text" | "hardBreak"),
            Self::ListItem => node == "listItem",
            Self::Paragraph => node == "paragraph",
        }
    }
}

#[derive(Default)]
struct DocumentWriter<'r> {
    html: Option<String>,
    resolve: Option<ImageResolver<'r>>,
    nodes: usize,
    text_length: usize,
}

impl DocumentWriter<'_> {
    fn node(
        &mut self,
        value: &Value,
        path: &str,
        expected: Kind,
        depth: usize,
    ) -> Result<(), FieldError> {
        if depth > MAX_DEPTH {
            return Err(error(path, format!("rich text depth exceeds {MAX_DEPTH}")));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(error(path, format!("rich text exceeds {MAX_NODES} nodes")));
        }
        let object = object(value, path)?;
        let node = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !expected.allows(node) {
            return Err(error(
                &format!("{path}.type"),
                "unexpected rich text node at this position",
            ));
        }
        if matches!(expected, Kind::Inline) {
            return self.inline(object, node, path);
        }
        if node == "image" {
            return self.image(object, path);
        }
        self.container(object, node, path, depth)
    }

    fn container(
        &mut self,
        node: &Map<String, Value>,
        kind: &str,
        path: &str,
        depth: usize,
    ) -> Result<(), FieldError> {
        let allows_attributes = matches!(kind, "heading" | "orderedList");
        check_keys(
            node,
            path,
            if allows_attributes {
                &["type", "content", "attrs"]
            } else {
                &["type", "content"]
            },
        )?;
        let (tag, children, required) = match kind {
            "doc" => ("", Kind::Block, true),
            "paragraph" => ("p", Kind::Inline, false),
            "heading" => (heading_tag(node, path)?, Kind::Inline, false),
            "blockquote" => ("blockquote", Kind::Block, true),
            "bulletList" => ("ul", Kind::ListItem, true),
            "orderedList" => ("ol", Kind::ListItem, true),
            "listItem" => ("li", Kind::Block, true),
            _ => return Err(error(path, "unsupported rich text container")),
        };
        let content_path = format!("{path}.content");
        let content = match node.get("content") {
            Some(Value::Array(items)) if !required || !items.is_empty() => items.as_slice(),
            None if !required => &[],
            _ => {
                return Err(error(
                    &content_path,
                    if required {
                        "expected a non-empty array of nodes"
                    } else {
                        "expected an array of nodes"
                    },
                ))
            }
        };
        if !tag.is_empty() {
            self.write("<");
            self.write(tag);
            if kind == "orderedList" {
                let start = ordered_list_start(node, path)?;
                if start != 1 {
                    self.write(&format!(" start=\"{start}\""));
                }
            }
            self.write(">");
        }
        for (index, child) in content.iter().enumerate() {
            let expected = if kind == "listItem" && index == 0 {
                Kind::Paragraph
            } else {
                children
            };
            self.node(
                child,
                &format!("{content_path}[{index}]"),
                expected,
                depth + 1,
            )?;
        }
        if !tag.is_empty() {
            self.close(tag);
        }
        Ok(())
    }

    fn inline(
        &mut self,
        node: &Map<String, Value>,
        kind: &str,
        path: &str,
    ) -> Result<(), FieldError> {
        let text = if kind == "text" {
            check_keys(node, path, &["type", "text", "marks"])?;
            let text_path = format!("{path}.text");
            let text = node
                .get("text")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| error(&text_path, "expected a non-empty string"))?;
            self.text_length += text.chars().count();
            if self.text_length > MAX_TEXT_LENGTH {
                return Err(error(
                    &text_path,
                    format!("rich text exceeds {MAX_TEXT_LENGTH} Unicode scalar values"),
                ));
            }
            Some(text)
        } else {
            check_keys(node, path, &["type", "marks"])?;
            None
        };

        let marks_path = format!("{path}.marks");
        let marks = match node.get("marks") {
            None => &[][..],
            Some(Value::Array(marks)) if marks.len() <= 3 => marks.as_slice(),
            _ => {
                return Err(error(
                    &marks_path,
                    "expected an array of at most three marks",
                ))
            }
        };
        let mut opened = Vec::with_capacity(marks.len());
        for (index, mark) in marks.iter().enumerate() {
            let mark_path = format!("{marks_path}[{index}]");
            let mark = object(mark, &mark_path)?;
            let tag = match mark.get("type").and_then(Value::as_str) {
                Some("bold") => "strong",
                Some("italic") => "em",
                Some("link") => "a",
                _ => {
                    return Err(error(
                        &format!("{mark_path}.type"),
                        "unsupported rich text mark",
                    ))
                }
            };
            if opened.contains(&tag) {
                return Err(error(&mark_path, "duplicate rich text mark"));
            }
            if tag == "a" {
                check_keys(mark, &mark_path, &["type", "attrs"])?;
                let href = link_address(mark, &mark_path)?;
                self.write("<a href=\"");
                self.escaped(href);
                self.write("\">");
            } else {
                check_keys(mark, &mark_path, &["type"])?;
                self.write("<");
                self.write(tag);
                self.write(">");
            }
            opened.push(tag);
        }
        if let Some(text) = text {
            self.escaped(text);
        } else {
            self.write("<br>");
        }
        for tag in opened.into_iter().rev() {
            self.close(tag);
        }
        Ok(())
    }

    /// A block image: `attrs.media` names a media record; optional `alt`
    /// and `caption` belong to this use (ADR 0051).
    fn image(&mut self, node: &Map<String, Value>, path: &str) -> Result<(), FieldError> {
        check_keys(node, path, &["type", "attrs"])?;
        let attrs_path = format!("{path}.attrs");
        let attrs = node
            .get("attrs")
            .and_then(Value::as_object)
            .ok_or_else(|| error(&attrs_path, "expected image attributes"))?;
        check_keys(attrs, &attrs_path, &["media", "alt", "caption"])?;
        let media = attrs
            .get("media")
            .and_then(Value::as_str)
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 64
                    && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
            .ok_or_else(|| error(&format!("{attrs_path}.media"), "expected a media record ID"))?;
        let text = |key: &str, max: usize| -> Result<Option<&str>, FieldError> {
            match attrs.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) if text.chars().count() <= max => Ok(Some(text.as_str())),
                _ => Err(error(
                    &format!("{attrs_path}.{key}"),
                    format!("expected text of at most {max} characters"),
                )),
            }
        };
        let alt = text("alt", MAX_ALT_LENGTH)?;
        let caption =
            text("caption", MAX_CAPTION_LENGTH)?.filter(|caption| !caption.trim().is_empty());
        self.text_length += alt.map_or(0, |alt| alt.chars().count())
            + caption.map_or(0, |caption| caption.chars().count());
        if self.text_length > MAX_TEXT_LENGTH {
            return Err(error(
                &attrs_path,
                format!("rich text exceeds {MAX_TEXT_LENGTH} Unicode scalar values"),
            ));
        }
        let Some(source) = self.resolve.and_then(|resolve| resolve(media)) else {
            return Ok(());
        };
        let alt = alt.map(str::to_string).or(source.alt).unwrap_or_default();
        let mut tag = String::new();
        self.write("<figure><img src=\"");
        self.escaped(&source.url);
        self.write("\" alt=\"");
        self.escaped(&alt);
        self.write("\"");
        if let (Some(width), Some(height)) = (source.width, source.height) {
            tag.push_str(&format!(" width=\"{width}\" height=\"{height}\""));
        }
        tag.push_str(" loading=\"lazy\">");
        self.write(&tag);
        if let Some(caption) = caption {
            self.write("<figcaption>");
            self.escaped(caption);
            self.write("</figcaption>");
        }
        self.write("</figure>");
        Ok(())
    }

    fn close(&mut self, tag: &str) {
        self.write("</");
        self.write(tag);
        self.write(">");
    }

    fn write(&mut self, text: &str) {
        if let Some(html) = &mut self.html {
            html.push_str(text);
        }
    }

    fn escaped(&mut self, text: &str) {
        if let Some(html) = &mut self.html {
            for character in text.chars() {
                match character {
                    '&' => html.push_str("&amp;"),
                    '<' => html.push_str("&lt;"),
                    '>' => html.push_str("&gt;"),
                    '"' => html.push_str("&quot;"),
                    '\'' => html.push_str("&#39;"),
                    _ => html.push(character),
                }
            }
        }
    }
}

fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, FieldError> {
    value
        .as_object()
        .ok_or_else(|| error(path, "expected a rich text object"))
}

fn check_keys(object: &Map<String, Value>, path: &str, allowed: &[&str]) -> Result<(), FieldError> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(error(
            &format!("{path}.{key}"),
            "unknown rich text property",
        ));
    }
    Ok(())
}

fn heading_tag(node: &Map<String, Value>, path: &str) -> Result<&'static str, FieldError> {
    let attrs_path = format!("{path}.attrs");
    let attrs = node
        .get("attrs")
        .and_then(Value::as_object)
        .ok_or_else(|| error(&attrs_path, "expected heading attributes"))?;
    check_keys(attrs, &attrs_path, &["level"])?;
    match attrs.get("level").and_then(Value::as_u64) {
        Some(2) => Ok("h2"),
        Some(3) => Ok("h3"),
        Some(4) => Ok("h4"),
        _ => Err(error(
            &format!("{attrs_path}.level"),
            "expected heading level 2, 3 or 4",
        )),
    }
}

fn ordered_list_start(node: &Map<String, Value>, path: &str) -> Result<u64, FieldError> {
    let attrs_path = format!("{path}.attrs");
    let Some(attrs) = node.get("attrs") else {
        return Ok(1);
    };
    let attrs = object(attrs, &attrs_path)?;
    check_keys(attrs, &attrs_path, &["start"])?;
    match attrs.get("start") {
        None => Ok(1),
        Some(start) => start
            .as_u64()
            .filter(|start| (1..=i32::MAX as u64).contains(start))
            .ok_or_else(|| {
                error(
                    &format!("{attrs_path}.start"),
                    "expected a positive 32-bit list start",
                )
            }),
    }
}

fn link_address<'a>(mark: &'a Map<String, Value>, path: &str) -> Result<&'a str, FieldError> {
    let attrs_path = format!("{path}.attrs");
    let attrs = mark
        .get("attrs")
        .and_then(Value::as_object)
        .ok_or_else(|| error(&attrs_path, "expected link attributes"))?;
    check_keys(attrs, &attrs_path, &["href"])?;
    attrs
        .get("href")
        .and_then(Value::as_str)
        .filter(|href| {
            if href.len() > MAX_LINK_LENGTH {
                return false;
            }
            if (href.starts_with('/') && !href.starts_with("//")) || href.starts_with('#') {
                return is_valid_web_url(&format!("https://example.invalid{href}"));
            }
            is_valid_web_url(href)
        })
        .ok_or_else(|| {
            error(
                &format!("{attrs_path}.href"),
                "expected an HTTP or HTTPS URL, a root-relative path or a fragment",
            )
        })
}

fn error(path: &str, message: impl Into<String>) -> FieldError {
    FieldError {
        path: path.to_string(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(content: Value) -> Value {
        json!({"type": "doc", "content": content})
    }

    fn paragraph(text: &str) -> Value {
        json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn renders_escaped_html_and_keeps_unicode() {
        let value = doc(json!([
            {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Zażółć <gęślą>"}]},
            {"type": "paragraph", "content": [
                {"type": "text", "text": "a & \"b\"", "marks": [{"type": "bold"}, {"type": "link", "attrs": {"href": "https://example.com/?a=1&b=2"}}]},
                {"type": "hardBreak"}
            ]},
            {"type": "orderedList", "attrs": {"start": 3}, "content": [{"type": "listItem", "content": [paragraph("x")]}]}
        ]));
        assert_eq!(
            render_html(&value, "body").unwrap(),
            "<h2>Zażółć &lt;gęślą&gt;</h2><p><strong><a href=\"https://example.com/?a=1&amp;b=2\">a &amp; &quot;b&quot;</a></strong><br></p><ol start=\"3\"><li><p>x</p></li></ol>"
        );
    }

    #[test]
    fn rejects_unsupported_content() {
        let bad_link = |href: &str| {
            doc(json!([{"type": "paragraph", "content": [
            {"type": "text", "text": "x", "marks": [{"type": "link", "attrs": {"href": href}}]}]}]))
        };
        for value in [
            json!("<p>raw html</p>"),
            doc(json!([])),
            doc(json!([{"type": "image"}])),
            doc(json!([{"type": "paragraph", "attrs": {"class": "x"}}])),
            doc(json!([{"type": "heading", "attrs": {"level": 1}, "content": []}])),
            doc(
                json!([{"type": "paragraph", "content": [{"type": "text", "text": "x", "marks": [{"type": "code"}]}]}]),
            ),
            doc(
                json!([{"type": "bulletList", "content": [{"type": "listItem", "content": [{"type": "blockquote", "content": [paragraph("x")]}]}]}]),
            ),
            bad_link("javascript:alert(1)"),
            bad_link("//evil.example"),
        ] {
            assert!(validate(&value, "body").is_err(), "{value}");
        }
        assert!(validate(&bad_link("/path#frag"), "body").is_ok());
    }

    #[test]
    fn image_nodes_store_ids_and_render_per_use_text() {
        let image = |attrs: Value| json!({"type": "image", "attrs": attrs});
        let value = doc(json!([
            image(json!({"media": "abc123", "alt": "Pier \"North\"", "caption": "<b>Gdańsk</b> at dusk"})),
            {"type": "blockquote", "content": [image(json!({"media": "def456"}))]},
            image(json!({"media": "gone"}))
        ]));
        assert!(validate(&value, "body").is_ok());
        assert_eq!(
            media_references(&value, "body"),
            [
                (
                    "body.content[0].attrs.media".to_string(),
                    "abc123".to_string()
                ),
                (
                    "body.content[1].content[0].attrs.media".to_string(),
                    "def456".to_string()
                ),
                (
                    "body.content[2].attrs.media".to_string(),
                    "gone".to_string()
                ),
            ]
        );
        let html = render_html_with(&value, "body", &|id| match id {
            "abc123" => Some(ImageSource {
                url: "/media/abc123/original.png".into(),
                alt: Some("ignored".into()),
                width: Some(3),
                height: Some(2),
            }),
            "def456" => Some(ImageSource {
                url: "/m/d.png".into(),
                alt: Some("Library alt".into()),
                width: None,
                height: None,
            }),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            html,
            "<figure><img src=\"/media/abc123/original.png\" alt=\"Pier &quot;North&quot;\" width=\"3\" height=\"2\" loading=\"lazy\"><figcaption>&lt;b&gt;Gdańsk&lt;/b&gt; at dusk</figcaption></figure><blockquote><figure><img src=\"/m/d.png\" alt=\"Library alt\" loading=\"lazy\"></figure></blockquote>"
        );
        assert_eq!(
            render_html(&value, "body").unwrap(),
            "<blockquote></blockquote>"
        );

        for invalid in [
            image(json!({"src": "https://example.com/x.png", "media": "a"})),
            image(json!({"media": "../x"})),
            image(json!({})),
            image(json!({"media": "a", "alt": 3})),
            image(json!({"media": "a", "caption": "x".repeat(501)})),
            json!({"type": "image", "attrs": {"media": "a"}, "content": []}),
            json!({"type": "paragraph", "content": [image(json!({"media": "a"}))]}),
        ] {
            assert!(
                validate(&doc(json!([invalid.clone()])), "body").is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn enforces_bounds() {
        let mut nested = paragraph("x");
        for _ in 0..MAX_DEPTH {
            nested = json!({"type": "blockquote", "content": [nested]});
        }
        assert!(validate(&doc(json!([nested])), "body").is_err());
        let many = vec![paragraph("x"); MAX_NODES];
        assert!(validate(&doc(Value::Array(many)), "body").is_err());
        assert!(validate(
            &doc(json!([paragraph(&"ż".repeat(MAX_TEXT_LENGTH))])),
            "body"
        )
        .is_ok());
        assert!(validate(
            &doc(json!([paragraph(&"ż".repeat(MAX_TEXT_LENGTH + 1))])),
            "body"
        )
        .is_err());
    }
}
