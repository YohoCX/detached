//! Converts Jira Cloud ADF (Atlassian Document Format) and Data Center wiki markup to markdown.

use regex::Regex;
use serde_json::Value;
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
    static LINK_NAMED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\[([^|\]]+)\|([^\]]+)\]").ok());
    static MONO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\{\{([^}]+)\}\}").ok());
    static BOLD: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(^|[\s(])\*([^*\n]+)\*([\s.,;:)!?]|$)").ok());
    static CODE_OPEN: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\{code(?::([a-zA-Z0-9_+-]+))?[^}]*\}$").ok());

    let mut out = Vec::new();
    let mut in_code = false;
    let mut in_quote = false;
    for raw in input.replace("\r\n", "\n").lines() {
        let trimmed = raw.trim();
        if trimmed == "{code}" || trimmed == "{noformat}" {
            in_code = !in_code;
            out.push("```".to_string());
            continue;
        }
        if !in_code && let Some(caps) = CODE_OPEN.as_ref().and_then(|re| re.captures(trimmed)) {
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
            in_quote = !in_quote;
            continue;
        }
        let mut line = if let Some(rest) = heading_rest(raw) {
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
        if let Some(re) = MONO.as_ref() {
            line = re.replace_all(&line, "`$1`").into_owned();
        }
        if let Some(re) = LINK_NAMED.as_ref() {
            line = re.replace_all(&line, "[$1]($2)").into_owned();
        }
        if let Some(re) = BOLD.as_ref() {
            line = re.replace_all(&line, "$1**$2**$3").into_owned();
        }
        if in_quote {
            out.push(format!("> {line}"));
        } else {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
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
