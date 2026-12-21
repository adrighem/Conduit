//! The canvas page model. Mirrors exactly what Slack's canvas HTML can say;
//! see the Wire Format section of the canvas tabs spec.

/// A converted canvas: blocks in reading order (columns are stacked).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CanvasDocument {
    pub nodes: Vec<CanvasNode>,
}

impl CanvasDocument {
    /// True when there is nothing to show: no nodes, or only blank lines.
    pub fn is_empty(&self) -> bool {
        self.nodes
            .iter()
            .all(|node| matches!(node, CanvasNode::BlankLine))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasNode {
    /// `h1` to `h3` (deeper headings clamp to 3). `placeholder` marks Slack's
    /// template text (`class="default-content"`) so the UI can dim it.
    Heading {
        level: u8,
        inlines: Vec<CanvasInline>,
        placeholder: bool,
    },
    Paragraph {
        inlines: Vec<CanvasInline>,
        placeholder: bool,
    },
    /// An empty `p.line`.
    BlankLine,
    Divider,
    Quote(Vec<CanvasNode>),
    /// Consecutive `p.prettyprint` lines joined with `\n`.
    CodeBlock(String),
    /// An embedded file or link, text only.
    Chip {
        kind: ChipKind,
        text: String,
    },
    List(CanvasList),
    Image(CanvasImage),
    Table(CanvasTable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipKind {
    File,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// `data-section-style="5"`.
    Bullet,
    /// `data-section-style="6"`.
    Numbered,
    /// `data-section-style="7"`; items carry their checked state.
    Check,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CanvasList {
    pub kind: ListKind,
    pub items: Vec<CanvasListItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CanvasListItem {
    pub inlines: Vec<CanvasInline>,
    /// `li.checked`; only meaningful for check lists.
    pub checked: bool,
    /// Nested items (same kind as the parent list).
    pub children: Vec<CanvasListItem>,
}

/// A block image (`div[data-section-style="11"] > img`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasImage {
    pub src: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub caption: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CanvasTable {
    pub rows: Vec<Vec<CanvasTableCell>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CanvasTableCell {
    /// A `th` cell.
    pub header: bool,
    pub blocks: Vec<CanvasNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasInline {
    Text {
        text: String,
        style: InlineStyle,
    },
    LineBreak,
    /// An inline image such as a custom emoji (`img[data-is-slack]`).
    Image {
        src: String,
        alt: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    /// `lnk[href]`.
    pub link: Option<String>,
    /// Text of a Slack entity (`control`, e.g. a mention). Text only: Slack
    /// sends neither an id nor an href for it.
    pub entity: bool,
}
