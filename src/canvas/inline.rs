//! Inline content: text runs, styles, links, entities and inline images.

use super::document::{CanvasInline, InlineStyle};
use super::html::{Element, Node};

const INLINE_TAGS: &[&str] = &[
    "a", "abbr", "b", "br", "code", "control", "del", "em", "font", "i", "img", "ins", "lnk",
    "mark", "s", "small", "span", "strike", "strong", "sub", "sup", "u",
];

pub(super) fn is_inline_tag(name: &str) -> bool {
    INLINE_TAGS.contains(&name)
}

/// Appends the inline runs of `nodes`, merging neighbours with equal style.
pub(super) fn collect(nodes: &[Node], style: &InlineStyle, out: &mut Vec<CanvasInline>) {
    for node in nodes {
        match node {
            Node::Text(text) => push_text(out, text, style),
            Node::Element(element) => collect_element(element, style, out),
        }
    }
}

fn collect_element(element: &Element, style: &InlineStyle, out: &mut Vec<CanvasInline>) {
    match element.name.as_str() {
        "script" | "style" => {}
        "br" => out.push(CanvasInline::LineBreak),
        "img" => push_image(element, style, out),
        _ => collect(&element.children, &styled(element, style), out),
    }
}

/// The style inside `element`: the outer style plus what the tag adds.
fn styled(element: &Element, outer: &InlineStyle) -> InlineStyle {
    let mut style = outer.clone();
    match element.name.as_str() {
        "b" | "strong" => style.bold = true,
        "i" | "em" => style.italic = true,
        "u" | "ins" => style.underline = true,
        "del" | "s" | "strike" => style.strike = true,
        "code" => style.code = true,
        "control" => style.entity = true,
        "lnk" | "a" => {
            if let Some(href) = element.attr("href").and_then(safe_link) {
                style.link = Some(href);
            }
        }
        _ => {}
    }
    style
}

/// Link schemes a canvas may open. Anything else (`file:`, `smb:`, custom
/// URI handlers, relative or unparsable targets) reads as plain text, so a
/// canvas cannot make a click launch a local handler.
const LINK_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// `href` when it is an absolute URL with an allowed scheme.
pub(super) fn safe_link(href: &str) -> Option<String> {
    let url = url::Url::parse(href.trim()).ok()?;
    LINK_SCHEMES
        .contains(&url.scheme())
        .then(|| href.trim().to_string())
}

fn push_text(out: &mut Vec<CanvasInline>, text: &str, style: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(CanvasInline::Text {
        text: last,
        style: last_style,
    }) = out.last_mut()
    {
        if last_style == style {
            last.push_str(text);
            return;
        }
    }
    out.push(CanvasInline::Text {
        text: text.to_string(),
        style: style.clone(),
    });
}

/// An inline image keeps its caption text as `alt` (Slack puts the emoji
/// name there). Without a `src` it degrades to that text.
fn push_image(element: &Element, style: &InlineStyle, out: &mut Vec<CanvasInline>) {
    let caption = text_content(&element.children, " ");
    let alt = if caption.trim().is_empty() {
        element.attr("alt").unwrap_or_default().to_string()
    } else {
        caption.trim().to_string()
    };
    match element.attr("src").filter(|src| !src.is_empty()) {
        Some(src) => out.push(CanvasInline::Image {
            src: src.to_string(),
            alt,
        }),
        None => push_text(out, &alt, style),
    }
}

/// All text below `nodes`; `line_break` stands in for each `br`.
pub(super) fn text_content(nodes: &[Node], line_break: &str) -> String {
    let mut text = String::new();
    append_text_content(nodes, line_break, &mut text);
    text
}

fn append_text_content(nodes: &[Node], line_break: &str, out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Element(element) => match element.name.as_str() {
                "br" => out.push_str(line_break),
                "script" | "style" => {}
                _ => append_text_content(&element.children, line_break, out),
            },
        }
    }
}

pub(super) fn trim_trailing_breaks(inlines: &mut Vec<CanvasInline>) {
    while matches!(inlines.last(), Some(CanvasInline::LineBreak)) {
        inlines.pop();
    }
}

/// True when the runs show nothing: no runs, or only breaks and whitespace.
pub(super) fn is_blank(inlines: &[CanvasInline]) -> bool {
    inlines.iter().all(|inline| match inline {
        CanvasInline::Text { text, .. } => text.trim().is_empty(),
        CanvasInline::LineBreak => true,
        CanvasInline::Image { .. } => false,
    })
}
