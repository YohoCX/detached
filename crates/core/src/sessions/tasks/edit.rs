use serde::{Deserialize, Serialize};

use super::{Decision, Lead, List, State, Task, change};
use crate::backend::AgentChoice;
use crate::error::{Error, Result};
use crate::state::AppState;

/// What a person or the lead changes; each constructor is one act of the Tasks list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Edit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decided: Vec<String>,
    pub items: Vec<Item>,
    pub remove: Vec<u32>,
}

/// Without an id a new task, with one the fields it changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Item {
    pub id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Ids; -1 is the first item of this edit, -2 the second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentChoice>,
    /// `now` starts it at once, whatever it waits for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    pub done: Option<bool>,
    pub by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Words for its worker; they put a task that is stuck or waits back in `Next`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Moves it before that task, or to the end with 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<u32>,
}

impl Item {
    fn state(&self) -> Option<State> {
        self.state.or(self.done.map(|done| match done {
            true => State::Done,
            false => State::Later,
        }))
    }

    /// Whether it changes what a running worker was told to do.
    fn redefines(&self) -> bool {
        self.title.is_some()
            || self.brief.is_some()
            || self.check.is_some()
            || self.repo.is_some()
            || self.after.is_some()
            || self.paths.is_some()
            || self.agent.is_some()
    }
}

impl Edit {
    fn of(id: u32, item: Item) -> Self {
        Self {
            items: vec![Item {
                id: Some(id),
                ..item
            }],
            ..Self::default()
        }
    }

    pub fn add(text: String, state: State) -> Self {
        let trimmed = text.trim();
        let (title, brief) = if trimmed.chars().count() > TITLE_MAX {
            (short_title(trimmed), Some(trimmed.to_owned()))
        } else {
            (text, None)
        };
        Self {
            items: vec![Item {
                title: Some(title),
                brief,
                state: Some(state),
                ..Item::default()
            }],
            ..Self::default()
        }
    }

    pub fn set_state(id: u32, state: State) -> Self {
        Self::of(
            id,
            Item {
                state: Some(state),
                ..Item::default()
            },
        )
    }

    pub fn start_now(id: u32) -> Self {
        Self::set_state(id, State::Now)
    }

    /// Before the task `before`, or to the end.
    pub fn place(id: u32, before: Option<u32>) -> Self {
        Self::of(
            id,
            Item {
                before: Some(before.unwrap_or(0)),
                ..Item::default()
            },
        )
    }

    /// A note to its worker, or the owner's answer to what it waits for.
    pub fn tell(id: u32, note: String) -> Self {
        Self::of(
            id,
            Item {
                note: Some(note),
                ..Item::default()
            },
        )
    }

    pub fn drop_task(id: u32) -> Self {
        Self {
            remove: vec![id],
            ..Self::default()
        }
    }

    pub fn pause(paused: bool) -> Self {
        Self {
            paused: Some(paused),
            ..Self::default()
        }
    }

    pub fn is_read(&self) -> bool {
        *self == Self::default()
    }

    /// `2 tasks added, 1 decided`: what the chat says of it; None when it only moved things on.
    pub fn summary(&self) -> Option<String> {
        let added = self.items.iter().filter(|i| i.id.is_none()).count();
        let tasks = match added {
            0 => None,
            1 => Some("1 task added".into()),
            n => Some(format!("{n} tasks added")),
        };
        let decided = (!self.decided.is_empty()).then(|| format!("{} decided", self.decided.len()));
        let said: Vec<_> = tasks.into_iter().chain(decided).collect();
        (!said.is_empty()).then(|| said.join(", "))
    }
}

const TITLE_MAX: usize = 80;

fn short_title(text: &str) -> String {
    let first = text.lines().next().unwrap_or(text).trim();
    if first.chars().count() <= TITLE_MAX {
        return first.to_owned();
    }
    let cut = first
        .char_indices()
        .nth(TITLE_MAX - 1)
        .map_or(first.len(), |(i, _)| i);
    let head = &first[..cut];
    let head = head
        .rfind(char::is_whitespace)
        .filter(|&i| i > 0)
        .map_or(head, |i| head[..i].trim_end());
    format!("{head}…")
}

fn check_titles(edit: &Edit) -> Result<()> {
    for item in &edit.items {
        if trimmed(&item.title).is_some_and(|t| t.chars().count() > TITLE_MAX) {
            return Err(Error::Other(format!(
                "Keep the task title within {TITLE_MAX} characters; put the rest into `brief`."
            )));
        }
    }
    Ok(())
}

/// The owner's edit: the lead reads of it on its next turn. A new task is `Later` unless it says.
pub fn edit(core: &AppState, workspace: &str, session: &str, edit: &Edit) -> Result<List> {
    check_titles(edit)?;
    let (list, ()) = change(core, workspace, session, |list| {
        let news = owner_news(list, edit);
        apply(list, edit, State::Later)?;
        if list.lead.is_some() {
            list.news.extend(news);
        }
        Ok(())
    })?;
    Ok(list)
}

/// The lead's edit; a new task is `Next` unless it says.
pub fn edit_as_lead(
    core: &AppState,
    workspace: &str,
    session: &str,
    edit: &Edit,
    lead: Lead,
) -> Result<List> {
    check_titles(edit)?;
    let (list, ()) = change(core, workspace, session, |list| {
        apply(list, edit, State::Next)?;
        list.lead = Some(lead);
        list.told();
        Ok(())
    })?;
    Ok(list)
}

fn apply(list: &mut List, edit: &Edit, fresh: State) -> Result<()> {
    let mut ids = vec![];
    let mut to_link = vec![];
    for item in &edit.items {
        let id = match item.id {
            Some(id) => id,
            None if item
                .receipt
                .as_ref()
                .is_some_and(|r| !list.receipts.insert(r.clone())) =>
            {
                let old = list.tasks.iter().find(|t| t.receipt == item.receipt);
                ids.push(old.map(|t| t.id));
                continue;
            }
            None => {
                list.next += 1;
                list.tasks.push(Task {
                    id: list.next,
                    receipt: item.receipt.clone(),
                    ..Task::default()
                });
                list.next
            }
        };
        ids.push(Some(id));
        to_link.push((item, id));
        let task = list.task_mut(id)?;
        define(task, item)?;
        match item.state().or(item.id.is_none().then_some(fresh)) {
            Some(State::Done) => list.close(id, State::Done)?,
            Some(state) => enter(task, state),
            None if item.note.is_some() && matches!(task.state, State::Stuck | State::Waiting) => {
                enter(task, State::Next)
            }
            None => {}
        }
        if let Some(why) = trimmed(&item.why) {
            list.task_mut(id)?.why = Some(why.into());
        }
    }
    for (item, id) in to_link {
        link(list, item, id, &ids)?;
    }
    for id in &edit.remove {
        list.close(*id, State::Done)?;
        list.tasks.retain(|t| t.id != *id);
        for task in &mut list.tasks {
            task.after.retain(|a| a != id);
        }
    }
    ring(list)?;
    if let Some(paused) = edit.paused {
        list.paused = paused;
    }
    if let Some(goal) = &edit.goal {
        list.goal = goal.trim().into();
    }
    if let Some(stopped) = &edit.stopped {
        list.stopped = stopped.trim().into();
    }
    let at = crate::os::now();
    let decided = edit.decided.iter().map(|t| t.trim());
    list.decided
        .extend(decided.filter(|t| !t.is_empty()).map(|text| Decision {
            text: text.into(),
            at,
        }));
    list.told_idle &= list.idle();
    Ok(())
}

fn trimmed(text: &Option<String>) -> Option<String> {
    let text = text.as_deref()?.trim();
    (!text.is_empty()).then(|| text.into())
}

fn define(task: &mut Task, item: &Item) -> Result<()> {
    if task.state == State::Now && item.redefines() {
        return Err(Error::Other(format!(
            "Task {} is running: give its worker a `note`, or put it in `later` first.",
            task.id
        )));
    }
    if item.id.is_none() || item.title.is_some() {
        task.title =
            trimmed(&item.title).ok_or_else(|| Error::Other("A task needs a title".into()))?;
    }
    if let Some(brief) = &item.brief {
        task.brief = brief.trim().into();
    }
    if let Some(check) = &item.check {
        task.check = check.trim().into();
    }
    if item.repo.is_some() {
        task.repo = trimmed(&item.repo);
    }
    if let Some(paths) = &item.paths {
        task.paths.clone_from(paths);
    }
    if let Some(agent) = &item.agent {
        task.agent.clone_from(agent);
        if task.state == State::Next {
            task.why = None;
        }
    }
    if item.by.is_some() {
        task.by = trimmed(&item.by);
    }
    if let Some(note) = trimmed(&item.note) {
        match &mut task.run {
            Some(run) => {
                run.notes.push(note);
                if run.question.take().is_some() {
                    task.why = None;
                }
            }
            None if task.brief.is_empty() => task.brief = note,
            None => task.brief = format!("{}\n\n{note}", task.brief),
        }
    }
    Ok(())
}

fn enter(task: &mut Task, state: State) {
    let was = task.state;
    if was == state || (was == State::Now && state == State::Next) {
        return;
    }
    task.at_once = state == State::Now;
    task.state = match state {
        State::Now => State::Next,
        state => state,
    };
    task.why = None;
    if was == State::Done {
        (task.report, task.by) = (None, None);
    }
    if let Some(run) = &mut task.run {
        if run.attempts > 0 || run.reported.is_some() {
            run.tries += 1;
        }
        (run.attempts, run.question) = (0, None);
    }
}

/// Sets what the task comes after and where it stands, once every new task has its id.
fn link(list: &mut List, item: &Item, id: u32, ids: &[Option<u32>]) -> Result<()> {
    if let Some(after) = &item.after {
        let mut found = vec![];
        for &a in after {
            let to = match a {
                a if a < 0 => ids.get(a.unsigned_abs() as usize - 1).copied().flatten(),
                a => u32::try_from(a).ok(),
            };
            let to = to
                .filter(|&to| list.task(to).is_some())
                .ok_or_else(|| Error::Other(format!("No task {a} to come after")))?;
            if !found.contains(&to) {
                found.push(to);
            }
        }
        list.task_mut(id)?.after = found;
    }
    if let Some(before) = item.before {
        let from = list.tasks.iter().position(|t| t.id == id);
        let task = list.tasks.remove(from.expect("the edited task is listed"));
        let to = match before {
            0 => list.tasks.len(),
            before => list
                .tasks
                .iter()
                .position(|t| t.id == before)
                .ok_or_else(|| Error::Other(format!("No task {before}")))?,
        };
        list.tasks.insert(to, task);
    }
    Ok(())
}

/// Refuses tasks that wait for each other.
fn ring(list: &List) -> Result<()> {
    let mut left: Vec<_> = list.tasks.iter().collect();
    loop {
        let waits = |t: &&Task| left.iter().any(|l| t.after.contains(&l.id));
        let next: Vec<_> = left.iter().copied().filter(waits).collect();
        if next.is_empty() {
            return Ok(());
        }
        if next.len() == left.len() {
            let ids: Vec<_> = next.iter().map(|t| t.id.to_string()).collect();
            return Err(Error::Other(format!(
                "Tasks {} would wait for each other",
                ids.join(", ")
            )));
        }
        left = next;
    }
}

fn owner_news(list: &List, edit: &Edit) -> Vec<String> {
    let mut news = vec![];
    for item in &edit.items {
        let Some(id) = item.id else {
            if item
                .receipt
                .as_ref()
                .is_some_and(|r| list.receipts.contains(r))
            {
                continue;
            }
            let title = item.title.as_deref().unwrap_or_default().trim();
            news.push(format!("The owner added a task: {title}"));
            continue;
        };
        let mut what = vec![];
        if item.redefines() {
            what.push("changed".to_owned());
        }
        if item.before.is_some() {
            what.push("moved".into());
        }
        if let Some(state) = item.state() {
            what.push(match state {
                State::Now => "started".into(),
                state => format!("put in {}", state.label()),
            });
        }
        let title = list.task(id).map_or("", |t| &t.title);
        if !what.is_empty() {
            news.push(format!("The owner {} task {id}: {title}", what.join(", ")));
        }
        if let Some(note) = trimmed(&item.note) {
            news.push(format!("The owner said on task {id}, {title}: {note}"));
        }
    }
    for id in &edit.remove {
        let title = list.task(*id).map_or("", |t| &t.title);
        news.push(format!("The owner dropped task {id}: {title}"));
    }
    if let Some(paused) = edit.paused {
        news.push(match paused {
            true => "The owner paused the list: nothing new starts.".into(),
            false => "The owner let the list go on.".into(),
        });
    }
    for text in &edit.decided {
        news.push(format!("The owner decided: {text}"));
    }
    news
}
