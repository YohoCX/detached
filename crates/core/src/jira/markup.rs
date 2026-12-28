//! Converts Jira Cloud ADF (Atlassian Document Format) and Data Center wiki markup to markdown.

use regex::{Captures, Regex};
use serde_json::Value;
use std::sync::LazyLock;

mod encode;

pub use encode::{encode, markdown_to_adf, markdown_to_wiki};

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
        "blockquote" | "panel" => {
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
        "table" => render_table(children, out, indent),
        "taskList" | "decisionList" => {
            for item in children.into_iter().flatten() {
                match item["type"].as_str() {
                    Some("taskList") => render_block(item, out, &format!("{indent}  ")),
                    Some("decisionItem") => render_list_item(item, out, indent, "- "),
                    _ if item["attrs"]["state"] == "DONE" => {
                        render_list_item(item, out, indent, "- [x] ");
                    }
                    _ => render_list_item(item, out, indent, "- [ ] "),
                }
            }
            if !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
        "blockCard" | "embedCard" => {
            push_block(
                out,
                indent,
                node["attrs"]["url"].as_str().unwrap_or_default(),
            );
        }
        "media" => push_block(out, indent, media_name(node)),
        _ => {
            if let Some(title) = node["attrs"]["title"].as_str().filter(|t| !t.is_empty()) {
                push_block(out, indent, &format!("**{title}**"));
            }
            let Some(items) = children else { return };
            if items.first().is_some_and(is_inline) {
                push_block(out, indent, &render_inlines(children));
                return;
            }
            for child in items {
                render_block(child, out, indent);
            }
        }
    }
}

fn is_inline(node: &Value) -> bool {
    let kind = node["type"].as_str().unwrap_or_default();
    matches!(
        kind,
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

fn media_name(node: &Value) -> &str {
    let alt = node["attrs"]["alt"].as_str().filter(|a| !a.is_empty());
    alt.unwrap_or("attachment")
}

fn render_list_item(item: &Value, out: &mut String, indent: &str, bullet: &str) {
    let Some(children) = item["content"].as_array() else {
        return;
    };
    if children.first().is_some_and(is_inline) {
        let text = render_inlines(Some(children));
        out.push_str(&format!("{indent}{bullet}{text}\n"));
        return;
    }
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
    if text.is_empty() {
        return;
    }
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
            "status" => out.push_str(node["attrs"]["text"].as_str().unwrap_or_default()),
            "date" => {
                let ms = node["attrs"]["timestamp"]
                    .as_str()
                    .and_then(|t| t.parse().ok());
                if let Some(day) = ms.and_then(crate::utc::from_millis) {
                    out.push_str(&crate::utc::format_date(day.date()));
                }
            }
            "mediaInline" => out.push_str(media_name(node)),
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

/// `text` with every `{code…}`, `{noformat…}` and `{quote}` on a line of its own, but for those
/// inside `{{mono}}`, a row of a table or another block of code, and a code no one closes.
fn split_fences(text: &str) -> String {
    static FENCE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let fence = r"[ \t]*(\{(code|noformat|quote)(?::[^}\n]*)?\})[ \t]*";
        Regex::new(&format!(
            r"(?m)\{{\{{.*?\}}\}}|^[ \t]*\|.*\|[ \t]*$|{fence}"
        ))
        .ok()
    });
    let Some(re) = FENCE.as_ref() else {
        return text.into();
    };
    let mut open = None;
    let split = re.replace_all(text, |caps: &Captures| {
        let as_is = caps[0].to_string();
        let (Some(all), Some(fence), Some(word)) = (caps.get(0), caps.get(1), caps.get(2)) else {
            return as_is;
        };
        match open {
            Some(of) if fence.as_str() != format!("{{{of}}}") => return as_is,
            Some(_) => open = None,
            None if word.as_str() == "quote" => {}
            None if !text[all.end()..].contains(&format!("{{{}}}", word.as_str())) => return as_is,
            None => open = Some(&text[word.range()]),
        }
        let (before, after) = (&text[..all.start()], &text[all.end()..]);
        let line_end = |there: bool| if there { "" } else { "\n" };
        let start = line_end(before.is_empty() || before.ends_with('\n'));
        let end = line_end(after.is_empty() || after.starts_with('\n'));
        format!("{start}{}{end}", fence.as_str())
    });
    split.into_owned()
}

/// Converts Jira Data Center / Server wiki markup to plain markdown-ish text.
pub fn wiki_to_markdown(input: &str) -> String {
    let mut out = Vec::new();
    let mut table: Vec<Vec<String>> = Vec::new();
    let mut code = None;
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
    for raw in split_fences(&input.replace("\r\n", "\n")).lines() {
        let trimmed = raw.trim();
        if let Some(word) = code {
            let closes = trimmed.strip_prefix('{').and_then(|t| t.strip_suffix('}')) == Some(word);
            if closes {
                code = None;
            }
            out.push(if closes { "```" } else { raw }.to_string());
            continue;
        }
        if let Some((word, lang)) = code_fence(trimmed) {
            end_table(&mut table, &mut out, in_quote, false);
            code = Some(word);
            out.push(format!("```{lang}"));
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
    if code.is_some() {
        out.push("```".to_string());
    }
    flush_wiki_table(&mut table, &mut out, in_quote);
    out.join("\n").trim().to_string()
}

/// The word and the language of a line that opens a block of code.
fn code_fence(line: &str) -> Option<(&'static str, &str)> {
    let tag = line.strip_prefix('{')?.strip_suffix('}')?;
    let (word, params) = tag.split_once(':').unwrap_or((tag, ""));
    let word = ["code", "noformat"].into_iter().find(|w| *w == word)?;
    let lang = params.split('|').find(|p| !p.contains('='));
    Some((word, lang.unwrap_or_default().trim()))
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
