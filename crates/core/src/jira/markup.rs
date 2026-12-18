//! Converts Jira Cloud ADF (Atlassian Document Format) and Data Center wiki markup to markdown.

use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Renders an ADF JSON document or plain/wiki string into markdown.
pub fn render(value: &Value, is_cloud: bool) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => {
            if is_cloud {
                s.trim().to_string()
            } else {
                wiki_to_markdown(s)
            }
        }
        Value::Object(_) => adf_to_markdown(value),
        _ => String::new(),
    }
}

/// Converts an Atlassian Document Format (ADF) JSON tree to markdown.
pub fn adf_to_markdown(doc: &Value) -> String {
    let mut out = String::new();
    render_block(doc, &mut out, "");
    out.trim().to_string()
}

fn render_block(node: &Value, out: &mut String, indent: &str) {
    let kind = node["type"].as_str().unwrap_or_default();
    let children = node["content"].as_array();
    match kind {
        "doc" => {
            if let Some(items) = children {
                for child in items {
                    render_block(child, out, indent);
                }
            }
        }
        "paragraph" => {
            let text = render_inlines(children);
            if !text.is_empty() {
                push_block(out, indent, &text);
            }
        }
        "heading" => {
            let level = node["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize;
            let text = render_inlines(children);
            if !text.is_empty() {
                let hashes = "#".repeat(level);
                push_block(out, indent, &format!("{hashes} {text}"));
            }
        }
        "codeBlock" => {
            let lang = node["attrs"]["language"].as_str().unwrap_or_default();
            let code = collect_plain_text(children);
            push_block(out, indent, &format!("```{lang}\n{code}\n```"));
        }
        "blockquote" => {
            let mut inner = String::new();
            if let Some(items) = children {
                for child in items {
                    render_block(child, &mut inner, "");
                }
            }
            let quoted: Vec<String> = inner
                .trim()
                .lines()
                .map(|line| format!("{indent}> {line}"))
                .collect();
            if !quoted.is_empty() {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push_str(&quoted.join("\n"));
                out.push_str("\n\n");
            }
        }
        "bulletList" => {
            if let Some(items) = children {
                for item in items {
                    render_list_item(item, out, indent, "- ");
                }
                if !out.ends_with("\n\n") {
                    out.push('\n');
                }
            }
        }
        "orderedList" => {
            let start = node["attrs"]["order"].as_u64().unwrap_or(1);
            if let Some(items) = children {
                for (i, item) in items.iter().enumerate() {
                    let prefix = format!("{}. ", start + i as u64);
                    render_list_item(item, out, indent, &prefix);
                }
                if !out.ends_with("\n\n") {
                    out.push('\n');
                }
            }
        }
        "rule" => push_block(out, indent, "---"),
        "panel" => {
            let mut inner = String::new();
            if let Some(items) = children {
                for child in items {
                    render_block(child, &mut inner, "");
                }
            }
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                let quoted: Vec<String> = trimmed
                    .lines()
                    .map(|line| format!("{indent}> {line}"))
                    .collect();
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push_str(&quoted.join("\n"));
                out.push_str("\n\n");
            }
        }
        "table" => render_table(children, out, indent),
        _ => {
            if let Some(items) = children {
                for child in items {
                    render_block(child, out, indent);
                }
            }
        }
    }
}

fn render_list_item(item: &Value, out: &mut String, indent: &str, bullet: &str) {
    let Some(children) = item["content"].as_array() else {
        return;
    };
    let next_indent = format!("{indent}  ");
    for (i, child) in children.iter().enumerate() {
        let kind = child["type"].as_str().unwrap_or_default();
        if i == 0 && kind == "paragraph" {
            let text = render_inlines(child["content"].as_array());
            out.push_str(indent);
            out.push_str(bullet);
            out.push_str(&text);
            out.push('\n');
        } else {
            render_block(child, out, &next_indent);
        }
    }
}

fn render_table(rows: Option<&Vec<Value>>, out: &mut String, indent: &str) {
    let Some(rows) = rows else { return };
    let mut lines = Vec::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let Some(cells) = row["content"].as_array() else {
            continue;
        };
        let vals: Vec<String> = cells
            .iter()
            .map(|cell| {
                let mut buf = String::new();
                if let Some(items) = cell["content"].as_array() {
                    for child in items {
                        render_block(child, &mut buf, "");
                    }
                }
                buf.trim().replace('\n', " ").replace('|', "\\|")
            })
            .collect();
        lines.push(format!("{indent}| {} |", vals.join(" | ")));
        if row_idx == 0 {
            let sep: Vec<&str> = vals.iter().map(|_| "---").collect();
            lines.push(format!("{indent}| {} |", sep.join(" | ")));
        }
    }
    if !lines.is_empty() {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
    }
}

fn push_block(out: &mut String, indent: &str, text: &str) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(indent);
        out.push_str(line);
    }
    out.push_str("\n\n");
}

fn render_inlines(nodes: Option<&Vec<Value>>) -> String {
    let Some(nodes) = nodes else {
        return String::new();
    };
    let mut out = String::new();
    for node in nodes {
        let kind = node["type"].as_str().unwrap_or_default();
        match kind {
            "text" => {
                let mut text = node["text"].as_str().unwrap_or_default().to_string();
                if let Some(marks) = node["marks"].as_array() {
                    for mark in marks {
                        match mark["type"].as_str().unwrap_or_default() {
                            "code" => text = format!("`{text}`"),
                            "strong" => text = format!("**{text}**"),
                            "em" => text = format!("*{text}*"),
                            "strike" => text = format!("~~{text}~~"),
                            "link" => {
                                if let Some(href) = mark["attrs"]["href"].as_str() {
                                    text = format!("[{text}]({href})");
                                }
                            }
                            _ => {}
                        }
                    }
                }
                out.push_str(&text);
            }
            "hardBreak" => out.push('\n'),
            "mention" => {
                let text = node["attrs"]["text"].as_str().unwrap_or("@user");
                out.push_str(text);
            }
            "inlineCard" => {
                if let Some(url) = node["attrs"]["url"].as_str() {
                    out.push_str(url);
                }
            }
            "emoji" => {
                let text = node["attrs"]["text"]
                    .as_str()
                    .or_else(|| node["attrs"]["shortName"].as_str())
                    .unwrap_or_default();
                out.push_str(text);
            }
            _ => out.push_str(&render_inlines(node["content"].as_array())),
        }
    }
    out
}

fn collect_plain_text(nodes: Option<&Vec<Value>>) -> String {
    let Some(nodes) = nodes else {
        return String::new();
    };
    let mut out = String::new();
    for node in nodes {
        if let Some(text) = node["text"].as_str() {
            out.push_str(text);
        } else if node["type"].as_str() == Some("hardBreak") {
            out.push('\n');
        } else {
            out.push_str(&collect_plain_text(node["content"].as_array()));
        }
    }
    out
}

/// Converts Jira Data Center / Server wiki markup to plain markdown-ish text.
pub fn wiki_to_markdown(input: &str) -> String {
    static CODE_OPEN: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\{code(?::([a-zA-Z0-9_+-]+))?[^}]*\}$").ok());

    let mut out = Vec::new();
    let mut table: Vec<Vec<String>> = Vec::new();
    let mut in_code = false;
    let mut in_quote = false;
    let end_table =
        |table: &mut Vec<Vec<String>>, out: &mut Vec<String>, in_quote: bool, next_blank: bool| {
            if !table.is_empty() {
                flush_wiki_table(table, out, in_quote);
                if !next_blank {
                    out.push(if in_quote { ">" } else { "" }.to_string());
                }
            }
        };
    for raw in input.replace("\r\n", "\n").lines() {
        let trimmed = raw.trim();
        if trimmed == "{code}" || trimmed == "{noformat}" {
            end_table(&mut table, &mut out, in_quote, false);
            in_code = !in_code;
            out.push("```".to_string());
            continue;
        }
        if !in_code && let Some(caps) = CODE_OPEN.as_ref().and_then(|re| re.captures(trimmed)) {
            end_table(&mut table, &mut out, in_quote, false);
            in_code = true;
            let lang = caps.get(1).map_or("", |m| m.as_str());
            out.push(format!("```{lang}"));
            continue;
        }
        if in_code {
            out.push(raw.to_string());
            continue;
        }
        if trimmed == "{quote}" {
            flush_wiki_table(&mut table, &mut out, in_quote);
            in_quote = !in_quote;
            continue;
        }
        if let Some(cells) = parse_wiki_table_row(trimmed) {
            table.push(cells);
            continue;
        }
        end_table(&mut table, &mut out, in_quote, trimmed.is_empty());
        let line = if let Some(rest) = heading_rest(raw) {
            rest
        } else if let Some(rest) = raw.strip_prefix("bq. ") {
            format!("> {rest}")
        } else if trimmed == "----" {
            "---".to_string()
        } else if let Some(rest) = list_prefix(raw) {
            rest
        } else {
            raw.to_string()
        };
        let line = wiki_inline(&line);
        if in_quote {
            out.push(format!("> {line}"));
        } else {
            out.push(line);
        }
    }
    flush_wiki_table(&mut table, &mut out, in_quote);
    out.join("\n").trim().to_string()
}

fn wiki_inline(text: &str) -> String {
    static LINK_NAMED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\[([^|\]]+)\|([^\]]+)\]").ok());
    static MONO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\{\{([^}]+)\}\}").ok());
    static BOLD: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(^|[\s(])\*([^*\n]+)\*([\s.,;:)!?]|$)").ok());

    let mut line = text.to_string();
    if let Some(re) = MONO.as_ref() {
        line = re.replace_all(&line, "`$1`").into_owned();
    }
    if let Some(re) = LINK_NAMED.as_ref() {
        line = re.replace_all(&line, "[$1]($2)").into_owned();
    }
    if let Some(re) = BOLD.as_ref() {
        line = re.replace_all(&line, "$1**$2**$3").into_owned();
    }
    line
}

fn parse_wiki_table_row(trimmed: &str) -> Option<Vec<String>> {
    if !trimmed.starts_with('|')
        || !trimmed.ends_with('|')
        || trimmed.len() < 3
        || !trimmed.bytes().any(|b| b != b'|')
    {
        return None;
    }
    let (inner, double_pipe) =
        if trimmed.starts_with("||") && trimmed.ends_with("||") && trimmed.len() >= 5 {
            (&trimmed[2..trimmed.len() - 2], true)
        } else {
            let body = trimmed
                .strip_prefix("||")
                .or_else(|| trimmed.strip_prefix('|'))?;
            (body.strip_suffix('|')?, false)
        };
    Some(
        split_wiki_cells(inner, double_pipe)
            .into_iter()
            .map(|cell| escape_table_pipes(&wiki_inline(cell.trim())))
            .collect(),
    )
}

fn split_wiki_cells(inner: &str, double_pipe: bool) -> Vec<&str> {
    let bytes = inner.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'|') {
            i += 2;
            continue;
        }
        // Keep pipes inside {{mono}} and [label|url] within the same cell.
        if bytes[i..].starts_with(b"{{")
            && let Some(end) = inner[i + 2..].find("}}")
        {
            i += end + 4;
            continue;
        }
        if bytes[i] == b'['
            && let Some(end) = inner[i + 1..].find(']')
            && !inner[i + 1..i + 1 + end].contains('[')
        {
            i += end + 2;
            continue;
        }
        if double_pipe && bytes[i..].starts_with(b"||") {
            cells.push(&inner[start..i]);
            i += 2;
            start = i;
            continue;
        }
        if !double_pipe && bytes[i] == b'|' {
            cells.push(&inner[start..i]);
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    cells.push(&inner[start..]);
    cells
}

fn escape_table_pipes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_bs = false;
    for ch in s.chars() {
        if ch == '|' && !prev_bs {
            out.push('\\');
        }
        out.push(ch);
        prev_bs = ch == '\\' && !prev_bs;
    }
    out
}

fn is_md_separator(row: &[String]) -> bool {
    !row.is_empty()
        && row.iter().all(|c| {
            let s = c.trim();
            let s = s.strip_prefix(':').unwrap_or(s);
            let s = s.strip_suffix(':').unwrap_or(s);
            !s.is_empty() && s.bytes().all(|b| b == b'-')
        })
}

fn flush_wiki_table(rows: &mut Vec<Vec<String>>, out: &mut Vec<String>, in_quote: bool) {
    if rows.is_empty() {
        return;
    }
    let prefix = if in_quote { "> " } else { "" };
    let blank = if in_quote { ">" } else { "" };
    if out.last().is_some_and(|l| l.trim() != blank) {
        out.push(blank.to_string());
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let has_sep = rows.get(1).is_some_and(|r| is_md_separator(r));
    for (idx, mut cells) in rows.drain(..).enumerate() {
        let pad = if idx == 1 && has_sep { "---" } else { "" };
        cells.resize(cols, pad.into());
        out.push(format!("{prefix}| {} |", cells.join(" | ")));
        if idx == 0 && !has_sep {
            let sep = vec!["---"; cols];
            out.push(format!("{prefix}| {} |", sep.join(" | ")));
        }
    }
}

fn heading_rest(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'h'
        && (b'1'..=b'6').contains(&bytes[1])
        && bytes[2] == b'.'
        && bytes[3] == b' '
    {
        let level = (bytes[1] - b'0') as usize;
        return Some(format!("{} {}", "#".repeat(level), &line[4..]));
    }
    None
}

fn list_prefix(line: &str) -> Option<String> {
    let stars = line.bytes().take_while(|&b| b == b'*').count();
    if stars > 0 && line.as_bytes().get(stars) == Some(&b' ') {
        let indent = "  ".repeat(stars - 1);
        return Some(format!("{indent}- {}", &line[stars + 1..]));
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if hashes > 0 && line.as_bytes().get(hashes) == Some(&b' ') {
        let indent = "  ".repeat(hashes - 1);
        return Some(format!("{indent}1. {}", &line[hashes + 1..]));
    }
    None
}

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
