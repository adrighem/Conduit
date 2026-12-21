use super::convert;
use super::convert::{MAX_BLOCKS, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS};
use super::document::{
    CanvasDocument, CanvasImage, CanvasInline, CanvasList, CanvasListItem, CanvasNode,
    CanvasTableCell, ChipKind, InlineStyle, ListKind,
};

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

fn plain(text: &str) -> CanvasInline {
    CanvasInline::Text {
        text: text.to_string(),
        style: InlineStyle::default(),
    }
}

fn styled(text: &str, style: InlineStyle) -> CanvasInline {
    CanvasInline::Text {
        text: text.to_string(),
        style,
    }
}

fn entity(text: &str) -> CanvasInline {
    styled(
        text,
        InlineStyle {
            entity: true,
            ..InlineStyle::default()
        },
    )
}

fn paragraph(inlines: Vec<CanvasInline>) -> CanvasNode {
    CanvasNode::Paragraph {
        inlines,
        placeholder: false,
    }
}

fn item(text: &str, children: Vec<CanvasListItem>) -> CanvasListItem {
    CanvasListItem {
        inlines: vec![plain(text)],
        checked: false,
        children,
    }
}

fn checked(mut item: CanvasListItem) -> CanvasListItem {
    item.checked = true;
    item
}

fn list(kind: ListKind, items: Vec<CanvasListItem>) -> CanvasNode {
    CanvasNode::List(CanvasList { kind, items })
}

fn text_of(inlines: &[CanvasInline]) -> String {
    inlines
        .iter()
        .map(|run| match run {
            CanvasInline::Text { text, .. } => text.clone(),
            CanvasInline::LineBreak => "\n".to_string(),
            CanvasInline::Image { alt, .. } => alt.clone(),
        })
        .collect()
}

mod document {
    use super::*;

    #[test]
    fn zero_byte_body_is_an_empty_canvas() {
        let document = convert("");
        assert!(document.nodes.is_empty());
        assert!(document.is_empty());
        assert_eq!(document, CanvasDocument::default());
    }

    #[test]
    fn canvas_with_only_blank_lines_is_empty() {
        let document = convert(
            "<div class=\"quip-canvas-content\"><p class=\"line\"></p><p class=\"line\"></p></div>",
        );
        assert_eq!(
            document.nodes,
            vec![CanvasNode::BlankLine, CanvasNode::BlankLine]
        );
        assert!(document.is_empty());
        assert!(!convert("<p>text</p>").is_empty());
    }

    #[test]
    fn nested_lists_attach_sibling_lists_to_the_preceding_item() {
        let document = convert(LISTS_NESTED);
        assert_eq!(
            document.nodes,
            vec![
                CanvasNode::Heading {
                    level: 1,
                    inlines: vec![plain("Alpha heading")],
                    placeholder: false,
                },
                CanvasNode::Heading {
                    level: 2,
                    inlines: vec![entity("Beta Person")],
                    placeholder: false,
                },
                CanvasNode::BlankLine,
                paragraph(vec![plain("Intro line")]),
                list(
                    ListKind::Bullet,
                    vec![
                        item(
                            "Alpha item",
                            vec![
                                CanvasListItem {
                                    inlines: vec![plain("Child one "), entity("Gamma Person")],
                                    checked: false,
                                    children: vec![item("Grandchild", vec![])],
                                },
                                item("Child two", vec![]),
                            ]
                        ),
                        item("Beta item", vec![]),
                    ]
                ),
                list(
                    ListKind::Numbered,
                    vec![
                        CanvasListItem {
                            inlines: vec![
                                styled(
                                    "First link",
                                    InlineStyle {
                                        link: Some("https://example.com/one".to_string()),
                                        ..InlineStyle::default()
                                    }
                                ),
                                plain(" and text"),
                            ],
                            checked: false,
                            children: vec![],
                        },
                        item("Second step", vec![]),
                    ]
                ),
            ]
        );
    }

    #[test]
    fn check_lists_keep_their_state_in_tables_and_at_top_level() {
        let document = convert(CHECKLIST_TABLE);
        assert_eq!(document.nodes.len(), 2);
        assert_eq!(
            document.nodes[0],
            list(
                ListKind::Check,
                vec![
                    checked(item("Done task", vec![])),
                    item("Open task", vec![checked(item("Done subtask", vec![]))]),
                ]
            )
        );
        let CanvasNode::Table(table) = &document.nodes[1] else {
            panic!("expected a table, got {:?}", document.nodes[1]);
        };
        assert_eq!(table.rows.len(), 3);
        let header: Vec<(bool, String)> = table.rows[0]
            .iter()
            .map(|cell| (cell.header, cell_text(cell)))
            .collect();
        assert_eq!(
            header,
            vec![(true, "Name".to_string()), (true, "Status".to_string())]
        );
        assert!(table.rows[1].iter().all(|cell| !cell.header));
        assert_eq!(
            table.rows[1][0].blocks,
            vec![paragraph(vec![entity("Delta Person")])]
        );
        assert_eq!(
            table.rows[1][1].blocks,
            vec![list(
                ListKind::Check,
                vec![
                    checked(item("Cell done", vec![])),
                    item("Cell open", vec![])
                ]
            )]
        );
        assert_eq!(
            table.rows[2][0].blocks,
            vec![
                paragraph(vec![plain("Plain cell")]),
                paragraph(vec![plain("Second paragraph")]),
            ]
        );
        assert_eq!(table.rows[2][1].blocks, vec![CanvasNode::BlankLine]);
    }

    fn cell_text(cell: &CanvasTableCell) -> String {
        match cell.blocks.first() {
            Some(CanvasNode::Paragraph { inlines, .. }) => text_of(inlines),
            _ => String::new(),
        }
    }

    #[test]
    fn code_quote_rule_and_chips() {
        let document = convert(CODE_QUOTE_RULE);
        assert_eq!(
            document.nodes,
            vec![
                paragraph(vec![plain("Before code")]),
                CanvasNode::CodeBlock(
                    "let a = 1;\nlet b = 2;\n\nreturn a + b;\nsecond <line> & more".to_string()
                ),
                paragraph(vec![plain("Between blocks")]),
                CanvasNode::CodeBlock("separate block".to_string()),
                CanvasNode::Quote(vec![paragraph(vec![
                    plain("Quoted "),
                    styled(
                        "text",
                        InlineStyle {
                            bold: true,
                            ..InlineStyle::default()
                        }
                    ),
                    plain(" here"),
                ])]),
                CanvasNode::Divider,
                CanvasNode::Chip {
                    kind: ChipKind::File,
                    text: "Report file name".to_string(),
                },
                CanvasNode::Chip {
                    kind: ChipKind::Link,
                    text: "https://example.com/page".to_string(),
                },
            ]
        );
    }

    #[test]
    fn columns_stack_in_order_with_block_and_inline_images() {
        let document = convert(IMAGES_COLUMNS);
        assert_eq!(document.nodes.len(), 6);
        assert_eq!(
            document.nodes[0],
            CanvasNode::Image(CanvasImage {
                src: "https://example.com/files/one.png".to_string(),
                width: Some(640),
                height: Some(480),
                caption: "Figure one".to_string(),
            })
        );
        assert!(matches!(
            &document.nodes[1],
            CanvasNode::Heading { level: 2, inlines, .. } if text_of(inlines) == "Left heading"
        ));
        assert_eq!(
            document.nodes[2],
            paragraph(vec![
                plain("Left first"),
                CanvasInline::LineBreak,
                plain(" left second"),
            ])
        );
        assert_eq!(
            document.nodes[3],
            CanvasNode::Image(CanvasImage {
                src: "https://example.com/files/two.png".to_string(),
                width: None,
                height: None,
                caption: String::new(),
            })
        );
        assert_eq!(document.nodes[4], paragraph(vec![plain("Right text")]));
        let CanvasNode::Paragraph { inlines, .. } = &document.nodes[5] else {
            panic!("expected the emoji paragraph");
        };
        assert_eq!(
            inlines[0],
            CanvasInline::Image {
                src: "https://example.com/emoji/party.png".to_string(),
                alt: ":party:".to_string(),
            }
        );
        assert_eq!(text_of(inlines), ":party: Emoji then\nnext line");
    }

    #[test]
    fn inline_styles_links_entities_and_entity_decoding() {
        let document = convert(INLINE_STYLES);
        let style = |bold, italic, underline, strike, code| InlineStyle {
            bold,
            italic,
            underline,
            strike,
            code,
            ..InlineStyle::default()
        };
        assert_eq!(
            document.nodes[0],
            paragraph(vec![
                styled("Bold", style(true, false, false, false, false)),
                plain(" "),
                styled("italic", style(false, true, false, false, false)),
                plain(" "),
                styled("under", style(false, false, true, false, false)),
                plain(" "),
                styled("struck", style(false, false, false, true, false)),
                plain(" "),
                styled("mono", style(false, false, false, false, true)),
                plain(" plain"),
            ])
        );
        assert_eq!(
            document.nodes[1],
            paragraph(vec![
                styled(
                    "Nested bold link",
                    InlineStyle {
                        bold: true,
                        link: Some("https://example.com/a?x=1&y=2".to_string()),
                        ..InlineStyle::default()
                    }
                ),
                styled(" tail", style(true, false, false, false, false)),
            ])
        );
        assert_eq!(
            document.nodes[2],
            paragraph(vec![styled(
                "Code strike",
                style(false, false, false, true, true)
            )])
        );
        assert_eq!(
            document.nodes[3],
            paragraph(vec![
                plain("Mention "),
                entity("Epsilon Person"),
                plain(" done")
            ])
        );
        assert_eq!(
            document.nodes[4],
            paragraph(vec![plain("Entities & <tags> AB \u{a0}end &bogus; &#xZZ;")])
        );
    }

    #[test]
    fn unknown_elements_keep_their_text() {
        let document = convert(INLINE_STYLES);
        assert_eq!(
            document.nodes[5],
            paragraph(vec![plain("Unknown wrapperOdd text")])
        );
        let nested = convert("<section><p>One</p><p>Two</p></section>");
        assert_eq!(
            nested.nodes,
            vec![paragraph(vec![plain("One")]), paragraph(vec![plain("Two")])]
        );
        let loose = convert("Loose <blink>words</blink><script>var x = 1;</script>");
        assert_eq!(loose.nodes, vec![paragraph(vec![plain("Loose words")])]);
    }

    #[test]
    fn template_placeholder_text_is_flagged() {
        let document = convert(TEMPLATE_DEFAULT);
        assert!(matches!(
            &document.nodes[0],
            CanvasNode::Heading {
                placeholder: true,
                ..
            }
        ));
        assert!(matches!(
            &document.nodes[1],
            CanvasNode::Paragraph { placeholder: true, inlines }
                if text_of(inlines) == "Replace this hint with your text"
        ));
        assert!(matches!(
            &document.nodes[2],
            CanvasNode::Paragraph {
                placeholder: false,
                ..
            }
        ));
    }

    #[test]
    fn degenerate_blocks_degrade_instead_of_vanishing() {
        let document = convert(
            "<h4>Deep</h4><h2></h2><img>no source</img><ul><ul><li>orphan child</li></ul></ul>\
             <ol><li>numbered</li></ol><table></table>",
        );
        assert_eq!(
            document.nodes,
            vec![
                CanvasNode::Heading {
                    level: 3,
                    inlines: vec![plain("Deep")],
                    placeholder: false,
                },
                CanvasNode::BlankLine,
                paragraph(vec![plain("no source")]),
                list(
                    ListKind::Bullet,
                    vec![CanvasListItem {
                        inlines: vec![],
                        checked: false,
                        children: vec![item("orphan child", vec![])],
                    }]
                ),
                list(ListKind::Numbered, vec![item("numbered", vec![])]),
                CanvasNode::Table(Default::default()),
            ]
        );
    }

    #[test]
    fn huge_tables_and_deep_nesting_convert() {
        let rows = "<tr><td><p>cell</p></td><td><p>cell</p></td></tr>".repeat(5_000);
        let document = convert(&format!("<table>{rows}</table><p>after</p>"));
        let [CanvasNode::Table(table), CanvasNode::Paragraph { .. }, CanvasNode::Truncated] =
            document.nodes.as_slice()
        else {
            panic!("expected a capped table, then the rest");
        };
        assert_eq!(table.rows.len(), MAX_TABLE_ROWS);
        let wide = format!("<table><tr>{}</tr></table>", "<td>c</td>".repeat(80));
        let CanvasNode::Table(table) = &convert(&wide).nodes[0] else {
            panic!("expected a table");
        };
        assert_eq!(table.rows[0].len(), MAX_TABLE_COLUMNS);

        let paragraphs = convert(&"<p>line</p>".repeat(MAX_BLOCKS + 10)).nodes;
        assert_eq!(paragraphs.len(), MAX_BLOCKS + 1);
        assert_eq!(paragraphs.last(), Some(&CanvasNode::Truncated));
        let exact = convert(&"<p>line</p>".repeat(MAX_BLOCKS)).nodes;
        assert!(!exact.contains(&CanvasNode::Truncated));
        let items = convert(&format!("<ul>{}</ul>", "<li>x</li>".repeat(MAX_BLOCKS * 2))).nodes;
        let [CanvasNode::List(list), CanvasNode::Truncated] = items.as_slice() else {
            panic!("expected a capped list");
        };
        assert_eq!(list.items.len(), MAX_BLOCKS - 1);

        let depth = 50_000;
        let nested = format!("{}deep{}", "<div>".repeat(depth), "</div>".repeat(depth));
        assert_eq!(convert(&nested).nodes, vec![paragraph(vec![plain("deep")])]);
        let lists = format!("{}x", "<ul><li>".repeat(depth));
        assert!(!convert(&lists).nodes.is_empty());
    }

    #[test]
    fn stray_table_content_keeps_its_text() {
        let document =
            convert("<table><caption>Plan</caption><tr><td>a</td><span>loose</span></tr>x</table>");
        let [CanvasNode::Table(table), CanvasNode::Paragraph { inlines, .. }] =
            document.nodes.as_slice()
        else {
            panic!("expected the table and its loose text");
        };
        assert_eq!(table.rows[0].len(), 1);
        assert_eq!(inlines, &vec![plain("Plan loose x")]);
    }

    #[test]
    fn truncated_and_garbage_input_never_panics() {
        for fixture in ALL_FIXTURES {
            let mut boundaries: Vec<usize> = fixture.char_indices().map(|(at, _)| at).collect();
            boundaries.push(fixture.len());
            for end in boundaries {
                convert(&fixture[..end]);
            }
        }
        for garbage in [
            "<",
            "</",
            "<a",
            "<a href",
            "<a href=",
            "<a href=\"x",
            "<a =>",
            "<!--",
            "<!-- x",
            "<!",
            "<?xml",
            "<<<>>>",
            "</>",
            "</ p>",
            "&",
            "&#",
            "&#99999999999;",
            "&#0;",
            "&#xD800;",
            "<p class=>text",
            "<script>never closed",
            "<img src=x>caption",
            "<\u{1f600}>\u{e9}</\u{e9}>",
            "\u{0}\u{1}\u{2}",
        ] {
            convert(garbage);
        }
    }
}
