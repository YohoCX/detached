//! What a mission made itself and so may undo without asking.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::state::AppState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Branch,
    Worktree,
    Database,
    Volume,
    Container,
    /// `pid:start`, so a number the system gives out again is not taken for it.
    Process,
}

/// The file of the record, beside the mission's manifest.
pub const FILE: &str = "made.json";

pub type Made = BTreeMap<Kind, BTreeSet<String>>;

/// A mission's record in a file its chats share, or in memory for a chat without a mission.
#[derive(Default)]
pub struct Record {
    file: Option<PathBuf>,
    memory: Mutex<Made>,
}

impl Record {
    pub fn at(file: PathBuf) -> Record {
        Record {
            file: Some(file),
            ..Record::default()
        }
    }

    pub fn of(core: &AppState, workspace: &str, mission: &str) -> Result<Record> {
        Ok(Record::at(crate::sessions::beside(
            core, workspace, mission, FILE,
        )?))
    }

    /// A branch in `repo` made for the mission.
    pub fn branch(&self, core: &AppState, repo: &Path, branch: &str) -> Result<()> {
        match super::git::branch_name(&core.env(), repo, branch) {
            Some(name) => self.add(Kind::Branch, name),
            None => Ok(()),
        }
    }

    /// A worktree at `path` made for the mission with its branch.
    pub fn checkout(&self, core: &AppState, repo: &Path, branch: &str, path: &str) -> Result<()> {
        self.add(Kind::Worktree, path)?;
        self.branch(core, repo, branch)
    }

    pub fn read(&self) -> Result<Made> {
        match &self.file {
            Some(file) => load(file),
            None => Ok(self
                .memory
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()),
        }
    }

    pub fn has(&self, kind: Kind, name: &str) -> bool {
        self.read()
            .is_ok_and(|made| made.get(&kind).is_some_and(|names| names.contains(name)))
    }

    pub fn change(&self, edit: impl FnOnce(&mut Made)) -> Result<()> {
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        let Some(file) = &self.file else {
            edit(&mut memory);
            return Ok(());
        };
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(file.with_extension("lock"))?;
        lock.lock()?;
        let mut made = load(file)?;
        edit(&mut made);
        crate::store::atomic(file, &serde_json::to_vec_pretty(&made)?)
    }

    pub fn add(&self, kind: Kind, name: impl Into<String>) -> Result<()> {
        let name = name.into();
        if self.has(kind, &name) {
            return Ok(());
        }
        self.change(|made| _ = made.entry(kind).or_default().insert(name))
    }
}

fn load(file: &Path) -> Result<Made> {
    match fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Made::default()),
        Err(e) => Err(e.into()),
    }
}
