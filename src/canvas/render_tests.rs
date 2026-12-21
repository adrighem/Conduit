use super::convert::convert;

const LISTS_NESTED: &str = include_str!("fixtures/lists_nested.html");
const CHECKLIST_TABLE: &str = include_str!("fixtures/checklist_table.html");
const CODE_QUOTE_RULE: &str = include_str!("fixtures/code_quote_rule.html");
const IMAGES_COLUMNS: &str = include_str!("fixtures/images_columns.html");
const INLINE_STYLES: &str = include_str!("fixtures/inline_styles.html");
const TEMPLATE_DEFAULT: &str = include_str!("fixtures/template_default_content.html");
const ALL_FIXTURES: [&str; 6] = [
    LISTS_NESTED,
    CHECKLIST_TABLE,
    CODE_QUOTE_RULE,
    IMAGES_COLUMNS,
    INLINE_STYLES,
    TEMPLATE_DEFAULT,
];

#[test]
fn every_fixture_converts_to_content() {
    // Guards the graphical tests below: they assert on what these produce.
    for html in ALL_FIXTURES {
        assert!(!convert(html).is_empty());
    }
}

mod graphical {
    use std::cell::RefCell;
    use std::rc::Rc;

    use adw::prelude::*;
    use gtk::{glib, Widget};

    use super::*;
    use crate::canvas::render::{render_document, CanvasRender, LinkHandler};
    use crate::timeline::tests::{descendants, pump, pump_until, run_gtk_test};

    fn render_with(html: &str, on_link: LinkHandler) -> CanvasRender {
        let _ = adw::init();
        render_document(&convert(html), on_link)
    }

    fn render(html: &str) -> CanvasRender {
        render_with(html, Rc::new(|_| {}))
    }

    fn all(render: &CanvasRender) -> Vec<Widget> {
        descendants(render.root().upcast_ref())
    }

    fn labels(render: &CanvasRender) -> Vec<gtk::Label> {
        all(render)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .collect()
    }

    fn with_class(render: &CanvasRender, class: &str) -> Vec<gtk::Label> {
        labels(render)
            .into_iter()
            .filter(|label| label.has_css_class(class))
            .collect()
    }

    fn texts(labels: &[gtk::Label]) -> Vec<String> {
        labels
            .iter()
            .map(|label| label.text().to_string())
            .collect()
    }

    fn check_buttons(render: &CanvasRender) -> Vec<gtk::CheckButton> {
        all(render)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::CheckButton>().ok())
            .collect()
    }

    fn texture() -> gtk::gdk::Texture {
        let pixels = glib::Bytes::from_owned(vec![0xffu8; 4 * 4 * 4]);
        gtk::gdk::MemoryTexture::new(4, 4, gtk::gdk::MemoryFormat::R8g8b8a8, &pixels, 16).upcast()
    }

    /// A stable description of the tree: widget type, classes, label text.
    fn structure(widget: &Widget) -> Vec<String> {
        let mut lines = Vec::new();
        for node in std::iter::once(widget.clone()).chain(descendants(widget)) {
            let text = node
                .downcast_ref::<gtk::Label>()
                .map(|label| label.label().to_string())
                .unwrap_or_default();
            lines.push(format!(
                "{} {:?} {text}",
                node.type_().name(),
                node.css_classes()
            ));
        }
        lines
    }

    #[test]
    fn headings_use_title_styles_and_keep_their_text() {
        run_gtk_test(|| {
            let rendered = render(LISTS_NESTED);
            assert_eq!(texts(&with_class(&rendered, "title-1")), ["Alpha heading"]);
            // The mention inside the h2 is plain entity text.
            assert_eq!(texts(&with_class(&rendered, "title-2")), ["Beta Person"]);
            assert!(with_class(&rendered, "title-3").is_empty());
            assert!(with_class(&rendered, "dim-label").is_empty());
        });
    }

    #[test]
    fn lists_show_markers_nesting_and_numbers() {
        run_gtk_test(|| {
            let rendered = render(LISTS_NESTED);
            let markers: Vec<String> = labels(&rendered)
                .iter()
                .map(|label| label.text().to_string())
                .filter(|text| text.chars().count() <= 3 && !text.is_empty())
                .collect();
            assert_eq!(
                markers,
                ["\u{2022}", "\u{25E6}", "\u{25AA}", "\u{25E6}", "\u{2022}", "1.", "2."]
            );
            // Two nested bullet levels, indented under their parents.
            let indented = all(&rendered)
                .into_iter()
                .filter(|widget| widget.is::<gtk::Box>() && widget.margin_start() == 24)
                .count();
            assert_eq!(indented, 2, "child list and grandchild list");
        });
    }

    #[test]
    fn links_become_markup_and_reach_the_handler() {
        run_gtk_test(|| {
            let clicked = Rc::new(RefCell::new(Vec::<String>::new()));
            let sink = clicked.clone();
            let rendered = render_with(
                LISTS_NESTED,
                Rc::new(move |uri| sink.borrow_mut().push(uri.to_string())),
            );
            let link = labels(&rendered)
                .into_iter()
                .find(|label| {
                    label
                        .label()
                        .contains("<a href=\"https://example.com/one\">")
                })
                .expect("the link label");
            assert!(link.label().contains(">First link</a> and text"));
            let handled: bool =
                link.emit_by_name("activate-link", &[&"https://example.com/one".to_string()]);
            assert!(handled, "clicks never fall through to GTK's own opener");
            assert_eq!(*clicked.borrow(), ["https://example.com/one"]);
        });
    }

    #[test]
    fn check_lists_are_read_only_and_keep_their_state() {
        run_gtk_test(|| {
            let rendered = render(CHECKLIST_TABLE);
            let checks = check_buttons(&rendered);
            let states: Vec<bool> = checks.iter().map(|check| check.is_active()).collect();
            // Top list with a nested item, then the list inside a table cell.
            assert_eq!(states, [true, false, true, true, false]);
            assert!(checks.iter().all(|check| !check.is_sensitive()));
        });
    }

    #[test]
    fn tables_are_bordered_grids_with_bold_headers() {
        run_gtk_test(|| {
            let rendered = render(CHECKLIST_TABLE);
            let grid = all(&rendered)
                .into_iter()
                .find_map(|widget| {
                    widget
                        .has_css_class("timeline-table")
                        .then(|| widget.downcast::<gtk::Grid>().ok())
                        .flatten()
                })
                .expect("a table grid");
            let cells: Vec<Widget> =
                std::iter::successors(grid.first_child(), |widget| widget.next_sibling()).collect();
            assert_eq!(cells.len(), 6, "three rows of two cells");
            assert!(cells
                .iter()
                .all(|cell| cell.has_css_class("timeline-table-cell")));
            for (column, name) in [(0, "Name"), (1, "Status")] {
                let header = grid.child_at(column, 0).expect("header cell");
                let label = descendants(&header)
                    .into_iter()
                    .find_map(|widget| widget.downcast::<gtk::Label>().ok())
                    .expect("header label");
                assert_eq!(label.label(), format!("<b>{name}</b>"));
            }
            let body = grid.child_at(0, 1).expect("body cell");
            let body_label = descendants(&body)
                .into_iter()
                .find_map(|widget| widget.downcast::<gtk::Label>().ok())
                .expect("body label");
            assert_eq!(body_label.label(), "Delta Person");
            // A cell holding two paragraphs keeps both.
            let multi = grid.child_at(0, 2).expect("multi paragraph cell");
            let paragraphs = descendants(&multi)
                .into_iter()
                .filter(|widget| widget.is::<gtk::Label>())
                .count();
            assert_eq!(paragraphs, 2);
        });
    }

    #[test]
    fn placeholder_text_is_dimmed_and_real_text_is_not() {
        run_gtk_test(|| {
            let rendered = render(TEMPLATE_DEFAULT);
            let dimmed = with_class(&rendered, "dim-label");
            assert_eq!(
                texts(&dimmed),
                ["Template title", "Replace this hint with your text"]
            );
            let real = labels(&rendered)
                .into_iter()
                .find(|label| label.text() == "Real content")
                .expect("real content");
            assert!(!real.has_css_class("dim-label"));
        });
    }

    #[test]
    fn code_quotes_dividers_and_chips_render_as_blocks() {
        run_gtk_test(|| {
            let rendered = render(CODE_QUOTE_RULE);
            let code = with_class(&rendered, "code-block");
            assert_eq!(
                texts(&code),
                [
                    "let a = 1;\nlet b = 2;\n\nreturn a + b;\nsecond <line> & more",
                    "separate block"
                ]
            );
            assert!(code.iter().all(|label| label.is_selectable()
                && label.has_css_class("monospace")
                && label.wraps()));

            let quote = all(&rendered)
                .into_iter()
                .find(|widget| widget.has_css_class("blockquote"))
                .expect("a quote");
            let quoted = descendants(&quote)
                .into_iter()
                .find_map(|widget| widget.downcast::<gtk::Label>().ok())
                .expect("quoted label");
            assert_eq!(quoted.label(), "Quoted <b>text</b> here");

            assert!(all(&rendered)
                .iter()
                .any(|widget| widget.is::<gtk::Separator>()));
            let chips: Vec<Widget> = all(&rendered)
                .into_iter()
                .filter(|widget| widget.has_css_class("card"))
                .collect();
            assert_eq!(chips.len(), 2);
            let chip_text: Vec<String> = chips
                .iter()
                .flat_map(descendants)
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .map(|label| label.text().to_string())
                .collect();
            assert_eq!(chip_text, ["Report file name", "https://example.com/page"]);
        });
    }

    #[test]
    fn inline_styles_become_pango_markup() {
        run_gtk_test(|| {
            let rendered = render(INLINE_STYLES);
            let markup: Vec<String> = labels(&rendered)
                .iter()
                .map(|label| label.label().to_string())
                .collect();
            assert!(markup[0].starts_with("<b>Bold</b> <i>italic</i> <u>under</u> <s>struck</s>"));
            assert!(markup[0].contains("<tt>mono</tt>"));
            assert!(markup
                .iter()
                .any(|text| text.contains("<a href=\"https://example.com/a?x=1&amp;y=2\">")));
            assert!(markup
                .iter()
                .any(|text| text.contains("Mention Epsilon Person done")));
            // Entities, angle brackets and ampersands are escaped, never markup.
            assert!(markup
                .iter()
                .any(|text| text.contains("Entities &amp; &lt;tags&gt;")));
        });
    }

    #[test]
    fn images_wait_as_placeholders_until_a_texture_arrives() {
        run_gtk_test(|| {
            let rendered = render(IMAGES_COLUMNS);
            assert_eq!(
                rendered.image_keys(),
                [
                    "https://example.com/files/one.png",
                    "https://example.com/files/two.png",
                    "https://example.com/emoji/party.png"
                ]
            );
            let pictures = || -> Vec<gtk::Picture> {
                all(&rendered)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Picture>().ok())
                    .collect()
            };
            assert_eq!(pictures().len(), 2);
            assert!(pictures()
                .iter()
                .all(|picture| picture.paintable().is_none()
                    && picture.has_css_class("timeline-media-placeholder")));
            let caption = with_class(&rendered, "caption");
            assert_eq!(texts(&caption), ["Figure one"]);

            assert_eq!(
                rendered.set_texture("https://example.com/files/one.png", &texture()),
                1
            );
            pump_until(2000, || pictures()[0].paintable().is_some());
            assert!(pictures()[0].paintable().is_some());
            assert!(!pictures()[0].has_css_class("timeline-media-placeholder"));
            assert!(
                pictures()[1].paintable().is_none(),
                "other slots stay waiting"
            );

            // The emoji sits in a wrapping row of its own next to the text.
            let party = "https://example.com/emoji/party.png";
            let images = || -> Vec<gtk::Image> {
                all(&rendered)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
                    .filter(|image| image.pixel_size() == 20)
                    .collect()
            };
            assert_eq!(images().len(), 1);
            assert_eq!(rendered.set_texture(party, &texture()), 1);
            assert!(images()[0].paintable().is_some());
            assert_eq!(rendered.mark_failed("https://example.com/files/two.png"), 1);
            assert_eq!(
                rendered.set_texture("https://example.com/none.png", &texture()),
                0
            );
            pump(10);
        });
    }

    #[test]
    fn rendering_twice_gives_the_same_structure() {
        run_gtk_test(|| {
            for html in ALL_FIXTURES {
                let first = render(html);
                let second = render(html);
                assert_eq!(
                    structure(first.root().upcast_ref()),
                    structure(second.root().upcast_ref())
                );
                assert_eq!(first.image_keys(), second.image_keys());
            }
        });
    }

    #[test]
    fn an_empty_document_renders_an_empty_tree() {
        run_gtk_test(|| {
            let rendered = render("");
            assert!(all(&rendered).is_empty());
            assert!(rendered.image_keys().is_empty());
        });
    }

    #[test]
    fn a_truncated_canvas_ends_with_a_dim_notice() {
        run_gtk_test(|| {
            let rendered = render(&"<p>line</p>".repeat(6_000));
            let last = labels(&rendered).pop().expect("the notice");
            assert!(last.has_css_class("dim-label"));
            assert!(last.text().contains("Canvas truncated"));
        });
    }
}
