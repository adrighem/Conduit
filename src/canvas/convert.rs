//! Quip HTML to [`CanvasDocument`]. Pure and total: any input converts.
//!
//! Containers without meaning of their own (`div`, flexbox columns, unknown
//! block elements) are flattened into document order. Unknown elements keep
//! their text content.

use super::document::{
    CanvasDocument, CanvasImage, CanvasInline, CanvasList, CanvasListItem, CanvasNode, CanvasTable,
    CanvasTableCell, ChipKind, InlineStyle, ListKind,
};
use super::html::{self, Element, Node};
use super::inline;

/// Converts a canvas download. A 0 byte body gives an empty document.
pub(crate) fn convert(html: &str) -> CanvasDocument {
    CanvasDocument {
        nodes: blocks(&html::parse(html)),
    }
}

fn blocks(nodes: &[Node]) -> Vec<CanvasNode> {
    let mut builder = BlockBuilder::default();
    for node in nodes {
        builder.node(node);
    }
    builder.finish()
}

/// Collects blocks; loose inline content between blocks becomes paragraphs.
#[derive(Default)]
struct BlockBuilder {
    out: Vec<CanvasNode>,
    pending: Vec<CanvasInline>,
    /// The last node is a code block that another `p.prettyprint` extends.
    extend_code: bool,
}

impl BlockBuilder {
    fn finish(mut self) -> Vec<CanvasNode> {
        self.flush();
        self.out
    }

    fn flush(&mut self) {
        let inlines = std::mem::take(&mut self.pending);
        if !inline::is_blank(&inlines) {
            self.out.push(CanvasNode::Paragraph {
                inlines,
                placeholder: false,
            });
        }
    }

    fn push(&mut self, node: CanvasNode) {
        self.flush();
        self.out.push(node);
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
            "blockquote" => self.push(CanvasNode::Quote(blocks(&element.children))),
            "table" => self.push(CanvasNode::Table(table(element))),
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
        self.out.extend(blocks(children));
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
        let items = list_items(&element.children);
        self.push(CanvasNode::List(CanvasList { kind, items }));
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

    /// An image without a source still shows its caption.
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
fn list_items(children: &[Node]) -> Vec<CanvasListItem> {
    let mut items: Vec<CanvasListItem> = Vec::new();
    for child in children {
        match child {
            Node::Element(li) if li.name == "li" => items.push(list_item(li)),
            Node::Element(list) if is_list_tag(&list.name) => {
                attach_nested(&mut items, list_items(&list.children));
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

fn list_item(li: &Element) -> CanvasListItem {
    let mut inlines = Vec::new();
    let mut nested = Vec::new();
    for child in &li.children {
        match child {
            Node::Element(list) if is_list_tag(&list.name) => {
                nested.extend(list_items(&list.children));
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

fn table(element: &Element) -> CanvasTable {
    let mut rows = Vec::new();
    collect_rows(&element.children, &mut rows);
    CanvasTable { rows }
}

fn collect_rows(nodes: &[Node], rows: &mut Vec<Vec<CanvasTableCell>>) {
    for node in nodes {
        let Node::Element(element) = node else {
            continue;
        };
        match element.name.as_str() {
            "tr" => rows.push(cells(element)),
            "thead" | "tbody" | "tfoot" => collect_rows(&element.children, rows),
            _ => {}
        }
    }
}

fn cells(row: &Element) -> Vec<CanvasTableCell> {
    row.children
        .iter()
        .filter_map(|node| match node {
            Node::Element(cell) if matches!(cell.name.as_str(), "td" | "th") => {
                Some(CanvasTableCell {
                    header: cell.name == "th",
                    blocks: blocks(&cell.children),
                })
            }
            _ => None,
        })
        .collect()
}
