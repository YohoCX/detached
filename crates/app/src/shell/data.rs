//! Read-only data feeds for the Stillness shell (left rail, right rail, Overview, title bar).
//! Each top-level function is the single seam a later 0.8.0 item (F10, F11, M-items, R1) replaces.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::backend::{Question, Tool};
use detached_core::council::record::Subject;
use detached_core::council::track::Fate;
use detached_core::docs::Docs;
use detached_core::sessions::{MAIN, MemberState, Workset};
use gpui_kit::{App, Entity, EntityId, Window};
use kernel::council::{Rounds, fixes, live};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::session::{self, Answer, Item, Session, State as RunState};
use kernel::workspace::Workspace;
use serde_json::Value;

use crate::ui::Signal;
use crate::{chat, dock, sessions, util};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteHost {
    pub name: String,
    pub transport: String,
    pub connected: bool,
}

/// Replaceable seam for R1 remote transport: returns `Some` when attached to a remote host.
pub(crate) fn remote_host(_cx: &App) -> Option<RemoteHost> {
    None
}

#[derive(Clone, Debug)]
pub struct QuotaRow {
    pub provider: String,
    pub window: String,
    pub pct_left: f32,
    pub low: bool,
}

/// Replaceable seam for F13/L3 account quota feed: reads plan limits reported by open sessions.
pub(crate) fn quota_rows(cx: &App) -> Vec<QuotaRow> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for s in session::all(cx) {
        let s = s.read(cx);
        if matches!(s.state, RunState::Ended(_)) {
            continue;
        }
        let Some(limits) = s.limits.as_deref() else {
            continue;
        };
        let provider = s.spec.provider.name;
        for limit in limits {
            let key = (provider.to_string(), limit.name.clone());
            if !seen.insert(key) {
                continue;
            }
            let pct_left = (100.0 - limit.used).clamp(0.0, 100.0) as f32;
            rows.push(QuotaRow {
                provider: provider.into(),
                window: limit.name.clone(),
                pct_left,
                low: pct_left <= 20.0,
            });
        }
    }
    rows
}

#[derive(Clone)]
pub struct StaleDoc {
    pub repo: String,
    pub repo_name: String,
    pub session_id: String,
    pub session_label: String,
    pub path: String,
    pub newer_count: usize,
    pub latest_subject: String,
    pub covers: Vec<String>,
}

#[derive(Clone)]
pub struct ReadyFix {
    pub repo: String,
    pub repo_name: String,
    pub session_id: String,
    pub session_label: String,
    pub task: String,
    pub round: String,
    pub finding: String,
    pub title: String,
    pub branch: String,
    pub tree: String,
    pub subject: Subject,
}

#[derive(Clone)]
pub enum WaitingKind {
    Permission {
        session: Entity<Session>,
        item: usize,
        chat: Option<(String, u32)>,
        provider: String,
        tool: String,
        input: String,
        scope: String,
    },
    Question {
        session: Entity<Session>,
        item: usize,
        chat: Option<(String, u32)>,
        provider: String,
        questions: Vec<Question>,
    },
    CouncilFix(ReadyFix),
    StaleDoc(StaleDoc),
}

#[derive(Clone)]
pub struct WaitingItem {
    pub session_id: Option<String>,
    pub session_label: String,
    pub repo_name: String,
    pub kind: WaitingKind,
}

/// Fast waiting count without borrowing `Chat` entities (safe during any render pass).
pub(crate) fn waiting_count(cx: &App, stale_docs: &[StaleDoc], ready_fixes: &[ReadyFix]) -> usize {
    let asks: usize = session::all(cx)
        .map(|s| {
            s.read(cx)
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Ask {
                            answer: Answer::Waiting,
                            ..
                        }
                    )
                })
                .count()
        })
        .sum();
    asks + ready_fixes.len() + stale_docs.len()
}

/// Fast count of ready-to-accept sessions without borrowing `Chat` entities.
pub(crate) fn ready_count(cx: &App) -> usize {
    let w = Workspace::get(cx);
    let busy_cwds: HashSet<String> = session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            let active = s.state == RunState::Running
                || !s.tasks.is_empty()
                || s.items.iter().any(|i| {
                    matches!(
                        i,
                        Item::Ask {
                            answer: Answer::Waiting,
                            ..
                        }
                    )
                });
            active.then(|| s.spec.cwd.clone())
        })
        .collect();
    w.sessions()
        .iter()
        .filter(|set| {
            set.visible()
                && set.members.iter().all(|m| {
                    m.state == MemberState::Ready
                        && !busy_cwds.contains(&m.path)
                        && Repo::get(cx, &m.path)
                            .and_then(Repo::status)
                            .is_none_or(|s| s.changes.is_empty() && s.in_progress.is_none())
                })
        })
        .count()
}

/// Replaceable seam for F10's waiting index: collects asks, ready Council fixes, and stale docs.
pub(crate) fn waiting_items(
    cx: &App,
    stale_docs: &[StaleDoc],
    ready_fixes: &[ReadyFix],
) -> Vec<WaitingItem> {
    let w = Workspace::get(cx);
    let mut out = Vec::new();
    let mut seen: HashSet<EntityId> = HashSet::new();

    for (repo, n, chat_entity) in chat::open(cx) {
        let chat_r = chat_entity.read(cx);
        let Some(sess_entity) = chat_r.current().cloned() else {
            continue;
        };
        seen.insert(sess_entity.entity_id());
        let owner_session = chat_r.owner().map(|(_, s)| s.to_string());
        let session_label = owner_session
            .as_deref()
            .map_or_else(|| "Chat".into(), |id| session_name(w, id));
        let repo_name = chat::label(&repo, cx);
        let provider = chat_r.provider.name.to_string();
        collect_session_asks(
            &sess_entity,
            Some((repo, n)),
            owner_session,
            session_label,
            repo_name,
            provider,
            &mut out,
            cx,
        );
    }

    for sess_entity in session::all(cx) {
        if !seen.insert(sess_entity.entity_id()) {
            continue;
        }
        let s = sess_entity.read(cx);
        let repo_name = chat::label(&s.spec.cwd, cx);
        let (sid, slabel) = repo_session(w, &s.spec.cwd);
        let provider = s.spec.provider.name.to_string();
        collect_session_asks(
            &sess_entity,
            None,
            Some(sid),
            slabel,
            repo_name,
            provider,
            &mut out,
            cx,
        );
    }

    for fix in ready_fixes {
        out.push(WaitingItem {
            session_id: Some(fix.session_id.clone()),
            session_label: fix.session_label.clone(),
            repo_name: fix.repo_name.clone(),
            kind: WaitingKind::CouncilFix(fix.clone()),
        });
    }

    for doc in stale_docs {
        out.push(WaitingItem {
            session_id: Some(doc.session_id.clone()),
            session_label: doc.session_label.clone(),
            repo_name: doc.repo_name.clone(),
            kind: WaitingKind::StaleDoc(doc.clone()),
        });
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn collect_session_asks(
    sess_entity: &Entity<Session>,
    chat_ref: Option<(String, u32)>,
    session_id: Option<String>,
    session_label: String,
    repo_name: String,
    provider: String,
    out: &mut Vec<WaitingItem>,
    cx: &App,
) {
    let s = sess_entity.read(cx);
    for (item, entry) in s.items.iter().enumerate() {
        let Item::Ask {
            tool,
            answer: Answer::Waiting,
            questions,
        } = entry
        else {
            continue;
        };
        let kind = if questions.is_empty() {
            let tool_name = tool
                .kind
                .as_deref()
                .or(tool.title.as_deref())
                .unwrap_or("tool")
                .to_string();
            let input = tool_input_preview(tool);
            let scope = format!("Checkout: {repo_name} ({session_label})");
            WaitingKind::Permission {
                session: sess_entity.clone(),
                item,
                chat: chat_ref.clone(),
                provider: provider.clone(),
                tool: tool_name,
                input,
                scope,
            }
        } else {
            WaitingKind::Question {
                session: sess_entity.clone(),
                item,
                chat: chat_ref.clone(),
                provider: provider.clone(),
                questions: questions.clone(),
            }
        };
        out.push(WaitingItem {
            session_id: session_id.clone(),
            session_label: session_label.clone(),
            repo_name: repo_name.clone(),
            kind,
        });
    }
}

fn tool_input_preview(tool: &Tool) -> String {
    if let Some(val) = &tool.input {
        if let Some(s) = val.as_str() {
            return util::clip(s.trim(), 240);
        }
        if let Some(obj) = val.as_object() {
            for key in ["command", "file_path", "path", "pattern", "query", "url"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str) {
                    return util::clip(s.trim(), 240);
                }
            }
        }
        if let Ok(text) = serde_json::to_string(val) {
            return util::clip(&text, 240);
        }
    }
    tool.title.clone().unwrap_or_default()
}

/// Reads stale docs from already-loaded `kernel::docs` Interests for every repo in the workspace.
pub(crate) fn collect_stale_docs(
    repos: &[(String, String, String, String)],
    interests: &HashMap<String, Interest<Docs>>,
    ignored: &HashSet<(String, String)>,
    cx: &App,
) -> Vec<StaleDoc> {
    let mut out = Vec::new();
    for (repo, repo_name, session_id, session_label) in repos {
        let Some(r) = interests.get(repo).and_then(|i| i.loaded(cx)) else {
            continue;
        };
        let Some(docs) = r.value.as_ref().filter(|_| r.error.is_none()) else {
            continue;
        };
        for d in &docs.all {
            if d.newer.is_empty() || ignored.contains(&(repo.clone(), d.path.clone())) {
                continue;
            }
            let latest_subject = d
                .newer
                .first()
                .map(|c| c.subject.clone())
                .unwrap_or_default();
            out.push(StaleDoc {
                repo: repo.clone(),
                repo_name: repo_name.clone(),
                session_id: session_id.clone(),
                session_label: session_label.clone(),
                path: d.path.clone(),
                newer_count: d.newer.len(),
                latest_subject,
                covers: d.covers.clone(),
            });
        }
    }
    out
}

/// Reads ready Council fixes from already-loaded `kernel::council::Rounds` Interests.
pub(crate) fn collect_ready_fixes(
    repos: &[(String, String, String, String)],
    interests: &HashMap<String, Interest<Rounds>>,
    cx: &App,
) -> Vec<ReadyFix> {
    let mut out = Vec::new();
    for (repo, repo_name, session_id, session_label) in repos {
        let Some(r) = interests.get(repo).and_then(|i| i.loaded(cx)) else {
            continue;
        };
        let Some(rounds) = r.value.as_ref().filter(|_| r.error.is_none()) else {
            continue;
        };
        for (task, entry) in &rounds.tasks {
            let Some(track) = entry.track.as_ref().filter(|t| !t.running) else {
                continue;
            };
            for thread in track.threads.iter().filter(|t| t.fate == Fate::FixReady) {
                let point = track
                    .rounds
                    .iter()
                    .zip(&thread.marks)
                    .rev()
                    .filter_map(|(round, mark)| Some((round, mark.as_ref()?.finding()?)))
                    .find(|(round, id)| {
                        entry
                            .fixing
                            .get(&(round.to_string(), id.to_string()))
                            .and_then(|s| s.check.as_ref())
                            .is_some_and(|c| c.passed == Some(true))
                    });
                let Some((round, id)) = point else { continue };
                if fixes::find(cx, [repo.as_str(), task.as_str(), round.as_str(), id]).is_some_and(
                    |f| {
                    matches!(
                        f.read(cx).phase,
                        fixes::Phase::Making | fixes::Phase::Working | fixes::Phase::Checking
                    )
                }) {
                    continue;
                }
                let Some(record) = rounds.records.get(&(task.clone(), round.clone())) else {
                    continue;
                };
                let (Some(started), Some(fixing)) =
                    (record.started.as_ref(), record.fixes.get(id))
                else {
                    continue;
                };
                if fixing.merged || fixing.discarded {
                    continue;
                }
                out.push(ReadyFix {
                    repo: repo.clone(),
                    repo_name: repo_name.clone(),
                    session_id: session_id.clone(),
                    session_label: session_label.clone(),
                    task: task.clone(),
                    round: round.clone(),
                    finding: id.to_string(),
                    title: thread.title.clone(),
                    branch: fixing.branch.clone(),
                    tree: fixing.tree.clone(),
                    subject: started.subject.clone(),
                });
            }
        }
    }
    out
}

/// Every `(repo_path, repo_name, session_id, session_label)` across visible sessions + main.
pub(crate) fn workspace_repos(cx: &App) -> Vec<(String, String, String, String)> {
    let w = Workspace::get(cx);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for set in w.sessions().iter().filter(|s| s.visible()) {
        for m in set.members.iter().filter(|m| m.state.usable()) {
            if seen.insert(m.path.clone()) {
                let name = w.name_of(&m.repo);
                let name = if name == m.repo {
                    util::folder_name(name).to_string()
                } else {
                    name.to_string()
                };
                out.push((m.path.clone(), name, set.id.clone(), set.name.clone()));
            }
        }
    }
    for r in w.repos().iter().filter(|r| r.worktree_of.is_none()) {
        if seen.insert(r.path.clone()) {
            out.push((
                r.path.clone(),
                r.name.clone(),
                MAIN.into(),
                "Main checkouts".into(),
            ));
        }
    }
    out
}

#[derive(Clone)]
pub enum TurnTarget {
    Chat {
        repo: String,
        n: u32,
        chat: Entity<chat::Chat>,
    },
    Council {
        repo: String,
        task: String,
        round: String,
        session: Entity<Session>,
    },
    Fix {
        repo: String,
        task: String,
        round: String,
        finding: String,
        session: Entity<Session>,
    },
}

impl TurnTarget {
    pub fn stop(&self, cx: &mut App) {
        match self {
            TurnTarget::Chat { chat, .. } => chat.update(cx, |c, cx| c.stop(cx)),
            TurnTarget::Council { session, .. } | TurnTarget::Fix { session, .. } => {
                session.update(cx, |s, cx| {
                    s.cancel();
                    cx.notify();
                });
            }
        }
    }

    pub fn open(&self, window: &mut Window, cx: &mut App) {
        match self {
            TurnTarget::Chat { repo, n, .. } => chat::foreground(repo.clone(), *n, cx),
            TurnTarget::Council {
                repo, task, round, ..
            } => {
                crate::shell::enter_session(window, cx);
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
                ..
            } => {
                crate::shell::enter_session(window, cx);
                crate::council::show_finding(repo, task, round, Some(finding), cx);
            }
        }
    }
}

#[derive(Clone)]
pub struct LiveTurn {
    pub title: String,
    pub detail: String,
    pub elapsed: Option<String>,
    pub meta: String,
    pub target: TurnTarget,
}

/// Replaceable seam for F11's run record: collects every running turn across chats, councils, fixes.
pub(crate) fn live_turns(cx: &App) -> Vec<LiveTurn> {
    let w = Workspace::get(cx);
    let mut out = Vec::new();

    for (repo, n, chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        let Some(sess_entity) = c.current() else {
            continue;
        };
        let s = sess_entity.read(cx);
        if s.state != RunState::Running && s.tasks.is_empty() {
            continue;
        }
        let title = c
            .topic(cx)
            .map_or_else(|| "Chat".into(), util::first_line);
        let detail = active_detail(s).unwrap_or_else(|| chat::label(&repo, cx));
        let elapsed = s.turn_at().map(|t| format_duration(t.elapsed()));
        let session_label = c
            .owner()
            .map_or_else(|| chat::label(&repo, cx), |(_, sid)| session_name(w, sid));
        let model = c
            .model
            .as_deref()
            .or_else(|| s.option("model"))
            .filter(|m| !m.is_empty() && *m != "default")
            .unwrap_or(c.provider.name);
        out.push(LiveTurn {
            title,
            detail,
            elapsed,
            meta: format!("{session_label} · {model}"),
            target: TurnTarget::Chat {
                repo,
                n,
                chat: chat_entity.clone(),
            },
        });
    }

    for council in live::all(cx) {
        let c = council.read(cx);
        if !matches!(c.phase, live::Phase::Preparing | live::Phase::Running) {
            continue;
        }
        let (_, session_label) = repo_session(w, &c.repo);
        for m in c.live.iter().filter(|m| m.status == live::Status::Running) {
            let Some(sess_entity) = m.session.clone() else {
                continue;
            };
            let s = sess_entity.read(cx);
            if s.state != RunState::Running {
                continue;
            }
            let detail = active_detail(s).unwrap_or_else(|| c.title());
            let elapsed = s.turn_at().map(|t| format_duration(t.elapsed()));
            out.push(LiveTurn {
                title: m.name.clone(),
                detail,
                elapsed,
                meta: format!("{session_label} · {}", s.spec.provider.name),
                target: TurnTarget::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    round: c.run.clone(),
                    session: sess_entity,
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
        if s.state != RunState::Running {
            continue;
        }
        let (_, session_label) = repo_session(w, &f.repo);
        let detail = active_detail(s).unwrap_or_else(|| f.task.clone());
        let elapsed = s.turn_at().map(|t| format_duration(t.elapsed()));
        out.push(LiveTurn {
            title: format!("fix · {}", f.finding),
            detail,
            elapsed,
            meta: format!("{session_label} · {}", s.spec.provider.name),
            target: TurnTarget::Fix {
                repo: f.repo.clone(),
                task: f.task.clone(),
                round: f.run.clone(),
                finding: f.finding.clone(),
                session: sess_entity,
            },
        });
    }

    out
}

fn active_detail(s: &Session) -> Option<String> {
    s.items.iter().rev().find_map(|item| match item {
        Item::Tool(t) => {
            let preview = tool_input_preview(t);
            (!preview.is_empty()).then(|| util::clip(&preview, 64))
        }
        Item::User(u) => {
            let line = u.lines().next()?.trim();
            (!line.is_empty()).then(|| util::clip(line, 64))
        }
        _ => None,
    })
}

/// Replaceable seam for F11's run record: summarizes model and duration for a session.
pub(crate) fn run_summary(cx: &App, session_id: &str) -> Option<String> {
    let ws = Workspace::get(cx).id()?;
    let mut best: Option<(String, Option<String>)> = None;
    for (_, _, chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        if !c.owned_by(ws, session_id) {
            continue;
        }
        let Some(sess_entity) = c.current() else {
            continue;
        };
        let s = sess_entity.read(cx);
        let model = c
            .model
            .as_deref()
            .or_else(|| s.option("model"))
            .filter(|m| !m.is_empty() && *m != "default")
            .unwrap_or(c.provider.name)
            .to_string();
        let dur = s.turn_at().map(|t| format_duration(t.elapsed())).or_else(|| {
            s.items.iter().rev().find_map(|it| match it {
                Item::End { ms, .. } => Some(format_duration(Duration::from_millis(*ms))),
                _ => None,
            })
        });
        best = Some((model, dur));
        if s.state == RunState::Running {
            break;
        }
    }
    best.map(|(model, dur)| match dur {
        Some(d) => format!("{model} · {d}"),
        None => model,
    })
}

#[derive(Clone)]
pub struct MissionCard {
    pub session_id: String,
    pub title: String,
    pub signal: Signal,
    pub pill_signal: Signal,
    pub pill_label: String,
    pub line2: String,
    pub foot_left: String,
    pub foot_right: String,
}

/// Replaceable seam for F11 + M-items: groups visible sessions into Ready to accept and Working.
pub(crate) fn mission_cards(cx: &App, waiting: &[WaitingItem]) -> (Vec<MissionCard>, Vec<MissionCard>) {
    let w = Workspace::get(cx);
    let ws = w.id();
    let mut ready = Vec::new();
    let mut working = Vec::new();

    for set in w.sessions().iter().filter(|s| s.visible()) {
        let asks = waiting
            .iter()
            .filter(|item| item.session_id.as_deref() == Some(set.id.as_str()))
            .count();
        let running = chat::open(cx)
            .into_iter()
            .filter(|(_, _, c)| {
                let c = c.read(cx);
                ws.is_some_and(|ws| c.owned_by(ws, &set.id)) && c.state(cx) == chat::State::Working
            })
            .count();
        let usable = set.members.iter().filter(|m| m.state.usable()).count();
        let problems = set.members.iter().any(|m| {
            m.state != MemberState::Ready
                || Repo::get(cx, &m.path)
                    .and_then(Repo::status)
                    .is_some_and(|s| s.in_progress.is_some())
        });
        let (changed, ahead): (usize, usize) = set
            .members
            .iter()
            .filter_map(|m| Repo::get(cx, &m.path).and_then(Repo::status))
            .fold((0, 0), |(c, a), s| (c + s.changes.len(), a + s.ahead));

        let repo_summary = match usable {
            0 => "no repos".into(),
            1 => "1 repo".into(),
            n => format!("{n} repos"),
        };
        let branch = sessions::shared_branch(set).unwrap_or(&set.name);
        let status_part = if problems {
            "needs attention".into()
        } else if changed > 0 {
            format!("{changed} changed")
        } else {
            "clean".into()
        };
        let line2 = format!("{branch} · {repo_summary} · {status_part}");
        let foot_left = if ahead > 0 {
            format!("{ahead} commit{} ahead", if ahead == 1 { "" } else { "s" })
        } else if changed > 0 {
            format!("{changed} file{} touched", if changed == 1 { "" } else { "s" })
        } else {
            "Up to date".into()
        };
        let foot_right = run_summary(cx, &set.id).unwrap_or_default();

        if running > 0 || asks > 0 || problems || changed > 0 {
            let (signal, pill_signal, pill_label) = if problems {
                (Signal::Fail, Signal::Fail, "Needs attention".into())
            } else if asks > 0 {
                let s = if asks == 1 { "" } else { "s" };
                (Signal::Wait, Signal::Wait, format!("{asks} ask{s}"))
            } else if running > 0 {
                (Signal::Pulse, Signal::Neutral, "Working".into())
            } else {
                (Signal::Neutral, Signal::Neutral, format!("●{changed}"))
            };
            working.push(MissionCard {
                session_id: set.id.clone(),
                title: set.name.clone(),
                signal,
                pill_signal,
                pill_label,
                line2,
                foot_left,
                foot_right,
            });
        } else {
            ready.push(MissionCard {
                session_id: set.id.clone(),
                title: set.name.clone(),
                signal: Signal::Ready,
                pill_signal: Signal::Ready,
                pill_label: "Review →".into(),
                line2,
                foot_left,
                foot_right,
            });
        }
    }

    (ready, working)
}

pub struct SessionRowMeta {
    pub signal: Signal,
    pub sub_left: String,
    pub sub_right: String,
    pub sub_right_signal: Option<Signal>,
    pub changed: usize,
}

/// Replaceable seam for F10 + M-items: computes the left-rail signal dot and sub-line per session.
pub(crate) fn session_signal(
    cx: &App,
    set: Option<&Workset>,
    waiting: &[WaitingItem],
) -> SessionRowMeta {
    let w = Workspace::get(cx);
    let ws = w.id();
    let Some(set) = set else {
        let count = w.repos().iter().filter(|r| r.worktree_of.is_none()).count();
        let changed: usize = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .filter_map(|r| Repo::get(cx, &r.path).and_then(Repo::status))
            .map(|s| s.changes.len())
            .sum();
        let sub_left = match count {
            0 => "No repos".into(),
            1 => "1 repo".into(),
            n => format!("{n} repos"),
        };
        let sub_right = if changed > 0 {
            format!("●{changed}")
        } else {
            "clean".into()
        };
        return SessionRowMeta {
            signal: Signal::Neutral,
            sub_left,
            sub_right,
            sub_right_signal: None,
            changed,
        };
    };

    let asks = waiting
        .iter()
        .filter(|item| item.session_id.as_deref() == Some(set.id.as_str()))
        .count();
    let working = chat::open(cx)
        .into_iter()
        .any(|(_, _, c)| {
            let c = c.read(cx);
            ws.is_some_and(|ws| c.owned_by(ws, &set.id)) && c.state(cx) == chat::State::Working
        });
    let problems = set.members.iter().any(|m| {
        m.state != MemberState::Ready
            || Repo::get(cx, &m.path)
                .and_then(Repo::status)
                .is_some_and(|s| s.in_progress.is_some())
    });
    let usable = set.members.iter().filter(|m| m.state.usable()).count();
    let changed: usize = set
        .members
        .iter()
        .filter_map(|m| Repo::get(cx, &m.path).and_then(Repo::status))
        .map(|s| s.changes.len())
        .sum();
    let repo_label = match usable {
        0 => "No repos".into(),
        1 => "1 repo".into(),
        n => format!("{n} repos"),
    };
    let sub_left = match sessions::shared_branch(set).filter(|b| *b != set.name) {
        Some(branch) => format!("{branch} · {repo_label}"),
        None => repo_label,
    };
    let (signal, sub_right, sub_right_signal) = if problems {
        (Signal::Fail, "problem".into(), Some(Signal::Fail))
    } else if asks > 0 {
        let s = if asks == 1 { "" } else { "s" };
        (Signal::Wait, format!("{asks} ask{s}"), Some(Signal::Wait))
    } else if working {
        let right = if changed > 0 {
            format!("●{changed}")
        } else {
            "working".into()
        };
        (Signal::Pulse, right, None)
    } else if changed > 0 {
        (Signal::Neutral, format!("●{changed}"), None)
    } else {
        (Signal::Ready, "ready".into(), Some(Signal::Ready))
    };
    SessionRowMeta {
        signal,
        sub_left,
        sub_right,
        sub_right_signal,
        changed,
    }
}

fn session_name(w: &Workspace, id: &str) -> String {
    if id == MAIN {
        return "Main checkouts".into();
    }
    w.sessions()
        .iter()
        .find(|s| s.id == id)
        .map_or_else(|| id.to_string(), |s| s.name.clone())
}

fn repo_session(w: &Workspace, repo: &str) -> (String, String) {
    for set in w.sessions().iter().filter(|s| s.visible()) {
        if set.members.iter().any(|m| m.path == repo) {
            return (set.id.clone(), set.name.clone());
        }
    }
    (MAIN.into(), "Main checkouts".into())
}

pub(crate) fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let mins = secs / 60;
    let rem = secs % 60;
    if mins >= 60 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else {
        format!("{mins}m {rem:02}s")
    }
}
