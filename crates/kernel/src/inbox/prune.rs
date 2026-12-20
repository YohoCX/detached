use std::collections::{BTreeMap, HashSet};

use detached_core::chat_index::{self, Entry};
use detached_core::error::Result;
use detached_core::inbox::{Group, Saved};
use detached_core::sessions;
use detached_core::state::AppState;
use gpui::{App, Entity, Task};

use crate::blocking;
use crate::resource::{self, Interest, On, Policy, Resource};
use crate::session;

use super::store::{GlobalMessages, write};
use super::{Messages, fresh_name, leave};

const SESSION_GROUP_PREFIX: &str = "session:";

pub(super) fn workset_group(cx: &App, conductor: &str) -> Option<String> {
    session::all(cx).find_map(|s| {
        let s = s.read(cx);
        if s.id.as_deref() != Some(conductor) {
            return None;
        }
        let (ws, sid) = s.who.workset.as_ref()?;
        (sid.as_str() != sessions::MAIN).then(|| format!("{SESSION_GROUP_PREFIX}{ws}:{sid}"))
    })
}

pub(super) fn group_worker(
    saved: &mut Saved,
    conductor: String,
    worker: String,
    wake: bool,
    session_group: Option<String>,
) {
    leave(saved, &worker);
    // The conductor waits for the report, so the report wakes it.
    if wake {
        saved.wake.insert(conductor.clone());
    }
    if let Some(g) = saved
        .groups
        .iter_mut()
        .find(|g| g.members.contains(&conductor))
    {
        g.members.push(worker);
    } else if let Some(name) = session_group {
        match saved.groups.iter_mut().find(|g| g.name == name) {
            Some(g) => {
                g.members.push(conductor);
                g.members.push(worker);
            }
            None => saved.groups.push(Group {
                name,
                members: vec![conductor, worker],
            }),
        }
    } else {
        let name = fresh_name(saved);
        saved.groups.push(Group {
            name,
            members: vec![conductor, worker],
        });
    }
}

fn parse_session_group(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix(SESSION_GROUP_PREFIX)?.split_once(':')
}

fn workset_gone(core: &AppState, ws: &str, session: &str) -> bool {
    session != sessions::MAIN
        && !sessions::get(core, ws, session).is_ok_and(|set| set.archived.is_none())
}

fn member_gone(core: &AppState, index: &BTreeMap<String, Entry>, id: &str) -> bool {
    let Some(entry) = index.get(id) else {
        return false;
    };
    entry.archived
        || !entry.deleted_by.is_empty()
        || entry
            .home
            .as_ref()
            .is_some_and(|h| workset_gone(core, &h.workspace, &h.session))
}

fn finished_workers(saved: &Saved) -> HashSet<String> {
    let mut done = HashSet::new();
    for (owner, inbox) in &saved.inboxes {
        for m in &inbox.messages {
            if m.report
                && m.from != *owner
                && m.id.strip_prefix("report:") == Some(m.from.as_str())
                && !saved.dispatches.contains_key(&m.from)
            {
                done.insert(m.from.clone());
            }
        }
    }
    done
}

/// Drops finished workers, archived/deleted members, archived session groups, and empty groups.
pub(super) fn saved(core: &AppState, saved: &mut Saved) -> bool {
    if saved.groups.is_empty() {
        return false;
    }
    let (dead_groups, mut dead_members) = find_dead(core, &saved.groups);
    dead_members.extend(finished_workers(saved));
    apply_dead(saved, &dead_groups, &dead_members)
}

fn find_dead(core: &AppState, groups: &[Group]) -> (HashSet<String>, HashSet<String>) {
    let index = chat_index::index(core);
    let mut dead_groups = HashSet::new();
    let mut dead_members = HashSet::new();
    for g in groups {
        if let Some((ws, sid)) = parse_session_group(&g.name)
            && workset_gone(core, ws, sid)
        {
            dead_groups.insert(g.name.clone());
            continue;
        }
        for id in &g.members {
            if member_gone(core, &index, id) {
                dead_members.insert(id.clone());
            }
        }
    }
    (dead_groups, dead_members)
}

fn apply_dead(
    saved: &mut Saved,
    dead_groups: &HashSet<String>,
    dead_members: &HashSet<String>,
) -> bool {
    let mut changed = false;
    saved.groups.retain_mut(|g| {
        if dead_groups.contains(&g.name) {
            changed = true;
            return false;
        }
        let before = g.members.len();
        g.members.retain(|id| !dead_members.contains(id));
        changed |= g.members.len() != before;
        let keep = !g.members.is_empty();
        changed |= !keep;
        keep
    });
    changed
}

fn prune_live(cx: &App) -> Task<Result<()>> {
    let Some(global) = cx.try_global::<GlobalMessages>() else {
        return Task::ready(Ok(()));
    };
    let m = global.entity.read(cx);
    if !m.loaded || m.local.saved.groups.is_empty() {
        return Task::ready(Ok(()));
    }
    let groups = m.local.saved.groups.clone();
    let has_empty = groups.iter().any(|g| g.members.is_empty());
    let core = crate::core(cx).clone();
    let scan = blocking::run(cx, move || find_dead(&core, &groups));
    crate::spawn_or(
        cx,
        || Ok(()),
        async move |cx| {
            let (dead_groups, dead_members) = scan.await;
            if !has_empty && dead_groups.is_empty() && dead_members.is_empty() {
                return Ok(());
            }
            cx.update(|cx| {
                write(
                    cx,
                    move |saved| Ok(apply_dead(saved, &dead_groups, &dead_members)),
                    None,
                )
            })
            .await
        },
    )
}

pub(super) fn attach(cx: &mut App, m: &Entity<Messages>) {
    let r = resource::get(cx, "inbox:prune".into(), || {
        Resource::from_task(
            Policy {
                fresh_for: None,
                poll: None,
            },
            prune_live,
        )
        .on(On::ChatHistory)
    });
    let interest = Interest::new(r, cx);
    m.update(cx, |m, _| m.prune = Some(interest));
}
