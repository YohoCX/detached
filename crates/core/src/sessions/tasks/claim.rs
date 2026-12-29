//! What can start now, and what each task in `Next` waits for.

use std::path::Path;

use super::{List, Run, State, Task, change};
use crate::error::Result;
use crate::limits::{self, Snapshot};
use crate::os::{self, Memory};
use crate::said::{LIMIT, Why};
use crate::sessions::ledger::repo_names;
use crate::sessions::{Member, Stage, get};
use crate::state::AppState;

/// Why no new work of `provider` on `model` starts on this machine now. Low memory still lets one task run.
pub fn short(
    core: &AppState,
    provider: &str,
    model: Option<&str>,
    running: bool,
    machine: bool,
) -> Option<Why> {
    match os::memory() {
        _ if !machine => {}
        Memory::Out => return Some("Waits for memory".into()),
        Memory::Low if running => return Some("Waits for memory".into()),
        _ => {}
    }
    limit(core, provider, model, os::now_ms()).map(|at| waits_for_limit(Some(at)))
}

/// When the used up limit that `provider` on `model` counts against resets, as far as it is known.
pub fn limit(core: &AppState, provider: &str, model: Option<&str>, now: u64) -> Option<u64> {
    let limits = Snapshot::load(core).ok()?;
    limits::reset(limits.current(provider), model, now)
}

/// Waits for the usage limit, which resets at `resets` when that is known.
pub fn waits_for_limit(resets: Option<u64>) -> Why {
    Why::Limit(match resets {
        Some(at) => format!("{LIMIT}, until {}", limits::reset_time(at)),
        None => LIMIT.into(),
    })
}

/// Moves every task that can start to `Now` and returns those; the rest of `Next` says what it
/// waits for. `held` is why nothing new of a task's agent starts at the moment.
pub fn claim(
    core: &AppState,
    workspace: &str,
    session: &str,
    held: impl Fn(&List, &Task) -> Option<Why>,
) -> Result<(List, Vec<Task>)> {
    let before = super::list(core, workspace, session)?;
    if before.tasks.iter().all(|t| t.state != State::Next) {
        return Ok((before, vec![]));
    }
    let set = get(core, workspace, session)?;
    if set.archived.is_some() {
        return Ok((before, vec![]));
    }
    change(core, workspace, session, |list| {
        let mut started = vec![];
        for i in 0..list.tasks.len() {
            let task = &list.tasks[i];
            if task.state != State::Next {
                continue;
            }
            match ready(list, task, &set.members)
                .and_then(|m| held(list, task).map_or(Ok(m), |why| Err(Some(why))))
            {
                Err(why) => list.tasks[i].why = why,
                Ok(member) => {
                    let retired = list.tasks[i].run.as_ref().is_some_and(|run| {
                        !run.home.is_empty()
                            && !same_checkout(&run.home, &member.path)
                            && (Path::new(&run.home).exists()
                                || set
                                    .members
                                    .iter()
                                    .any(|m| same_checkout(&run.home, &m.path)))
                    });
                    let old = retired.then(|| list.tasks[i].run.take()).flatten();
                    let task = &mut list.tasks[i];
                    (task.state, task.why, task.at_once) = (State::Now, None, false);
                    task.repo = Some(member.repo.clone());
                    if let Some(old) = old {
                        task.by = None;
                        task.run = Some(Run {
                            home: member.path.clone(),
                            notes: old.notes.clone(),
                            tries: old.tries,
                            ..Run::default()
                        });
                        started.push(task.clone());
                        if !old.tree.is_empty() {
                            list.over.push(old);
                        }
                    } else {
                        task.run
                            .get_or_insert_default()
                            .home
                            .clone_from(&member.path);
                        started.push(task.clone());
                    }
                }
            }
        }
        Ok(started)
    })
}

fn same_checkout(a: &str, b: &str) -> bool {
    a == b || os::real(Path::new(a)) == os::real(Path::new(b))
}

/// The mission's checkout `task` starts from, or what it waits for; a pause goes without words.
fn ready<'a>(
    list: &List,
    task: &Task,
    members: &'a [Member],
) -> std::result::Result<&'a Member, Option<Why>> {
    if !task.at_once {
        if list.paused {
            return Err(None);
        }
        let left: Vec<_> = (task.after.iter())
            .filter(|&&id| list.task(id).is_some_and(|t| !t.done()))
            .map(u32::to_string)
            .collect();
        if !left.is_empty() {
            return Err(Some(format!("After {}", left.join(", ")).into()));
        }
    }
    let member = member(task, members).map_err(|why| Some(why.into()))?;
    let same = |t: &&Task| t.repo.as_ref() == Some(&member.repo);
    match list
        .running()
        .filter(same)
        .find_map(|t| Some((t, meets(task, t)?)))
    {
        Some((other, path)) if !task.at_once => Err(Some(
            format!("After {}: both change {path}", other.id).into(),
        )),
        _ => Ok(member),
    }
}

fn member<'a>(task: &Task, members: &'a [Member]) -> std::result::Result<&'a Member, String> {
    let member = match (&task.repo, members) {
        (Some(repo), _) => {
            let called = |m: &&Member| m.path == *repo || Path::new(&m.repo).ends_with(repo);
            let mut called = members.iter().filter(called);
            match (called.next(), called.next()) {
                (Some(one), None) => Ok(one),
                (None, _) => Err(format!("{repo} is not a repository of this mission")),
                _ => Err(format!("Say which {repo}, with its folder")),
            }
        }
        (None, [one]) => Ok(one),
        (None, []) => Err("The mission has no repository yet".into()),
        (None, _) => Err("Say in which repository".into()),
    }?;
    if !member.state.usable() || member.stage != Stage::Ready {
        let name = &repo_names(members.iter().map(|m| &m.repo))[&member.repo];
        return Err(format!("Waits for the worktree of {name}"));
    }
    Ok(member)
}

/// The path two tasks of a repository share; one that names no paths may change everything.
fn meets(a: &Task, b: &Task) -> Option<String> {
    if a.paths.is_empty() || b.paths.is_empty() {
        return Some("the same repository".into());
    }
    let fixed = |p: &str| -> Vec<String> {
        p.split(['/', '\\'])
            .filter(|part| !matches!(*part, "" | "."))
            .take_while(|part| !part.contains(['*', '?', '[', '{']))
            .map(String::from)
            .collect()
    };
    a.paths.iter().find_map(|a| {
        let from = fixed(a);
        b.paths
            .iter()
            .any(|b| from.iter().zip(&fixed(b)).all(|(a, b)| a == b))
            .then(|| a.clone())
    })
}

impl List {
    /// Whether nothing runs and nothing would start by itself.
    pub(super) fn idle(&self) -> bool {
        let done = |id: &u32| self.task(*id).is_none_or(Task::done);
        !self.tasks.iter().any(|t| match t.state {
            State::Now => true,
            State::Next => t.at_once || t.after.iter().all(done),
            _ => false,
        })
    }

    /// The lead knows the list as it stands.
    pub fn told(&mut self) {
        self.told_idle = self.idle();
    }
}

/// Once the last task that could run ended: what to wake the lead with, one time.
pub fn idle_news(core: &AppState, workspace: &str, session: &str) -> Result<Option<String>> {
    let before = super::list(core, workspace, session)?;
    if before.paused
        || before.told_idle
        || before.tasks.is_empty()
        || !before.idle()
        || get(core, workspace, session)?.archived.is_some()
    {
        return Ok(None);
    }
    let (_, news) = change(core, workspace, session, |list| {
        if list.paused || list.told_idle || list.tasks.is_empty() || !list.idle() {
            return Ok(None);
        }
        list.told_idle = true;
        Ok(Some(
            "Nothing is left in Next. Check the goal: write the tasks that are missing, or tell the \
             owner that it is reached."
                .into(),
        ))
    })?;
    Ok(news)
}
