//! Encodes markdown as Jira Cloud ADF JSON and parses inline markdown spans.

use serde_json::{Value, json};

use super::{is_md_separator, parse_md_bullet, parse_md_heading, parse_md_ordered};

/// Converts markdown into an Atlassian Document Format (ADF) JSON document.
pub fn markdown_to_adf(input: &str) -> Value {
    let normalized = input.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    json!({ "version": 1, "type": "doc", "content": parse_blocks(&lines, true) })
}

fn parse_blocks(lines: &[&str], top_level: bool) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(fence) = line.trim_start().strip_prefix("```") {
            let lang = fence.trim();
            i += 1;
            let start = i;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                i += 1;
            }
            let code = lines[start..i].join("\n");
            if i < lines.len() {
                i += 1;
            }
            let mut node = json!({ "type": "codeBlock" });
            if !lang.is_empty() {
                node["attrs"] = json!({ "language": lang });
            }
            if !code.is_empty() {
                node["content"] = json!([{ "type": "text", "text": code }]);
            }
            blocks.push(node);
            continue;
        }
        if top_level && let Some((level, rest)) = parse_md_heading(line) {
            blocks.push(json!({
                "type": "heading",
                "attrs": { "level": level },
                "content": adf_inlines(rest),
            }));
            i += 1;
            continue;
        }
        if top_level && is_md_rule(line) {
            blocks.push(json!({ "type": "rule" }));
            i += 1;
            continue;
        }
        if top_level && strip_quote(line).is_some() {
            let mut inner = Vec::new();
            while i < lines.len()
                && let Some(rest) = strip_quote(lines[i])
            {
                inner.push(rest);
                i += 1;
            }
            let content = parse_blocks(&inner, false);
            if !content.is_empty() {
                blocks.push(json!({ "type": "blockquote", "content": content }));
            }
            continue;
        }
        if top_level && let Some(table) = parse_table(lines, &mut i) {
            blocks.push(table);
            continue;
        }
        if let Some((indent, kind, _)) = parse_list_line(line) {
            blocks.push(parse_list(lines, &mut i, indent, kind));
            continue;
        }
        let mut para = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty()
                || l.trim_start().starts_with("```")
                || parse_list_line(l).is_some()
                || (top_level
                    && (parse_md_heading(l).is_some()
                        || is_md_rule(l)
                        || strip_quote(l).is_some()
                        || table_header(lines, i).is_some()))
            {
                break;
            }
            para.push(l.trim());
            i += 1;
        }
        let text = para.join(" ");
        let content = adf_inlines(&text);
        if !content.is_empty() {
            blocks.push(json!({ "type": "paragraph", "content": content }));
        }
    }
    blocks
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Bullet,
    Ordered,
}

impl ListKind {
    fn adf_type(self) -> &'static str {
        match self {
            Self::Bullet => "bulletList",
            Self::Ordered => "orderedList",
        }
    }
}

fn is_md_rule(line: &str) -> bool {
    let mut chars = line.trim().chars().filter(|c| !c.is_ascii_whitespace());
    let Some(ch @ ('-' | '*' | '_')) = chars.next() else {
        return false;
    };
    let mut count = 1usize;
    for c in chars {
        if c != ch {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn strip_quote(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn parse_list_line(line: &str) -> Option<(usize, ListKind, &str)> {
    if is_md_rule(line) {
        return None;
    }
    if let Some((indent, body)) = parse_md_bullet(line) {
        return Some((indent, ListKind::Bullet, body));
    }
    parse_md_ordered(line).map(|(indent, body)| (indent, ListKind::Ordered, body))
}

fn parse_list(lines: &[&str], i: &mut usize, base_indent: usize, kind: ListKind) -> Value {
    let mut items = Vec::new();
    while *i < lines.len() {
        let Some((indent, line_kind, body)) = parse_list_line(lines[*i]) else {
            break;
        };
        if indent != base_indent || line_kind != kind {
            break;
        }
        let mut content = vec![json!({ "type": "paragraph", "content": adf_inlines(body) })];
        *i += 1;
        while *i < lines.len() {
            let Some((next_indent, next_kind, _)) = parse_list_line(lines[*i]) else {
                break;
            };
            if next_indent <= base_indent {
                break;
            }
            content.push(parse_list(lines, i, next_indent, next_kind));
        }
        items.push(json!({ "type": "listItem", "content": content }));
    }
    json!({ "type": kind.adf_type(), "content": items })
}

fn parse_md_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if trimmed == "|" || !trimmed.contains('|') {
        return None;
    }
    let body = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let even = |s: &&str| {
        let slashes = s.bytes().rev().take_while(|&b| b == b'\\').count();
        slashes.is_multiple_of(2)
    };
    let body = body.strip_suffix('|').filter(even).unwrap_or(body);
    let bytes = body.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut in_code = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' && !in_code && bytes.get(i + 1) == Some(&b'|') {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if bytes[i] == b'|' && !in_code {
            cells.push(body[start..i].trim().replace("\\|", "|"));
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    cells.push(body[start..].trim().replace("\\|", "|"));
    (!cells.is_empty()).then_some(cells)
}

fn table_header(lines: &[&str], i: usize) -> Option<Vec<String>> {
    let header = parse_md_table_row(lines.get(i)?)?;
    let sep = parse_md_table_row(lines.get(i + 1)?)?;
    is_md_separator(&sep).then_some(header)
}

fn parse_table(lines: &[&str], i: &mut usize) -> Option<Value> {
    let header = table_header(lines, *i)?;
    *i += 2;
    let mut body = Vec::new();
    while *i < lines.len() {
        let l = lines[*i];
        if l.trim().is_empty()
            || l.trim_start().starts_with("```")
            || parse_md_heading(l).is_some()
            || is_md_rule(l)
            || strip_quote(l).is_some()
            || parse_list_line(l).is_some()
        {
            break;
        }
        let Some(row) = parse_md_table_row(l) else {
            break;
        };
        body.push(row);
        *i += 1;
    }
    let cols = body.iter().map(Vec::len).fold(header.len(), usize::max);
    let make_row = |mut cells: Vec<String>, kind: &str| {
        cells.resize(cols, String::new());
        let cells: Vec<Value> = cells
            .into_iter()
            .map(|c| {
                json!({
                    "type": kind,
                    "content": [{ "type": "paragraph", "content": adf_inlines(&c) }],
                })
            })
            .collect();
        json!({ "type": "tableRow", "content": cells })
    };
    let mut rows = vec![make_row(header, "tableHeader")];
    rows.extend(body.into_iter().map(|r| make_row(r, "tableCell")));
    Some(json!({ "type": "table", "content": rows }))
}

pub(super) enum Inline<'a> {
    Text(&'a str),
    Code(&'a str),
    Bold(&'a str),
    Italic(&'a str),
    Link(&'a str, &'a str),
}

pub(super) fn parse_inlines<'a>(text: &'a str) -> Vec<Inline<'a>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut plain = 0;
    let mut i = 0;
    let flush = |out: &mut Vec<Inline<'a>>, start: usize, end: usize| {
        if start < end {
            out.push(Inline::Text(&text[start..end]));
        }
    };
    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(rel) = text[i + 1..].find('`')
            && rel > 0
        {
            flush(&mut out, plain, i);
            out.push(Inline::Code(&text[i + 1..i + 1 + rel]));
            i += rel + 2;
            plain = i;
            continue;
        }
        if bytes[i] == b'['
            && let Some(mid) = text[i + 1..].find("](")
            && mid > 0
            && !text[i + 1..i + 1 + mid].contains(['[', ']'])
            && let url_start = i + 1 + mid + 2
            && let Some(end) = text[url_start..].find(')')
            && end > 0
            && !text[url_start..url_start + end].contains(char::is_whitespace)
        {
            flush(&mut out, plain, i);
            out.push(Inline::Link(
                &text[i + 1..i + 1 + mid],
                &text[url_start..url_start + end],
            ));
            i = url_start + end + 1;
            plain = i;
            continue;
        }
        if text[i..].starts_with("**")
            && let Some(rel) = text[i + 2..].find("**")
            && rel > 0
        {
            flush(&mut out, plain, i);
            out.push(Inline::Bold(&text[i + 2..i + 2 + rel]));
            i += rel + 4;
            plain = i;
            continue;
        }
        if bytes[i] == b'*'
            && !text[i..].starts_with("**")
            && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace())
            && let Some(rel) = text[i + 1..].find('*')
            && rel > 0
            && !bytes[i + rel].is_ascii_whitespace()
        {
            flush(&mut out, plain, i);
            out.push(Inline::Italic(&text[i + 1..i + 1 + rel]));
            i += rel + 2;
            plain = i;
            continue;
        }
        if bytes[i] == b'_'
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace())
            && let Some(rel) = text[i + 1..].find('_')
            && rel > 0
            && !bytes[i + rel].is_ascii_whitespace()
            && bytes
                .get(i + rel + 2)
                .is_none_or(|b| !b.is_ascii_alphanumeric())
        {
            flush(&mut out, plain, i);
            out.push(Inline::Italic(&text[i + 1..i + 1 + rel]));
            i += rel + 2;
            plain = i;
            continue;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    flush(&mut out, plain, bytes.len());
    out
}

fn adf_inlines(text: &str) -> Vec<Value> {
    parse_inlines(text)
        .into_iter()
        .map(|item| match item {
            Inline::Text(s) => json!({ "type": "text", "text": s }),
            Inline::Code(s) => json!({ "type": "text", "text": s, "marks": [{ "type": "code" }] }),
            Inline::Bold(s) => {
                json!({ "type": "text", "text": s, "marks": [{ "type": "strong" }] })
            }
            Inline::Italic(s) => json!({ "type": "text", "text": s, "marks": [{ "type": "em" }] }),
            Inline::Link(label, href) => json!({
                "type": "text",
                "text": label,
                "marks": [{ "type": "link", "attrs": { "href": href } }],
            }),
        })
        .collect()
}
