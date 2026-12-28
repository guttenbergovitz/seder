//! `ProseMirror`-compatible structured rich text and standalone table validation and rendering (ADR 0051, ADR 0053, ADR 0056, ADR 0081).

use crate::{validate::FieldError, value::is_valid_web_url};
use serde_json::{Map, Value};
use std::fmt::Write as _;

const MAX_DEPTH: usize = 16;
const MAX_NODES: usize = 2_048;
const MAX_TEXT_LENGTH: usize = 100_000;
const MAX_LINK_LENGTH: usize = 2_048;
const MAX_ALT_LENGTH: usize = 1_000;
const MAX_CAPTION_LENGTH: usize = 500;
/// Record cards in one document: as many as `?expand=` returns for a field.
pub const MAX_RECORD_CARDS: usize = 50;
/// Maximum number of rows permitted in a rich-text or standalone table.
pub const MAX_TABLE_ROWS: usize = 100;
/// Maximum number of columns permitted in a rich-text or standalone table.
pub const MAX_TABLE_COLUMNS: usize = 20;

/// Where header cells must appear in a table field (ADR 0053).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HeaderCells {
    /// No header cells are permitted.
    None,
    /// Only the first row contains header cells.
    Row,
    /// Only the first column contains header cells.
    Column,
    /// Both the first row and the first column contain header cells.
    Both,
}

/// What a table may contain. Rich text tables use [`TableRules::RICH_TEXT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRules {
    /// Whether links are allowed inside table cells.
    pub links: bool,
    /// Whether block images are allowed inside table cells.
    pub images: bool,
    /// Required header placement; `None` lets editors choose.
    pub header: Option<HeaderCells>,
    /// Maximum permitted number of rows.
    pub max_rows: usize,
    /// Maximum permitted number of columns.
    pub max_columns: usize,
    /// Whether the table may declare a caption attribute.
    pub caption: bool,
}

impl TableRules {
    /// Default rules applied to tables embedded inside `richtext` documents.
    pub const RICH_TEXT: Self = Self {
        links: true,
        images: true,
        header: None,
        max_rows: MAX_TABLE_ROWS,
        max_columns: MAX_TABLE_COLUMNS,
        caption: true,
    };
}

/// Validates a standalone table, such as a `table` field value.
///
/// # Errors
///
/// Returns a [`FieldError`] if `table` is not a valid table node or violates `rules`.
pub fn validate_table(table: &Value, path: &str, rules: TableRules) -> Result<(), FieldError> {
    let mut writer = DocumentWriter {
        root_table: rules,
        ..DocumentWriter::default()
    };
    writer.node(table, path, Kind::TableRoot, 0)
}

/// Renders a standalone table as escaped HTML; see [`render_html_with`].
///
/// # Errors
///
/// Returns a [`FieldError`] if `table` fails validation against `rules`.
pub fn render_table_with(
    table: &Value,
    path: &str,
    rules: TableRules,
    resolve: ImageResolver<'_>,
) -> Result<String, FieldError> {
    let mut writer = DocumentWriter {
        html: Some(String::new()),
        resolve: Some(resolve),
        root_table: rules,
        ..DocumentWriter::default()
    };
    writer.node(table, path, Kind::TableRoot, 0)?;
    Ok(writer.html.unwrap_or_default())
}

/// One position of a table expanded into a rectangular grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSlot {
    /// Index of the source row in `table.content`.
    pub row: usize,
    /// Index of the source cell in that row's `content`.
    pub cell: usize,
    /// Whether this is the cell's top-left position.
    pub origin: bool,
    /// Whether the underlying cell is a `tableHeader` (`<th>`).
    pub header: bool,
}

/// Expands a valid table so every row has one slot per column, repeating
/// merged cells in each position they cover (ADR 0053).
///
/// # Errors
///
/// Returns a [`FieldError`] if `table` fails [`validate_table`].
pub fn table_grid(table: &Value, path: &str) -> Result<Vec<Vec<GridSlot>>, FieldError> {
    validate_table(table, path, TableRules::RICH_TEXT)?;
    let rows = table["content"].as_array().map_or(&[][..], Vec::as_slice);
    let mut grid: Vec<Vec<Option<GridSlot>>> = vec![Vec::new(); rows.len()];
    for (row, source) in rows.iter().enumerate() {
        let cells = source["content"].as_array().map_or(&[][..], Vec::as_slice);
        let mut column = 0;
        for (cell, node) in cells.iter().enumerate() {
            while grid[row].get(column).is_some_and(Option::is_some) {
                column += 1;
            }
            // Validation bounded both spans by the table size.
            let span = |key| {
                node["attrs"][key]
                    .as_u64()
                    .and_then(|span| usize::try_from(span).ok())
                    .unwrap_or(1)
            };
            let (colspan, rowspan) = (span("colspan"), span("rowspan"));
            let header = node["type"] == "tableHeader";
            for (offset, slots) in grid[row..row + rowspan].iter_mut().enumerate() {
                if slots.len() < column + colspan {
                    slots.resize(column + colspan, None);
                }
                for (index, slot) in slots[column..column + colspan].iter_mut().enumerate() {
                    *slot = Some(GridSlot {
                        row,
                        cell,
                        origin: offset == 0 && index == 0,
                        header,
                    });
                }
            }
            column += colspan;
        }
    }
    // Validation guarantees every position is filled.
    Ok(grid
        .into_iter()
        .map(|slots| slots.into_iter().flatten().collect())
        .collect())
}

/// How an image node's media reference is delivered (ADR 0051).
pub struct ImageSource {
    /// Public delivery URL for the resolved media asset.
    pub url: String,
    /// The media item's own alternative text, used when the node has none.
    pub alt: Option<String>,
    /// Intrinsic pixel width of the delivered image, if known.
    pub width: Option<u64>,
    /// Intrinsic pixel height of the delivered image, if known.
    pub height: Option<u64>,
}

/// Looks up how an image node's media ID is delivered.
pub type ImageResolver<'r> = &'r dyn Fn(&str) -> Option<ImageSource>;

/// Looks up the label of the record behind a card (ADR 0103).
pub type RecordResolver<'r> = &'r dyn Fn(&str) -> Option<String>;

/// Looks up what a document refers to. Images and record cards that are not
/// found are left out, so unpublished content never appears.
#[derive(Clone, Copy)]
pub struct Resolver<'r> {
    /// Delivery of image nodes.
    pub image: ImageResolver<'r>,
    /// Labels of record cards.
    pub record: RecordResolver<'r>,
}

/// Validates a `richtext` document against the allowed node, mark and size rules.
///
/// # Errors
///
/// Returns a [`FieldError`] on the first structural, attribute, nesting or length violation.
pub fn validate(document: &Value, path: &str) -> Result<(), FieldError> {
    let mut writer = DocumentWriter::default();
    writer.node(document, path, Kind::Document, 0)
}

/// Renders escaped HTML. Image nodes are omitted; use [`render_html_with`]
/// to deliver them.
///
/// # Errors
///
/// Returns a [`FieldError`] if `document` fails [`validate`].
pub fn render_html(document: &Value, path: &str) -> Result<String, FieldError> {
    let nothing = Resolver {
        image: &|_| None,
        record: &|_| None,
    };
    render_html_with(document, path, nothing)
}

/// Renders escaped HTML, looking up images and record cards through `resolve`.
///
/// # Errors
///
/// Returns a [`FieldError`] if `document` fails [`validate`].
pub fn render_html_with(
    document: &Value,
    path: &str,
    resolve: Resolver<'_>,
) -> Result<String, FieldError> {
    let mut writer = DocumentWriter {
        html: Some(String::new()),
        resolve: Some(resolve.image),
        records: Some(resolve.record),
        ..DocumentWriter::default()
    };
    writer.node(document, path, Kind::Document, 0)?;
    Ok(writer.html.unwrap_or_default())
}

/// Media IDs referenced by image nodes, with the path of each `media`
/// attribute. Malformed nodes are skipped; validation reports them.
#[must_use]
pub fn media_references(document: &Value, path: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    walk(document, path, &mut |node, path| {
        if let ("image", Some(id)) = (kind(node), text_attribute(node, "media")) {
            found.push((format!("{path}.attrs.media"), id.to_string()));
        }
    });
    found
}

/// A record that a card points at (ADR 0103).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordCard {
    /// Path of the card's `id` attribute.
    pub path: String,
    /// Type of the record.
    pub record_type: String,
    /// ID of the record.
    pub id: String,
}

/// Records referenced by cards, in document order. Malformed nodes are
/// skipped; validation reports them.
#[must_use]
pub fn record_cards(document: &Value, path: &str) -> Vec<RecordCard> {
    let mut found = Vec::new();
    walk(document, path, &mut |node, path| {
        if let ("record", Some(record_type), Some(id)) = (
            kind(node),
            text_attribute(node, "type"),
            text_attribute(node, "id"),
        ) {
            found.push(RecordCard {
                path: format!("{path}.attrs.id"),
                record_type: record_type.to_string(),
                id: id.to_string(),
            });
        }
    });
    found
}

/// Validates a document and allows cards only for the given record types.
///
/// # Errors
///
/// Returns a [`FieldError`] for the first broken rule.
pub fn validate_field(document: &Value, path: &str, records: &[String]) -> Result<(), FieldError> {
    validate(document, path)?;
    match record_cards(document, path)
        .iter()
        .find(|card| !records.contains(&card.record_type))
    {
        Some(card) => Err(error(
            &card.path,
            format!(
                "records of type '{}' are not allowed in this field",
                card.record_type
            ),
        )),
        None => Ok(()),
    }
}

fn walk(node: &Value, path: &str, visit: &mut dyn FnMut(&Value, &str)) {
    visit(node, path);
    if let Some(Value::Array(children)) = node.get("content") {
        for (index, child) in children.iter().enumerate() {
            walk(child, &format!("{path}.content[{index}]"), visit);
        }
    }
}

fn kind(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or_default()
}

fn text_attribute<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    node.get("attrs")?.get(name)?.as_str()
}

#[derive(Clone, Copy)]
enum Kind {
    Document,
    Block,
    Inline,
    ListItem,
    Paragraph,
    TableRoot,
    Cell,
}

impl Kind {
    fn allows(self, node: &str) -> bool {
        match self {
            Self::Document => node == "doc",
            Self::Block => matches!(
                node,
                "paragraph"
                    | "heading"
                    | "blockquote"
                    | "bulletList"
                    | "orderedList"
                    | "image"
                    | "table"
                    | "embed"
                    | "record"
            ),
            Self::TableRoot => node == "table",
            Self::Cell => matches!(node, "paragraph" | "image"),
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
    records: Option<RecordResolver<'r>>,
    nodes: usize,
    cards: usize,
    text_length: usize,
    /// Rules for a standalone table at the root.
    root_table: TableRules,
    /// Rules of the table being written, if any.
    table: Option<TableRules>,
}

impl Default for TableRules {
    fn default() -> Self {
        Self::RICH_TEXT
    }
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
            if self.table.is_some_and(|rules| !rules.images) {
                return Err(error(
                    &format!("{path}.type"),
                    "images are not allowed in this table",
                ));
            }
            return self.image(object, path);
        }
        if node == "embed" {
            return self.embed(object, path);
        }
        if node == "record" {
            return self.record(object, path);
        }
        if node == "table" {
            let rules = if matches!(expected, Kind::TableRoot) {
                self.root_table
            } else {
                TableRules::RICH_TEXT
            };
            return self.table(object, path, depth, rules);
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
                Some("link") if self.table.is_some_and(|rules| !rules.links) => {
                    return Err(error(
                        &format!("{mark_path}.type"),
                        "links are not allowed in this table",
                    ))
                }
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

    /// A table in the `prosemirror-tables` format (ADR 0053). Occupancy is
    /// computed with spans so that every row covers the same columns and no
    /// cells overlap, which keeps the check valid once spans may exceed 1.
    #[expect(
        clippy::too_many_lines,
        reason = "single-pass table grid validation and HTML emission shares row/column span state"
    )]
    fn table(
        &mut self,
        node: &Map<String, Value>,
        path: &str,
        depth: usize,
        rules: TableRules,
    ) -> Result<(), FieldError> {
        check_keys(node, path, &["type", "attrs", "content"])?;
        let attrs_path = format!("{path}.attrs");
        let caption = match node.get("attrs") {
            None => None,
            Some(attrs) => {
                let attrs = object(attrs, &attrs_path)?;
                check_keys(attrs, &attrs_path, &["caption"])?;
                match attrs.get("caption") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(caption))
                        if caption.chars().count() <= MAX_CAPTION_LENGTH =>
                    {
                        Some(caption.as_str()).filter(|caption| !caption.trim().is_empty())
                    }
                    _ => {
                        return Err(error(
                            &format!("{attrs_path}.caption"),
                            format!("expected text of at most {MAX_CAPTION_LENGTH} characters"),
                        ))
                    }
                }
            }
        };
        if caption.is_some() && !rules.caption {
            return Err(error(
                &format!("{attrs_path}.caption"),
                "this table has no caption",
            ));
        }
        let rows_path = format!("{path}.content");
        let rows = match node.get("content") {
            Some(Value::Array(rows)) if !rows.is_empty() && rows.len() <= rules.max_rows => rows,
            _ => {
                return Err(error(
                    &rows_path,
                    format!("expected 1 to {} table rows", rules.max_rows),
                ))
            }
        };
        let outer = self.table.replace(rules);
        self.write("<table>");
        if let Some(caption) = caption {
            self.text_length += caption.chars().count();
            self.write("<caption>");
            self.escaped(caption);
            self.write("</caption>");
        }
        self.write("<tbody>");
        // Remaining rows that a cell above still covers, per column.
        let mut covered: Vec<u64> = Vec::new();
        let mut width = None;
        for (row_index, row) in rows.iter().enumerate() {
            let row_path = format!("{rows_path}[{row_index}]");
            self.nodes += 1;
            let row = object(row, &row_path)?;
            if row.get("type").and_then(Value::as_str) != Some("tableRow") {
                return Err(error(&format!("{row_path}.type"), "expected a table row"));
            }
            check_keys(row, &row_path, &["type", "content"])?;
            let cells_path = format!("{row_path}.content");
            let cells = match row.get("content") {
                Some(Value::Array(cells))
                    if !cells.is_empty() && cells.len() <= rules.max_columns =>
                {
                    cells
                }
                _ => {
                    return Err(error(
                        &cells_path,
                        format!("expected 1 to {} cells", rules.max_columns),
                    ))
                }
            };
            self.write("<tr>");
            let mut column = 0;
            for (cell_index, cell) in cells.iter().enumerate() {
                let cell_path = format!("{cells_path}[{cell_index}]");
                self.nodes += 1;
                let cell = object(cell, &cell_path)?;
                let header = match cell.get("type").and_then(Value::as_str) {
                    Some("tableHeader") => true,
                    Some("tableCell") => false,
                    _ => return Err(error(&format!("{cell_path}.type"), "expected a table cell")),
                };
                check_keys(cell, &cell_path, &["type", "attrs", "content"])?;
                let (colspan, rowspan) = cell_spans(cell, &cell_path)?;
                while covered.get(column).is_some_and(|rows| *rows > 0) {
                    column += 1;
                }
                let end = column + usize::try_from(colspan).unwrap_or(usize::MAX);
                if end > rules.max_columns {
                    return Err(error(
                        &cell_path,
                        format!("tables have at most {} columns", rules.max_columns),
                    ));
                }
                if covered.len() < end {
                    covered.resize(end, 0);
                }
                if covered[column..end].iter().any(|rows| *rows > 0) {
                    return Err(error(&cell_path, "table cells overlap"));
                }
                covered[column..end].fill(rowspan);
                if let Some(placement) = rules.header {
                    let expected = match placement {
                        HeaderCells::None => false,
                        HeaderCells::Row => row_index == 0,
                        HeaderCells::Column => column == 0,
                        HeaderCells::Both => row_index == 0 || column == 0,
                    };
                    if header != expected {
                        return Err(error(
                            &format!("{cell_path}.type"),
                            if expected {
                                "expected a header cell"
                            } else {
                                "expected a data cell"
                            },
                        ));
                    }
                }
                let tag = if header { "th" } else { "td" };
                self.write("<");
                self.write(tag);
                if header && row_index == 0 {
                    self.write(" scope=\"col\"");
                } else if header && column == 0 {
                    self.write(" scope=\"row\"");
                }
                if colspan > 1 {
                    self.write(&format!(" colspan=\"{colspan}\""));
                }
                if rowspan > 1 {
                    self.write(&format!(" rowspan=\"{rowspan}\""));
                }
                self.write(">");
                let content_path = format!("{cell_path}.content");
                let content = match cell.get("content") {
                    Some(Value::Array(content)) if !content.is_empty() => content,
                    _ => return Err(error(&content_path, "expected a non-empty array of nodes")),
                };
                for (index, child) in content.iter().enumerate() {
                    self.node(
                        child,
                        &format!("{content_path}[{index}]"),
                        Kind::Cell,
                        depth + 3,
                    )?;
                }
                self.close(tag);
                column = end;
            }
            let row_width = covered.iter().filter(|rows| **rows > 0).count();
            match width {
                None => width = Some(row_width),
                Some(width) if width != row_width => {
                    return Err(error(
                        &cells_path,
                        format!(
                            "every row must cover {width} columns, this one covers {row_width}"
                        ),
                    ))
                }
                Some(_) => {}
            }
            for rows in &mut covered {
                *rows = rows.saturating_sub(1);
            }
            self.write("</tr>");
        }
        if covered.iter().any(|rows| *rows > 0) {
            return Err(error(&rows_path, "a cell spans past the last row"));
        }
        self.write("</tbody></table>");
        self.table = outer;
        Ok(())
    }

    /// A video, post or map: `attrs` is an embed value (ADR 0056).
    fn embed(&mut self, node: &Map<String, Value>, path: &str) -> Result<(), FieldError> {
        check_keys(node, path, &["type", "attrs"])?;
        let attrs_path = format!("{path}.attrs");
        let attrs = node
            .get("attrs")
            .ok_or_else(|| error(&attrs_path, "expected embed attributes"))?;
        if self.html.is_some() {
            let html = crate::embed::render_html(attrs, &attrs_path)?;
            self.write(&html);
        } else {
            crate::embed::validate(attrs, &attrs_path)?;
        }
        self.text_length += crate::embed::text_length(attrs);
        if self.text_length > MAX_TEXT_LENGTH {
            return Err(error(
                path,
                format!("rich text exceeds {MAX_TEXT_LENGTH} characters"),
            ));
        }
        Ok(())
    }

    /// A record card: `attrs` names the record and its type (ADR 0103).
    fn record(&mut self, node: &Map<String, Value>, path: &str) -> Result<(), FieldError> {
        check_keys(node, path, &["type", "attrs"])?;
        let attrs_path = format!("{path}.attrs");
        let attrs = node
            .get("attrs")
            .and_then(Value::as_object)
            .ok_or_else(|| error(&attrs_path, "expected record attributes"))?;
        check_keys(attrs, &attrs_path, &["type", "id"])?;
        let name = |key: &str, message: &str| {
            attrs
                .get(key)
                .and_then(Value::as_str)
                .filter(|name| {
                    (1..=64).contains(&name.len())
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                })
                .ok_or_else(|| error(&format!("{attrs_path}.{key}"), message))
        };
        let record_type = name("type", "expected a record type")?;
        let id = name("id", "expected a record ID")?;
        self.cards += 1;
        if self.cards > MAX_RECORD_CARDS {
            return Err(error(
                path,
                format!("rich text exceeds {MAX_RECORD_CARDS} record cards"),
            ));
        }
        if let Some(label) = self.records.and_then(|resolve| resolve(id)) {
            self.write(&format!(
                "<p data-record-type=\"{record_type}\" data-record=\"{id}\">"
            ));
            self.escaped(&label);
            self.write("</p>");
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
            let _ = write!(tag, " width=\"{width}\" height=\"{height}\"");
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

/// `colspan` and `rowspan`, defaulting to 1. Occupancy checks the table's
/// own bounds; these limits only keep the numbers sane.
fn cell_spans(cell: &Map<String, Value>, path: &str) -> Result<(u64, u64), FieldError> {
    let attrs_path = format!("{path}.attrs");
    let Some(attrs) = cell.get("attrs") else {
        return Ok((1, 1));
    };
    let attrs = object(attrs, &attrs_path)?;
    check_keys(attrs, &attrs_path, &["colspan", "rowspan"])?;
    let span = |key: &str, max: usize| -> Result<u64, FieldError> {
        match attrs.get(key) {
            None => Ok(1),
            Some(value) => match value.as_u64() {
                Some(span) if (1..=max as u64).contains(&span) => Ok(span),
                _ => Err(error(
                    &format!("{attrs_path}.{key}"),
                    format!("expected a span from 1 to {max}"),
                )),
            },
        }
    };
    Ok((
        span("colspan", MAX_TABLE_COLUMNS)?,
        span("rowspan", MAX_TABLE_ROWS)?,
    ))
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

/// Deterministically renders a validated `ProseMirror` JSON document (or
/// standalone `table` node) as clean, token-efficient Markdown for LLM
/// delivery (`/llms.txt`, `Accept: text/markdown`, and MCP Resources; ADR 0081).
#[must_use]
pub fn render_markdown(node: &Value, resolve: Resolver<'_>) -> String {
    let mut out = String::new();
    render_md_block(node, &mut out, 0, resolve);
    out.trim().to_string()
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive match over ProseMirror block node kinds"
)]
fn render_md_block(node: &Value, out: &mut String, depth: usize, resolve: Resolver<'_>) {
    if depth > MAX_DEPTH {
        return;
    }
    let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
    let children = node
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    match kind {
        "doc" => {
            for (idx, child) in children.iter().enumerate() {
                if idx > 0 && !out.ends_with("\n\n") {
                    if out.ends_with('\n') {
                        out.push('\n');
                    } else {
                        out.push_str("\n\n");
                    }
                }
                render_md_block(child, out, depth + 1, resolve);
            }
        }
        "paragraph" => {
            render_md_inlines(children, out);
        }
        "heading" => {
            let level = node
                .get("attrs")
                .and_then(|a| a.get("level"))
                .and_then(Value::as_u64)
                .unwrap_or(2)
                .clamp(1, 6) as usize;
            for _ in 0..level {
                out.push('#');
            }
            out.push(' ');
            render_md_inlines(children, out);
        }
        "blockquote" => {
            let mut inner = String::new();
            for (idx, child) in children.iter().enumerate() {
                if idx > 0 {
                    inner.push_str("\n\n");
                }
                render_md_block(child, &mut inner, depth + 1, resolve);
            }
            for (idx, line) in inner.trim().lines().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                if line.is_empty() {
                    out.push('>');
                } else {
                    out.push_str("> ");
                    out.push_str(line);
                }
            }
        }
        "bulletList" | "orderedList" => {
            let ordered = kind == "orderedList";
            for (idx, item) in children.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                let prefix = if ordered {
                    format!("{}. ", idx + 1)
                } else {
                    "- ".to_string()
                };
                let mut item_text = String::new();
                let item_children = item
                    .get("content")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                for (c_idx, child) in item_children.iter().enumerate() {
                    if c_idx > 0 {
                        item_text.push('\n');
                    }
                    render_md_block(child, &mut item_text, depth + 1, resolve);
                }
                for (l_idx, line) in item_text.trim().lines().enumerate() {
                    if l_idx == 0 {
                        out.push_str(&prefix);
                        out.push_str(line);
                    } else {
                        out.push('\n');
                        out.push_str("  ");
                        out.push_str(line);
                    }
                }
            }
        }
        "horizontalRule" => out.push_str("---"),
        "image" => {
            let attrs = node.get("attrs");
            let text = |key: &str| {
                attrs
                    .and_then(|attrs| attrs.get(key))
                    .and_then(Value::as_str)
            };
            // Unavailable media is left out, as in the HTML output.
            if let Some(source) = text("media").and_then(resolve.image) {
                let alt = text("alt").or(source.alt.as_deref()).unwrap_or_default();
                let _ = write!(out, "![{alt}]({})", source.url);
                if let Some(caption) = text("caption").map(str::trim).filter(|c| !c.is_empty()) {
                    let _ = write!(out, "\n*{caption}*");
                }
            }
        }
        "record" => {
            if let Some(label) = text_attribute(node, "id").and_then(resolve.record) {
                let _ = write!(out, "**{label}**");
            }
        }
        "table" => {
            render_md_table(children, out, resolve);
        }
        "video" | "embed" | "map" => {
            let attrs = node.get("attrs");
            let url = attrs
                .and_then(|a| a.get("url").or_else(|| a.get("href")))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let title = attrs
                .and_then(|a| a.get("title").or_else(|| a.get("label")))
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(url);
            if !url.is_empty() {
                let _ = write!(out, "[{title}]({url})");
            }
        }
        _ => {
            for (idx, child) in children.iter().enumerate() {
                if idx > 0 {
                    out.push_str("\n\n");
                }
                render_md_block(child, out, depth + 1, resolve);
            }
        }
    }
}

fn render_md_table(rows: &[Value], out: &mut String, resolve: Resolver<'_>) {
    let mut rendered_rows: Vec<Vec<String>> = Vec::new();
    for row in rows {
        if row.get("type").and_then(Value::as_str) != Some("tableRow") {
            continue;
        }
        let cells = row
            .get("content")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut line = Vec::new();
        for cell in cells {
            let mut text = String::new();
            let cell_children = cell
                .get("content")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            for (idx, child) in cell_children.iter().enumerate() {
                if idx > 0 {
                    text.push(' ');
                }
                render_md_block(child, &mut text, 1, resolve);
            }
            line.push(text.trim().replace('\n', " ").replace('|', "\\|"));
        }
        if !line.is_empty() {
            rendered_rows.push(line);
        }
    }
    let Some(cols) = rendered_rows.iter().map(Vec::len).max().filter(|&n| n > 0) else {
        return;
    };
    for (idx, row) in rendered_rows.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push('|');
        for col in 0..cols {
            let cell = row.get(col).map_or("", String::as_str);
            out.push(' ');
            out.push_str(cell);
            out.push_str(" |");
        }
        if idx == 0 {
            out.push('\n');
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
        }
    }
}

fn render_md_inlines(nodes: &[Value], out: &mut String) {
    for node in nodes {
        match node.get("type").and_then(Value::as_str) {
            Some("hardBreak") => out.push('\n'),
            Some("text") => {
                let Some(text) = node.get("text").and_then(Value::as_str) else {
                    continue;
                };
                let mut rendered = text.to_string();
                let marks = node
                    .get("marks")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                let mut href: Option<&str> = None;
                let mut is_code = false;
                let mut is_bold = false;
                let mut is_italic = false;
                for mark in marks {
                    match mark.get("type").and_then(Value::as_str) {
                        Some("code") => is_code = true,
                        Some("bold" | "strong") => is_bold = true,
                        Some("italic" | "em") => is_italic = true,
                        Some("link") => {
                            href = mark
                                .get("attrs")
                                .and_then(|a| a.get("href"))
                                .and_then(Value::as_str);
                        }
                        _ => {}
                    }
                }
                if is_code {
                    rendered = format!("`{rendered}`");
                }
                if is_italic {
                    rendered = format!("*{rendered}*");
                }
                if is_bold {
                    rendered = format!("**{rendered}**");
                }
                if let Some(url) = href {
                    rendered = format!("[{rendered}]({url})");
                }
                out.push_str(&rendered);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(content: Value) -> Value {
        let mut map = Map::new();
        map.insert("type".to_string(), Value::String("doc".to_string()));
        map.insert("content".to_string(), content);
        Value::Object(map)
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
        let html = render_html_with(
            &value,
            "body",
            Resolver {
                record: &|_| None,
                image: &|id| match id {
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
                },
            },
        )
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
    fn record_cards_store_type_and_id_and_show_known_labels() {
        let card = |id: &str| json!({"type": "record", "attrs": {"type": "starships", "id": id}});
        let document = doc(json!([
            paragraph("Before"),
            {"type": "blockquote", "content": [card("x-wing_1")]},
            card("gone")
        ]));
        let allowed = ["starships".to_string()];
        validate_field(&document, "body", &allowed).unwrap();
        let refused = validate_field(&document, "body", &["authors".to_string()]).unwrap_err();
        assert_eq!(refused.path, "body.content[1].content[0].attrs.id");
        assert!(validate_field(&document, "body", &[]).is_err());
        assert_eq!(
            record_cards(&document, "body")
                .iter()
                .map(|card| card.id.as_str())
                .collect::<Vec<_>>(),
            ["x-wing_1", "gone"]
        );

        let resolve = Resolver {
            image: &|_| None,
            record: &|id| (id == "x-wing_1").then(|| "X-wing <T-65>".to_string()),
        };
        assert_eq!(
            render_html_with(&document, "body", resolve).unwrap(),
            "<p>Before</p><blockquote><p data-record-type=\"starships\" data-record=\"x-wing_1\">\
             X-wing &lt;T-65&gt;</p></blockquote>"
        );
        assert_eq!(
            render_markdown(&document, resolve),
            "Before\n\n> **X-wing <T-65>**"
        );

        for bad in [
            json!({"type": "record"}),
            json!({"type": "record", "attrs": {"type": "starships"}}),
            json!({"type": "record", "attrs": {"type": "starships", "id": "a b"}}),
            json!({"type": "record", "attrs": {"type": "starships", "id": "a", "label": "A"}}),
            json!({"type": "record", "attrs": {"type": "starships", "id": "a"}, "content": []}),
        ] {
            assert!(validate(&doc(json!([bad])), "body").is_err(), "{bad}");
        }
        let mut in_cell = cell(false, "", None);
        in_cell["content"] = json!([card("a")]);
        assert!(validate(&doc(json!([table(vec![vec![in_cell]])])), "body").is_err());
        let many = |count| doc(Value::Array(vec![card("a"); count]));
        assert!(validate(&many(MAX_RECORD_CARDS), "body").is_ok());
        assert!(validate(&many(MAX_RECORD_CARDS + 1), "body").is_err());
    }

    #[test]
    fn markdown_keeps_available_images() {
        let document = doc(json!([
            paragraph("Before"),
            {"type": "image", "attrs": {"media": "abc", "caption": "At dawn"}},
            {"type": "image", "attrs": {"media": "gone", "alt": "Hidden"}}
        ]));
        validate(&document, "body").unwrap();
        let resolve = |id: &str| {
            (id == "abc").then(|| ImageSource {
                url: "/media/abc/original.png".into(),
                alt: Some("Pier".into()),
                width: None,
                height: None,
            })
        };
        assert_eq!(
            render_markdown(
                &document,
                Resolver {
                    image: &resolve,
                    record: &|_| None
                }
            ),
            "Before\n\n![Pier](/media/abc/original.png)\n*At dawn*"
        );
    }

    fn cell(header: bool, text: &str, spans: Option<(u64, u64)>) -> Value {
        let mut cell = json!({
            "type": if header { "tableHeader" } else { "tableCell" },
            "content": [paragraph(text)]
        });
        if let Some((colspan, rowspan)) = spans {
            cell["attrs"] = json!({"colspan": colspan, "rowspan": rowspan});
        }
        cell
    }

    fn table(rows: Vec<Vec<Value>>) -> Value {
        json!({"type": "table", "content": rows.into_iter().map(|cells| json!({"type": "tableRow", "content": cells})).collect::<Vec<_>>()})
    }

    #[test]
    fn tables_render_headers_captions_and_escaped_cells() {
        let mut grid = table(vec![
            vec![
                cell(true, "Plan", Some((1, 1))),
                cell(true, "Price <€>", None),
            ],
            vec![cell(true, "Basic", None), cell(false, "10 & up", None)],
        ]);
        grid["attrs"] = json!({"caption": "Prices \"2027\""});
        let value = doc(json!([grid]));
        assert_eq!(
            render_html(&value, "body").unwrap(),
            "<table><caption>Prices &quot;2027&quot;</caption><tbody><tr><th scope=\"col\"><p>Plan</p></th><th scope=\"col\"><p>Price &lt;€&gt;</p></th></tr><tr><th scope=\"row\"><p>Basic</p></th><td><p>10 &amp; up</p></td></tr></tbody></table>"
        );
    }

    #[test]
    fn embeds_validate_render_and_stay_out_of_table_cells() {
        let video = json!({"type": "embed", "attrs": {"provider": "vimeo", "url": "https://vimeo.com/76979871", "id": "76979871"}});
        let post = json!({"type": "embed", "attrs": {"provider": "bluesky", "url": "https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l", "text": "Hi <all>"}});
        let html = render_html(&doc(json!([video, post])), "body").unwrap();
        assert!(html.starts_with("<figure class=\"seder-video\"><a class=\"seder-video__link\" href=\"https://vimeo.com/76979871\" data-player=\"https://player.vimeo.com/video/76979871?dnt=1&amp;autoplay=1\""), "{html}");
        assert!(html.ends_with("<p>Hi &lt;all&gt;</p><footer><a href=\"https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l\">View on Bluesky</a></footer></blockquote></figure>"), "{html}");
        let error = validate(&doc(json!([{"type": "embed", "attrs": {"provider": "x", "url": "https://x.com/a/status/1", "html": "<script>"}}])), "body").unwrap_err();
        assert_eq!(error.path, "body.content[0].attrs.html");
        let in_cell = table(vec![vec![
            json!({"type": "tableCell", "content": [video_node()]}),
        ]]);
        assert!(validate(&doc(json!([in_cell])), "body").is_err());
    }

    fn video_node() -> Value {
        json!({"type": "embed", "attrs": {"provider": "youtube", "url": "https://youtu.be/dQw4w9WgXcQ", "id": "dQw4w9WgXcQ"}})
    }

    #[test]
    fn media_references_include_images_in_table_cells() {
        let grid = table(vec![vec![json!({
            "type": "tableCell",
            "content": [{"type": "image", "attrs": {"media": "m1"}}]
        })]]);
        let value = doc(json!([grid]));
        validate(&value, "body").unwrap();
        assert_eq!(
            media_references(&value, "body"),
            [(
                "body.content[0].content[0].content[0].content[0].attrs.media".to_string(),
                "m1".to_string()
            )]
        );
    }

    #[test]
    fn tables_reject_uneven_grids_spans_and_foreign_content() {
        let invalid = [
            (
                table(vec![
                    vec![cell(false, "a", None), cell(false, "b", None)],
                    vec![cell(false, "c", None)],
                ]),
                "covers",
            ),
            (
                table(vec![
                    vec![cell(false, "a", None), cell(false, "Tall", Some((1, 2)))],
                    vec![cell(false, "Wide", Some((2, 1)))],
                ]),
                "overlap",
            ),
            (
                table(vec![vec![cell(false, "a", Some((21, 1)))]]),
                "span from 1 to 20",
            ),
            (
                table(vec![vec![cell(false, "a", Some((0, 1)))]]),
                "span from 1 to 20",
            ),
            (json!({"type": "table", "content": []}), "table rows"),
            (
                json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableCell", "attrs": {"colwidth": [100]}, "content": [paragraph("a")]}]}]}),
                "unknown",
            ),
            (
                json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableCell", "content": [table(vec![vec![cell(false, "x", None)]])]}]}]}),
                "unexpected",
            ),
            (
                json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableCell", "content": [{"type": "heading", "attrs": {"level": 2}}]}]}]}),
                "unexpected",
            ),
            (
                json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableCell", "content": []}]}]}),
                "non-empty",
            ),
            (
                table(vec![(0..21).map(|_| cell(false, "a", None)).collect()]),
                "cells",
            ),
        ];
        for (value, message) in invalid {
            let error = validate(&doc(json!([value.clone()])), "body").unwrap_err();
            assert!(
                error.message.contains(message),
                "{value}: {}",
                error.message
            );
        }
    }

    #[test]
    fn merged_cells_validate_render_and_expand_into_a_grid() {
        let check = |value: &Value| validate_table(value, "t", TableRules::RICH_TEXT);
        // A 3-column grid: a header across all columns, then a cell two rows tall.
        let merged = table(vec![
            vec![cell(true, "All", Some((3, 1)))],
            vec![
                cell(false, "Tall", Some((1, 2))),
                cell(false, "b", None),
                cell(false, "c", None),
            ],
            vec![cell(false, "d", None), cell(false, "e", None)],
        ]);
        assert!(check(&merged).is_ok());
        assert_eq!(
            render_html(&doc(json!([merged.clone()])), "body").unwrap(),
            "<table><tbody><tr><th scope=\"col\" colspan=\"3\"><p>All</p></th></tr><tr><td rowspan=\"2\"><p>Tall</p></td><td><p>b</p></td><td><p>c</p></td></tr><tr><td><p>d</p></td><td><p>e</p></td></tr></tbody></table>"
        );
        let slot = |row, cell, origin, header| GridSlot {
            row,
            cell,
            origin,
            header,
        };
        assert_eq!(
            table_grid(&merged, "t").unwrap(),
            [
                vec![
                    slot(0, 0, true, true),
                    slot(0, 0, false, true),
                    slot(0, 0, false, true)
                ],
                vec![
                    slot(1, 0, true, false),
                    slot(1, 1, true, false),
                    slot(1, 2, true, false)
                ],
                vec![
                    slot(1, 0, false, false),
                    slot(2, 0, true, false),
                    slot(2, 1, true, false)
                ],
            ]
        );
        // Tables stored before merging stay valid: explicit spans of 1.
        assert!(check(&table(vec![vec![cell(false, "a", Some((1, 1)))]])).is_ok());
        let uneven = table(vec![
            vec![cell(false, "Tall", Some((1, 2))), cell(false, "b", None)],
            vec![cell(false, "c", None), cell(false, "d", None)],
        ]);
        assert!(check(&uneven).unwrap_err().message.contains("covers"));
        let past_end = table(vec![vec![cell(false, "a", Some((1, 2)))]]);
        assert!(check(&past_end)
            .unwrap_err()
            .message
            .contains("past the last row"));
    }

    #[test]
    fn table_fields_enforce_cell_kinds_headers_and_captions() {
        let rules = TableRules {
            links: false,
            images: false,
            header: Some(HeaderCells::Row),
            max_rows: 2,
            max_columns: 2,
            caption: false,
        };
        let ok = table(vec![
            vec![cell(true, "A", None)],
            vec![cell(false, "1", None)],
        ]);
        assert!(validate_table(&ok, "prices", rules).is_ok());
        let linked = json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableHeader", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "x", "marks": [{"type": "link", "attrs": {"href": "/a"}}]}]}
        ]}]}]});
        let imaged = json!({"type": "table", "content": [{"type": "tableRow", "content": [{"type": "tableHeader", "content": [
            {"type": "image", "attrs": {"media": "abc"}}
        ]}]}]});
        let mut captioned = ok.clone();
        captioned["attrs"] = json!({"caption": "x"});
        for (value, message) in [
            (linked, "links are not allowed"),
            (imaged, "images are not allowed"),
            (captioned, "no caption"),
            (
                table(vec![vec![cell(false, "A", None)]]),
                "expected a header cell",
            ),
            (
                table(vec![
                    vec![cell(true, "A", None)],
                    vec![cell(true, "B", None)],
                ]),
                "expected a data cell",
            ),
            (
                table(vec![
                    vec![cell(true, "A", None)],
                    vec![cell(false, "1", None)],
                    vec![cell(false, "2", None)],
                ]),
                "table rows",
            ),
            (doc(json!([])), "unexpected"),
        ] {
            let error = validate_table(&value, "prices", rules).unwrap_err();
            assert!(
                error.message.contains(message),
                "{value}: {}",
                error.message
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
