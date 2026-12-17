//! A mission's versioned brief and the owner's approval, independent of its checklist.

use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::plan_loop::Plan;
use crate::error::{Error, Result};
use crate::host::{Act, WorkAct};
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

pub enum Launch {
    Started(Value),
    Reserved(LaunchReceipt),
}

/// The per-request lock stays held until the host can return the original launch result.
pub struct LaunchReceipt {
    lock: File,
    path: PathBuf,
    fingerprint: String,
    action: Box<Act>,
}

#[derive(Serialize, Deserialize)]
struct SavedLaunch {
    fingerprint: String,
    result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    action: Option<Act>,
}

impl LaunchReceipt {
    pub fn save(&self, result: Value) -> Result<()> {
        let receipt = SavedLaunch {
            fingerprint: self.fingerprint.clone(),
            result,
            action: Some((*self.action).clone()),
        };
        crate::store::atomic(&self.path, &serde_json::to_vec(&receipt)?)
    }
}

impl Drop for LaunchReceipt {
    fn drop(&mut self) {
        // Release the reservation even if a duplicate descriptor is still open.
        let _ = self.lock.unlock();
    }
}

/// A stable request ID can distinguish two launches of the same approved assignment. Without
/// one, the complete action determines its identity within the current approved revision.
pub fn reserve_launch(
    core: &AppState,
    owner: &(String, String),
    revision: u64,
    action: &Act,
) -> Result<Launch> {
    let request = match action {
        Act::Work(work) => work.request_id.as_deref(),
        Act::Loop(plan) => plan.request_id.as_deref(),
        _ => {
            return Err(Error::Other(
                "Only a worker or plan can be launched.".into(),
            ));
        }
    };
    if request.is_some_and(|id| {
        id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    }) {
        return Err(Error::Other(
            "Use a requestId of 1–64 letters, digits, hyphens, underscores or periods.".into(),
        ));
    }
    let fingerprint = hex::encode(Sha256::digest(serde_json::to_vec(action)?));
    let key = match request {
        Some(id) => format!("{revision}-{}-named-{id}", action.name()),
        None => format!("{revision}-automatic-{fingerprint}"),
    };
    let dir = file(core, owner)?.with_file_name("launches");
    crate::store::no_links(&dir)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{key}.json"));
    let lock_path = dir.join(format!("{key}.lock"));
    crate::store::no_links(&path)?;
    crate::store::no_links(&lock_path)?;
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(Error::Other(
                "This mission request is already starting. Retry the same request to read its result.".into(),
            ));
        }
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    let receipt = LaunchReceipt {
        lock,
        path,
        fingerprint,
        action: Box::new(action.clone()),
    };
    match fs::read(&receipt.path) {
        Ok(bytes) => {
            let saved: SavedLaunch = serde_json::from_slice(&bytes)?;
            if saved.fingerprint != receipt.fingerprint {
                return Err(Error::Other(
                    "This requestId was already used for different launch parameters.".into(),
                ));
            }
            Ok(Launch::Started(saved.result))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Launch::Reserved(receipt)),
        Err(error) => Err(error.into()),
    }
}

pub fn launched(core: &AppState, owner: &(String, String), revision: u64) -> Result<Vec<Act>> {
    let dir = file(core, owner)?.with_file_name("launches");
    crate::store::no_links(&dir)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    let prefix = format!("{revision}-");
    let mut actions = vec![];
    for entry in entries {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(&prefix) || !name.ends_with(".json") {
            continue;
        }
        crate::store::no_links(&path)?;
        let saved: SavedLaunch = serde_json::from_slice(&fs::read(&path)?)?;
        if let Some(action) = saved.action {
            actions.push(action);
        }
    }
    Ok(actions)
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
                "Fill in {}: ask the owner only for what the repos, tracker and docs do not answer.",
                missing.join(", ")
            )));
        }
        if let Some(decision) = self.brief.decisions.first() {
            return Err(Error::Other(format!(
                "Settle this first and record it in the mission; ask the owner only for a product decision: {decision}"
            )));
        }
        Ok(())
    }

    pub fn next_step(&self) -> String {
        if let Err(error) = self.readiness() {
            return error.to_string();
        }
        if self.approved() {
            "The brief is approved: launch its assignments now and go on until the acceptance is met.".into()
        } else {
            "Request the owner's approval of this brief once with `mission`, then launch it.".into()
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::accounts::store::MemoryStore;
    use crate::git::testutil::Sandbox;

    fn work(request_id: Option<&str>, brief: &str) -> Act {
        Act::Work(WorkAct {
            repo: Some("/fixture".into()),
            brief: brief.into(),
            request_id: request_id.map(str::to_owned),
            agent: Default::default(),
            scope: None,
            plugins: None,
        })
    }

    #[test]
    fn a_launch_receipt_serializes_concurrent_requests_and_survives_reopen() {
        let sb = Sandbox::new();
        let (workspace, set) = super::super::new_mission(&sb.state, None).unwrap();
        let owner = (workspace, set.id);
        let action = work(None, "Check the result");
        let Launch::Reserved(receipt) = reserve_launch(&sb.state, &owner, 1, &action).unwrap()
        else {
            panic!("A new request must be reserved");
        };
        std::thread::scope(|s| {
            s.spawn(|| {
                let error = reserve_launch(&sb.state, &owner, 1, &action).err().unwrap();
                assert!(error.to_string().contains("already starting"));
            })
            .join()
            .unwrap();
        });
        let result = json!({"worker": "only-worker"});
        receipt.save(result.clone()).unwrap();
        drop(receipt);
        let reopened = AppState::new(
            sb.state.config_dir.clone(),
            crate::settings::Settings::load(&sb.state.config_dir),
            sb.state.env(),
            Arc::new(MemoryStore::default()),
        );
        let Launch::Started(saved) = reserve_launch(&reopened, &owner, 1, &action).unwrap() else {
            panic!("The repeated request already has a launch result");
        };
        assert_eq!(saved, result);
    }

    #[test]
    fn a_new_explicit_request_has_its_own_receipt_and_failed_starts_can_retry() {
        let sb = Sandbox::new();
        let (workspace, set) = super::super::new_mission(&sb.state, None).unwrap();
        let owner = (workspace, set.id);
        let reserve = |action| match reserve_launch(&sb.state, &owner, 1, &action).unwrap() {
            Launch::Reserved(receipt) => receipt,
            Launch::Started(result) => panic!("Expected an unused request, got {result}"),
        };
        drop(reserve(work(Some("first"), "Check the result")));
        reserve(work(Some("first"), "Check the result"))
            .save(json!({"worker": "first"}))
            .unwrap();
        reserve(work(Some("follow-up"), "Check the result"))
            .save(json!({"worker": "second"}))
            .unwrap();
        let error = reserve_launch(
            &sb.state,
            &owner,
            1,
            &work(Some("first"), "Change the result"),
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("different launch parameters"));
        for (request, id) in [("first", "first"), ("follow-up", "second")] {
            let Launch::Started(result) = reserve_launch(
                &sb.state,
                &owner,
                1,
                &work(Some(request), "Check the result"),
            )
            .unwrap() else {
                panic!("The named request already has a launch result");
            };
            assert_eq!(result["worker"], id);
        }
    }

    #[cfg(unix)]
    #[test]
    fn launch_reservation_ends_even_with_a_cloned_file_description() {
        let sb = Sandbox::new();
        let (workspace, set) = super::super::new_mission(&sb.state, None).unwrap();
        let owner = (workspace, set.id);
        let action = work(Some("start"), "Check the result");
        let reserve = || match reserve_launch(&sb.state, &owner, 1, &action).unwrap() {
            Launch::Reserved(receipt) => receipt,
            Launch::Started(result) => panic!("Expected an unused request, got {result}"),
        };

        let first = reserve();
        let first_clone = first.lock.try_clone().unwrap();
        drop(first);
        let retry = reserve();
        let retry_clone = retry.lock.try_clone().unwrap();
        let result = json!({"worker": "only-worker"});
        retry.save(result.clone()).unwrap();
        drop(retry);

        let Launch::Started(saved) = reserve_launch(&sb.state, &owner, 1, &action).unwrap() else {
            panic!("The completed request must replay its saved result");
        };
        assert_eq!(saved, result);
        drop((first_clone, retry_clone));
    }

    #[test]
    fn launched_lists_only_saved_receipts_for_that_revision() {
        let sb = Sandbox::new();
        let (workspace, set) = super::super::new_mission(&sb.state, None).unwrap();
        let owner = (workspace, set.id);
        let first = work(None, "First");
        let second = work(None, "Second");
        if let Launch::Reserved(r) = reserve_launch(&sb.state, &owner, 1, &first).unwrap() {
            r.save(json!({"worker": "w1"})).unwrap();
        }
        // Unsaved reservation must not appear as launched.
        let _unsaved = reserve_launch(&sb.state, &owner, 1, &second).unwrap();
        assert_eq!(launched(&sb.state, &owner, 1).unwrap(), vec![first]);
        assert!(launched(&sb.state, &owner, 2).unwrap().is_empty());
    }
}
