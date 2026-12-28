//! The messages of another machine as they come over the link.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use detached_core::error::Result;
use detached_core::inbox::{ActiveCouncil, Dispatch, Inbox, Saved, Watched};
use gpui::{App, Context, Entity};
use serde::{Deserialize, Serialize};

use super::{Messages, View};
use crate::calls::{ScopeId, invalid};
use crate::remote::changes;
use crate::session::{self, Session};
use crate::workspace::Workspace;

pub(super) fn dispatches(
    all: &HashMap<String, Dispatch>,
    ids: &HashSet<String>,
) -> HashMap<String, Dispatch> {
    all.iter()
        .filter(|(id, d)| ids.contains(*id) || ids.contains(&d.conductor))
        .map(|(id, d)| (id.clone(), d.clone()))
        .collect()
}

pub(super) fn councils(
    all: &HashMap<String, ActiveCouncil>,
    scope: &ScopeId,
    ids: &HashSet<String>,
) -> HashMap<String, ActiveCouncil> {
    all.iter()
        .filter(|(_, c)| {
            c.workspace == scope.workspace || c.askers.iter().any(|id| ids.contains(id))
        })
        .map(|(id, c)| (id.clone(), c.clone()))
        .collect()
}

pub(super) fn watches(
    all: &HashMap<u64, Watched>,
    scope: &ScopeId,
    ids: &HashSet<String>,
    cx: &App,
) -> HashMap<u64, Watched> {
    all.iter()
        .filter(|(_, w)| {
            ids.contains(&w.watcher)
                || w.workspace == scope.workspace
                || Workspace::get(cx).repo_in(scope, &w.repo).is_some()
        })
        .map(|(&id, w)| (id, w.clone()))
        .collect()
}

/// What moved in a `View`: its inboxes and workers one by one, all else at once.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Patch {
    pub(super) rest: Option<View>,
    pub(super) inboxes: BTreeMap<String, Option<Arc<Inbox>>>,
    pub(super) working: BTreeMap<String, Option<session::Snapshot>>,
    /// The new rows of workers of which nothing else moved.
    pub(super) words: BTreeMap<String, session::Transcript>,
}

impl Patch {
    pub(crate) fn is_empty(&self) -> bool {
        self.rest.is_none()
            && self.inboxes.is_empty()
            && self.working.is_empty()
            && self.words.is_empty()
    }
}

impl View {
    pub(crate) fn patch(&self, before: &Self) -> Patch {
        let (new, old) = (&self.saved, &before.saved);
        let rest = self.watches != before.watches
            || self.workers != before.workers
            || new.dispatches != old.dispatches
            || new.councils != old.councils
            || new.watches != old.watches
            || new.groups != old.groups
            || new.wake != old.wake;
        let mut words = BTreeMap::new();
        let mut working = changes(&before.working, &self.working);
        working.retain(|id, now| {
            let both = now.as_ref().zip(before.working.get(id));
            let rows = both.and_then(|(now, old)| now.rows_alone(old));
            rows.map(|rows| words.insert(id.clone(), rows)).is_none()
        });
        Patch {
            rest: rest.then(|| View {
                saved: Saved {
                    dispatches: new.dispatches.clone(),
                    councils: new.councils.clone(),
                    watches: new.watches.clone(),
                    groups: new.groups.clone(),
                    wake: new.wake.clone(),
                    ..Saved::default()
                },
                watches: self.watches.clone(),
                workers: self.workers.clone(),
                ..View::default()
            }),
            inboxes: changes(&old.inboxes, &new.inboxes),
            working,
            words,
        }
    }
}

/// Changes what `scope` mirrors. New words of a worker show in its chat alone, so they wake no list.
fn change(
    scope: &ScopeId,
    cx: &mut App,
    f: impl FnOnce(&mut Messages, &mut Context<Messages>) -> Result<bool>,
) -> Result<()> {
    let told = |m: &Messages, cx: &App| -> Vec<_> {
        let workers = m.mirrored_workers.get(scope).into_iter().flatten();
        workers
            .map(|(_, w)| (w.entity_id(), w.read(cx).summary()))
            .collect()
    };
    Messages::global(cx).update(cx, |m, cx| {
        let before = told(m, cx);
        if f(m, cx)? || told(m, cx) != before {
            cx.notify();
        }
        Ok(())
    })
}

pub(crate) fn project(scope: &ScopeId, mut view: View, cx: &mut App) -> Result<()> {
    change(scope, cx, |m, cx| {
        let working = std::mem::take(&mut view.working);
        let workers = m.mirrored_workers.entry(scope.clone()).or_default();
        workers.retain(|id, _| working.contains_key(id));
        let old = m.mirrors.insert(scope.clone(), view);
        let working = working.into_iter().map(|(id, s)| (id, Some(s)));
        project_workers(workers, scope, working, cx)?;
        Ok(old.as_ref() != m.mirrors.get(scope))
    })
}

pub(crate) fn apply(scope: &ScopeId, patch: Patch, cx: &mut App) -> Result<()> {
    if patch.is_empty() {
        return Ok(());
    }
    change(scope, cx, |m, cx| {
        let moved = patch.rest.is_some() || !patch.inboxes.is_empty();
        let view = m.mirrors.entry(scope.clone()).or_default();
        if let Some(rest) = patch.rest {
            let inboxes = std::mem::take(&mut view.saved.inboxes);
            *view = rest;
            view.saved.inboxes = inboxes;
        }
        for (id, inbox) in patch.inboxes {
            match inbox {
                Some(inbox) => _ = view.saved.inboxes.insert(id, inbox),
                None => _ = view.saved.inboxes.remove(&id),
            }
        }
        let workers = m.mirrored_workers.entry(scope.clone()).or_default();
        project_workers(workers, scope, patch.working, cx)?;
        for (id, rows) in patch.words {
            let worker = workers.get(&id).ok_or_else(invalid)?;
            worker.update(cx, |worker, cx| worker.project_items(rows, cx))?;
        }
        Ok(moved)
    })
}

fn project_workers(
    workers: &mut BTreeMap<String, Entity<Session>>,
    scope: &ScopeId,
    working: impl IntoIterator<Item = (String, Option<session::Snapshot>)>,
    cx: &mut App,
) -> Result<()> {
    for (id, snapshot) in working {
        match snapshot {
            Some(snapshot) => {
                let worker = snapshot.project(scope, workers.get(&id), cx)?;
                workers.insert(id, worker);
            }
            None => _ = workers.remove(&id),
        }
    }
    Ok(())
}
