use serde_json::Value;

use crate::backend::{CommandInput, EditBody, EditHunk, FileEdit, Tool, ToolKind};

/// A tool call as the feed shows it: its name, the first line of what it acts on, its input.
pub(super) fn tool(id: &str, name: &str, input: &Value) -> Tool {
    let on = ["file_path", "command", "pattern", "description", "url"];
    let on = on
        .iter()
        .find_map(|k| input[k].as_str())
        .unwrap_or_default();
    let count = |v: &Value| v.as_str().map_or(0, |s| s.lines().count());
    let lines = match name {
        "Edit" => Some((count(&input["new_string"]), count(&input["old_string"]))),
        "MultiEdit" => Some(
            input["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .fold((0, 0), |(a, r), e| {
                    (a + count(&e["new_string"]), r + count(&e["old_string"]))
                }),
        ),
        "Write" => Some((count(&input["content"]), 0)),
        _ => None,
    };
    Tool {
        id: id.into(),
        title: Some(
            on.lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        ),
        kind: Some(name.into()),
        status: Some("in_progress".into()),
        input: Some(input.clone()),
        output: None,
        lines,
    }
}

pub(crate) fn kind(raw: &str) -> Option<ToolKind> {
    match raw {
        "Bash" => Some(ToolKind::Execute),
        "Read" => Some(ToolKind::Read),
        "Edit" | "MultiEdit" => Some(ToolKind::Edit),
        "Write" => Some(ToolKind::Write),
        "NotebookEdit" => Some(ToolKind::NotebookEdit),
        "Grep" | "Glob" | "WebSearch" => Some(ToolKind::Search),
        "WebFetch" => Some(ToolKind::Fetch),
        _ => None,
    }
}

pub(crate) fn label(raw: &str) -> &str {
    kind(raw).map_or(raw, ToolKind::label)
}

pub(crate) fn command(tool: &Tool) -> Option<CommandInput> {
    if tool.kind.as_deref() == Some("Bash") {
        crate::backend::command_object(tool.input.as_ref(), "command")
    } else {
        None
    }
}

pub(crate) fn edits(tool: &Tool) -> Option<Vec<FileEdit>> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let kind = tool.kind.as_deref()?;
    let path = || {
        input["file_path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| tool.title.as_deref().filter(|s| !s.is_empty()))
            .map(str::to_string)
    };
    match kind {
        "Write" => {
            let content = input["content"].as_str()?;
            Some(vec![FileEdit {
                path: path(),
                body: EditBody::Write(content.into()),
            }])
        }
        "MultiEdit" => {
            let edits = input["edits"].as_array().filter(|a| !a.is_empty())?;
            let hunks = edits
                .iter()
                .map(|edit| EditHunk {
                    old: edit["old_string"].as_str().unwrap_or_default().into(),
                    new: edit["new_string"].as_str().unwrap_or_default().into(),
                })
                .collect();
            Some(vec![FileEdit {
                path: path(),
                body: EditBody::Replace {
                    hunks,
                    replace_all: false,
                },
            }])
        }
        "Edit" | "edit" => {
            let (old, new) = (input["old_string"].as_str()?, input["new_string"].as_str()?);
            let replace_all = input["replace_all"].as_bool() == Some(true);
            Some(vec![FileEdit {
                path: path(),
                body: EditBody::Replace {
                    hunks: vec![EditHunk {
                        old: old.into(),
                        new: new.into(),
                    }],
                    replace_all,
                },
            }])
        }
        _ => None,
    }
}

pub(crate) fn file_path(input: &Value) -> Option<&str> {
    ["file_path", "notebook_path"]
        .into_iter()
        .find_map(|k| input[k].as_str().filter(|s| !s.is_empty()))
}

pub(crate) fn format_model_id(id: &str) -> Option<String> {
    if id.contains('-') && !id.starts_with("claude-") {
        return None;
    }
    let (trimmed, wide) = match id.strip_suffix("[1m]") {
        Some(id) => (id, " (1M)"),
        None => (id, ""),
    };
    let mut parts = trimmed.trim_start_matches("claude-").split('-');
    let mut name = parts.next().unwrap_or_default().chars();
    let first = name.next()?;
    let version: Vec<_> = parts.take_while(|p| p.len() <= 2).collect();
    let mut out = first.to_uppercase().to_string() + name.as_str();
    if !version.is_empty() {
        out = format!("{out} {}", version.join("."));
    }
    Some(out + wide)
}
