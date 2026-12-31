//! Conservative Markdown import. Keep Slack syntax and untouched source verbatim.
use crate::composer::{
    ComposerBlockKind as Kind, ComposerBlockSpan, ComposerStyleSpan, ComposerTextStyle,
    RichComposerDraft,
};
use pulldown_cmark::{Event, Options, Parser, Tag};
use unicode_width::UnicodeWidthStr;

pub type Rows = Vec<Vec<String>>;

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut row = vec![];
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    let mut slack_link = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                cell.push('|');
            }
            '<' if chars
                .clone()
                .take(5)
                .collect::<String>()
                .starts_with("http") =>
            {
                slack_link = true;
                cell.push(c);
            }
            '>' => {
                slack_link = false;
                cell.push(c);
            }
            '|' if !slack_link => {
                row.push(cell.trim().to_owned());
                cell.clear();
            }
            _ => cell.push(c),
        }
    }
    if !line.ends_with('|') || !cell.is_empty() {
        row.push(cell.trim().to_owned());
    }
    row
}

// Limit native widgets per table and avoid turning arbitrary pipe-delimited
// logs into tables. Never discard extra columns on malformed input.
pub fn table(lines: &[&str]) -> Option<(Rows, usize)> {
    let sep = *lines.get(1)?;
    if !sep.contains('|') || !sep.contains('-') || !lines[0].contains('|') {
        return None;
    }
    let rules = cells(sep);
    if rules.is_empty()
        || rules.len() > 24
        || !rules.iter().all(|s| {
            let d = s.trim_matches(':');
            !d.is_empty() && d.bytes().all(|b| b == b'-')
        })
    {
        return None;
    }
    let head = cells(lines[0]);
    if head.len() != rules.len() {
        return None;
    }
    let mut rows = vec![head];
    for line in &lines[2..] {
        if !line.contains('|') {
            break;
        }
        let row = cells(line);
        if row.len() != rules.len() {
            break;
        }
        if (rows.len() + 1) * row.len() > 256 {
            return None;
        }
        rows.push(row);
    }
    let used = rows.len() + 1;
    Some((rows, used))
}

fn aligned(rows: &Rows, rules: &str) -> Option<String> {
    let escaped: Rows = rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.replace('|', "\\|")).collect())
        .collect();
    let rows = &escaped;
    let mut widths = vec![3; rows[0].len()];
    for row in rows {
        for (i, c) in row.iter().enumerate() {
            widths[i] = widths[i].max(c.width());
        }
    }
    let rules = cells(rules);
    if (widths.iter().sum::<usize>() + 3 * widths.len() + 1) * (rows.len() + 1) > 16000 {
        return None;
    }
    let mut out = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let fields = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let pad = widths[i] - c.width();
                let left = if rules[i].ends_with(':') {
                    if rules[i].starts_with(':') {
                        pad / 2
                    } else {
                        pad
                    }
                } else {
                    0
                };
                format!("{}{c}{}", " ".repeat(left), " ".repeat(pad - left))
            })
            .collect::<Vec<_>>();
        out.push(format!("| {} |", fields.join(" | ")));
        if r == 0 {
            out.push(format!(
                "| {} |",
                widths
                    .iter()
                    .enumerate()
                    .map(|(i, w)| {
                        let mut line = "-".repeat(*w);
                        if rules[i].starts_with(':') {
                            line.replace_range(..1, ":");
                        }
                        if rules[i].ends_with(':') {
                            line.replace_range(w - 1.., ":");
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
    }
    Some(out.join("\n"))
}

fn alignment(rule: &str) -> &'static str {
    match (rule.starts_with(':'), rule.ends_with(':')) {
        (true, true) => "center",
        (_, true) => "right",
        _ => "left",
    }
}

pub fn native_table(text: &str, budget: &mut usize) -> Option<serde_json::Value> {
    use serde_json::json;
    let lines: Vec<_> = text.lines().collect();
    let (rows, n) = table(&lines)?;
    if n != lines.len() || rows.len() > 100 || rows[0].len() > 20 {
        return None;
    }
    let size = rows
        .iter()
        .flatten()
        .map(|v| v.chars().count())
        .sum::<usize>();
    *budget = budget.checked_sub(size)?;
    let settings = cells(lines[1])
        .iter()
        .map(|rule| json!({"align":alignment(rule),"is_wrapped":true}))
        .collect::<Vec<_>>();
    let data = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| json!({"type":"raw_text","text":v}))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    Some(json!({"type":"table","column_settings":settings,"rows":data}))
}

pub fn table_source(rows: &Rows, settings: Option<&serde_json::Value>) -> Option<String> {
    let width = rows.first()?.len();
    if width == 0
        || rows
            .iter()
            .any(|r| r.len() != width || r.iter().any(|cell| cell.contains('\n')))
    {
        return None;
    }
    let markers = (0..width)
        .map(|i| match settings.and_then(|s| s[i]["align"].as_str()) {
            Some("center") => ":---:",
            Some("right") => "---:",
            _ => "---",
        })
        .collect::<Vec<_>>()
        .join("|");
    aligned(rows, &markers)
}

// Only downgrade our own plain-cell tables, keeping surrounding rich blocks.
pub fn table_fallback(raw: &str) -> Option<String> {
    let mut blocks: Vec<serde_json::Value> = serde_json::from_str(raw).ok()?;
    let mut replaced = false;
    for block in &mut blocks {
        if block["type"] != "table" {
            continue;
        }
        let rows: Rows = block["rows"]
            .as_array()?
            .iter()
            .map(|r| {
                r.as_array()?
                    .iter()
                    .map(|c| {
                        if c["type"] != "raw_text" {
                            return None;
                        }
                        Some(c["text"].as_str()?.to_owned())
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<_>>()?;
        let text = table_source(&rows, block.get("column_settings"))?;
        *block = serde_json::json!({"type":"rich_text","elements":[{"type":"rich_text_preformatted","elements":[{"type":"text","text":text}]}]});
        replaced = true;
    }
    replaced
        .then(|| serde_json::to_string(&blocks).ok())
        .flatten()
}

// Offsets from the parser are UTF-8 bytes. GTK style offsets count characters.
fn inline(line: &str, mut draft: Option<&mut RichComposerDraft>, base: usize) -> String {
    let mut edits = vec![];
    let mut spans = vec![];
    if !line.contains(['*', '_', '~', '`', '[']) {
        return line.to_owned();
    }
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    for (event, range) in Parser::new_ext(line, options).into_offset_iter() {
        let raw = &line[range.clone()];
        let mut style = ComposerTextStyle::default();
        let (n, marker) = match event {
            Event::Start(Tag::Strong) => {
                style.bold = true;
                (2, "*")
            }
            Event::Start(Tag::Emphasis) if draft.is_some() => {
                style.italic = true;
                (1, "_")
            }
            Event::Start(Tag::Strikethrough) if raw.starts_with("~~") => {
                style.strike = true;
                (2, "~")
            }
            Event::Code(_) if draft.is_some() && !raw.starts_with("``") => {
                style.code = true;
                (1, "`")
            }
            Event::Start(Tag::Link { dest_url, .. })
                if draft.is_none()
                    && (dest_url.starts_with("https://") || dest_url.starts_with("http://"))
                    && raw.starts_with('[') =>
            {
                if let Some((label, _)) = raw[1..].split_once("](") {
                    if !label.contains(['<', '>', '|']) && !dest_url.contains(['<', '>', '|']) {
                        edits.push((range.start, range.end, format!("<{dest_url}|{label}>")));
                    }
                }
                continue;
            }
            _ => continue,
        };
        if raw.len() <= 2 * n {
            continue;
        }
        let replacement = if draft.is_some() { "" } else { marker };
        edits.push((range.start, range.start + n, replacement.to_owned()));
        edits.push((range.end - n, range.end, replacement.to_owned()));
        spans.push((range.start + n, range.end - n, style));
    }
    if edits.is_empty() {
        return line.to_owned();
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::new();
    let mut pos = 0;
    for (start, end, text) in &edits {
        if *start < pos {
            continue;
        }
        out.push_str(&line[pos..*start]);
        out.push_str(text);
        pos = *end;
    }
    out.push_str(&line[pos..]);
    if let Some(d) = draft.as_mut() {
        let mut offsets = vec![0; line.len() + 1];
        let mut cursor = base;
        let mut removed = edits.iter().peekable();
        for (i, _) in line.char_indices() {
            offsets[i] = cursor;
            while removed.peek().is_some_and(|e| e.1 <= i) {
                removed.next();
            }
            if removed.peek().is_none_or(|e| e.0 > i) {
                cursor += 1;
            }
        }
        offsets[line.len()] = cursor;
        for (a, b, style) in spans {
            d.styles.push(ComposerStyleSpan {
                start: offsets[a],
                end: offsets[b],
                style,
            });
        }
    }
    out
}

fn heading(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    (1..=6)
        .contains(&(line.len() - rest.len()))
        .then(|| rest.strip_prefix(' '))
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

pub fn display(line: &str) -> String {
    if let Some(title) = heading(line) {
        return format!("*{title}*");
    }
    if line.contains("**") || line.contains("__") || line.contains("~~") || line.contains("](") {
        inline(line, None, 0)
    } else if let Some(item) = line.strip_prefix("- ") {
        format!("• {item}")
    } else {
        line.to_owned()
    }
}

// Inspect the original source at send time, even if the user pressed Enter
// before the debounced Markdown suggestion appeared. Never mutate the buffer.
pub fn automatic_tables(text: &str) -> Option<Vec<ComposerBlockSpan>> {
    if text.len() > 64000
        || !text.contains('|')
        || !text.contains('-')
        || text.trim_start().starts_with('/')
    {
        return None;
    }
    let lines: Vec<_> = text.split('\n').collect();
    let mut spans = Vec::new();
    let mut surrounding = String::new();
    let (mut i, mut offset) = (0, 0);
    while i < lines.len() {
        if let Some((_, count)) = table(&lines[i..]) {
            let start = offset;
            for line in &lines[i..i + count] {
                if line.starts_with("    ")
                    || line.starts_with('\t')
                    || line.trim_start().starts_with(['>', '#'])
                {
                    return Some(Vec::new());
                }
                offset += line.chars().count() + 1;
            }
            spans.push(ComposerBlockSpan {
                start,
                end: offset - 1,
                kind: Kind::Table,
            });
            surrounding.push_str("\n\n");
            i += count;
        } else {
            surrounding.push_str(lines[i]);
            surrounding.push('\n');
            offset += lines[i].chars().count() + 1;
            i += 1;
        }
    }
    if spans.is_empty() {
        return None;
    }
    // A heading, list, fence, inline formatting or link indicates a larger
    // Markdown document. Leave its source intact unless explicitly formatted.
    if Parser::new_ext(&surrounding, Options::ENABLE_STRIKETHROUGH).any(|event| {
        !matches!(
            event,
            Event::Start(Tag::Paragraph) | Event::End(_) | Event::Text(_) | Event::SoftBreak
        )
    }) {
        return Some(Vec::new());
    }
    Some(spans)
}

pub fn format(text: &str) -> Option<RichComposerDraft> {
    if text.len() > 64000
        || text.trim_start().starts_with('/')
        || !text.contains(['*', '_', '~', '`', '|', '#', '-', '>', '+', '.'])
    {
        return None;
    }
    let mut d = RichComposerDraft::default();
    let lines = text.split('\n').collect::<Vec<_>>();
    let mut start = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if i > 0 {
            d.text.push('\n');
            start += 1;
        }
        let mut kind = None;
        let mut used = 1;
        let rendered = if line.trim_start().starts_with("```") {
            if !line
                .trim_start()
                .trim_start_matches("```")
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '#'))
            {
                return None;
            }
            let end = lines[i + 1..].iter().position(|l| l.trim() == "```")? + i + 1;
            used = end - i + 1;
            kind = Some(Kind::Preformatted);
            lines[i + 1..end].join("\n")
        } else if let Some((rows, count)) = table(&lines[i..]) {
            used = count;
            kind = Some(Kind::Table);
            aligned(&rows, lines[i + 1])?
        } else {
            let title = heading(line);
            let body = if let Some(value) = title {
                value
            } else if let Some((_, value)) = line.split_once(". ").filter(|(n, _)| {
                !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())
            }) {
                kind = Some(Kind::NumberedList);
                value
            } else if let Some(value) = line.strip_prefix("> ") {
                kind = Some(Kind::Quote);
                value
            } else if let Some(value) = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("+ "))
            {
                kind = Some(Kind::BulletedList);
                value
            } else {
                line
            };
            let value = inline(body, Some(&mut d), start);
            if title.is_some() {
                d.styles.push(ComposerStyleSpan {
                    start,
                    end: start + value.chars().count(),
                    style: ComposerTextStyle {
                        bold: true,
                        ..Default::default()
                    },
                });
            }
            value
        };
        let end = start + rendered.chars().count();
        if let Some(kind) = kind {
            let mut cursor = start;
            for l in rendered.split('\n') {
                let count = l.chars().count();
                if count > 0 {
                    d.blocks.push(ComposerBlockSpan {
                        start: cursor,
                        end: cursor + count,
                        kind,
                    });
                }
                cursor += count + 1;
            }
        }
        d.text.push_str(&rendered);
        start = end;
        i += used;
    }
    ((d.text != text || !d.blocks.is_empty()) && !d.text.trim().is_empty()).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_styles_and_slack_blocks() {
        let d = format("🚀 **café** _ok_ ~~old~~ `x`\n# Ship\n- first\n> note").unwrap();
        assert_eq!(d.text, "🚀 café ok old x\nShip\nfirst\nnote");
        assert_eq!((d.styles[0].start, d.styles[0].end), (2, 6));
        let payload = d.slack_payload().unwrap().blocks_json;
        for tag in [
            "bold",
            "italic",
            "strike",
            "code",
            "rich_text_list",
            "rich_text_quote",
        ] {
            assert!(payload.contains(tag), "{payload}");
        }
        assert_eq!(display("**new** ~~old~~"), "*new* ~old~");
        assert_eq!(
            display("[docs](https://example.org)"),
            "<https://example.org|docs>"
        );
    }
    #[test]
    fn table_alignment_handles_wide_characters_and_escaped_pipes() {
        let d = format("Team | Size\n--- | ---:\n東京 | 4\nA\\|B | 200").unwrap();
        assert_eq!(
            d.text,
            "| Team | Size |\n| ---- | ---: |\n| 東京 |    4 |\n| A\\|B |  200 |"
        );
        assert!(d.slack_payload().unwrap().blocks_json.contains("\"table\""));
        assert!(format("| Key | Val |\n| --- | --- |\n| one | two |").is_some());
    }
    #[test]
    fn leave_code_and_ordinary_messages_alone() {
        for value in [
            "a | b\n1 | 2",
            "/report **user**",
            "snake_case",
            "<@U1>",
            "\u{60}\u{60}\u{60}rust\n**incomplete**",
            "x * y",
        ] {
            assert!(format(value).is_none(), "{value}");
        }
        let d = format("```rust\n**keep**\n```").unwrap();
        assert_eq!(d.text, "**keep**");
        assert!(d.styles.is_empty());
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use serde_json::Value;
    fn payload(text: &str) -> String {
        format(text).unwrap().slack_payload().unwrap().blocks_json
    }
    #[test]
    fn native_table_automatic_on_send_preserves_draft_and_plain_context() {
        let table = "Name | Qty\n--- | ---:\n東京 | 2";
        for (text, index) in [
            (table.to_owned(), 0),
            (format!("\n{table}\n"), 0),
            (format!("Résumé 🚀\n{table}\nEnd"), 1),
        ] {
            let d = RichComposerDraft {
                text: text.clone(),
                ..Default::default()
            };
            let payload = d.new_message_payload().unwrap();
            let b: Value = serde_json::from_str(&payload.blocks_json).unwrap();
            assert_eq!(b.as_array().unwrap().len(), if index == 0 { 1 } else { 3 });
            assert_eq!(b[index]["type"], "table");
            assert_eq!(b[index]["rows"][1][0]["text"], "東京");
            assert_eq!(b[index]["column_settings"][1]["align"], "right");
            if index == 1 {
                assert_eq!(b[0]["elements"][0]["elements"][0]["text"], "Résumé 🚀");
                assert_eq!(b[2]["elements"][0]["elements"][0]["text"], "End");
            }
            assert_eq!(d.text, text);
            assert!(d.blocks.is_empty());
            assert_eq!(payload.fallback_text, text);
        }
    }

    #[test]
    fn native_table_auto_preserves_mixed_documents_and_fences() {
        for (before, after) in [
            ("# Plan", "[docs](https://example.org)"),
            ("**Review**", ""),
            ("", "- item"),
            ("```md", "```"),
            ("~~~", "~~~"),
            ("> quote", ""),
            ("A _word_", ""),
            ("", "[link](https://example.org)"),
        ] {
            let text = format!("{before}\nA | B\n--- | ---\nx | y\n{after}");
            let d = RichComposerDraft {
                text: text.clone(),
                ..Default::default()
            };
            let p = d.new_message_payload().unwrap();
            let b: Value = serde_json::from_str(&p.blocks_json).unwrap();
            assert_eq!(b[0]["elements"][0]["elements"][0]["text"], text);
            assert_eq!(b.as_array().unwrap().len(), 1);
            assert_eq!(p.fallback_text, text);
        }
        let formatted = format("**Summary**\nA | B\n--- | ---\nx | y").unwrap();
        assert_eq!(formatted.new_message_payload(), formatted.slack_payload());
    }

    #[test]
    fn native_table_preserves_block_order_alignment_escapes_and_editability() {
        let raw = payload("**Before**\nA | B | C\n--- | :---: | ---:\nx\\|y | 01 | 23\nAfter");
        let b: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(b[0]["type"], "rich_text");
        assert_eq!(b[1]["type"], "table");
        assert_eq!(b[1]["column_settings"][1]["align"], "center");
        assert_eq!(b[1]["column_settings"][2]["align"], "right");
        assert_eq!(b[1]["rows"][1][0]["text"], "x|y");
        assert_eq!(b[1]["rows"][1][1]["text"], "01");
        assert_eq!(b[2]["elements"][0]["elements"][0]["text"], "After");
        let fallback = table_fallback(&raw).unwrap();
        let f: Value = serde_json::from_str(&fallback).unwrap();
        assert_eq!(f[1]["elements"][0]["type"], "rich_text_preformatted");
        assert_eq!(b[0], f[0]);
        assert_eq!(b[2], f[2]);
        assert!(table_fallback(&fallback).is_none());
        let mut msg = crate::models::SlackMessage {
            blocks: Some(b),
            ..Default::default()
        };
        msg.refresh_canonical_content();
        let (edit, _) =
            crate::composer::composer_draft_from_message(&msg, &Default::default()).unwrap();
        assert_eq!(edit.slack_payload().unwrap().blocks_json, raw);
    }
    #[test]
    fn native_table_budget_and_code_guards() {
        let input = "A | B\n--- | ---\nx | y";
        assert!(native_table(input, &mut 3).is_none());
        assert!(native_table(input, &mut 4).is_some());
        assert!(payload(&format!("```\n{input}\n```")).contains("rich_text_preformatted"));
        let wide = ["a", "---", "b"].map(|s| vec![s; 21].join("|")).join("\n");
        assert!(payload(&wide).contains("rich_text_preformatted"));
    }
}
