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
    let named = name_branch(core, ws, id, label, branch)?;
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
    let making = |m: &super::Member| !matches!(m.stage, Stage::Ready | Stage::Removed);
    if set.members.iter().any(making) {
        return Ok(None);
    }
    let on = (set.members.iter())
        .filter(|m| m.branch.as_deref() == Some(branch) && m.stage == Stage::Ready);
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

/// Whether the branch was waiting for a name and got `branch`, or one from the words of `label`.
fn name_branch(
    core: &AppState,
    ws: &str,
    id: &str,
    label: &str,
    branch: Option<&str>,
) -> Result<bool> {
    let _lock = lock(core)?;
    let path = provision::path(core, ws, id)?;
    let mut set = provision::load(&path)?;
    let Some((old, repos)) = waiting(core, &set)? else {
        return Ok(false);
    };
    let name = match branch.map(str::trim) {
        Some(whole) if whole.contains('/') && !whole.contains(char::is_whitespace) => whole.into(),
        None if !label.is_ascii() => {
            let why = "Name the branch too, in two to four English words";
            return Err(Error::Other(why.into()));
        }
        words => branch_for(words.unwrap_or(label)),
    };
    if name.is_empty() || !name.is_ascii() {
        let why = "Name the branch in two to four English words, such as faster-search";
        return Err(Error::Other(why.into()));
    }
    for repo in &repos {
        worktree::check_branch(core, Path::new(repo), &name)?;
    }
    let new = free_branch(core, &repos, &name)?;
    let record = crate::asks::Record::of(core, ws, id)?;
    for repo in &repos {
        record.branch(core, Path::new(repo), &new)?;
    }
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
        if m.branch.as_ref() == Some(&old) && m.stage == Stage::Ready {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::asks::{Act, Guard, Record};
    use crate::git::testutil::Sandbox;
    use crate::sessions::{Beginning, assembly_repositories, begin_worktrees, get, new_mission};
    use crate::state::Cancel;

    fn office() -> (Sandbox, String) {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        for name in ["api", "web"] {
            let folder = sb.clone_pair(name).display().to_string();
            sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        }
        (sb, ws)
    }

    fn mission(sb: &Sandbox, ws: &str, branch: Option<&str>) -> Workset {
        let repos = assembly_repositories(&sb.state, ws)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        let (_, set) = new_mission(&sb.state, Some(ws)).unwrap();
        let start = Beginning {
            repos,
            branch: branch.map(Into::into),
            name: String::new(),
            bases: BTreeMap::new(),
        };
        begin_worktrees(&sb.state, ws, &set.id, &start, &Cancel::default(), &|_| {}).unwrap()
    }

    #[test]
    fn a_non_ascii_name_needs_an_english_branch_while_the_branch_waits() {
        let (sb, ws) = office();
        let set = mission(&sb, &ws, None);
        name_by_prompt(&sb.state, &ws, &set.id, "Ускорить поиск").unwrap();
        let err = name_mission(&sb.state, &ws, &set.id, "Быстрый поиск", None)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "Name the branch too, in two to four English words");
        assert_eq!(get(&sb.state, &ws, &set.id).unwrap().name, "Ускорить поиск");
        assert!(waits_for_name(&sb.state, &ws, &set.id));

        let named = name_mission(
            &sb.state,
            &ws,
            &set.id,
            "Быстрый поиск",
            Some("faster search"),
        )
        .unwrap();
        assert_eq!(named.name, "Быстрый поиск");
        assert_eq!(named.branch.as_deref(), Some("feature/faster-search"));

        let own = mission(&sb, &ws, Some("mine"));
        let named = name_mission(&sb.state, &ws, &own.id, "Быстрый поиск", None).unwrap();
        assert_eq!(named.name, "Быстрый поиск");
        assert_eq!(named.branch.as_deref(), Some("mine"));
    }

    #[test]
    fn naming_waits_for_every_worktree_to_be_ready_and_retitles_meanwhile() {
        let (sb, ws) = office();
        let set = mission(&sb, &ws, None);
        let manifest = provision::path(&sb.state, &ws, &set.id).unwrap();
        let set_stage = |stage| {
            let mut saved = get(&sb.state, &ws, &set.id).unwrap();
            saved.members[1].stage = stage;
            provision::save(&manifest, &saved).unwrap();
        };
        for (stage, waits) in [
            (Stage::Pending, false),
            (Stage::Adding, false),
            (Stage::Copy, false),
            (Stage::Install, false),
            (Stage::Removing, false),
            (Stage::Removed, true),
            (Stage::Ready, true),
        ] {
            set_stage(stage);
            assert_eq!(waits_for_name(&sb.state, &ws, &set.id), waits, "{stage:?}");
        }

        set_stage(Stage::Install);
        let named = name_mission(&sb.state, &ws, &set.id, "Faster search", None).unwrap();
        assert_eq!(named.name, "Faster search");
        assert_eq!(named.branch.as_deref(), set.unnamed_branch());

        set_stage(Stage::Ready);
        assert!(waits_for_name(&sb.state, &ws, &set.id));
        let named = name_mission(
            &sb.state,
            &ws,
            &set.id,
            "Faster search",
            Some("faster-search"),
        )
        .unwrap();
        assert_eq!(named.name, "Faster search");
        assert_eq!(named.branch.as_deref(), Some("feature/faster-search"));
    }

    #[test]
    fn a_renamed_branch_stays_the_missions_own() {
        let (sb, ws) = office();
        let set = mission(&sb, &ws, None);
        let named = name_mission(
            &sb.state,
            &ws,
            &set.id,
            "Faster search",
            Some("faster-search"),
        )
        .unwrap();
        let branch = named.branch.unwrap();
        let core = Arc::new(AppState::new(
            sb.state.config_dir.clone(),
            sb.state.get_settings(),
            sb.state.env(),
            sb.state.tokens.clone(),
        ));
        let record = Record::of(&sb.state, &ws, &set.id).unwrap();
        let guard = Guard::new(core, record, set.id.clone());
        let delete = format!("git push origin --delete {branch}");
        for member in &set.members {
            let tree = Path::new(&member.path);
            sb.commit(tree, "work.txt", "1\n", "work");
            // Both have one origin here.
            sb.git(tree, &["push", "-qf", "origin", &branch]);
            let act = Act::read(&json!({"command": delete}), tree);
            assert_eq!(guard.check("call", &act), None, "{}", member.repo);
        }
    }

    #[test]
    fn a_slash_in_a_title_or_spaced_branch_is_slugified_while_an_explicit_branch_stays() {
        let (sb, ws) = office();
        for (label, branch, want) in [
            ("Fix UI/UX spacing", None, "feature/fix-ui-ux-spacing"),
            ("UI/UX", None, "feature/ui-ux"),
            (
                "Fix login",
                Some("fix/login page"),
                "feature/fix-login-page",
            ),
            ("Fix login", Some("fix/login"), "fix/login"),
        ] {
            let set = mission(&sb, &ws, None);
            let named = name_mission(&sb.state, &ws, &set.id, label, branch).unwrap();
            assert_eq!(named.name, label);
            assert_eq!(
                named.branch.as_deref(),
                Some(want),
                "{label:?} / {branch:?}"
            );
        }
    }
}
