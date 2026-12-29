//! What the menu and the pages read.

use std::collections::HashSet;

use detached_core::sessions::{MAIN, MemberState, Workset};
use gpui_kit::App;
use kernel::repo::Repo;
use kernel::session::Session;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::State;
use kit::fmt::capitalize;

use crate::chat::{self, SessionChat};
use crate::repos::status::{CheckoutStatus, listing_note, not_committed, unfinished};
use crate::sessions::{self, MissionState, mission_state};

pub struct SessionRowMeta {
    pub signal: Tone,
    /// What its agents are at.
    pub work: Option<String>,
    /// What the first of them asks, what is wrong, what goes on now or was said last.
    pub now: Option<String>,
    pub repositories: String,
}

impl SessionRowMeta {
    pub(super) fn state(&self) -> State {
        match self.signal {
            Tone::Waits | Tone::Bad => State::Waiting,
            Tone::Runs => State::Running,
            Tone::Good => State::Ready,
            _ => State::Quiet,
        }
    }

    pub(super) fn lines(&self, tasks: Option<(usize, usize)>) -> (String, String) {
        let left = tasks
            .filter(|(done, total)| done < total)
            .map(|(done, total)| format!("{done} of {total}"));
        let under = [self.work.clone(), left, self.now.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let under = if under.is_empty() {
            self.repositories.clone()
        } else {
            under
        };
        let about = tasks
            .map(|(done, total)| format!("{done} of {total} tasks done"))
            .into_iter()
            .chain(self.work.clone())
            .chain(self.now.clone())
            .chain([self.repositories.clone()])
            .collect::<Vec<_>>()
            .join("\n");
        (under, about)
    }
}

pub(crate) fn session_signal(cx: &App, set: Option<&Workset>) -> SessionRowMeta {
    let id = set.map_or(MAIN, |s| &s.id);
    session_meta(cx, set, mission_state(set, id, cx))
}

pub(super) fn main_extra(chats: &[SessionChat], cx: &App) -> Option<SessionRowMeta> {
    let at = sessions::main_extra_state(chats, cx);
    (at != MissionState::Quiet).then(|| session_meta(cx, None, at))
}

fn session_meta(cx: &App, set: Option<&Workset>, at: MissionState) -> SessionRowMeta {
    let w = Workspace::get(cx);
    let id = set.map_or(MAIN, |s| &s.id);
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
            problem.get_or_insert("Making the worktree".into());
        } else if state != MemberState::Ready {
            problem.get_or_insert(state.label().into());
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
                    problem.get_or_insert(capitalize(unfinished(op)));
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
    let trouble: Option<String> = match gone {
        true => Some(MemberState::Removed.label().into()),
        false => problem,
    };
    let state = if let Some(trouble) = trouble.clone() {
        trouble
    } else if total == 0 {
        String::new()
    } else if checked > 0 && checked < total {
        match failed {
            true => format!("{checked}/{total} checked · Unavailable"),
            false => format!("{checked}/{total} checked"),
        }
    } else if !w.scope().is_connected() {
        "Offline".into()
    } else if failed {
        "Status unavailable".into()
    } else if checked < total {
        "Reading…".into()
    } else if changed > 0 {
        not_committed(changed)
    } else if at == MissionState::Ready {
        "Ready for review".into()
    } else {
        "clean".into()
    };
    let chats: Vec<_> = (kernel::chat::all(w.scope().id(), cx))
        .map(|chat| chat.read(cx))
        .filter(|chat| chat.owned_by(&w.scope().id().workspace, id))
        .collect();
    SessionRowMeta {
        signal: at.signal(),
        work: at.words(),
        now: waiting_summary(id, cx)
            .or(trouble)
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
    let at = sessions::chat_state(live, &chat.key(cx), cx);
    let work = match &at {
        MissionState::Waiting(s) if s == "1 ask" => Some("Asks you".into()),
        MissionState::Working(s) if s == "1 agent" => Some("Working".into()),
        _ => at.words(),
    };
    let ask = live.and_then(|chat| {
        let ws = Workspace::get(cx).id()?;
        crate::waiting::asks_in(ws, MAIN, cx)
            .find(|entry| crate::waiting::entry_chat(entry, cx).as_ref() == Some(chat))
    });
    SessionRowMeta {
        signal: at.signal(),
        work,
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

    #[gpui_kit::test]
    fn checkout_trouble_does_not_mark_mission_waiting(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let (ws, repos) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
        let tree = sb.path("retry");
        let checkout = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "retry", &checkout]);
        let set = detached_core::sessions::adopt(
            &sb.state,
            &ws,
            "Retry",
            std::slice::from_ref(&checkout),
        )
        .unwrap();
        cx.update(|cx| {
            kernel::init(Arc::new(sb.state), cx);
            let scope = Scope::remote("host".into(), ws, std::future::pending);
            let w = Workspace::global(cx);
            let mut listed = repos;
            let mut work = detached_core::types::RepoInfo::at(&checkout);
            work.name = "api".into();
            work.worktree_of = Some(repo.display().to_string());
            listed.push(work);
            w.update(cx, |w, cx| {
                w.open_scope(scope.clone(), cx);
                w.project(
                    scope.clone(),
                    listed,
                    Default::default(),
                    vec![set.clone()],
                    cx,
                );
                w.project_status(scope.id(), &checkout, Err("Cannot read index".into()), cx);
            });
            let unavailable = session_signal(cx, Some(&set));
            assert_eq!(unavailable.state(), State::Quiet);
            assert!(unavailable.repositories.contains("Status unavailable"));

            let mut broken = set.clone();
            broken.members[0].state = MemberState::InstallFailed;
            let install = session_signal(cx, Some(&broken));
            assert_eq!(install.state(), State::Quiet);
            assert_eq!(install.now.as_deref(), Some("Install incomplete"));

            broken.members[0].state = MemberState::Removed;
            let removed = session_signal(cx, Some(&broken));
            assert_eq!(removed.state(), State::Quiet);
            assert_eq!(removed.now.as_deref(), Some("Worktree removed"));
        });
    }
}
