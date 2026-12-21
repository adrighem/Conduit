//! Pure helpers behind the canvas renderer: Pango markup from inline runs,
//! list markers and heading classes. No widgets, so they run without GTK.

use gtk::glib;

use super::document::{CanvasInline, InlineStyle, ListKind};

/// Pango markup for `inlines`; every text is escaped. `bold` wraps the whole
/// run (table header cells). Inline images have no place in a label, so they
/// read as their alt text; the renderer splits paragraphs at images first
/// (see [`split_at_images`]).
pub(super) fn inlines_to_pango(inlines: &[CanvasInline], bold: bool) -> String {
    let mut markup = String::new();
    for inline in inlines {
        match inline {
            CanvasInline::Text { text, style } => push_styled(&mut markup, text, style),
            CanvasInline::LineBreak => markup.push('\n'),
            CanvasInline::Image { alt, .. } => markup.push_str(&glib::markup_escape_text(alt)),
        }
    }
    if bold && !markup.is_empty() {
        format!("<b>{markup}</b>")
    } else {
        markup
    }
}

fn push_styled(markup: &mut String, text: &str, style: &InlineStyle) {
    // Outermost first, so the closing tags mirror the opening ones. An entity
    // (a mention, say) is plain text: Slack sends neither id nor href for it.
    let mut closers = Vec::new();
    if let Some(href) = style.link.as_deref() {
        markup.push_str(&format!("<a href=\"{}\">", glib::markup_escape_text(href)));
        closers.push("</a>");
    }
    for (on, open, close) in [
        (style.bold, "<b>", "</b>"),
        (style.italic, "<i>", "</i>"),
        (style.underline, "<u>", "</u>"),
        (style.strike, "<s>", "</s>"),
        (style.code, "<tt>", "</tt>"),
    ] {
        if on {
            markup.push_str(open);
            closers.push(close);
        }
    }
    markup.push_str(&glib::markup_escape_text(text));
    for close in closers.iter().rev() {
        markup.push_str(close);
    }
}

/// One stretch of a paragraph: text a label can show, or an inline image
/// that needs a widget of its own.
#[derive(Debug, PartialEq)]
pub(super) enum Segment<'a> {
    Text(&'a [CanvasInline]),
    Image { src: &'a str, alt: &'a str },
}

/// Splits `inlines` at every inline image, keeping the order.
pub(super) fn split_at_images(inlines: &[CanvasInline]) -> Vec<Segment<'_>> {
    let mut segments = Vec::new();
    let mut start = 0;
    for (index, inline) in inlines.iter().enumerate() {
        if let CanvasInline::Image { src, alt } = inline {
            if start < index {
                segments.push(Segment::Text(&inlines[start..index]));
            }
            segments.push(Segment::Image { src, alt });
            start = index + 1;
        }
    }
    if start < inlines.len() {
        segments.push(Segment::Text(&inlines[start..]));
    }
    segments
}

/// True when `inlines` show nothing: no runs, or only empty text.
pub(super) fn is_blank(inlines: &[CanvasInline]) -> bool {
    inlines.iter().all(|inline| match inline {
        CanvasInline::Text { text, .. } => text.is_empty(),
        CanvasInline::LineBreak | CanvasInline::Image { .. } => false,
    })
}

/// The marker drawn before list item `index` (zero based) at nesting `depth`.
/// Check lists draw a check button instead, so they have none.
pub(super) fn list_marker(kind: ListKind, depth: usize, index: usize) -> Option<String> {
    match kind {
        ListKind::Bullet => Some(["\u{2022}", "\u{25E6}", "\u{25AA}"][depth.min(2)].to_string()),
        ListKind::Numbered => Some(format!("{}.", index + 1)),
        ListKind::Check => None,
    }
}

/// The libadwaita title style of heading `level`; deeper levels clamp.
pub(super) fn heading_class(level: u8) -> &'static str {
    match level {
        0 | 1 => "title-1",
        2 => "title-2",
        _ => "title-3",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, style: InlineStyle) -> CanvasInline {
        CanvasInline::Text {
            text: text.to_string(),
            style,
        }
    }

    fn plain(value: &str) -> CanvasInline {
        text(value, InlineStyle::default())
    }

    fn image(src: &str) -> CanvasInline {
        CanvasInline::Image {
            src: src.to_string(),
            alt: ":x:".to_string(),
        }
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            inlines_to_pango(&[plain("a < b & \"c\"")], false),
            "a &lt; b &amp; &quot;c&quot;"
        );
    }

    #[test]
    fn styles_nest_and_close_in_order() {
        let style = InlineStyle {
            bold: true,
            italic: true,
            underline: true,
            strike: true,
            code: true,
            link: Some("https://example.com/?a=1&b=\"2\"".to_string()),
            entity: false,
        };
        assert_eq!(
            inlines_to_pango(&[text("x", style)], false),
            "<a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">\
             <b><i><u><s><tt>x</tt></s></u></i></b></a>"
        );
    }

    #[test]
    fn entities_stay_plain_text() {
        let style = InlineStyle {
            entity: true,
            ..InlineStyle::default()
        };
        assert_eq!(inlines_to_pango(&[text("@ada", style)], false), "@ada");
    }

    #[test]
    fn line_breaks_and_alt_text_read_inline() {
        let runs = [plain("a"), CanvasInline::LineBreak, image("u")];
        assert_eq!(inlines_to_pango(&runs, false), "a\n:x:");
    }

    #[test]
    fn bold_wraps_the_whole_run_but_not_nothing() {
        assert_eq!(inlines_to_pango(&[plain("h")], true), "<b>h</b>");
        assert_eq!(inlines_to_pango(&[], true), "");
    }

    #[test]
    fn split_keeps_order_around_images() {
        let runs = [plain("a"), image("1"), image("2"), plain("b")];
        let segments = split_at_images(&runs);
        assert_eq!(
            segments,
            vec![
                Segment::Text(&runs[0..1]),
                Segment::Image {
                    src: "1",
                    alt: ":x:"
                },
                Segment::Image {
                    src: "2",
                    alt: ":x:"
                },
                Segment::Text(&runs[3..4]),
            ]
        );
        assert_eq!(split_at_images(&runs[..1]), vec![Segment::Text(&runs[..1])]);
        assert!(split_at_images(&[]).is_empty());
    }

    #[test]
    fn blank_detection() {
        assert!(is_blank(&[]));
        assert!(is_blank(&[plain("")]));
        assert!(!is_blank(&[plain(" ")]));
        assert!(!is_blank(&[CanvasInline::LineBreak]));
    }

    #[test]
    fn markers_follow_kind_depth_and_position() {
        assert_eq!(
            list_marker(ListKind::Bullet, 0, 4).as_deref(),
            Some("\u{2022}")
        );
        assert_eq!(
            list_marker(ListKind::Bullet, 1, 0).as_deref(),
            Some("\u{25E6}")
        );
        assert_eq!(
            list_marker(ListKind::Bullet, 9, 0).as_deref(),
            Some("\u{25AA}")
        );
        assert_eq!(list_marker(ListKind::Numbered, 0, 0).as_deref(), Some("1."));
        assert_eq!(
            list_marker(ListKind::Numbered, 2, 11).as_deref(),
            Some("12.")
        );
        assert_eq!(list_marker(ListKind::Check, 0, 0), None);
    }

    #[test]
    fn heading_levels_clamp_to_title_styles() {
        assert_eq!(heading_class(1), "title-1");
        assert_eq!(heading_class(2), "title-2");
        assert_eq!(heading_class(3), "title-3");
        assert_eq!(heading_class(7), "title-3");
    }
}
