//! The canvas page model. Mirrors exactly what Slack's canvas HTML can say;
//! see the Wire Format section of the canvas tabs spec.

/// A converted canvas: blocks in reading order (columns are stacked).
/// `pub` only because the `pub` `RuntimeEventKind` carries it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CanvasDocument {
    pub(crate) nodes: Vec<CanvasNode>,
}

impl CanvasDocument {
    /// True when there is nothing to show: no nodes, or only blank lines.
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes
            .iter()
            .all(|node| matches!(node, CanvasNode::BlankLine))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CanvasNode {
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
    /// Conversion stopped at a size cap; the rest is only in Slack.
    Truncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChipKind {
    File,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    /// `data-section-style="5"`.
    Bullet,
    /// `data-section-style="6"`.
    Numbered,
    /// `data-section-style="7"`; items carry their checked state.
    Check,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CanvasList {
    pub(crate) kind: ListKind,
    pub(crate) items: Vec<CanvasListItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CanvasListItem {
    pub(crate) inlines: Vec<CanvasInline>,
    /// `li.checked`; only meaningful for check lists.
    pub(crate) checked: bool,
    /// Nested items (same kind as the parent list).
    pub(crate) children: Vec<CanvasListItem>,
}

/// A block image (`div[data-section-style="11"] > img`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CanvasImage {
    pub(crate) src: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) caption: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CanvasTable {
    pub(crate) rows: Vec<Vec<CanvasTableCell>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CanvasTableCell {
    /// A `th` cell.
    pub(crate) header: bool,
    pub(crate) blocks: Vec<CanvasNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CanvasInline {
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
pub(crate) struct InlineStyle {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
    /// `lnk[href]`.
    pub(crate) link: Option<String>,
    /// Text of a Slack entity (`control`, e.g. a mention). Text only: Slack
    /// sends neither an id nor an href for it.
    pub(crate) entity: bool,
}
