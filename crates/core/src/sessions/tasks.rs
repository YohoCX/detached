//! A mission's list, in `tasks.json` beside its manifest: tasks in order, decisions, and what the
//! runner needs to go on after a restart.

mod claim;
mod edit;
mod goes;
pub mod memory;
mod stopped;
mod stuck;
pub mod tree;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

pub use claim::{claim, idle_news, limit, short, waits_for_limit};
pub use edit::{Edit, Item, edit, edit_as_lead};
pub use goes::Goes;
pub use stopped::{Stopped, stop_old_plans};
pub use stuck::Stuck;

use super::{beside, require_workspace, root, segment};
use crate::backend::AgentChoice;
use crate::error::{Error, Result};
use crate::paths::directories;
use crate::plugins::PluginFilter;
use crate::said::Why;
use crate::state::AppState;

const FILE: &str = "tasks.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Noted; nothing starts it.
    #[default]
    Later,
    /// Starts by itself once what it comes after is done.
    Next,
    Now,
    Done,
    /// A decision of the owner is missing.
    Waiting,
    /// Its worker gave up; the lead takes it apart.
    Stuck,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Later => "Later",
            State::Next => "Next",
            State::Now => "Now",
            State::Done => "Done",
            State::Waiting => "Waiting for you",
            State::Stuck => "Stuck",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Task {
    pub id: u32,
    /// What to do, in a line.
    pub title: String,
    /// What a worker has to know beyond the title.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub brief: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub check: String,
    /// The repository's main checkout; the mission's only one when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The tasks that have to be done first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    /// What it changes, relative to the repository; empty when unknown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "AgentChoice::is_empty")]
    pub agent: AgentChoice,
    /// 0.10 kept `done` alone.
    #[serde(alias = "done", deserialize_with = "state_or_done")]
    pub state: State,
    /// What it waits for or why it is stuck, in words for a person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<Why>,
    /// What its worker said it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Who does it: a worker's conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The owner said `Start now`: what it comes after, shared paths and a pause do not hold it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub at_once: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// Of the call that made it, so a repeated one finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

impl Task {
    pub fn done(&self) -> bool {
        self.state == State::Done
    }
}

fn state_or_done<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<State, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Done(bool),
        State(State),
    }
    Ok(match Saved::deserialize(d)? {
        Saved::Done(true) => State::Done,
        Saved::Done(false) => State::Later,
        Saved::State(state) => state,
    })
}

/// What a worker says of its commit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepReport {
    pub sha: String,
    pub summary: String,
}

impl StepReport {
    pub fn check(&self) -> std::result::Result<(), String> {
        if !matches!(self.sha.len(), 40 | 64)
            || !self.sha.bytes().all(|b| b.is_ascii_hexdigit())
            || self.summary.trim().is_empty()
        {
            return Err("Give report_step a full commit SHA and a summary.".into());
        }
        Ok(())
    }
}

/// A started task's own worktree and how far its worker got.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Run {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    /// The mission's checkout its commits go into.
    pub home: String,
    pub tree: String,
    pub branch: String,
    pub base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The agent of `worker`; none before 0.11.4.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub attempts: u32,
    pub tries: u32,
    /// The worker's commit, until it is in the mission's branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported: Option<StepReport>,
    /// What the worker asked the lead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// Words for the worker it has not read yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Run {
    /// Whether `provider` can go on with the conversation of its worker.
    pub fn worker_is_of(&self, provider: &str) -> bool {
        self.provider.as_deref().is_none_or(|p| p == provider)
    }

    /// Takes out the notes that its worker has.
    pub fn told(&mut self, notes: &[String]) {
        for note in notes {
            if let Some(at) = self.notes.iter().position(|n| n == note) {
                self.notes.remove(at);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub text: String,
    /// Seconds since the epoch.
    pub at: i64,
}

/// The conversation that leads the mission, and what its workers take from it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lead {
    pub id: String,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub plugins: PluginFilter,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct List {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub goal: String,
    pub tasks: Vec<Task>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decided: Vec<Decision>,
    /// Where the lead stopped, in its own words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stopped: String,
    /// Nothing new starts; what runs goes on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<Lead>,
    /// What happened since the lead last ran.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<String>,
    /// Runs of tasks that ended or went, until their worktrees are gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<Run>,
    /// The lead was told that nothing is left in `Next`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    told_idle: bool,
    next: u32,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    receipts: BTreeSet<String>,
}

/// What a 0.10 host sends.
impl From<Vec<Task>> for List {
    fn from(tasks: Vec<Task>) -> Self {
        Self {
            next: tasks.iter().map(|t| t.id).max().unwrap_or(0),
            tasks,
            ..Self::default()
        }
    }
}

impl List {
    pub fn task(&self, id: u32) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn task_mut(&mut self, id: u32) -> Result<&mut Task> {
        self.tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| Error::Other(format!("No task {id}")))
    }

    /// The list as its lead reads it, without what only the runner needs.
    pub fn for_lead(mut self) -> Self {
        for task in &mut self.tasks {
            (task.run, task.at_once, task.receipt) = (None, false, None);
        }
        (self.lead, self.told_idle) = (None, false);
        self.news.clear();
        self.over.clear();
        self.receipts.clear();
        self
    }

    /// Ends a task with `state`: what its worker made goes once it is in the mission's branch.
    pub fn close(&mut self, id: u32, state: State) -> Result<()> {
        let task = self.task_mut(id)?;
        (task.state, task.why, task.at_once) = (state, None, false);
        let run = task.run.take();
        self.over.extend(run.filter(|r| !r.tree.is_empty()));
        Ok(())
    }

    pub fn running(&self) -> impl Iterator<Item = &Task> {
        self.tasks.iter().filter(|t| t.state == State::Now)
    }
}

fn read(path: &Path) -> Result<List> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(List::default()),
        Err(e) => Err(e.into()),
    }
}

fn file(core: &AppState, workspace: &str, session: &str) -> Result<PathBuf> {
    beside(core, workspace, session, FILE)
}

pub fn list(core: &AppState, workspace: &str, session: &str) -> Result<List> {
    read(&file(core, workspace, session)?)
}

/// Every session's list in the workspace, by session id; sessions without one, or whose list
/// does not read, are left out.
pub fn all(core: &AppState, workspace: &str) -> Result<BTreeMap<String, List>> {
    require_workspace(core, workspace)?;
    let mut all = BTreeMap::new();
    for dir in directories(&root(core).join(workspace).join("sessions"))? {
        let Some(id) = dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|id| segment(id))
        else {
            continue;
        };
        match read(&dir.join(FILE)) {
            Ok(list)
                if !(list.tasks.is_empty() && list.decided.is_empty() && list.over.is_empty()) =>
            {
                all.insert(id.to_owned(), list);
            }
            Ok(_) => {}
            Err(e) => crate::logger::again("mission", format!("tasks of session {id}: {e}")),
        }
    }
    Ok(all)
}

/// Changes the list under a lock of its own, so it never waits on provisioning; reads need none,
/// as the file is replaced whole. An error of `f` saves nothing.
pub fn change<T>(
    core: &AppState,
    workspace: &str,
    session: &str,
    f: impl FnOnce(&mut List) -> Result<T>,
) -> Result<(List, T)> {
    let path = file(core, workspace, session)?;
    if !path.with_file_name(super::MANIFEST).is_file() {
        return Err(Error::Other("Session no longer exists".into()));
    }
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let before = read(&path)?;
    let mut list = before.clone();
    let out = f(&mut list)?;
    if list != before {
        crate::store::atomic(&path, &serde_json::to_vec_pretty(&list)?)?;
        if let Err(e) = memory::save(&path, &list) {
            crate::logger::warn(
                "mission",
                format!("The notes of {session} were not written: {e}"),
            );
        }
    }
    Ok((list, out))
}

/// Changes one task; None when it is gone.
#[cfg(any(test, feature = "testutil"))]
pub fn change_task(
    core: &AppState,
    (workspace, session): (&str, &str),
    id: u32,
    f: impl FnOnce(&mut Task),
) -> Result<Option<Task>> {
    let (_, task) = change(core, workspace, session, |list| {
        Ok(list.task_mut(id).ok().map(|task| {
            f(task);
            task.clone()
        }))
    })?;
    Ok(task)
}

/// What the lead has not heard yet, once.
pub fn take_news(core: &AppState, workspace: &str, session: &str) -> Result<Vec<String>> {
    if list(core, workspace, session)?.news.is_empty() {
        return Ok(vec![]);
    }
    Ok(change(core, workspace, session, |list| {
        Ok(std::mem::take(&mut list.news))
    })?
    .1)
}

#[cfg(test)]
mod tests;
