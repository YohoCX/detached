//! The short list of acts that ask in every mode, and what tells that an act is on it.

mod command;
mod container;
mod data;
mod git;
mod guard;
mod made;
mod process;
mod shell;

use std::collections::{BTreeMap, BTreeSet};

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::AppState;

pub use command::deploys;
pub use guard::{Act, Guard};
pub use made::{FILE, Kind, Made, Record};

pub const BLOCK: &str = "asks";

/// A class of acts that only the owner allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Row {
    Main,
    Lost,
    Foreign,
    Plugins,
    Name,
    Access,
    Rights,
}

impl Row {
    pub const ALL: [Row; 7] = [
        Row::Main,
        Row::Lost,
        Row::Foreign,
        Row::Plugins,
        Row::Name,
        Row::Access,
        Row::Rights,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Row::Main => "Main and deploy",
            Row::Lost => "Can't come back",
            Row::Foreign => "Not its own",
            Row::Plugins => "Plugins",
            Row::Name => "In your name",
            Row::Access => "Access",
            Row::Rights => "Its own rights",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Row::Main => "Push or merge into main on the server, deploy, run a job that deploys",
            Row::Lost => {
                "Force push over others' commits; delete an unmerged branch on the server, a \
                 mission for good, a database or volume it did not make"
            }
            Row::Foreign => "Stop a program it did not start",
            Row::Plugins => "Use a plugin's tool that wants a yes each time",
            Row::Name => "Approve a merge request",
            Row::Access => {
                "Pair or remove a machine, read secrets and tokens, use a profile with secrets, \
                 trust a repository, let a plugin run something new"
            }
            Row::Rights => "Change its mode or this list",
        }
    }

    /// Whether the owner may set the row to "Do it".
    pub fn settable(self) -> bool {
        !matches!(self, Row::Access | Row::Rights)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Rule {
    #[default]
    Ask,
    Do,
}

/// What an `Always` allowed: one act of a row, in one repository when it has one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Allowed {
    pub row: Row,
    pub act: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

impl Allowed {
    /// "merge into main in api".
    pub fn text(&self) -> String {
        let name = self
            .repo
            .as_deref()
            .and_then(|r| r.rsplit(['/', '\\']).next());
        name.map_or_else(
            || self.act.clone(),
            |name| format!("{} in {name}", self.act),
        )
    }
}

/// The settings block: each row's rule, and what `Always` answers allowed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    rows: BTreeMap<Row, Rule>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub always: BTreeSet<Allowed>,
}

impl Rules {
    pub fn read(settings: &Settings) -> Rules {
        settings.block(BLOCK).unwrap_or_default()
    }

    pub fn row(&self, row: Row) -> Rule {
        let rule = self.rows.get(&row).copied().unwrap_or_default();
        if row.settable() { rule } else { Rule::Ask }
    }

    pub fn asks(&self, danger: &Danger) -> bool {
        self.row(danger.row) == Rule::Ask
            && !(danger.always.as_ref()).is_some_and(|a| self.always.contains(a))
    }
}

/// The folder that names `path`'s repository in an `Always`, one for all its worktrees.
pub fn repository(core: &AppState, path: &Path) -> String {
    git::repository(&core.env(), path).unwrap_or_else(|| path.to_string_lossy().into())
}

pub fn set_row(core: &AppState, row: Row, rule: Rule) -> Result<Settings> {
    if !row.settable() {
        return Err(Error::Other(format!("“{}” always asks", row.title())));
    }
    core.change_block(BLOCK, |rules: &mut Rules| {
        match rule {
            Rule::Ask => rules.rows.remove(&row),
            Rule::Do => rules.rows.insert(row, rule),
        };
    })
}

pub fn allow(core: &AppState, allowed: Allowed) -> Result<Settings> {
    if !allowed.row.settable() {
        return Err(Error::Other(format!(
            "“{}” always asks",
            allowed.row.title()
        )));
    }
    core.change_block(BLOCK, |rules: &mut Rules| _ = rules.always.insert(allowed))
}

pub fn disallow(core: &AppState, allowed: &Allowed) -> Result<Settings> {
    core.change_block(BLOCK, |rules: &mut Rules| _ = rules.always.remove(allowed))
}

/// An act on the list: why it asks and exactly what would be done.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Danger {
    pub row: Row,
    pub why: String,
    pub what: String,
    /// `Delete the database x`; empty from an older host.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// What an `Always` would allow; None where the row only asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<Allowed>,
}

impl Danger {
    /// `act` names it for an `Always`: "merge into main".
    pub fn new(row: Row, act: &str, why: impl Into<String>) -> Danger {
        let always = row.settable().then(|| Allowed {
            row,
            act: act.into(),
            repo: None,
        });
        Danger {
            row,
            why: why.into(),
            what: String::new(),
            title: String::new(),
            always,
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Danger {
        self.title = title.into();
        self
    }

    pub fn repo(mut self, repo: &str) -> Danger {
        if let Some(always) = &mut self.always {
            always.repo = Some(repo.into());
        }
        self
    }

    pub fn what(mut self, what: impl Into<String>) -> Danger {
        self.what = what.into();
        self
    }
}

#[cfg(test)]
mod tests;
