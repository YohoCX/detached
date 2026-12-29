//! How a session gets its name: from the owner, from its agent, or from its first prompt.

use std::fs;
use std::path::Path;

use serde::Serialize;

use super::beginning::{branch_for, free_branch};
use super::{
    MAIN, MAIN_NAME, MANIFEST, NEW_MISSION, Stage, Workset, lock, provision, require_workspace,
    root, segment,
};
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::{locked, worktree};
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

/// A mission and its branch as they are called now.
#[derive(Debug, PartialEq, Serialize)]
pub struct Named {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// The agent's naming: the mission only while it has the default name or its first prompt's, its
/// branch while that waits for a name. Without `branch` an English `label` names both.
pub fn name_mission(
    core: &AppState,
    ws: &str,
    id: &str,
    label: &str,
    branch: Option<&str>,
) -> Result<Named> {
    name(label)?;
    let words = branch.or(label.is_ascii().then_some(label));
    let named = match words {
        Some(words) => name_branch(core, ws, id, words)?,
        None => false,
    };
    let retitled = retitle(core, ws, id, label, By::Agent);
    let set = provision::get(core, ws, id)?;
    match retitled {
        Err(e) if !named => Err(e),
        _ => Ok(Named {
            name: set.name,
            branch: set.branch,
        }),
    }
}

/// The branch and its repositories while it waits for a name: nobody renamed or pushed it.
fn waiting(core: &AppState, set: &Workset) -> Result<Option<(String, Vec<String>)>> {
    let Some(branch) = set.unnamed_branch() else {
        return Ok(None);
    };
    let on = (set.members.iter())
        .filter(|m| m.branch.as_deref() == Some(branch) && m.stage != Stage::Removed);
    let repos: Vec<_> = on.map(|m| m.repo.clone()).collect();
    let here = format!("refs/heads/{branch}");
    let there = format!("refs/remotes/*/{branch}");
    for repo in &repos {
        let refs = ["for-each-ref", "--format=%(refname)", &here, &there];
        if out(&core.env(), Path::new(repo), &refs, Kind::Read)?.trim() != here {
            return Ok(None);
        }
    }
    Ok((!repos.is_empty()).then(|| (branch.into(), repos)))
}

/// Whether the agent is still to name the branch.
pub fn waits_for_name(core: &AppState, ws: &str, id: &str) -> bool {
    let set = provision::get(core, ws, id);
    set.and_then(|set| waiting(core, &set))
        .is_ok_and(|w| w.is_some())
}

/// Whether the branch was waiting for a name and got the one of `words`.
fn name_branch(core: &AppState, ws: &str, id: &str, words: &str) -> Result<bool> {
    let _lock = lock(core)?;
    let path = provision::path(core, ws, id)?;
    let mut set = provision::load(&path)?;
    let Some((old, repos)) = waiting(core, &set)? else {
        return Ok(false);
    };
    let words = words.trim();
    let name = match words.contains('/') {
        true => words.into(),
        false => branch_for(words),
    };
    if name.is_empty() || !name.is_ascii() {
        let why = "Name the branch in two to four English words, such as faster-search";
        return Err(Error::Other(why.into()));
    }
    if set
        .members
        .iter()
        .any(|m| !matches!(m.stage, Stage::Ready | Stage::Removed))
    {
        let why = "Its worktrees are being made, name the branch after that";
        return Err(Error::Other(why.into()));
    }
    for repo in &repos {
        worktree::check_branch(core, Path::new(repo), &name)?;
    }
    let new = free_branch(core, &repos, &name)?;
    let call = |repo: &String, from: &str, to: &str| {
        let repo = Path::new(repo);
        let args = ["branch", "-m", from, to];
        locked(core, repo, || worktree::hookless(&core.env(), repo, &args))
    };
    for (n, repo) in repos.iter().enumerate() {
        if let Err(e) = call(repo, &old, &new) {
            for repo in &repos[..n] {
                _ = call(repo, &new, &old);
            }
            return Err(e);
        }
    }
    for m in &mut set.members {
        if m.branch.as_ref() == Some(&old) {
            m.branch = Some(new.clone());
        }
    }
    set.branch = Some(new);
    provision::save(&path, &set)?;
    Ok(true)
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
        let by = match value["by_agent"] == true {
            true => "You",
            false => "The owner",
        };
        return Err(Error::Other(format!(
            "{by} named this session; keep its name."
        )));
    }
    value["name"] = name.clone().into();
    value["prompted"] = (by == By::Prompt).into();
    value["by_agent"] = (by == By::Agent).into();
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&value)?)?;
    Ok(name)
}
