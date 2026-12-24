//! How a session gets its name: from the owner, from its agent, or from its first prompt.

use std::fs;

use super::{MAIN, MAIN_NAME, MANIFEST, NEW_MISSION, lock, require_workspace, root, segment};
use crate::error::{Error, Result};
use crate::state::AppState;

const PROMPT_NAME_MAX: usize = 60;

pub(super) fn name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.eq_ignore_ascii_case(MAIN_NAME)
        || value.chars().any(char::is_control)
    {
        return Err(Error::Other(format!(
            "Enter a session name other than {MAIN_NAME}"
        )));
    }
    Ok(value.into())
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    Owner,
    Agent,
    Prompt,
}

pub fn rename(core: &AppState, workspace: &str, id: &str, label: &str) -> Result<()> {
    retitle(core, workspace, id, label, By::Owner).map(drop)
}

/// The agent's naming: only while the session has the default name or its first prompt's.
pub fn name_mission(core: &AppState, workspace: &str, id: &str, label: &str) -> Result<String> {
    retitle(core, workspace, id, label, By::Agent)
}

/// Names a mission that nobody named after its first prompt's first line.
pub fn name_by_prompt(core: &AppState, workspace: &str, id: &str, prompt: &str) -> Result<String> {
    let line = prompt.lines().find(|l| !l.trim().is_empty());
    let line = line
        .unwrap_or_default()
        .trim()
        .replace(char::is_control, " ");
    let label = match line.char_indices().nth(PROMPT_NAME_MAX) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    };
    retitle(core, workspace, id, &label, By::Prompt)
}

fn retitle(core: &AppState, workspace: &str, id: &str, label: &str, by: By) -> Result<String> {
    let name = name(label)?;
    if !segment(id) || id == MAIN {
        return Err(Error::Other("Choose a named session to rename".into()));
    }
    let _lock = lock(core)?;
    require_workspace(core, workspace)?;
    let path = root(core)
        .join(workspace)
        .join("sessions")
        .join(id)
        .join(MANIFEST);
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    if value.get("id").and_then(serde_json::Value::as_str) != Some(id) {
        return Err(Error::Other(format!("Invalid session {id}")));
    }
    let unnamed = value["name"] == NEW_MISSION;
    let free = match by {
        By::Owner => true,
        By::Agent => unnamed || value["prompted"] == true,
        By::Prompt => unnamed,
    };
    if !free {
        return Err(Error::Other(
            "The owner named this session; keep its name.".into(),
        ));
    }
    value["name"] = name.clone().into();
    value["prompted"] = (by == By::Prompt).into();
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&value)?)?;
    Ok(name)
}
