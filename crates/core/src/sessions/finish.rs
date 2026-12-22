//! The workspace's durable log of work completion and its confirmed steps.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::state::AppState;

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
    let owner = (workspace.to_owned(), session.to_owned());
    let list = super::tasks::list(core, workspace, session)?;
    let remaining = (list.tasks.iter())
        .filter(|t| !t.done())
        .map(|t| format!("- {}", t.title))
        .collect::<Vec<_>>();
    Ok(Summary {
        goal: match list.goal.is_empty() {
            true => super::mission::get(core, &owner)?.brief.goal,
            false => list.goal,
        },
        remaining: remaining.join("\n"),
        ..Summary::default()
    })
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
}

fn path(core: &AppState, workspace: &str) -> Result<PathBuf> {
    super::require_workspace(core, workspace)?;
    Ok(super::root(core).join(workspace).join("work-history.json"))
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

pub fn edit(core: &AppState, workspace: &str, edit: Edit) -> Result<Record> {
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
    let now = crate::os::now();
    let record = match edit {
        Edit::Begin {
            target,
            summary,
            jobs,
        } => {
            if let Some(found) = all
                .iter()
                .find(|r| r.completed.is_none() && r.target == target)
            {
                return Ok(found.clone());
            }
            if all.iter().any(|r| r.completed.is_none()) {
                return Err(Error::Other(
                    "Resume the pending finish operation in this workspace first.".into(),
                ));
            }
            if let Target::Session(session) = &target {
                super::get(core, workspace, session)?;
            }
            for job in &jobs {
                match job {
                    Job::Archive { session, .. } => {
                        super::get(core, workspace, session)?;
                    }
                    Job::Draft { session, .. }
                    | Job::Agent { session, .. }
                    | Job::Tabs { session }
                        if session != super::MAIN =>
                    {
                        super::get(core, workspace, session)?;
                    }
                    _ => {}
                }
            }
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
            record
        }
        Edit::Record { id, key, outcome } => {
            let record = all
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or_else(|| Error::Other("This finish operation was not found.".into()))?;
            let job = record
                .jobs
                .iter()
                .find(|job| job.key() == key)
                .ok_or_else(|| {
                    Error::Other("This item was not in the confirmed finish preview.".into())
                })?;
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
                record.completed.get_or_insert(now);
            }
            record.clone()
        }
    };
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&all)?)?;
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{mission::Brief, new_mission, tasks};

    #[test]
    fn the_draft_holds_the_mission_goal_and_the_open_items() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        let core = &sb.state;
        assert!(draft(core, &ws, &set.id).unwrap().goal.is_empty());
        let brief = Brief {
            goal: "Faster search".into(),
            ..Brief::default()
        };
        super::super::mission::propose(core, &(ws.clone(), set.id.clone()), brief).unwrap();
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
}
