//! A mission's versioned brief and the owner's approval, independent of its checklist.

use std::fs::{self, File};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::plan_loop::Plan;
use crate::error::{Error, Result};
use crate::host::WorkAct;
use crate::state::AppState;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Brief {
    pub goal: String,
    pub limits: String,
    pub acceptance: String,
    pub verification: String,
    pub playbook: Option<String>,
    pub decisions: Vec<String>,
    pub workers: Vec<WorkAct>,
    pub loops: Vec<Plan>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proposal {
    pub brief: Brief,
    #[serde(default)]
    pub request_approval: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mission {
    pub revision: u64,
    pub brief: Brief,
    pub approval: Option<Approval>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub revision: u64,
    pub at: i64,
    /// The owner-facing approval card, for the same revision.
    pub decision: String,
}

impl Mission {
    pub fn missing(&self) -> Vec<&'static str> {
        [
            ("goal", &self.brief.goal),
            ("limits", &self.brief.limits),
            ("acceptance", &self.brief.acceptance),
            ("verification", &self.brief.verification),
        ]
        .into_iter()
        .filter_map(|(name, value)| value.trim().is_empty().then_some(name))
        .collect()
    }

    pub fn approved(&self) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|a| a.revision == self.revision)
            && self.missing().is_empty()
            && self.brief.decisions.is_empty()
    }

    pub fn stage(&self) -> &'static str {
        if self.revision == 0 {
            "NEW"
        } else if self.approved() {
            "AGREED"
        } else {
            "DRAFT"
        }
    }

    pub fn readiness(&self) -> Result<()> {
        let missing = self.missing();
        if !missing.is_empty() {
            return Err(Error::Other(format!(
                "Clarify {} with the owner.",
                missing.join(", ")
            )));
        }
        if let Some(decision) = self.brief.decisions.first() {
            return Err(Error::Other(format!(
                "Resolve this question with the owner first: {decision}"
            )));
        }
        Ok(())
    }

    pub fn next_step(&self) -> String {
        if let Err(error) = self.readiness() {
            return error.to_string();
        }
        if self.approved() {
            "Use the agreed brief and launch only the approved assignments the task needs.".into()
        } else {
            "Ask the owner to approve the current mission brief before launching work.".into()
        }
    }
}

fn file(core: &AppState, owner: &(String, String)) -> Result<PathBuf> {
    let manifest = super::provision::path(core, &owner.0, &owner.1)?;
    if !manifest.is_file() {
        return Err(Error::Other("The mission session no longer exists.".into()));
    }
    Ok(manifest.with_file_name("mission.json"))
}

fn read(path: &std::path::Path) -> Result<Mission> {
    crate::store::no_links(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Mission::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn get(core: &AppState, owner: &(String, String)) -> Result<Mission> {
    read(&file(core, owner)?)
}

fn update(
    core: &AppState,
    owner: &(String, String),
    edit: impl FnOnce(&mut Mission) -> Result<bool>,
) -> Result<Mission> {
    let path = file(core, owner)?;
    let lock = path.with_extension("lock");
    crate::store::no_links(&lock)?;
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    lock.lock()?;
    let mut mission = read(&path)?;
    if edit(&mut mission)? {
        crate::store::atomic(&path, &serde_json::to_vec_pretty(&mission)?)?;
    }
    Ok(mission)
}

pub fn propose(core: &AppState, owner: &(String, String), brief: Brief) -> Result<Mission> {
    if serde_json::to_vec(&brief)?.len() > 32 * 1024 {
        return Err(Error::Other(
            "Keep the whole mission brief under 32 KiB.".into(),
        ));
    }
    if brief
        .playbook
        .as_deref()
        .is_some_and(|p| !matches!(p, "work" | "brainstorm" | "plan-review" | "loop"))
    {
        return Err(Error::Other(
            "Select work, brainstorm, plan-review or loop.".into(),
        ));
    }
    update(core, owner, |mission| {
        if mission.brief == brief {
            return Ok(false);
        }
        mission.revision += 1;
        mission.brief = brief;
        mission.approval = None;
        Ok(true)
    })
}

pub fn approve(
    core: &AppState,
    owner: &(String, String),
    revision: u64,
    decision: String,
    at: i64,
) -> Result<Mission> {
    update(core, owner, |mission| {
        if mission.revision != revision {
            return Err(Error::Other(
                "The mission brief changed. Review the current version.".into(),
            ));
        }
        mission.readiness()?;
        if mission.approved() {
            return Ok(false);
        }
        mission.approval = Some(Approval {
            revision,
            decision,
            at,
        });
        Ok(true)
    })
}
