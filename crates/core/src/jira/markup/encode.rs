//! Writes markdown as Jira Cloud ADF and Data Center wiki markup.

use serde_json::{Value, json};

use super::{is_md_separator, split_wiki_cells};

/// Encodes markdown as ADF (Cloud) or Jira wiki markup string (Data Center).
pub fn encode(markdown: &str, is_cloud: bool) -> Value {
    if is_cloud {
        markdown_to_adf(markdown)
    } else {
        Value::String(markdown_to_wiki(markdown))
    }
}

/// Converts markdown into an Atlassian Document Format (ADF) JSON document.
pub fn markdown_to_adf(input: &str) -> Value {
    let normalized = input.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    json!({ "version": 1, "type": "doc", "content": adf_blocks(&lines, false) })
}

/// The blocks of `lines`; ADF takes only paragraphs, lists and code in a quote.
fn adf_blocks(lines: &[&str], in_quote: bool) -> Vec<Value> {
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
        if !in_quote && let Some((level, rest)) = parse_md_heading(line) {
            blocks.push(json!({
                "type": "heading",
                "attrs": { "level": level },
                "content": adf_inlines(rest),
            }));
            i += 1;
            continue;
        }
        if !in_quote && is_rule(line) {
            blocks.push(json!({ "type": "rule" }));
            i += 1;
            continue;
        }
        if !in_quote && quoted(line).is_some() {
            let inner: Vec<&str> = lines[i..].iter().map_while(|l| quoted(l)).collect();
            i += inner.len();
            let content = adf_blocks(&inner, true);
            if !content.is_empty() {
                blocks.push(json!({ "type": "blockquote", "content": content }));
            }
            continue;
        }
        if !in_quote && is_table(&lines[i..]) {
            let rows: Vec<_> = lines[i..].iter().map_while(|l| table_row(l)).collect();
            i += rows.len();
            blocks.push(adf_table(rows));
            continue;
        }
        if let Some((depth, kind, _)) = list_item(line) {
            blocks.push(adf_list(lines, &mut i, depth, kind));
            continue;
        }
        let mut para = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty()
                || l.trim_start().starts_with("```")
                || list_item(l).is_some()
                || !in_quote
                    && (parse_md_heading(l).is_some()
                        || is_rule(l)
                        || quoted(l).is_some()
                        || is_table(&lines[i..]))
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

fn is_rule(line: &str) -> bool {
    let l = line.trim().as_bytes();
    l.len() > 2 && b"-*_".contains(&l[0]) && l.iter().all(|b| *b == l[0])
}

fn quoted(line: &str) -> Option<&str> {
    let line = line.trim_start();
    line.strip_prefix("> ")
        .or((line.trim_end() == ">").then_some(""))
}

fn table_row(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let cells = split_wiki_cells(inner, false).into_iter();
    Some(cells.map(|c| c.trim().replace("\\|", "|")).collect())
}

fn is_table(lines: &[&str]) -> bool {
    lines.first().is_some_and(|l| table_row(l).is_some())
        && (lines.get(1).and_then(|l| table_row(l))).is_some_and(|r| is_md_separator(&r))
}

/// The table of `rows`, whose second only separates the head.
fn adf_table(mut rows: Vec<Vec<String>>) -> Value {
    rows.remove(1);
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let row = |(n, mut cells): (usize, Vec<String>)| {
        cells.resize(cols, String::new());
        let kind = if n == 0 { "tableHeader" } else { "tableCell" };
        let cell = |text: &String| {
            let text = json!({ "type": "paragraph", "content": adf_inlines(text) });
            json!({ "type": kind, "content": [text] })
        };
        json!({ "type": "tableRow", "content": cells.iter().map(cell).collect::<Vec<_>>() })
    };
    let rows: Vec<_> = rows.into_iter().enumerate().map(row).collect();
    json!({ "type": "table", "content": rows })
}

/// The depth, the ADF list and the text of a list's line.
fn list_item(line: &str) -> Option<(usize, &'static str, &str)> {
    let bullet = parse_md_bullet(line).map(|(indent, text)| (indent / 2, "bulletList", text));
    bullet
        .or_else(|| parse_md_ordered(line).map(|(indent, text)| (indent / 2, "orderedList", text)))
}

/// The list that begins at line `i`, the deeper ones inside its items.
fn adf_list(lines: &[&str], i: &mut usize, depth: usize, kind: &str) -> Value {
    let mut items: Vec<Value> = Vec::new();
    while let Some((d, k, text)) = lines.get(*i).and_then(|l| list_item(l)) {
        if d > depth
            && let Some(last) = items.last_mut().and_then(|l| l["content"].as_array_mut())
        {
            last.push(adf_list(lines, i, d, k));
        } else if d == depth && k == kind {
            items.push(json!({
                "type": "listItem",
                "content": [{ "type": "paragraph", "content": adf_inlines(text) }],
            }));
            *i += 1;
        } else {
            break;
        }
    }
    json!({ "type": kind, "content": items })
}

/// Converts markdown into Jira Data Center / Server wiki markup.
pub fn markdown_to_wiki(input: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for raw in input.replace("\r\n", "\n").lines() {
        let trimmed = raw.trim();
        if let Some(fence) = trimmed.strip_prefix("```") {
            if in_code {
                in_code = false;
                out.push("{code}".to_string());
            } else {
                in_code = true;
                let lang = fence.trim();
                out.push(if lang.is_empty() {
                    "{code}".to_string()
                } else {
                    format!("{{code:{lang}}}")
                });
            }
            continue;
        }
        if in_code {
            out.push(raw.to_string());
            continue;
        }
        if let Some((level, rest)) = parse_md_heading(raw) {
            out.push(format!("h{level}. {}", wiki_inlines(rest)));
        } else if let Some((indent, rest)) = parse_md_bullet(raw) {
            let depth = indent / 2 + 1;
            out.push(format!("{} {}", "*".repeat(depth), wiki_inlines(rest)));
        } else if let Some((indent, rest)) = parse_md_ordered(raw) {
            let depth = indent / 2 + 1;
            out.push(format!("{} {}", "#".repeat(depth), wiki_inlines(rest)));
        } else {
            out.push(wiki_inlines(raw));
        }
    }
    if in_code {
        out.push("{code}".to_string());
    }
    out.join("\n").trim().to_string()
}

fn parse_md_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ') {
        let rest = line[hashes + 1..].trim();
        if !rest.is_empty() {
            return Some((hashes, rest));
        }
    }
    None
}

fn parse_md_bullet(line: &str) -> Option<(usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    rest.strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .map(|body| (indent, body))
}

fn parse_md_ordered(line: &str) -> Option<(usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && rest.as_bytes().get(digits..digits + 2) == Some(b". ") {
        return Some((indent, &rest[digits + 2..]));
    }
    None
}

enum Inline<'a> {
    Text(&'a str),
    Code(&'a str),
    Bold(&'a str),
    Italic(&'a str),
    Link(&'a str, &'a str),
}

fn parse_inlines<'a>(text: &'a str) -> Vec<Inline<'a>> {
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

fn wiki_inlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for item in parse_inlines(text) {
        match item {
            Inline::Text(s) => out.push_str(s),
            Inline::Code(s) => {
                out.push_str("{{");
                out.push_str(s);
                out.push_str("}}");
            }
            Inline::Bold(s) => {
                out.push('*');
                out.push_str(s);
                out.push('*');
            }
            Inline::Italic(s) => {
                out.push('_');
                out.push_str(s);
                out.push('_');
            }
            Inline::Link(label, href) => {
                out.push('[');
                out.push_str(label);
                out.push('|');
                out.push_str(href);
                out.push(']');
            }
        }
    }
    out
}
