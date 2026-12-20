use serde_json::Value;

use crate::backend::{CommandInput, EditBody, FileEdit, Tool};

pub(crate) fn command(tool: &Tool) -> Option<CommandInput> {
    if tool.kind.as_deref() == Some("execute") {
        crate::backend::command_object(tool.input.as_ref(), "command")
    } else {
        None
    }
}

pub(crate) fn edits(tool: &Tool) -> Option<Vec<FileEdit>> {
    if tool.kind.as_deref() != Some("edit") {
        return None;
    }
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let changes = input["changes"].as_array().or_else(|| input.as_array())?;
    let out: Vec<_> = changes
        .iter()
        .filter_map(|change| {
            let patch = change["diff"].as_str().filter(|s| !s.is_empty())?;
            let path = change["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Some(FileEdit {
                path,
                body: EditBody::Patch(patch.into()),
            })
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Returns `Some(Some(path))` for a single-file change list, `Some(None)` for a multi-file or
/// pathless change list (suppressing title fallback), and `None` when not a change list.
pub(crate) fn file_path(input: &Value) -> Option<Option<&str>> {
    let changes = input.as_array().or_else(|| input["changes"].as_array())?;
    let [only] = changes.as_slice() else {
        return Some(None);
    };
    Some(only["path"].as_str().filter(|s| !s.is_empty()))
}
