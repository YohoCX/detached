//! Converts Jira Cloud ADF (Atlassian Document Format) and Data Center wiki markup to markdown.

mod encode;

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use encode::{Inline, parse_inlines};

pub use encode::markdown_to_adf;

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

fn is_inline(node: &Value) -> bool {
    matches!(
        node["type"].as_str().unwrap_or_default(),
        "text"
            | "hardBreak"
            | "mention"
            | "inlineCard"
            | "emoji"
            | "status"
            | "date"
            | "mediaInline"
    )
}

fn media_label(node: &Value) -> &str {
    node["attrs"]["alt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("attachment")
}

fn format_adf_date(node: &Value) -> Option<String> {
    let raw = &node["attrs"]["timestamp"];
    let ts = raw
        .as_str()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| raw.as_i64());
    if let Some(dt) = ts.and_then(|ts| {
        if ts.abs() >= 100_000_000_000 {
            crate::utc::from_millis(ts)
        } else {
            crate::utc::from_secs(ts)
        }
    }) {
        return Some(crate::utc::format_date(dt.date()));
    }
    raw.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn render_quoted(children: Option<&[Value]>, out: &mut String, indent: &str) {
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

fn push_list_line(out: &mut String, indent: &str, prefix: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(indent);
    out.push_str(prefix);
    out.push_str(text);
    out.push('\n');
}

fn render_block(node: &Value, out: &mut String, indent: &str) {
    let kind = node["type"].as_str().unwrap_or_default();
    let children = node["content"].as_array().map(Vec::as_slice);
    match kind {
        "doc" => render_children(children, out, indent),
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
                push_block(out, indent, &format!("{} {text}", "#".repeat(level)));
            }
        }
        "codeBlock" => {
            let lang = node["attrs"]["language"].as_str().unwrap_or_default();
            let code = collect_plain_text(children);
            push_block(out, indent, &format!("```{lang}\n{code}\n```"));
        }
        "blockquote" | "panel" => render_quoted(children, out, indent),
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
        "taskList" | "decisionList" => {
            if let Some(items) = children {
                for item in items {
                    let sub = match item["type"].as_str() {
                        Some("taskList" | "decisionList") => format!("{indent}  "),
                        _ => indent.to_string(),
                    };
                    render_block(item, out, &sub);
                }
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
            }
        }
        "taskItem" => {
            let done = node["attrs"]["state"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("DONE"));
            let mark = if done { "- [x] " } else { "- [ ] " };
            push_list_line(out, indent, mark, &render_inlines(children));
        }
        "decisionItem" => push_list_line(out, indent, "- ", &render_inlines(children)),
        "expand" | "nestedExpand" => {
            if let Some(title) = node["attrs"]["title"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                push_block(out, indent, &format!("**{title}**"));
            }
            render_children(children, out, indent);
        }
        "blockCard" | "embedCard" => {
            if let Some(url) = node["attrs"]["url"]
                .as_str()
                .or_else(|| node["attrs"]["data"]["url"].as_str())
                .filter(|s| !s.is_empty())
            {
                push_block(out, indent, url);
            }
        }
        "media" => push_block(out, indent, media_label(node)),
        "rule" => push_block(out, indent, "---"),
        "table" => render_table(children, out, indent),
        _ if is_inline(node) => {
            let text = render_inlines(Some(std::slice::from_ref(node)));
            if !text.is_empty() {
                push_block(out, indent, &text);
            }
        }
        _ => {
            if let Some(items) = children {
                if items.first().is_some_and(is_inline) {
                    let text = render_inlines(Some(items));
                    if !text.is_empty() {
                        push_block(out, indent, &text);
                    }
                } else {
                    render_children(Some(items), out, indent);
                }
            }
        }
    }
}

fn render_children(children: Option<&[Value]>, out: &mut String, indent: &str) {
    if let Some(items) = children {
        for child in items {
            render_block(child, out, indent);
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
            let text = render_inlines(child["content"].as_array().map(Vec::as_slice));
            out.push_str(indent);
            out.push_str(bullet);
            out.push_str(&text);
            out.push('\n');
        } else {
            render_block(child, out, &next_indent);
        }
    }
}

fn render_table(rows: Option<&[Value]>, out: &mut String, indent: &str) {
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
                render_children(cell["content"].as_array().map(Vec::as_slice), &mut buf, "");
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

fn render_inlines(nodes: Option<&[Value]>) -> String {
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
            "status" => {
                if let Some(text) = node["attrs"]["text"].as_str().filter(|s| !s.is_empty()) {
                    out.push_str(text);
                }
            }
            "date" => {
                if let Some(date) = format_adf_date(node) {
                    out.push_str(&date);
                }
            }
            "mediaInline" | "media" => out.push_str(media_label(node)),
            _ => out.push_str(&render_inlines(
                node["content"].as_array().map(Vec::as_slice),
            )),
        }
    }
    out
}

fn collect_plain_text(nodes: Option<&[Value]>) -> String {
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
            out.push_str(&collect_plain_text(
                node["content"].as_array().map(Vec::as_slice),
            ));
        }
    }
    out
}

fn parse_wiki_code_open(tag: &str) -> Option<(&'static str, &str)> {
    let inner = tag.strip_prefix('{')?.strip_suffix('}')?;
    let (name, params) = match inner.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (inner, None),
    };
    match name {
        "code" => {
            let lang = params
                .and_then(|p| {
                    let first = p.split('|').next().unwrap_or_default().trim();
                    if !first.is_empty()
                        && !first.contains('=')
                        && first
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
                    {
                        return Some(first);
                    }
                    p.split('|')
                        .find_map(|part| part.trim().strip_prefix("language="))
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                })
                .unwrap_or_default();
            Some(("code", lang))
        }
        "noformat" => Some(("noformat", "")),
        _ => None,
    }
}

/// Finds the earliest `{code…}`, `{noformat…}`, or `{quote}` outside `{{mono}}`.
fn find_wiki_fence(line: &str) -> Option<(usize, usize)> {
    static FENCE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\{(?:(?:code|noformat)(?::[^}]*)?|quote)\}").ok());
    let re = FENCE.as_ref()?;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"{{")
            && let Some(end) = line[i + 2..].find("}}")
        {
            i += end + 4;
            continue;
        }
        if bytes[i] == b'{'
            && let Some(m) = re.find(&line[i..])
        {
            return Some((i, i + m.len()));
        }
        i += 1;
    }
    None
}

fn push_wiki_text(raw: &str, table: &mut Vec<Vec<String>>, out: &mut Vec<String>, in_quote: bool) {
    let trimmed = raw.trim();
    if !table.is_empty() {
        flush_wiki_table(table, out, in_quote);
        if !trimmed.is_empty() {
            out.push(if in_quote { ">" } else { "" }.to_string());
        }
    }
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

/// Converts Jira Data Center / Server wiki markup to plain markdown-ish text.
pub fn wiki_to_markdown(input: &str) -> String {
    let mut out = Vec::new();
    let mut table: Vec<Vec<String>> = Vec::new();
    let mut code_tag: Option<&'static str> = None;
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
        let mut rest = raw;
        let mut split = false;
        loop {
            if let Some(tag) = code_tag {
                let close = match tag {
                    "code" => "{code}",
                    _ => "{noformat}",
                };
                if let Some(at) = rest.find(close) {
                    let before = &rest[..at];
                    if !before.trim().is_empty() {
                        out.push(before.trim_end().to_string());
                    }
                    code_tag = None;
                    out.push("```".to_string());
                    rest = rest[at + close.len()..].trim_start();
                    split = true;
                    if rest.is_empty() {
                        break;
                    }
                    continue;
                }
                out.push(rest.to_string());
                break;
            }
            let trimmed = rest.trim();
            if !split && let Some(cells) = parse_wiki_table_row(trimmed) {
                table.push(cells);
                break;
            }
            if let Some((start, end)) = find_wiki_fence(rest) {
                let before = &rest[..start];
                if !before.trim().is_empty() {
                    push_wiki_text(before.trim_end(), &mut table, &mut out, in_quote);
                }
                let fence = &rest[start..end];
                if fence == "{quote}" {
                    flush_wiki_table(&mut table, &mut out, in_quote);
                    in_quote = !in_quote;
                } else if let Some((tag, lang)) = parse_wiki_code_open(fence) {
                    end_table(&mut table, &mut out, in_quote, false);
                    code_tag = Some(tag);
                    out.push(format!("```{lang}"));
                }
                rest = rest[end..].trim_start();
                split = true;
                if rest.is_empty() {
                    break;
                }
                continue;
            }
            if !split || !trimmed.is_empty() {
                push_wiki_text(rest, &mut table, &mut out, in_quote);
            }
            break;
        }
    }
    if code_tag.is_some() {
        out.push("```".to_string());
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

pub(super) fn is_md_separator(row: &[String]) -> bool {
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

pub(super) fn parse_md_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ') {
        let rest = line[hashes + 1..].trim();
        if !rest.is_empty() {
            return Some((hashes, rest));
        }
    }
    None
}

pub(super) fn parse_md_bullet(line: &str) -> Option<(usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    rest.strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .map(|body| (indent, body))
}

pub(super) fn parse_md_ordered(line: &str) -> Option<(usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && rest.as_bytes().get(digits..digits + 2) == Some(b". ") {
        return Some((indent, &rest[digits + 2..]));
    }
    None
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
