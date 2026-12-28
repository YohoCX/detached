//! Encodes markdown as Jira Cloud ADF JSON and parses inline markdown spans.

use serde_json::{Value, json};

use super::{parse_md_bullet, parse_md_heading, parse_md_ordered};

/// Converts markdown into an Atlassian Document Format (ADF) JSON document.
pub fn markdown_to_adf(input: &str) -> Value {
    let normalized = input.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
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
        if let Some((level, rest)) = parse_md_heading(line) {
            blocks.push(json!({
                "type": "heading",
                "attrs": { "level": level },
                "content": adf_inlines(rest),
            }));
            i += 1;
            continue;
        }
        if parse_md_bullet(line).is_some() {
            let mut items = Vec::new();
            while i < lines.len()
                && let Some((_, rest)) = parse_md_bullet(lines[i])
            {
                items.push(json!({
                    "type": "listItem",
                    "content": [{ "type": "paragraph", "content": adf_inlines(rest) }],
                }));
                i += 1;
            }
            blocks.push(json!({ "type": "bulletList", "content": items }));
            continue;
        }
        if parse_md_ordered(line).is_some() {
            let mut items = Vec::new();
            while i < lines.len()
                && let Some((_, rest)) = parse_md_ordered(lines[i])
            {
                items.push(json!({
                    "type": "listItem",
                    "content": [{ "type": "paragraph", "content": adf_inlines(rest) }],
                }));
                i += 1;
            }
            blocks.push(json!({ "type": "orderedList", "content": items }));
            continue;
        }
        let mut para = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty()
                || l.trim_start().starts_with("```")
                || parse_md_heading(l).is_some()
                || parse_md_bullet(l).is_some()
                || parse_md_ordered(l).is_some()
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
    json!({ "version": 1, "type": "doc", "content": blocks })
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
