//! What the menu and the pages read.

use std::collections::HashSet;

use detached_core::sessions::{MAIN, MAIN_NAME, MemberState, Workset};
use gpui_kit::App;
use kernel::repo::Repo;
use kernel::session::Session;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::fmt::capitalize;

use crate::chat::{self, SessionChat};
use crate::repos::status::{CheckoutStatus, listing_note, not_committed, unfinished};
use crate::sessions::{self, MissionState, mission_state};

pub(crate) fn workspace_repos(cx: &App) -> Vec<(String, String, String, String)> {
    let w = Workspace::get(cx);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for set in w.sessions().iter().filter(|s| s.visible()) {
        for m in set.members.iter().filter(|m| m.state.usable()) {
            if seen.insert(m.path.clone()) {
                let name = w.name_of(&m.repo).to_owned();
                out.push((m.path.clone(), name, set.name.clone(), set.id.clone()));
            }
        }
    }
    for r in w.repos().iter().filter(|r| r.worktree_of.is_none()) {
        if seen.insert(r.path.clone()) {
            out.push((
                r.path.clone(),
                r.name.clone(),
                MAIN_NAME.into(),
                MAIN.into(),
            ));
        }
    }
    out
}

pub struct SessionRowMeta {
    pub signal: Tone,
    /// What its agents are at.
    pub work: Option<String>,
    /// What the first of them asks, what is wrong, what goes on now or was said last.
    pub now: Option<String>,
    pub repositories: String,
}

pub(crate) fn session_signal(cx: &App, set: Option<&Workset>) -> SessionRowMeta {
    let w = Workspace::get(cx);
    let id = set.map_or(MAIN, |s| &s.id);
    let at = mission_state(set, id, cx);
    let main = if set.is_none() { w.repos() } else { &[] };
    let main = main
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .map(|r| (r.path.as_str(), MemberState::Ready, false));
    let members = set
        .into_iter()
        .flat_map(|s| s.members.iter().map(|m| (m.path.as_str(), m.state, m.busy)));
    let mut seen = HashSet::new();
    let (mut checked, mut changed) = (0, 0);
    let (mut problem, mut failed) = (None, false);
    for (path, state, busy) in main.chain(members) {
        if busy {
            problem.get_or_insert(("Making the worktree".into(), Tone::Runs));
        } else if state != MemberState::Ready {
            problem.get_or_insert((state.label().into(), Tone::Bad));
        }
        let key = Repo::get(cx, path).map_or(path, |r| r.path.as_str());
        if !seen.insert(key) || !state.usable() {
            continue;
        }
        match CheckoutStatus::read(path, cx) {
            CheckoutStatus::Checked(s) => {
                checked += 1;
                changed += s.changes.len();
                if let (Some(op), Some(_)) = (&s.in_progress, set) {
                    problem.get_or_insert((capitalize(unfinished(op)), Tone::Waits));
                }
            }
            CheckoutStatus::Failed => failed = true,
            _ => {}
        }
    }
    let total = seen.len();
    let listing = (total == 0).then(|| listing_note(cx)).flatten();
    let repo_label = match total {
        0 => listing.unwrap_or("No repos").into(),
        n => kit::fmt::count(n, "repo", "repos"),
    };
    let gone = set.is_some_and(Workset::worktrees_gone);
    let place = match set.and_then(|s| sessions::shared_branch(s).filter(|b| *b != s.name)) {
        Some(branch) => format!("{branch} · {repo_label}"),
        None => repo_label,
    };
    let trouble = match gone {
        true => Some((MemberState::Removed.label().into(), Tone::Waits)),
        false => problem,
    };
    let (state, repo_signal) = if let Some(trouble) = trouble.clone() {
        trouble
    } else if total == 0 {
        (String::new(), Tone::Dim)
    } else if checked > 0 && checked < total {
        match failed {
            true => (
                format!("{checked}/{total} checked · Unavailable"),
                Tone::Bad,
            ),
            false => (format!("{checked}/{total} checked"), Tone::Dim),
        }
    } else if !w.scope().is_connected() {
        ("Offline".into(), Tone::Dim)
    } else if failed {
        ("Status unavailable".into(), Tone::Bad)
    } else if checked < total {
        ("Reading…".into(), Tone::Dim)
    } else if changed > 0 {
        (not_committed(changed), Tone::Dim)
    } else if at == MissionState::Ready {
        ("Ready for review".into(), Tone::Good)
    } else {
        ("clean".into(), Tone::Dim)
    };
    let signal = if trouble.is_some() || at == MissionState::Quiet {
        repo_signal
    } else {
        at.signal()
    };
    let chats: Vec<_> = (kernel::chat::all(w.scope().id(), cx))
        .map(|chat| chat.read(cx))
        .filter(|chat| chat.owned_by(&w.scope().id().workspace, id))
        .collect();
    SessionRowMeta {
        // A broken checkout is said over what its agents are at.
        signal,
        work: at.words(),
        now: waiting_summary(id, cx)
            .or(trouble.map(|(words, _)| words))
            .or_else(|| doing(id, &chats, cx))
            .or_else(|| said(chats.into_iter(), cx))
            .or_else(|| kernel::chat::said(w.scope().id(), id, cx)),
        repositories: [place, state]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

/// The same for a chat without a mission.
pub(super) fn chat_signal(chat: &SessionChat, cx: &App) -> SessionRowMeta {
    let live = chat.tab.chat.as_ref();
    let (signal, work) = match live.map(|c| c.read(cx).state(cx)) {
        Some(chat::State::Waiting) => (Tone::Waits, Some("Asks you")),
        Some(chat::State::Failed) => (Tone::Bad, Some("Chat failed")),
        Some(chat::State::Working) => (Tone::Runs, Some("Working")),
        _ => (Tone::Dim, None),
    };
    let ask = live.and_then(|chat| {
        let ws = Workspace::get(cx).id()?;
        crate::waiting::asks_in(ws, MAIN, cx)
            .find(|entry| crate::waiting::entry_chat(entry, cx).as_ref() == Some(chat))
    });
    SessionRowMeta {
        signal,
        work: work.map(Into::into),
        now: ask
            .and_then(|entry| chat::entry_summary(entry, cx))
            .or_else(|| chat::doing_now(live?.read(cx).current()?.read(cx)))
            .or_else(|| said(live.map(|chat| chat.read(cx)).into_iter(), cx)),
        repositories: chat.tab.place.clone(),
    }
}

/// What the first waiting ask in `session_id` asks, in plain words.
fn waiting_summary(session_id: &str, cx: &App) -> Option<String> {
    let ws = Workspace::get(cx).id()?;
    crate::waiting::asks_in(ws, session_id, cx).find_map(|entry| chat::entry_summary(entry, cx))
}

/// What the agent of a mission that began its turn last does this moment, a chat's or a worker.
fn doing(id: &str, chats: &[&chat::Chat], cx: &App) -> Option<String> {
    let scope = Workspace::get(cx).scope().id();
    let mine = |s: &&Session| (s.who.workset.as_ref()).is_some_and(|(_, session)| session == id);
    let workers = kernel::inbox::workers(scope, cx).map(|s| s.read(cx));
    let workers = workers.filter(|s| s.workspace() == scope).filter(mine);
    let chats = chats
        .iter()
        .filter_map(|chat| Some(chat.current()?.read(cx)));
    let acts = chats
        .chain(workers)
        .filter_map(|s| Some((s.turn_began_ms(), chat::doing_now(s)?)));
    acts.max_by_key(|(began, _)| *began).map(|(_, act)| act)
}

/// The last words of the chat that spoke last, or what it is about.
fn said<'a>(chats: impl Iterator<Item = &'a chat::Chat>, cx: &'a App) -> Option<String> {
    chat::last_words(chats.max_by_key(|chat| chat_touched(chat, cx))?, cx)
}

/// When anything last happened in a session's chats, in milliseconds.
pub(super) fn touched(id: &str, cx: &App) -> Option<i64> {
    let scope = Workspace::get(cx).scope().id();
    let chats = kernel::chat::all(scope, cx).map(|c| c.read(cx));
    chats
        .filter(|c| c.owned_by(&scope.workspace, id))
        .filter_map(|c| chat_touched(c, cx))
        .max()
}

pub(super) fn chat_touched(chat: &chat::Chat, cx: &App) -> Option<i64> {
    let session = chat.current()?.read(cx);
    let done = session.last_run().map(|run| run.finished_at_ms);
    session.turn_began_ms().or(done)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::{api, git::testutil::Sandbox};
    use gpui_kit::TestAppContext;
    use kernel::calls::Scope;

    use super::*;

    #[gpui_kit::test]
    fn main_row_waits_for_every_checkout_before_reporting_clean(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let sb = Sandbox::new();
        for repo in ["repos/a", "repos/b"] {
            sb.git(sb.dir.path(), &["init", "-q", repo]);
        }
        let (id, repos) =
            api::add_folder_in(&sb.state, None, sb.path("repos").display().to_string()).unwrap();
        let a = repos[0].path.clone();
        let b = repos[1].path.clone();
        let clean = api::repo_status(&sb.state, &a).unwrap();
        std::fs::write(std::path::Path::new(&a).join("draft"), "work").unwrap();
        let dirty = api::repo_status(&sb.state, &a).unwrap();
        cx.update(|cx| {
            kernel::init(Arc::new(sb.state), cx);
            let scope = Scope::remote("host".into(), id, std::future::pending);
            let ws = Workspace::global(cx);
            let listing = |repos, cx: &mut App| {
                ws.update(cx, |w, cx| {
                    w.project(scope.clone(), repos, Default::default(), vec![], cx);
                })
            };
            let status = |path: &str, result, cx: &mut App| {
                ws.update(cx, |w, cx| {
                    w.project_status(scope.id(), path, result, cx);
                })
            };
            let row = |cx: &App, says: &str| {
                assert_eq!(session_signal(cx, None).repositories, says);
            };
            ws.update(cx, |w, cx| w.open_scope(scope.clone(), cx));
            row(cx, "Loading repositories…");
            listing(vec![], cx);
            row(cx, "No repos");
            listing(repos, cx);
            row(cx, "2 repos · Reading…");
            status(&a, Ok(dirty), cx);
            row(cx, "2 repos · 1/2 checked");
            status(&b, Err("Cannot read index".into()), cx);
            row(cx, "2 repos · 1/2 checked · Unavailable");
            status(&a, Err("Cannot read index".into()), cx);
            row(cx, "2 repos · Status unavailable");
            status(&a, Ok(clean.clone()), cx);
            row(cx, "2 repos · 1/2 checked · Unavailable");
            status(&b, Ok(clean), cx);
            row(cx, "2 repos · clean");
        });
    }
}
