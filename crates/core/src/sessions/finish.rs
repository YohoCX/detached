//! The workspace's durable log of work completion and its confirmed steps.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::state::AppState;

/// In the folder of a workspace.
pub(crate) const HISTORY: &str = "work-history.json";
/// Recorded after an agent acknowledges a stop requested through Finish work.
pub const AGENT_STOPPED_BY_OWNER: &str = "Stopped at the owner’s request from Finish work";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Summary {
    pub goal: String,
    pub outcome: String,
    pub checks: String,
    pub remaining: String,
}

/// The form's start for a session: its mission goal and the checklist items still open.
pub fn draft(core: &AppState, workspace: &str, session: &str) -> Result<Summary> {
    let list = super::tasks::list(core, workspace, session)?;
    let remaining = (list.tasks.iter())
        .filter(|t| !t.done())
        .map(|t| format!("- {}", t.title))
        .collect::<Vec<_>>();
    Ok(Summary {
        goal: match list.goal.is_empty() {
            true => old_goal(core, workspace, session)?,
            false => list.goal,
        },
        remaining: remaining.join("\n"),
        ..Summary::default()
    })
}

/// Missions made before 0.11 kept their goal apart from the list.
fn old_goal(core: &AppState, workspace: &str, session: &str) -> Result<String> {
    let path = super::beside(core, workspace, session, "mission.json")?;
    crate::store::no_links(&path)?;
    if !path.is_file() {
        return Ok(String::new());
    }
    let mission: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    let goal = mission["brief"]["goal"].as_str();
    Ok(goal.unwrap_or_default().to_owned())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Workspace,
    Session(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Job {
    Draft {
        session: String,
        doc: String,
        title: String,
    },
    Agent {
        session: String,
        entry: String,
        name: String,
    },
    Process {
        repo: String,
        name: String,
    },
    Archive {
        session: String,
        name: String,
    },
    Tabs {
        session: String,
    },
}

impl Job {
    pub fn key(&self) -> String {
        match self {
            Self::Draft { session, doc, .. } => format!("draft:{session}:{doc}"),
            Self::Agent { entry, .. } => format!("agent:{entry}"),
            Self::Process { repo, name } => format!("process:{}:{repo}:{name}", repo.len()),
            Self::Archive { session, .. } => format!("archive:{session}"),
            Self::Tabs { session } => format!("tabs:{session}"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub target: Target,
    pub at: i64,
    pub completed: Option<i64>,
    pub summary: Summary,
    pub jobs: Vec<Job>,
    pub results: BTreeMap<String, Outcome>,
    pub stopped_work: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Outcome {
    Confirmed(String),
    Failed(String),
}

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Begin {
        target: Target,
        summary: Summary,
        jobs: Vec<Job>,
    },
    Record {
        id: String,
        key: String,
        outcome: Outcome,
    },
    /// Lets go of a finish that stopped on the way.
    Drop { id: String },
}

fn path(core: &AppState, workspace: &str) -> Result<PathBuf> {
    super::require_workspace(core, workspace)?;
    Ok(super::root(core).join(workspace).join(HISTORY))
}

fn read(path: &Path) -> Result<Vec<Record>> {
    crate::store::no_links(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

pub fn list(core: &AppState, workspace: &str) -> Result<Vec<Record>> {
    read(&path(core, workspace)?)
}

fn locked<T>(
    core: &AppState,
    workspace: &str,
    act: impl FnOnce(&mut Vec<Record>) -> Result<T>,
) -> Result<T> {
    let path = path(core, workspace)?;
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| Error::Other("The workspace has no storage.".into()))?,
    )?;
    let lock = path.with_extension("lock");
    crate::store::no_links(&lock)?;
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    lock.lock()?;
    let mut all = read(&path)?;
    let done = act(&mut all)?;
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&all)?)?;
    Ok(done)
}

/// A stopped finish that put a mission in History ends there; any other leaves no trace.
fn let_go(all: &mut Vec<Record>, at: usize) -> Record {
    let record = &mut all[at];
    let archived = |job: &Job| {
        matches!(job, Job::Archive { .. })
            && matches!(record.results.get(&job.key()), Some(Outcome::Confirmed(_)))
    };
    if !record.jobs.iter().any(archived) {
        return all.remove(at);
    }
    record.completed = Some(crate::os::now());
    record.clone()
}

/// Lets go of the stopped finish of a mission that is deleted or brought back.
pub(in crate::sessions) fn forget(core: &AppState, workspace: &str, session: &str) -> Result<()> {
    let stopped = |r: &Record| {
        r.completed.is_none() && matches!(&r.target, Target::Session(id) if id == session)
    };
    if !list(core, workspace)?.iter().any(stopped) {
        return Ok(());
    }
    locked(core, workspace, |all| {
        while let Some(at) = all.iter().position(stopped) {
            let_go(all, at);
        }
        Ok(())
    })
}

/// Records a completed session archive, dropping any stopped finish for it.
pub fn complete(
    core: &AppState,
    workspace: &str,
    session: &str,
    name: String,
    summary: Summary,
) -> Result<Record> {
    let job = Job::Archive {
        session: session.to_owned(),
        name,
    };
    let key = job.key();
    let target = Target::Session(session.to_owned());
    locked(core, workspace, |all| {
        while let Some(at) = all
            .iter()
            .position(|r| r.completed.is_none() && r.target == target)
        {
            let_go(all, at);
        }
        let now = crate::os::now();
        let record = Record {
            id: crate::backend::random(),
            target,
            at: now,
            completed: Some(now),
            summary,
            jobs: vec![job],
            results: BTreeMap::from([(key, Outcome::Confirmed("Moved to History".into()))]),
            stopped_work: false,
        };
        all.push(record.clone());
        Ok(record)
    })
}

pub fn edit(core: &AppState, workspace: &str, edit: Edit) -> Result<Record> {
    locked(core, workspace, |all| match edit {
        Edit::Begin {
            target,
            summary,
            jobs,
        } => begin(core, workspace, all, target, summary, jobs),
        Edit::Record { id, key, outcome } => record(all, &id, key, outcome),
        Edit::Drop { id } => {
            let at = all.iter().position(|r| r.id == id && r.completed.is_none());
            let at = at.ok_or_else(|| Error::Other("This finish has ended.".into()))?;
            Ok(let_go(all, at))
        }
    })
}

fn begin(
    core: &AppState,
    workspace: &str,
    all: &mut Vec<Record>,
    target: Target,
    summary: Summary,
    jobs: Vec<Job>,
) -> Result<Record> {
    let mut stopped = all.iter().filter(|r| r.completed.is_none());
    if let Some(found) = stopped.find(|r| r.target == target) {
        return Ok(found.clone());
    }
    if let Target::Session(session) = &target {
        super::get(core, workspace, session)?;
    }
    for job in &jobs {
        match job {
            Job::Archive { session, .. } => {
                super::get(core, workspace, session)?;
            }
            Job::Draft { session, .. } | Job::Agent { session, .. } | Job::Tabs { session }
                if session != super::MAIN =>
            {
                super::get(core, workspace, session)?;
            }
            _ => {}
        }
    }
    let now = crate::os::now();
    let record = Record {
        id: crate::backend::random(),
        target,
        at: now,
        completed: jobs.is_empty().then_some(now),
        summary,
        jobs,
        results: BTreeMap::new(),
        stopped_work: false,
    };
    all.push(record.clone());
    Ok(record)
}

fn record(all: &mut [Record], id: &str, key: String, outcome: Outcome) -> Result<Record> {
    let record = all
        .iter_mut()
        .find(|r| r.id == id)
        .ok_or_else(|| Error::Other("This finish operation was not found.".into()))?;
    let job = record
        .jobs
        .iter()
        .find(|job| job.key() == key)
        .ok_or_else(|| Error::Other("This item was not in the confirmed finish preview.".into()))?;
    if !matches!(record.results.get(&key), Some(Outcome::Confirmed(_))) {
        if matches!(job, Job::Agent { .. } | Job::Process { .. })
            && (matches!(outcome, Outcome::Confirmed(ref text) if matches!(text.as_str(), "Stop requested" | "Stopped" | AGENT_STOPPED_BY_OWNER))
                || matches!(outcome, Outcome::Failed(ref text) if text.starts_with("Stop requested.")))
        {
            record.stopped_work = true;
        }
        record.results.insert(key, outcome);
    }
    if record
        .jobs
        .iter()
        .all(|job| matches!(record.results.get(&job.key()), Some(Outcome::Confirmed(_))))
    {
        record.completed.get_or_insert(crate::os::now());
    }
    Ok(record.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{beside, new_mission, tasks};

    #[test]
    fn the_draft_holds_the_mission_goal_and_the_open_items() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        let core = &sb.state;
        assert!(draft(core, &ws, &set.id).unwrap().goal.is_empty());
        let old = r#"{"revision": 2, "brief": {"goal": "Faster search", "limits": "src"},
            "approval": {"revision": 2, "at": 1, "decision": "card"}}"#;
        fs::write(beside(core, &ws, &set.id, "mission.json").unwrap(), old).unwrap();
        let item = |title: &str| tasks::Item {
            title: Some(title.into()),
            ..Default::default()
        };
        let edit = tasks::Edit {
            items: vec![item("Parse"), item("Test")],
            ..Default::default()
        };
        tasks::edit(core, &ws, &set.id, &edit).unwrap();
        let tick = tasks::Item {
            id: Some(1),
            done: Some(true),
            ..Default::default()
        };
        let tick = tasks::Edit {
            items: vec![tick],
            ..Default::default()
        };
        tasks::edit(core, &ws, &set.id, &tick).unwrap();
        let got = draft(core, &ws, &set.id).unwrap();
        assert_eq!(
            (got.goal.as_str(), got.remaining.as_str()),
            ("Faster search", "- Test")
        );
    }
    #[test]
    fn a_stopped_finish_holds_its_own_mission_until_it_is_dropped() {
        let sb = Sandbox::new();
        let core = &sb.state;
        let (ws, one) = new_mission(core, None).unwrap();
        let (_, two) = new_mission(core, Some(&ws)).unwrap();
        let begin = |session: &str| {
            edit(
                core,
                &ws,
                Edit::Begin {
                    target: Target::Session(session.into()),
                    summary: Summary::default(),
                    jobs: vec![Job::Tabs {
                        session: session.into(),
                    }],
                },
            )
            .unwrap()
        };
        let stopped = begin(&one.id);
        let other = begin(&two.id);
        assert_ne!(stopped.id, other.id);
        assert_eq!(begin(&one.id).id, stopped.id);

        let drop = |id: &str| edit(core, &ws, Edit::Drop { id: id.into() });
        assert_eq!(drop(&stopped.id).unwrap().id, stopped.id);
        assert!(drop(&stopped.id).is_err());
        assert_ne!(begin(&one.id).id, stopped.id);

        let done = Outcome::Confirmed("Tabs closed".into());
        let end = Edit::Record {
            id: other.id.clone(),
            key: other.jobs[0].key(),
            outcome: done,
        };
        assert!(edit(core, &ws, end).unwrap().completed.is_some());
        assert!(drop(&other.id).is_err(), "what ended stays in the history");

        for id in [&one.id, &two.id] {
            super::super::archive(core, &ws, id).unwrap();
            super::super::delete_record(core, &ws, id).unwrap();
        }
        let left: Vec<_> = list(core, &ws).unwrap().into_iter().map(|r| r.id).collect();
        assert_eq!(left, [other.id]);
    }

    #[test]
    fn a_finish_that_stopped_after_the_archive_ends_as_its_mission_comes_back() {
        let sb = Sandbox::new();
        let core = &sb.state;
        let (ws, set) = new_mission(core, None).unwrap();
        let begin = || Edit::Begin {
            target: Target::Session(set.id.clone()),
            summary: Summary::default(),
            jobs: vec![
                Job::Archive {
                    session: set.id.clone(),
                    name: set.name.clone(),
                },
                Job::Tabs {
                    session: set.id.clone(),
                },
            ],
        };
        let stopped = edit(core, &ws, begin()).unwrap();
        let step = Edit::Record {
            id: stopped.id.clone(),
            key: stopped.jobs[0].key(),
            outcome: Outcome::Confirmed("Archived".into()),
        };
        assert!(edit(core, &ws, step).unwrap().completed.is_none());
        super::super::archive(core, &ws, &set.id).unwrap();
        super::super::resume(core, &ws, &set.id, false).unwrap();

        let ended = list(core, &ws).unwrap().remove(0);
        assert_eq!(ended.id, stopped.id);
        assert!(ended.completed.is_some());
        assert_ne!(edit(core, &ws, begin()).unwrap().id, stopped.id);
    }
}
