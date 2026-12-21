use super::html::{self, Node, Token};
use super::inline;

fn start(name: &str, attrs: &[(&str, &str)], self_closing: bool) -> Token {
    Token::Start {
        name: name.to_string(),
        attrs: attrs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
        self_closing,
    }
}

#[test]
fn reads_attributes_in_every_form() {
    let tokens = html::tokenize(
        "<A HREF=\"a&amp;b\" data-x='1' data-flag class=plain id = spaced /><br/><hr style=\"\">",
    );
    assert_eq!(
        tokens,
        vec![
            start(
                "a",
                &[
                    ("href", "a&b"),
                    ("data-x", "1"),
                    ("data-flag", ""),
                    ("class", "plain"),
                    ("id", "spaced"),
                ],
                true
            ),
            start("br", &[], true),
            start("hr", &[("style", "")], false),
        ]
    );
}

#[test]
fn skips_comments_and_declarations_and_keeps_lone_angle_brackets() {
    let tokens = html::tokenize("<!DOCTYPE html>a<!-- <b>hidden</b> -->b < c <3");
    let text: String = tokens
        .iter()
        .filter_map(|token| match token {
            Token::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "ab < c <3");
}

#[test]
fn decodes_named_and_numeric_entities() {
    assert_eq!(
        html::decode_entities("&lt;&gt;&amp;&quot;&apos;&nbsp;&hellip;&#233;&#xe9;&#X41;"),
        "<>&\"'\u{a0}\u{2026}\u{e9}\u{e9}A"
    );
    assert_eq!(html::decode_entities("&#0;&#xD800;"), "\u{fffd}\u{fffd}");
    assert_eq!(html::decode_entities("a & b &amp c &;"), "a & b &amp c &;");
}

#[test]
fn tolerates_slack_quirks_in_the_tree() {
    let forest = html::parse("<p>a<br></br>b</p></span><img src=\"u\">cap</img><i>open");
    let [Node::Element(p), Node::Element(img), Node::Element(italic)] = forest.as_slice() else {
        panic!("unexpected forest {forest:?}");
    };
    assert_eq!(p.children.len(), 3);
    assert_eq!(img.name, "img");
    assert_eq!(img.attr("src"), Some("u"));
    assert_eq!(inline::text_content(&img.children, " "), "cap");
    assert_eq!(inline::text_content(&italic.children, " "), "open");
}

#[test]
fn img_without_a_closing_tag_stays_a_leaf() {
    let forest = html::parse("<p><img src=\"u\">after</p>");
    let [Node::Element(p)] = forest.as_slice() else {
        panic!("unexpected forest {forest:?}");
    };
    assert_eq!(p.children.len(), 2);
    assert!(matches!(&p.children[1], Node::Text(text) if text == "after"));
}

#[test]
fn end_tag_closes_unclosed_children() {
    let forest = html::parse("<div><p><b>one</div>two");
    assert_eq!(forest.len(), 2);
    assert!(matches!(&forest[1], Node::Text(text) if text == "two"));
}

#[test]
fn only_web_and_mail_links_stay_links() {
    for href in [
        "https://example.com/a?b=1",
        "http://example.com",
        "mailto:someone@example.com",
        " HTTPS://example.com ",
    ] {
        assert!(inline::safe_link(href).is_some(), "{href}");
    }
    for href in [
        "file:///etc/passwd",
        "smb://server/share",
        "javascript:alert(1)",
        "steam://run/1",
        "/relative/path",
        "relative",
        "",
    ] {
        assert_eq!(inline::safe_link(href), None, "{href}");
    }
    let document = super::convert(
        r#"<p><lnk href="file:///etc/passwd">local</lnk> <a href="https://example.com">web</a></p>"#,
    );
    let super::CanvasDocument { nodes } = document;
    let rendered = format!("{nodes:?}");
    assert!(!rendered.contains("file://"));
    assert!(rendered.contains("local"));
    assert!(rendered.contains(r#"link: Some("https://example.com")"#));
}

#[test]
fn many_script_tags_tokenize_in_linear_time() {
    // Each tag once lowercased the rest of the input: quadratic.
    let html = "<script>x</SCRIPT><style>y</style>".repeat(50_000);
    let started = std::time::Instant::now();
    let tokens = html::tokenize(&html);
    assert_eq!(tokens.len(), 300_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(
        html::tokenize("<style>a</sTyLe >b"),
        vec![
            start("style", &[], false),
            Token::Text("a".to_string()),
            Token::End("style".to_string()),
            Token::Text("b".to_string()),
        ]
    );
}
