//! A small, lenient HTML tokenizer and tree builder for Slack's canvas
//! markup. It is not a spec parser: it accepts what Slack sends (`<br></br>`,
//! `<img ...>caption</img>`, valueless attributes) and whatever garbage a
//! truncated download leaves behind, and it never panics.

/// Open elements nested deeper than this stop nesting (their tags are kept as
/// leaves), so hostile input cannot overflow the stack of a recursive walk.
const MAX_DEPTH: usize = 200;

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Token {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    End(String),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Node {
    Text(String),
    Element(Element),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Element {
    pub(super) name: String,
    pub(super) attrs: Vec<(String, String)>,
    pub(super) children: Vec<Node>,
}

impl Element {
    pub(super) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(super) fn has_attr(&self, name: &str) -> bool {
        self.attr(name).is_some()
    }

    pub(super) fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|value| value.split_whitespace().any(|part| part == class))
    }
}

/// Parses `input` into a forest of nodes. Total: any input yields a tree.
pub(super) fn parse(input: &str) -> Vec<Node> {
    build_tree(tokenize(input))
}

pub(super) fn tokenize(input: &str) -> Vec<Token> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(offset) = input[pos..].find('<') else {
            push_text(&mut tokens, &input[pos..]);
            break;
        };
        push_text(&mut tokens, &input[pos..pos + offset]);
        pos += offset;
        pos = match read_markup(input, pos, &mut tokens) {
            Some(next) => next,
            None => {
                // A lone `<` is just text.
                push_text(&mut tokens, "<");
                pos + 1
            }
        };
    }
    tokens
}

fn push_text(tokens: &mut Vec<Token>, raw: &str) {
    if !raw.is_empty() {
        tokens.push(Token::Text(decode_entities(raw)));
    }
}

/// Reads the markup construct starting at `input[pos] == '<'`. Returns the
/// position after it, or `None` when it is not markup. Truncated constructs
/// consume the rest of the input and emit nothing.
fn read_markup(input: &str, pos: usize, tokens: &mut Vec<Token>) -> Option<usize> {
    let bytes = input.as_bytes();
    match *bytes.get(pos + 1)? {
        b'!' => Some(skip_declaration(input, pos)),
        b'?' => Some(skip_to_gt(input, pos)),
        b'/' if bytes.get(pos + 2)?.is_ascii_alphabetic() => Some(read_end_tag(input, pos, tokens)),
        byte if byte.is_ascii_alphabetic() => Some(read_start_tag(input, pos, tokens)),
        _ => None,
    }
}

fn skip_declaration(input: &str, pos: usize) -> usize {
    if input[pos..].starts_with("<!--") {
        return match input[pos + 4..].find("-->") {
            Some(end) => pos + 4 + end + 3,
            None => input.len(),
        };
    }
    skip_to_gt(input, pos)
}

fn skip_to_gt(input: &str, pos: usize) -> usize {
    match input[pos..].find('>') {
        Some(end) => pos + end + 1,
        None => input.len(),
    }
}

fn read_end_tag(input: &str, pos: usize, tokens: &mut Vec<Token>) -> usize {
    let end = skip_to_gt(input, pos);
    if input[pos..end].ends_with('>') {
        let name: String = input[pos + 2..end - 1]
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '/')
            .collect();
        tokens.push(Token::End(name.to_ascii_lowercase()));
    }
    end
}

fn read_start_tag(input: &str, pos: usize, tokens: &mut Vec<Token>) -> usize {
    let bytes = input.as_bytes();
    let mut cursor = pos + 1;
    let name_start = cursor;
    while cursor < bytes.len() && !is_tag_name_end(bytes[cursor]) {
        cursor += 1;
    }
    let name = input[name_start..cursor].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        cursor = skip_whitespace(bytes, cursor);
        match bytes.get(cursor) {
            None => return input.len(), // truncated tag: drop it
            Some(b'>') => {
                cursor += 1;
                break;
            }
            Some(b'/') => {
                self_closing = bytes.get(cursor + 1) == Some(&b'>');
                cursor += 1;
            }
            Some(b'=') => cursor += 1, // stray `=`
            Some(_) => match read_attribute(input, cursor) {
                Some((attr, next)) => {
                    attrs.push(attr);
                    cursor = next;
                }
                None => return input.len(),
            },
        }
    }
    let raw_text = matches!(name.as_str(), "script" | "style") && !self_closing;
    tokens.push(Token::Start {
        name: name.clone(),
        attrs,
        self_closing,
    });
    if raw_text {
        return read_raw_text(input, cursor, &name, tokens);
    }
    cursor
}

/// Script and style bodies are raw text up to their closing tag.
fn read_raw_text(input: &str, start: usize, name: &str, tokens: &mut Vec<Token>) -> usize {
    let end = find_closing_tag(&input[start..], name).map_or(input.len(), |at| start + at);
    if end > start {
        tokens.push(Token::Text(input[start..end].to_string()));
    }
    end
}

/// Offset of the first `</name` in `text`, ignoring ASCII case, without
/// copying `text` (a lowercased copy per tag made many tags quadratic).
fn find_closing_tag(text: &str, name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(offset) = text[from..].find("</") {
        let at = from + offset;
        let tag = &bytes[at + 2..];
        if tag.len() >= name.len() && tag[..name.len()].eq_ignore_ascii_case(name.as_bytes()) {
            return Some(at);
        }
        from = at + 2;
    }
    None
}

fn is_tag_name_end(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == b'/' || byte == b'>'
}

fn skip_whitespace(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    cursor
}

/// Reads `name`, `name=value`, `name="value"` or `name='value'`. `None` means
/// the input ended inside a quoted value.
fn read_attribute(input: &str, start: usize) -> Option<((String, String), usize)> {
    let bytes = input.as_bytes();
    let mut cursor = start;
    while cursor < bytes.len()
        && !bytes[cursor].is_ascii_whitespace()
        && !matches!(bytes[cursor], b'=' | b'>' | b'/')
    {
        cursor += 1;
    }
    let name = input[start..cursor].to_ascii_lowercase();
    let after_name = skip_whitespace(bytes, cursor);
    if bytes.get(after_name) != Some(&b'=') {
        return Some(((name, String::new()), cursor));
    }
    cursor = skip_whitespace(bytes, after_name + 1);
    match bytes.get(cursor) {
        Some(&quote) if quote == b'"' || quote == b'\'' => {
            let value_start = cursor + 1;
            let length = input[value_start..].find(quote as char)?;
            let value = decode_entities(&input[value_start..value_start + length]);
            Some(((name, value), value_start + length + 1))
        }
        _ => {
            let value_start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'>'
            {
                cursor += 1;
            }
            let value = decode_entities(&input[value_start..cursor]);
            Some(((name, value), cursor))
        }
    }
}

fn build_tree(tokens: Vec<Token>) -> Vec<Node> {
    let mut roots: Vec<Node> = Vec::new();
    let mut stack: Vec<Element> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(text) => append_text(&mut roots, &mut stack, text),
            Token::Start {
                name,
                attrs,
                self_closing,
            } => {
                let element = Element {
                    name: name.clone(),
                    attrs: attrs.clone(),
                    children: Vec::new(),
                };
                let leaf = *self_closing
                    || stack.len() >= MAX_DEPTH
                    || is_leaf_tag(name, &tokens[index + 1..]);
                if leaf {
                    append_node(&mut roots, &mut stack, Node::Element(element));
                } else {
                    stack.push(element);
                }
            }
            Token::End(name) => close_element(&mut roots, &mut stack, name),
        }
    }
    while !stack.is_empty() {
        pop_element(&mut roots, &mut stack);
    }
    roots
}

/// Void tags are leaves. `img` is a leaf unless Slack wrapped a caption in
/// it, which shows as a closing `</img>` before the next `<img`.
fn is_leaf_tag(name: &str, rest: &[Token]) -> bool {
    if name == "img" {
        for token in rest {
            match token {
                Token::End(end) if end == "img" => return false,
                Token::Start { name, .. } if name == "img" => return true,
                _ => {}
            }
        }
        return true;
    }
    VOID_TAGS.contains(&name)
}

fn append_text(roots: &mut Vec<Node>, stack: &mut [Element], text: &str) {
    let siblings = match stack.last_mut() {
        Some(element) => &mut element.children,
        None => roots,
    };
    if let Some(Node::Text(existing)) = siblings.last_mut() {
        existing.push_str(text);
    } else {
        siblings.push(Node::Text(text.to_string()));
    }
}

fn append_node(roots: &mut Vec<Node>, stack: &mut [Element], node: Node) {
    match stack.last_mut() {
        Some(element) => element.children.push(node),
        None => roots.push(node),
    }
}

fn pop_element(roots: &mut Vec<Node>, stack: &mut Vec<Element>) {
    if let Some(element) = stack.pop() {
        append_node(roots, stack, Node::Element(element));
    }
}

/// Closes the nearest open element called `name` (and anything left open
/// inside it). A stray end tag with no match is ignored.
fn close_element(roots: &mut Vec<Node>, stack: &mut Vec<Element>, name: &str) {
    let Some(depth) = stack.iter().rposition(|element| element.name == name) else {
        return;
    };
    while stack.len() > depth {
        pop_element(roots, stack);
    }
}

/// Decodes the common named entities plus `&#N;` and `&#xN;`. Unknown or
/// malformed references stay as written.
pub(super) fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match decode_reference(rest) {
            Some((decoded, used)) => {
                out.push(decoded);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Decodes the reference at the start of `text` (which begins with `&`).
fn decode_reference(text: &str) -> Option<(char, usize)> {
    let limit = text.len().min(12);
    let end = text.as_bytes()[..limit].iter().position(|b| *b == b';')?;
    let body = &text[1..end];
    let decoded = match body.strip_prefix('#') {
        Some(number) => decode_numeric(number)?,
        None => named_entity(body)?,
    };
    Some((decoded, end + 1))
}

fn decode_numeric(number: &str) -> Option<char> {
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => number.parse::<u32>().ok()?,
    };
    Some(
        char::from_u32(code)
            .filter(|c| *c != '\0')
            .unwrap_or('\u{fffd}'),
    )
}

fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "trade" => '\u{2122}',
        "hellip" => '\u{2026}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        "middot" => '\u{b7}',
        "laquo" => '\u{ab}',
        "raquo" => '\u{bb}',
        "times" => '\u{d7}',
        "deg" => '\u{b0}',
        "larr" => '\u{2190}',
        "rarr" => '\u{2192}',
        "euro" => '\u{20ac}',
        _ => return None,
    })
}
