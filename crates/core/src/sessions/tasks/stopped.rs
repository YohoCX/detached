//! Plans that 0.11.2 and older ran apart from the list. One that was running is over: its first step
//! that is not done says so in the list, with what is left after it.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use super::{List, State, Stuck, Task, change};
use crate::error::Result;
use crate::paths::directories;
use crate::sessions::get;
use crate::state::AppState;
use crate::store::RepoStore;

#[derive(Deserialize)]
struct Launch {
    plan: Plan,
    owner: (String, String),
    conductor: String,
}

#[derive(Deserialize)]
struct Plan {
    repo: String,
    branch: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    item: String,
    check: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct Progress {
    step: At,
    /// The steps' tasks, in order, once the list had them.
    #[serde(default)]
    tasks: Option<Vec<u32>>,
}

#[derive(Deserialize)]
struct At {
    index: usize,
}

pub struct Stopped {
    pub owner: (String, String),
    /// The conversation that led the plan, and what to tell it.
    pub lead: String,
    pub text: String,
}

/// Ends the plans that were running, each once.
pub fn stop_old_plans(core: &AppState) -> Vec<Stopped> {
    let mut seen = HashSet::new();
    let mut stopped = vec![];
    for repo in core.all_repos() {
        let Ok(store) = RepoStore::open(core, Path::new(&repo.path)) else {
            continue;
        };
        if !seen.insert(store.local.clone()) {
            continue;
        }
        for dir in directories(&store.local.join("loop")).unwrap_or_default() {
            match stop(core, &dir) {
                Ok(plan) => stopped.extend(plan),
                Err(e) => {
                    crate::logger::again("mission", format!("the plan in {}: {e}", dir.display()))
                }
            }
        }
    }
    stopped
}

fn stop(core: &AppState, dir: &Path) -> Result<Option<Stopped>> {
    let active = dir.join("active.json");
    crate::store::no_links(&active)?;
    if !active.is_file() {
        return Ok(None);
    }
    let (launch, progress): (Launch, Progress) = serde_json::from_slice(&fs::read(&active)?)?;
    let (ws, session) = &launch.owner;
    let at = match get(core, ws, session) {
        Ok(_) => {
            change(core, ws, session, |list| {
                Ok(mark(list, &launch.plan, &progress))
            })?
            .1
        }
        // The mission was deleted.
        Err(_) => None,
    };
    fs::remove_file(&active)?;
    // The backups of its worktree go some days after this mark.
    crate::store::atomic(&dir.join("ended"), b"")?;
    let text = at.map(|step| {
        let Plan { repo, branch, .. } = &launch.plan;
        format!(
            "The plan on {branch} stopped at step {step}: this version of Detached runs work from \
             the task list alone. The steps before it are committed on {branch}; what a worker did \
             not commit lies in {repo}. The rest is in the list: look at what is there, then go on \
             with `track`."
        )
    });
    Ok(text.map(|text| Stopped {
        lead: launch.conductor.clone(),
        owner: launch.owner,
        text,
    }))
}

/// The number of the step it stopped at, unless every one was done.
fn mark(list: &mut List, plan: &Plan, progress: &Progress) -> Option<usize> {
    let ids = progress.tasks.clone().filter(|ids| !ids.is_empty());
    let ids = ids.unwrap_or_else(|| add(list, &plan.steps, progress.step.index));
    let (mut at, mut last) = (None, None);
    for (i, (step, id)) in plan.steps.iter().zip(ids).enumerate() {
        let task = list.tasks.iter_mut().find(|t| t.id == id && !t.done());
        let Some(task) = task else { continue };
        (task.by, task.repo) = (None, Some(plan.repo.clone()));
        (task.check, task.paths) = (step.check.clone(), step.paths.clone());
        match last {
            Some(last) => task.after = vec![last],
            None => {
                (task.state, task.why) = (State::Stuck, Some(Stuck::Updated.to_person().into()))
            }
        }
        at = at.or(Some(i + 1));
        last = Some(id);
    }
    list.told();
    at
}

fn add(list: &mut List, steps: &[Step], running: usize) -> Vec<u32> {
    let add = |(i, step): (usize, &Step)| {
        list.next += 1;
        list.tasks.push(Task {
            id: list.next,
            title: step.item.clone(),
            state: match i + 1 < running {
                true => State::Done,
                false => State::Later,
            },
            ..Task::default()
        });
        list.next
    };
    steps.iter().enumerate().map(add).collect()
}
