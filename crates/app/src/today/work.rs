//! What agents do now, by mission.

use std::collections::HashSet;
use std::time::Duration;

use detached_core::sessions::{MAIN, MAIN_NAME};
use gpui_kit::{
    App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window,
    div,
};
use kernel::council::owner::{council_mission, fix_mission, session_name_in};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::session::{Session, State as RunState};
use kernel::waiting::{Kind, Waiting};
use kernel::workspace::Workspace;
use kit::controls::{State, mark};
use kit::fmt::took;
use kit::patterns::{list_row, section};

use crate::council::council_active;
use crate::sessions::{self, MissionState, mission_state};
use crate::{chat, dock, pages};

const SECOND: Duration = Duration::from_secs(1);

/// Leaf view for the Working section so 1-second elapsed ticks do not re-render whole Home.
pub(super) struct Working {
    tick: Option<Task<()>>,
}

impl Working {
    pub(super) fn new() -> Self {
        Self { tick: None }
    }

    fn run(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(SECOND).await;
                let keep = this.update_in(cx, |this, window, cx| {
                    if !pages::is_open(pages::TODAY, window, cx) || !any_working(cx) {
                        this.tick = None;
                        cx.notify();
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
            }
        })
    }
}

impl Render for Working {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if any_working(cx) {
            if self.tick.is_none() {
                self.tick = Some(self.run(window, cx));
            }
        } else {
            self.tick = None;
        }
        div().w_full().children(working(cx))
    }
}

#[derive(Clone)]
enum TurnTarget {
    Mission(String),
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
            TurnTarget::Mission(id) => sessions::resume(id, window, cx),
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
struct LiveTurn {
    mission: String,
    elapsed: Option<String>,
    waiting: bool,
    target: TurnTarget,
}

/// The name of the session a chat belongs to, else its place.
pub(super) fn chat_session(c: &chat::Chat, cx: &App) -> String {
    let w = Workspace::get(cx);
    c.owner()
        .map(|(_, id)| session_name_in(w.scope().id(), id, cx))
        .unwrap_or_else(|| chat::label(&c.repo, cx))
}

fn live_turns(cx: &App) -> Vec<LiveTurn> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let mut out = Vec::new();
    let mut chats = HashSet::new();

    for (_, _, chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        let Some(sess_entity) = c.current() else {
            continue;
        };
        let s = sess_entity.read(cx);
        if !s.is_working() {
            continue;
        }
        chats.insert(s.entry_id());
        out.push(LiveTurn {
            mission: c.owner().map_or(MAIN, |(_, id)| id).into(),
            elapsed: turn_elapsed(s, cx),
            waiting: s.is_waiting(),
            target: TurnTarget::Chat(chat_entity),
        });
    }

    for worker in kernel::inbox::workers(scope, cx) {
        let s = worker.read(cx);
        if !s.is_working() || chats.contains(s.entry_id()) || s.workspace() != scope {
            continue;
        }
        out.push(LiveTurn {
            mission: (s.who.workset.as_ref()).map_or(MAIN, |(_, id)| id).into(),
            elapsed: turn_elapsed(s, cx),
            waiting: s.is_waiting(),
            target: TurnTarget::Worker(worker),
        });
    }

    for council in live::all_in(scope, cx) {
        let c = council.read(cx);
        if !council_active(c) {
            continue;
        }
        let (mission, _) = council_mission(scope, c, cx);
        let target = TurnTarget::Council {
            repo: c.repo.clone(),
            task: c.task.clone(),
            round: c.run.clone(),
        };
        let mut pushed = false;
        for m in c.live.iter().filter(|m| m.status == live::Status::Running) {
            let Some((entry, _)) = m.activity(cx) else {
                continue;
            };
            let session = m.session.as_ref().map(|s| s.read(cx));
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
                elapsed,
                waiting,
                target: target.clone(),
            });
            pushed = true;
        }
        if !pushed {
            let elapsed = (c.state.at > 0).then(|| {
                let secs =
                    (detached_core::council::record::now() - c.state.at).max(0) as u64 / 1000;
                took(Some(secs))
            });
            out.push(LiveTurn {
                mission,
                elapsed,
                waiting: false,
                target,
            });
        }
    }

    for fix in fixes::all_in(scope, cx) {
        let f = fix.read(cx);
        if !f.phase.active() {
            continue;
        }
        let (mission, _) = fix_mission(scope, f, cx);
        let session = f.session.as_ref().map(|s| s.read(cx));
        let running = session.filter(|s| s.state == RunState::Running && s.workspace() == scope);
        out.push(LiveTurn {
            mission,
            elapsed: running.and_then(|s| turn_elapsed(s, cx)),
            waiting: running.is_some_and(Session::is_waiting),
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

fn turn_elapsed(s: &Session, cx: &App) -> Option<String> {
    let began = s.turn_at()?;
    let ran = cx
        .background_executor()
        .now()
        .saturating_duration_since(began);
    Some(took(Some(ran.as_secs())))
}

pub(super) fn any_working(cx: &App) -> bool {
    let w = Workspace::get(cx);
    w.sessions()
        .iter()
        .filter(|s| s.visible())
        .map(|s| (Some(s), s.id.as_str()))
        .chain(std::iter::once((None, MAIN)))
        .any(|(set, id)| matches!(mission_state(set, id, cx), MissionState::Working(_)))
}

/// Missions at work: what each does now and for how long.
pub(super) fn working(cx: &App) -> Option<impl IntoElement + use<>> {
    let w = Workspace::get(cx);
    let turns = live_turns(cx);
    let missions = w
        .sessions()
        .iter()
        .filter(|s| s.visible())
        .map(|s| (Some(s), s.id.as_str(), s.name.as_str()))
        .chain(std::iter::once((None, MAIN, MAIN_NAME)));
    let mut rows = Vec::new();
    for (set, id, place) in missions {
        let MissionState::Working(words) = mission_state(set, id, cx) else {
            continue;
        };
        let first = turns.iter().find(|t| !t.waiting && t.mission == id);
        let row = list_row(
            SharedString::from(format!("today.working.{id}")),
            place.to_owned(),
        )
        .under(words)
        .leading(mark(State::Running));
        let row = match first.and_then(|t| t.elapsed.clone()) {
            Some(elapsed) => row.aside(elapsed),
            None => row,
        };
        let target = first
            .map(|t| t.target.clone())
            .unwrap_or_else(|| TurnTarget::Mission(id.to_owned()));
        rows.push(row.on_click(move |_, window, cx| target.open(window, cx)));
    }
    (!rows.is_empty()).then(|| section("today.working", "Working now").rows(rows))
}
