//! A named session's task checklist, in `tasks.json` beside its manifest.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{provision::path, require_workspace, root, segment};
use crate::error::{Error, Result};
use crate::paths::directories;
use crate::state::AppState;

const FILE: &str = "tasks.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: u32,
    pub title: String,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Edit {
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
    pub done: Option<bool>,
    pub by: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    next: u32,
    tasks: Vec<Task>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    receipts: BTreeSet<String>,
}

fn read(path: &Path) -> Result<Saved> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Saved::default()),
        Err(e) => Err(e.into()),
    }
}

fn file(core: &AppState, workspace: &str, session: &str) -> Result<PathBuf> {
    Ok(path(core, workspace, session)?.with_file_name(FILE))
}

pub fn list(core: &AppState, workspace: &str, session: &str) -> Result<Vec<Task>> {
    Ok(read(&file(core, workspace, session)?)?.tasks)
}

/// Every session's tasks in the workspace, by session id; sessions without any, or whose list
/// does not read, are left out.
pub fn all(core: &AppState, workspace: &str) -> Result<BTreeMap<String, Vec<Task>>> {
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
            Ok(saved) if !saved.tasks.is_empty() => drop(all.insert(id.to_owned(), saved.tasks)),
            Ok(_) => {}
            Err(e) => eprintln!("tasks of session {id}: {e}"),
        }
    }
    Ok(all)
}

/// Writes under a lock of its own, so it never waits on provisioning; reads need none, as the
/// file is replaced whole.
pub fn edit(core: &AppState, workspace: &str, session: &str, edit: &Edit) -> Result<Vec<Task>> {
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
    let mut saved = read(&path)?;
    let title = |t: &str| match t.trim() {
        "" => Err(Error::Other("A task needs a title".into())),
        t => Ok(t.to_owned()),
    };
    let by = |by: &Option<String>| {
        by.as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(Into::into)
    };
    for item in &edit.items {
        let Some(id) = item.id else {
            if let Some(receipt) = &item.receipt
                && !saved.receipts.insert(receipt.clone())
            {
                continue;
            }
            saved.next += 1;
            saved.tasks.push(Task {
                id: saved.next,
                title: title(item.title.as_deref().unwrap_or_default())?,
                done: item.done.unwrap_or_default(),
                by: by(&item.by),
            });
            continue;
        };
        let task = saved
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| Error::Other(format!("No task {id}")))?;
        if let Some(t) = &item.title {
            task.title = title(t)?;
        }
        if let Some(done) = item.done {
            task.done = done;
        }
        if item.by.is_some() {
            task.by = by(&item.by);
        }
    }
    for id in &edit.remove {
        let at = saved.tasks.iter().position(|t| t.id == *id);
        saved
            .tasks
            .remove(at.ok_or_else(|| Error::Other(format!("No task {id}")))?);
    }
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&saved)?)?;
    Ok(saved.tasks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{MAIN, new_mission};

    fn add(title: &str) -> Item {
        Item {
            title: Some(title.into()),
            ..Item::default()
        }
    }

    #[test]
    fn tasks_are_added_ticked_and_removed_with_ids_never_reused() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        let core = &sb.state;
        assert!(list(core, &ws, &set.id).unwrap().is_empty());
        let edited = |e: Edit| edit(core, &ws, &set.id, &e);
        let both = edited(Edit {
            items: vec![add(" Write the parser "), add("Test it")],
            remove: vec![],
        })
        .unwrap();
        assert_eq!(
            both.iter()
                .map(|t| (t.id, t.title.as_str()))
                .collect::<Vec<_>>(),
            [(1, "Write the parser"), (2, "Test it")]
        );
        let ticked = Item {
            id: Some(1),
            done: Some(true),
            by: Some("loop:p1".into()),
            ..Item::default()
        };
        let after = edited(Edit {
            items: vec![ticked, add("Ship it")],
            remove: vec![2],
        })
        .unwrap();
        assert_eq!(after.len(), 2);
        assert!(after[0].done && after[0].by.as_deref() == Some("loop:p1"));
        assert_eq!((after[1].id, after[1].done), (3, false));
        edited(Edit {
            remove: vec![3],
            ..Edit::default()
        })
        .unwrap();
        let next = edited(Edit {
            items: vec![add("Again")],
            ..Edit::default()
        })
        .unwrap();
        assert_eq!(next.last().unwrap().id, 4);
        assert_eq!(list(core, &ws, &set.id).unwrap(), next);
        assert_eq!(all(core, &ws).unwrap()[&set.id], next);

        let blank = Item {
            id: Some(4),
            by: Some("  ".into()),
            ..Item::default()
        };
        let trimmed = Item {
            by: Some(" loop:p1 ".into()),
            ..add("Trim")
        };
        let after = edited(Edit {
            items: vec![blank, trimmed],
            ..Edit::default()
        })
        .unwrap();
        assert_eq!(
            (after[1].by.as_deref(), after[2].by.as_deref()),
            (None, Some("loop:p1"))
        );

        let (_, broken) = new_mission(core, Some(&ws)).unwrap();
        fs::write(file(core, &ws, &broken.id).unwrap(), "{").unwrap();
        let listed = all(core, &ws).unwrap();
        assert!(listed.contains_key(&set.id) && !listed.contains_key(&broken.id));
    }

    #[test]
    fn a_bad_edit_changes_nothing() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        let core = &sb.state;
        let one = Edit {
            items: vec![add("One")],
            ..Edit::default()
        };
        edit(core, &ws, &set.id, &one).unwrap();
        let unknown = Item {
            id: Some(9),
            done: Some(true),
            ..Item::default()
        };
        for bad in [
            Edit {
                items: vec![add("Two"), unknown],
                ..Edit::default()
            },
            Edit {
                items: vec![add("  ")],
                ..Edit::default()
            },
            Edit {
                remove: vec![5],
                ..Edit::default()
            },
        ] {
            assert!(edit(core, &ws, &set.id, &bad).is_err());
        }
        assert_eq!(list(core, &ws, &set.id).unwrap().len(), 1);
        for session in [MAIN, "..", "missing"] {
            assert!(edit(core, &ws, session, &one).is_err(), "{session}");
        }
        assert!(list(core, &ws, MAIN).is_err());
        assert!(edit(core, "../x", &set.id, &one).is_err());
    }
}
