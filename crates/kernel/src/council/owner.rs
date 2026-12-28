//! Whose Councils and Fixes these are.

use detached_core::sessions::{MAIN, MAIN_NAME};
use gpui::{App, Entity, EntityId};

use super::{fixes, live};
use crate::calls::ScopeId;
use crate::session::Session;
use crate::workspace::Workspace;

pub fn session_name_in(scope: &ScopeId, id: &str, cx: &App) -> String {
    if id == MAIN {
        return MAIN_NAME.into();
    }
    Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .find(|s| s.id == id)
        .map_or_else(|| "Mission".into(), |s| s.name.clone())
}

fn repo_session_in(scope: &ScopeId, repo: &str, cx: &App) -> (String, String) {
    let w = Workspace::get(cx);
    for set in w.sessions_in(scope).iter().filter(|s| s.visible()) {
        if set.members.iter().any(|m| m.path == repo) {
            return (set.id.clone(), set.name.clone());
        }
    }
    (MAIN.into(), MAIN_NAME.into())
}

fn chat_owner_of(scope: &ScopeId, asker: &str, cx: &App) -> Option<String> {
    for c in crate::chat::all(scope, cx) {
        let chat = c.read(cx);
        let matches = chat.shows(asker, cx)
            || chat
                .sessions
                .iter()
                .any(|s| s.read(cx).id.as_deref() == Some(asker));
        if matches {
            return Some(chat.owner().map_or(MAIN, |(_, id)| id).to_owned());
        }
    }
    None
}

fn asker_mission(scope: &ScopeId, asker: &str, cx: &App) -> Option<String> {
    if let Some(id) = chat_owner_of(scope, asker, cx) {
        return Some(id);
    }
    for s in crate::inbox::workers(scope, cx) {
        let s = s.read(cx);
        if s.id.as_deref() == Some(asker) {
            return Some(s.who.workset.as_ref().map_or(MAIN, |(_, id)| id).to_owned());
        }
    }
    if let Some(m) = crate::inbox::Messages::in_scope(scope, cx)
        && let Some(d) = m.saved.dispatches.get(asker)
    {
        return chat_owner_of(scope, &d.conductor, cx);
    }
    None
}

/// The mission that owns a Council: its asking agent's mission first, else its recorded session,
/// and only without one the mission that has its repository.
pub fn council_mission(scope: &ScopeId, c: &live::Council, cx: &App) -> (String, String) {
    let mut askers = c.askers.iter().chain(&c.state.askers);
    if let Some(id) = askers
        .find_map(|a| asker_mission(scope, a, cx))
        .or_else(|| c.start.session.clone())
        .or_else(|| c.state.started.as_ref().and_then(|s| s.session.clone()))
    {
        let name = session_name_in(scope, &id, cx);
        return (id, name);
    }
    repo_session_in(scope, &c.repo, cx)
}

/// The mission that owns a Fix: its Council's mission first, else the mission that has its repo.
pub fn fix_mission(scope: &ScopeId, f: &fixes::Fix, cx: &App) -> (String, String) {
    round_mission(scope, &f.repo, &f.task, &f.run, cx)
        .unwrap_or_else(|| repo_session_in(scope, &f.repo, cx))
}

/// The mission that started a round, live or read from its record.
pub(crate) fn round_mission(
    scope: &ScopeId,
    repo: &str,
    task: &str,
    run: &str,
    cx: &App,
) -> Option<(String, String)> {
    if let Some(council) = live::find_in(scope, cx, repo, task, run) {
        return Some(council_mission(scope, council.read(cx), cx));
    }
    let rounds = super::loaded_rounds_in(cx, scope, repo).or_else(|| {
        scope
            .is_local()
            .then(|| crate::waiting::Waiting::get(cx).rounds(repo, cx))
            .flatten()
    })?;
    let state = rounds.records.get(&(task.to_owned(), run.to_owned()))?;
    let mut askers = state.askers.iter();
    let id = askers
        .find_map(|a| asker_mission(scope, a, cx))
        .or_else(|| state.started.as_ref().and_then(|s| s.session.clone()))?;
    let name = session_name_in(scope, &id, cx);
    Some((id, name))
}

/// The mission whose Council or Fix the session `id` works for.
pub fn run_mission(id: EntityId, cx: &App) -> Option<(String, String)> {
    let is = |s: &Entity<Session>| s.entity_id() == id;
    let council = live::everywhere(cx)
        .map(|c| c.read(cx))
        .find(|c| c.live.iter().any(|p| p.session.as_ref().is_some_and(is)))
        .map(|c| (c.scope(), council_mission(c.scope(), c, cx)));
    let fix = || {
        let mut all = fixes::everywhere(cx).map(|f| f.read(cx));
        let fix = all.find(|f| f.session.as_ref().is_some_and(is))?;
        Some((&fix.scope, fix_mission(&fix.scope, fix, cx)))
    };
    let (scope, (session, _)) = council.or_else(fix)?;
    Some((scope.workspace.clone(), session))
}

/// The workspace and mission that own a local waiting Council entry, when recorded.
pub fn council_owner(repo: &str, task: &str, round: &str, cx: &App) -> Option<(String, String)> {
    let w = Workspace::get(cx);
    let places = crate::waiting::Waiting::get(cx).places(repo);
    let mut workspaces: Vec<&str> = places.iter().map(|(ws, _)| ws.as_str()).collect();
    workspaces.sort_unstable();
    workspaces.dedup();
    let mut fallback = None;
    for ws in workspaces {
        let scope = ScopeId::local(ws.into());
        let Some((id, _)) = round_mission(&scope, repo, task, round, cx) else {
            continue;
        };
        if id != MAIN && w.sessions_in(&scope).iter().any(|s| s.id == id) {
            return Some((ws.into(), id));
        }
        if fallback.is_none() || w.id() == Some(ws) {
            fallback = Some((ws.into(), id));
        }
    }
    fallback
}
