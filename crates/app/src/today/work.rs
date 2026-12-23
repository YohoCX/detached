//! What agents do now, by mission.

use std::collections::HashSet;
use std::time::Duration;

use detached_core::sessions::acceptance::Merge;
use detached_core::sessions::{MAIN, MemberState, Workset};
use gpui_kit::{App, Entity, IntoElement, SharedString, Window};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::session::plan_loop::StepState;
use kernel::session::{Item, Session, State as RunState};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{State, mark};
use kit::patterns::{ListRow, list_row, section};

use crate::sessions::{self, attention};
use crate::{chat, dock, util, waiting};

pub(crate) fn has_commits_ahead(set: &Workset, cx: &App) -> bool {
    set.members
        .iter()
        .any(|m| m.state.usable() && kernel::workset::has_commits_ahead(cx, m))
}

/// All of it is in the main branches of this machine, which the remote's may not have yet.
fn landed(set: &Workset, cx: &App) -> bool {
    let rows = kernel::workset::acceptance::loaded_preview(cx, set);
    rows.is_some_and(|rows| {
        rows.iter()
            .all(|row| matches!(row.merge, Ok(Merge::AlreadyMerged | Merge::NoCommits)))
    })
}

/// Its work is committed and nothing of it runs, waits or is broken.
pub(crate) fn is_ready(set: &Workset, cx: &App) -> bool {
    let calm = |m: &detached_core::sessions::Member| {
        let status = Repo::get(cx, &m.path).and_then(Repo::status);
        m.state == MemberState::Ready
            && status.is_none_or(|s| s.in_progress.is_none() && s.changes.is_empty())
    };
    set.visible()
        && !set.worktrees_gone()
        && set.members.iter().all(calm)
        && has_commits_ahead(set, cx)
        && !landed(set, cx)
        && session_work(&set.id, cx).is_none()
}

#[derive(Clone)]
enum TurnTarget {
    Chat(Entity<chat::Chat>),
    Worker(Entity<Session>),
    Council {
        repo: String,
        task: String,
        round: String,
    },
    Fix {
        repo: String,
        task: String,
        round: String,
        finding: String,
    },
}

impl TurnTarget {
    fn open(&self, window: &mut Window, cx: &mut App) {
        match self {
            TurnTarget::Chat(chat) => chat::show_chat(chat, cx),
            TurnTarget::Worker(session) => chat::foreground_worker(session.clone(), cx),
            TurnTarget::Council { repo, task, round } => {
                crate::window::enter_session(window, cx);
                dock::open_doc(
                    Doc::Council {
                        repo: repo.clone(),
                        task: task.clone(),
                        round: round.clone(),
                    },
                    true,
                    window,
                    cx,
                );
            }
            TurnTarget::Fix {
                repo,
                task,
                round,
                finding,
            } => {
                crate::window::enter_session(window, cx);
                crate::council::show_finding(repo, task, round, Some(finding), cx);
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct LiveTurn {
    /// The id of its mission.
    mission: String,
    /// The name of its mission.
    place: String,
    detail: String,
    elapsed: Option<String>,
    waiting: bool,
    target: TurnTarget,
}

/// The name of the session a chat belongs to, else its place.
pub(super) fn chat_session(c: &chat::Chat, cx: &App) -> String {
    c.owner()
        .and_then(|(_, id)| session_name(Workspace::get(cx), id))
        .unwrap_or_else(|| chat::label(&c.repo, cx))
}

pub(super) fn live_turns(cx: &App) -> Vec<LiveTurn> {
    let w = Workspace::get(cx);
    let mut out = Vec::new();
    let mut chats = HashSet::new();

    for (repo, _, chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        let Some(sess_entity) = c.current() else {
            continue;
        };
        let s = sess_entity.read(cx);
        if !s.is_working() {
            continue;
        }
        chats.insert(s.entry_id());
        let detail = active_detail(s).unwrap_or_else(|| chat::label(&repo, cx));
        let elapsed = turn_elapsed(s, cx);
        let place = chat_session(c, cx);
        out.push(LiveTurn {
            mission: c.owner().map_or(MAIN, |(_, id)| id).into(),
            place,
            detail,
            elapsed,
            waiting: s.is_waiting(),
            target: TurnTarget::Chat(chat_entity),
        });
    }

    for worker in kernel::inbox::workers(w.scope().id(), cx) {
        let s = worker.read(cx);
        if !s.is_working() || chats.contains(s.entry_id()) || s.workspace() != w.scope().id() {
            continue;
        }
        let place = (s.who.workset.as_ref())
            .and_then(|(_, sid)| session_name(w, sid))
            .unwrap_or_else(|| chat::label(&s.spec.repo, cx));
        out.push(LiveTurn {
            mission: (s.who.workset.as_ref()).map_or(MAIN, |(_, id)| id).into(),
            place,
            detail: active_detail(s).unwrap_or_else(|| chat::label(&s.spec.repo, cx)),
            elapsed: turn_elapsed(s, cx),
            waiting: s.is_waiting(),
            target: TurnTarget::Worker(worker),
        });
    }

    for council in live::all(cx) {
        let c = council.read(cx);
        if !matches!(c.phase, live::Phase::Preparing | live::Phase::Running) {
            continue;
        }
        let (mission, place) = repo_session(w, &c.repo);
        for m in c.live.iter().filter(|m| m.status == live::Status::Running) {
            let Some((entry, _)) = m.activity(cx) else {
                continue;
            };
            let session = m.session.as_ref().map(|s| s.read(cx));
            let detail = session.and_then(active_detail).unwrap_or_else(|| c.title());
            let elapsed = session.and_then(|s| turn_elapsed(s, cx));
            let waiting = session.map_or_else(
                || {
                    Waiting::get(cx).entries().any(|e| {
                        matches!(&e.kind, Kind::Ask { session, .. }
                        if session.upgrade().is_some_and(|s| {
                            let s = s.read(cx);
                            s.workspace() == c.scope() && s.entry_id() == entry
                        }))
                    })
                },
                Session::is_waiting,
            );
            out.push(LiveTurn {
                mission: mission.clone(),
                place: place.clone(),
                detail,
                elapsed,
                waiting,
                target: TurnTarget::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    round: c.run.clone(),
                },
            });
        }
    }

    for fix in fixes::all(cx) {
        let f = fix.read(cx);
        if !matches!(f.phase, fixes::Phase::Making | fixes::Phase::Working) {
            continue;
        }
        let Some(sess_entity) = f.session.clone() else {
            continue;
        };
        let s = sess_entity.read(cx);
        if s.state != RunState::Running || s.workspace() != w.scope().id() {
            continue;
        }
        let (mission, place) = repo_session(w, &f.repo);
        let detail = active_detail(s).unwrap_or_else(|| f.task.clone());
        let elapsed = turn_elapsed(s, cx);
        out.push(LiveTurn {
            mission,
            place,
            detail,
            elapsed,
            waiting: s.is_waiting(),
            target: TurnTarget::Fix {
                repo: f.repo.clone(),
                task: f.task.clone(),
                round: f.run.clone(),
                finding: f.finding.clone(),
            },
        });
    }

    out
}

fn active_detail(s: &Session) -> Option<String> {
    s.items.iter().rev().find_map(|item| match item {
        Item::Tool(tool) => {
            let summary = chat::tool_summary_in(tool, Some(&s.spec.repo), Some(64));
            (!summary.is_empty()).then_some(summary)
        }
        Item::User(u) => {
            let line = u.lines().next()?.trim();
            (!line.is_empty()).then(|| util::clip(line, 64))
        }
        _ => None,
    })
}

fn turn_elapsed(s: &Session, cx: &App) -> Option<String> {
    let began = s.turn_at()?;
    Some(format_duration(
        cx.background_executor()
            .now()
            .saturating_duration_since(began),
    ))
}

pub(crate) fn session_work(id: &str, cx: &App) -> Option<(Tone, String)> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let (mut asks, mut fixes, mut findings) = (0usize, 0usize, 0usize);
    for entry in session_waiting(w.id(), id, cx) {
        match entry.kind {
            Kind::Ask { .. } => asks += 1,
            Kind::Fix { .. } => fixes += 1,
            Kind::Council { count, .. } => findings += count,
        }
    }
    if asks > 0 {
        return Some((Tone::Waits, kit::fmt::count(asks, "ask", "asks")));
    }
    if fixes > 0 {
        return Some((
            Tone::Waits,
            format!("{} ready", kit::fmt::count(fixes, "fix", "fixes")),
        ));
    }
    if findings > 0 {
        return Some((
            Tone::Waits,
            format!(
                "Council: {}",
                kit::fmt::count(findings, "finding", "findings")
            ),
        ));
    }
    let plans = kernel::session::plan_loop::plans(scope, cx).filter(|p| p.workset == id);
    let mut working = false;
    for plan in plans {
        use kernel::session::plan_loop::StepState;
        match plan.state {
            StepState::Paused(_) => return Some((Tone::Waits, "Plan paused".into())),
            StepState::Sleeping(_) => return Some((Tone::Waits, "Waiting for quota".into())),
            StepState::Settled(_) => {}
            _ => working = true,
        }
    }
    for c in kernel::chat::all(scope, cx)
        .map(|c| c.read(cx))
        .filter(|c| c.owned_by(&scope.workspace, id))
    {
        match c.state(cx) {
            chat::State::Failed => return Some((Tone::Bad, "Chat failed".into())),
            chat::State::Working => working = true,
            _ => {}
        }
    }
    (working
        || kernel::inbox::workers(scope, cx).any(|s| {
            let s = s.read(cx);
            s.workspace() == scope
                && s.who
                    .workset
                    .as_ref()
                    .is_some_and(|(_, session)| session == id)
                && s.busy()
        }))
    .then(|| (Tone::Runs, "Working".into()))
}

fn session_waiting<'a>(
    workspace: Option<&'a str>,
    session: &'a str,
    cx: &'a App,
) -> impl Iterator<Item = &'a Entry> {
    Waiting::get(cx).entries().filter(move |entry| {
        workspace.is_some_and(|ws| waiting::in_session(entry, ws, session, cx))
    })
}

fn session_name(w: &Workspace, id: &str) -> Option<String> {
    if id == MAIN {
        return Some("Main checkouts".into());
    }
    w.sessions()
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.name.clone())
}

fn repo_session(w: &Workspace, repo: &str) -> (String, String) {
    for set in w.sessions().iter().filter(|s| s.visible()) {
        if set.members.iter().any(|m| m.path == repo) {
            return (set.id.clone(), set.name.clone());
        }
    }
    (MAIN.into(), "Main checkouts".into())
}

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let mins = secs / 60;
    let rem = secs % 60;
    if mins >= 60 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else {
        format!("{mins}m {rem:02}s")
    }
}

/// Plans that go on by themselves once a limit is over.
fn sleeping(cx: &App) -> Vec<ListRow> {
    let row = |need: attention::MissionAttention| {
        let attention::Attention::Plan(step) = &need.item else {
            return None;
        };
        let StepState::Sleeping(at) = step.state else {
            return None;
        };
        let of = (need.scope, need.session);
        let id = of.1.clone();
        let row = list_row(
            SharedString::from(format!("today.sleeping.{}", step.step.plan)),
            super::needs::mission(Some(&of), cx),
        );
        let row = row
            .under(goes_on((at / 1000) as i64, util::now()))
            .leading(mark(State::Quiet));
        let here = Workspace::get(cx).scope().id() == &of.0;
        Some(match here {
            true => row.on_click(move |_, window, cx| sessions::resume(&id, window, cx)),
            false => row,
        })
    };
    attention::pending(cx).into_iter().filter_map(row).collect()
}

fn goes_on(at: i64, now: i64) -> String {
    match at - now {
        left if left > 0 => format!(
            "The limit is reached, goes on in {} · {}",
            util::span(left),
            util::when(at)
        ),
        _ => "The limit is over, goes on now".into(),
    }
}

/// Missions at work: what each does now and for how long.
pub(super) fn working(cx: &App) -> Option<impl IntoElement + use<>> {
    let mut turns: Vec<(LiveTurn, usize)> = Vec::new();
    for turn in live_turns(cx).into_iter().filter(|t| !t.waiting) {
        match turns.iter_mut().find(|(t, _)| t.mission == turn.mission) {
            Some((_, more)) => *more += 1,
            None => turns.push((turn, 0)),
        }
    }
    let turns = turns.into_iter().map(|(turn, more)| {
        // A mission is named after its first message, which says nothing twice.
        let detail = match turn.place.starts_with(turn.detail.trim_end_matches('…')) {
            true => "Thinking".into(),
            false => turn.detail,
        };
        let under = match more {
            0 => detail,
            more => format!("{detail}, and {more} more at work"),
        };
        let row = list_row(
            SharedString::from(format!("today.working.{}", turn.mission)),
            turn.place,
        )
        .under(under)
        .leading(mark(State::Running));
        let row = match turn.elapsed {
            Some(elapsed) => row.aside(elapsed),
            None => row,
        };
        let target = turn.target;
        row.on_click(move |_, window, cx| target.open(window, cx))
    });
    let rows: Vec<_> = turns.chain(sleeping(cx)).collect();
    (!rows.is_empty()).then(|| section("today.working", "Working now").rows(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_that_waits_for_a_limit_says_when_it_goes_on() {
        let at = 1_800_000_000;
        assert_eq!(
            goes_on(at, at - 180),
            format!(
                "The limit is reached, goes on in 3 min · {}",
                util::when(at)
            )
        );
        assert_eq!(goes_on(at, at), "The limit is over, goes on now");
    }
}
