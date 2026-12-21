//! Quip HTML to [`CanvasDocument`]. Pure and total: any input converts.
//!
//! Containers without meaning of their own (`div`, flexbox columns, unknown
//! block elements) are flattened into document order. Unknown elements keep
//! their text content.
//!
//! The GTK thread builds a widget per block, so a document is capped: past
//! [`MAX_BLOCKS`] blocks (list items and table cells count),
//! [`MAX_TABLE_ROWS`] rows or [`MAX_TABLE_COLUMNS`] columns the rest is left
//! out and the document ends with [`CanvasNode::Truncated`].

use std::cell::Cell;

use super::document::{
    CanvasDocument, CanvasImage, CanvasInline, CanvasList, CanvasListItem, CanvasNode, CanvasTable,
    CanvasTableCell, ChipKind, InlineStyle, ListKind,
};
use super::html::{self, Element, Node};
use super::inline;

/// Most blocks one canvas converts to, nested ones included.
pub(super) const MAX_BLOCKS: usize = 5_000;
/// Most rows kept per table.
pub(super) const MAX_TABLE_ROWS: usize = 500;
/// Most cells kept per table row.
pub(super) const MAX_TABLE_COLUMNS: usize = 50;

/// Converts a canvas download. A 0 byte body gives an empty document.
pub(crate) fn convert(html: &str) -> CanvasDocument {
    let budget = Budget::default();
    let mut nodes = blocks(&html::parse(html), &budget);
    if budget.truncated.get() {
        nodes.push(CanvasNode::Truncated);
    }
    CanvasDocument { nodes }
}

/// The blocks left to convert, and whether a cap dropped content.
#[derive(Default)]
struct Budget {
    used: Cell<usize>,
    truncated: Cell<bool>,
}

impl Budget {
    /// Takes one block; false (and truncated) once the document is full.
    fn take(&self) -> bool {
        if self.used.get() >= MAX_BLOCKS {
            self.truncated.set(true);
            return false;
        }
        self.used.set(self.used.get() + 1);
        true
    }

    fn full(&self) -> bool {
        self.used.get() >= MAX_BLOCKS
    }
}

fn blocks(nodes: &[Node], budget: &Budget) -> Vec<CanvasNode> {
    let mut builder = BlockBuilder {
        budget,
        out: Vec::new(),
        pending: Vec::new(),
        extend_code: false,
    };
    for node in nodes {
        if budget.full() {
            budget.truncated.set(true);
            break;
        }
        builder.node(node);
    }
    builder.finish()
}

/// Collects blocks; loose inline content between blocks becomes paragraphs.
struct BlockBuilder<'a> {
    budget: &'a Budget,
    out: Vec<CanvasNode>,
    pending: Vec<CanvasInline>,
    /// The last node is a code block that another `p.prettyprint` extends.
    extend_code: bool,
}

impl BlockBuilder<'_> {
    fn finish(mut self) -> Vec<CanvasNode> {
        self.flush();
        self.out
    }

    fn flush(&mut self) {
        let inlines = std::mem::take(&mut self.pending);
        if !inline::is_blank(&inlines) && self.budget.take() {
            self.out.push(CanvasNode::Paragraph {
                inlines,
                placeholder: false,
            });
        }
    }

    /// Takes a container's block before its content uses the budget, so a
    /// full document drops the container instead of its last children.
    fn reserve(&mut self) -> bool {
        self.flush();
        self.extend_code = false;
        self.budget.take()
    }

    fn push(&mut self, node: CanvasNode) {
        self.flush();
        if self.budget.take() {
            self.out.push(node);
        }
        self.extend_code = false;
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Text(_) => self.push_inline(node),
            Node::Element(element) => self.element(node, element),
        }
    }

    fn push_inline(&mut self, node: &Node) {
        let nodes = std::slice::from_ref(node);
        inline::collect(nodes, &InlineStyle::default(), &mut self.pending);
    }

    fn element(&mut self, node: &Node, element: &Element) {
        match element.name.as_str() {
            "script" | "style" => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.heading(element),
            "p" => self.paragraph(element),
            "hr" => self.push(CanvasNode::Divider),
            "blockquote" if self.reserve() => {
                let quoted = blocks(&element.children, self.budget);
                self.out.push(CanvasNode::Quote(quoted));
            }
            "blockquote" => {}
            "table" => self.table(element),
            "ul" => self.push_list(element, ListKind::Bullet),
            "ol" => self.push_list(element, ListKind::Numbered),
            "img" if !element.has_attr("data-is-slack") => self.image(element, None),
            "div" => self.div(element),
            name if inline::is_inline_tag(name) => self.push_inline(node),
            _ if contains_block(element) => self.container(&element.children),
            _ => self.push_inline(node),
        }
    }

    fn container(&mut self, children: &[Node]) {
        self.flush();
        self.extend_code = false;
        let nested = blocks(children, self.budget);
        self.out.extend(nested);
    }

    fn heading(&mut self, element: &Element) {
        let mut inlines = collect_children(element);
        inline::trim_trailing_breaks(&mut inlines);
        if inline::is_blank(&inlines) {
            return self.push(CanvasNode::BlankLine);
        }
        let level = element.name[1..].parse::<u8>().unwrap_or(3).clamp(1, 3);
        self.push(CanvasNode::Heading {
            level,
            inlines,
            placeholder: element.has_class("default-content"),
        });
    }

    fn paragraph(&mut self, element: &Element) {
        if element.has_class("prettyprint") {
            return self.code_line(element);
        }
        let chip = if element.has_class("embedded-file") {
            Some(ChipKind::File)
        } else if element.has_class("embedded-link") {
            Some(ChipKind::Link)
        } else {
            None
        };
        if let Some(kind) = chip {
            let text = inline::text_content(&element.children, " ")
                .trim()
                .to_string();
            return self.push(CanvasNode::Chip { kind, text });
        }
        let inlines = collect_children(element);
        if inline::is_blank(&inlines) {
            return self.push(CanvasNode::BlankLine);
        }
        self.push(CanvasNode::Paragraph {
            inlines,
            placeholder: element.has_class("default-content"),
        });
    }

    /// Consecutive `p.prettyprint` lines form one code block.
    fn code_line(&mut self, element: &Element) {
        let text = inline::text_content(&element.children, "\n");
        if self.extend_code {
            if let Some(CanvasNode::CodeBlock(code)) = self.out.last_mut() {
                code.push('\n');
                code.push_str(&text);
                return;
            }
        }
        self.push(CanvasNode::CodeBlock(text));
        self.extend_code = true;
    }

    fn div(&mut self, element: &Element) {
        match element.attr("data-section-style") {
            Some("5") => self.list_section(element, ListKind::Bullet),
            Some("6") => self.list_section(element, ListKind::Numbered),
            Some("7") => self.list_section(element, ListKind::Check),
            Some("11") if self.image_section(element) => {}
            _ => self.container(&element.children),
        }
    }

    /// A list wrapper: each `ul`/`ol` inside is a list of `kind`.
    fn list_section(&mut self, element: &Element, kind: ListKind) {
        for child in &element.children {
            match child {
                Node::Element(list) if is_list_tag(&list.name) => self.push_list(list, kind),
                other => self.node(other),
            }
        }
    }

    fn push_list(&mut self, element: &Element, default_kind: ListKind) {
        let kind = if element.name == "ol" && default_kind == ListKind::Bullet {
            ListKind::Numbered
        } else {
            default_kind
        };
        if self.reserve() {
            let items = list_items(&element.children, self.budget);
            self.out.push(CanvasNode::List(CanvasList { kind, items }));
        }
    }

    /// A table, then the text of anything in it that is not a row or cell,
    /// so unknown markup still reads.
    fn table(&mut self, element: &Element) {
        if !self.reserve() {
            return;
        }
        let mut table = TableBuilder {
            budget: self.budget,
            rows: Vec::new(),
            loose: String::new(),
        };
        table.rows(&element.children);
        let loose = table.loose.trim().to_string();
        self.out
            .push(CanvasNode::Table(CanvasTable { rows: table.rows }));
        self.push_caption_only(loose);
    }

    /// A block image wrapper. Returns false when it holds no `img`.
    fn image_section(&mut self, element: &Element) -> bool {
        let mut images = element.children.iter().filter_map(|child| match child {
            Node::Element(img) if img.name == "img" => Some(img),
            _ => None,
        });
        let Some(first) = images.next() else {
            return false;
        };
        let loose_text: String = element
            .children
            .iter()
            .filter(|child| !matches!(child, Node::Element(img) if img.name == "img"))
            .map(|child| inline::text_content(std::slice::from_ref(child), " "))
            .collect();
        self.image(first, Some(loose_text.trim()));
        for img in images {
            self.image(img, None);
        }
        true
    }

    /// Pushes a block image; `extra_caption` fills in when the `img` has none.
    fn image(&mut self, element: &Element, extra_caption: Option<&str>) {
        let own = inline::text_content(&element.children, " ");
        let mut caption = own.trim().to_string();
        if caption.is_empty() {
            caption = extra_caption.unwrap_or_default().to_string();
        }
        let Some(src) = element.attr("src").filter(|src| !src.is_empty()) else {
            return self.push_caption_only(caption);
        };
        self.push(CanvasNode::Image(CanvasImage {
            src: src.to_string(),
            width: dimension(element, "width"),
            height: dimension(element, "height"),
            caption,
        }));
    }

    /// An image without a source still shows its caption (and loose table
    /// text its text).
    fn push_caption_only(&mut self, caption: String) {
        if caption.is_empty() {
            return;
        }
        let inlines = vec![CanvasInline::Text {
            text: caption,
            style: InlineStyle::default(),
        }];
        self.push(CanvasNode::Paragraph {
            inlines,
            placeholder: false,
        });
    }
}

fn dimension(element: &Element, name: &str) -> Option<u32> {
    element
        .attr(name)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
}

fn collect_children(element: &Element) -> Vec<CanvasInline> {
    let mut inlines = Vec::new();
    inline::collect(&element.children, &InlineStyle::default(), &mut inlines);
    inlines
}

fn is_list_tag(name: &str) -> bool {
    matches!(name, "ul" | "ol")
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "hr"
            | "blockquote"
            | "table"
            | "div"
            | "ul"
            | "ol"
    )
}

fn contains_block(element: &Element) -> bool {
    element.children.iter().any(|child| match child {
        Node::Element(child) => is_block_tag(&child.name) || contains_block(child),
        Node::Text(_) => false,
    })
}

/// Items of a `ul`. Slack nests a list as a sibling `ul` after the parent
/// `li`; it becomes that item's children. A `ul` inside an `li` works too.
/// Each item takes a block from `budget`; the list stops when it runs out.
fn list_items(children: &[Node], budget: &Budget) -> Vec<CanvasListItem> {
    let mut items: Vec<CanvasListItem> = Vec::new();
    for child in children {
        match child {
            Node::Element(li) if li.name == "li" => {
                if !budget.take() {
                    break;
                }
                items.push(list_item(li, budget));
            }
            Node::Element(list) if is_list_tag(&list.name) => {
                attach_nested(&mut items, list_items(&list.children, budget));
            }
            Node::Text(text) if text.trim().is_empty() => {}
            other => {
                let mut inlines = Vec::new();
                inline::collect(
                    std::slice::from_ref(other),
                    &InlineStyle::default(),
                    &mut inlines,
                );
                if !inline::is_blank(&inlines) {
                    if !budget.take() {
                        break;
                    }
                    items.push(plain_item(inlines));
                }
            }
        }
    }
    items
}

fn attach_nested(items: &mut Vec<CanvasListItem>, nested: Vec<CanvasListItem>) {
    if nested.is_empty() {
        return;
    }
    match items.last_mut() {
        Some(parent) => parent.children.extend(nested),
        None => {
            let mut orphan = plain_item(Vec::new());
            orphan.children = nested;
            items.push(orphan);
        }
    }
}

fn plain_item(inlines: Vec<CanvasInline>) -> CanvasListItem {
    CanvasListItem {
        inlines,
        checked: false,
        children: Vec::new(),
    }
}

fn list_item(li: &Element, budget: &Budget) -> CanvasListItem {
    let mut inlines = Vec::new();
    let mut nested = Vec::new();
    for child in &li.children {
        match child {
            Node::Element(list) if is_list_tag(&list.name) => {
                nested.extend(list_items(&list.children, budget));
            }
            other => inline::collect(
                std::slice::from_ref(other),
                &InlineStyle::default(),
                &mut inlines,
            ),
        }
    }
    inline::trim_trailing_breaks(&mut inlines);
    CanvasListItem {
        inlines,
        checked: li.has_class("checked"),
        children: nested,
    }
}

/// Rows and cells of one table, capped, plus the text of anything else.
struct TableBuilder<'a> {
    budget: &'a Budget,
    rows: Vec<Vec<CanvasTableCell>>,
    loose: String,
}

impl TableBuilder<'_> {
    fn rows(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Element(row) if row.name == "tr" => {
                    if self.rows.len() >= MAX_TABLE_ROWS || self.budget.full() {
                        self.budget.truncated.set(true);
                        return;
                    }
                    let cells = self.cells(row);
                    self.rows.push(cells);
                }
                Node::Element(group)
                    if matches!(group.name.as_str(), "thead" | "tbody" | "tfoot") =>
                {
                    self.rows(&group.children);
                }
                other => self.keep_text(other),
            }
        }
    }

    fn cells(&mut self, row: &Element) -> Vec<CanvasTableCell> {
        let mut cells = Vec::new();
        for node in &row.children {
            match node {
                Node::Element(cell) if matches!(cell.name.as_str(), "td" | "th") => {
                    if cells.len() >= MAX_TABLE_COLUMNS || !self.budget.take() {
                        self.budget.truncated.set(true);
                        break;
                    }
                    cells.push(CanvasTableCell {
                        header: cell.name == "th",
                        blocks: blocks(&cell.children, self.budget),
                    });
                }
                other => self.keep_text(other),
            }
        }
        cells
    }

    fn keep_text(&mut self, node: &Node) {
        let text = inline::text_content(std::slice::from_ref(node), " ");
        let text = text.trim();
        if !text.is_empty() {
            if !self.loose.is_empty() {
                self.loose.push(' ');
            }
            self.loose.push_str(text);
        }
    }
}
