//! Read-only data feeds for the Stillness shell (left rail, right rail, Overview, title bar).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use detached_core::backend::{Question, Tool};
use detached_core::council::record::{End, Gate, Of, Started};
use detached_core::council::track::Fate;
use detached_core::run_record::Metrics;
use detached_core::sessions::{MAIN, MemberState, Workset};
use detached_core::types::{Pipeline, PipelineStatus};
use gpui_kit::{App, Entity, Global, Window};
use kernel::activity::{Activity, Level, Logged};
use kernel::calls::{FixAction, Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::session::resources::Usage;
use kernel::session::{self, Answer, Item, Session, State as RunState};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workset::acceptance;
use kernel::workspace::Workspace;

use super::readiness;
use crate::repos::status::{CheckoutStatus, listing_note};
use crate::{chat, dock, sessions, util, waiting};
use ui::Signal;

/// Counts sessions ready for review without borrowing `Chat` entities.
pub(crate) fn ready_count(cx: &App) -> usize {
    let w = Workspace::get(cx);
    let waiting = Waiting::get(cx);
    let busy_cwds: HashSet<_> = session::all(cx)
        .filter_map(|session| {
            let s = session.read(cx);
            let active = s.state == RunState::Running
                || !s.tasks.is_empty()
                || waiting.has_ask(session.entity_id());
            active.then_some(s.spec.repo.as_str())
        })
        .collect();
    w.sessions()
        .iter()
        .filter(|set| {
            set.listed()
                && has_commits_ahead(set, cx)
                && set.members.iter().all(|m| {
                    m.state == MemberState::Ready
                        && !busy_cwds.contains(m.path.as_str())
                        && CheckoutStatus::read(&m.path, cx)
                            .checked()
                            .is_some_and(|s| s.changes.is_empty() && s.in_progress.is_none())
                })
        })
        .count()
}

pub(super) fn has_commits_ahead(set: &Workset, cx: &App) -> bool {
    set.members
        .iter()
        .any(|m| m.state.usable() && kernel::workset::has_commits_ahead(cx, m))
}

pub(crate) fn ask_item<'a>(
    session: &'a Session,
    id: &str,
) -> Option<(&'a Tool, Option<&'a str>, &'a [Question])> {
    session.items.iter().rev().find_map(|item| match item {
        Item::Ask {
            id: ask_id,
            tool,
            answer: Answer::Waiting,
            always,
            questions,
        } if id == ask_id => Some((tool, always.as_deref(), questions.as_slice())),
        _ => None,
    })
}

pub(crate) fn single_choice(questions: &[Question]) -> Option<&Question> {
    let [q] = questions else { return None };
    (!q.multi && !q.options.is_empty()).then_some(q)
}

pub(crate) fn answer_question(entry: &Entry, choice: &str, cx: &mut App) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    let Some(q) =
        ask_item(session.read(cx), id).and_then(|(_, _, questions)| single_choice(questions))
    else {
        return false;
    };
    let answers = BTreeMap::from([(q.question.clone(), choice.to_owned())]);
    answer_questions(entry, answers, cx)
}

pub(crate) fn answer_questions(
    entry: &Entry,
    answers: BTreeMap<String, String>,
    cx: &mut App,
) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    if session.read(cx).is_mirror() {
        chat::answer(
            &session,
            id.clone(),
            kernel::calls::AskAnswer::Questions(answers),
            cx,
        );
        return false;
    }
    let result = session.update(cx, |s, cx| s.answer_questions(id, answers, cx));
    report_result(result, None, cx)
}

pub(crate) fn answer(entry: &Entry, answer: Answer, cx: &mut App) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    let run = session.read(cx);
    let Some((tool, rule, _)) = ask_item(run, id) else {
        return false;
    };
    if council_blocked(tool) && answer != Answer::Rejected {
        return false;
    }
    if answer == Answer::Always && rule.or_else(|| run.ask_rule(id)).is_none() {
        return false;
    }
    if run.is_mirror() {
        chat::answer(
            &session,
            id.clone(),
            kernel::calls::AskAnswer::Permission(answer),
            cx,
        );
        return false;
    }
    let save_council =
        answer == Answer::Always && tool.kind.as_deref() == Some(kernel::council::launch::KIND);
    let result = session.update(cx, |s, cx| s.answer(id, answer, cx));
    let answered = report_result(result, None, cx);
    if answered && save_council {
        kernel::agents::set_council(cx, detached_core::adapters::CouncilStart::Free).detach();
    }
    answered
}

pub(crate) fn council_blocked(tool: &Tool) -> bool {
    tool.kind.as_deref() == Some(kernel::council::launch::KIND)
        && tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true)
}

fn report_result(
    result: detached_core::error::Result<()>,
    success: Option<&str>,
    cx: &mut App,
) -> bool {
    match result {
        Ok(()) => {
            if let Some(message) = success {
                Activity::global(cx).update(cx, |a, cx| a.say(message, false, cx));
            }
            true
        }
        Err(e) => {
            Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
            false
        }
    }
}

pub(crate) fn act_on_fix(entry: &Entry, merge: bool, cx: &mut App) {
    let Kind::Fix {
        task,
        round,
        finding,
        review,
        ..
    } = &entry.kind
    else {
        return;
    };
    let waiting = Waiting::get(cx);
    if !waiting.entries().any(|pending| pending == entry) || (merge && !review.mergeable) {
        return;
    }
    let scope = if let Some(scope) = &entry.scope {
        chat::route(scope, cx)
    } else {
        let places = waiting.places(&entry.repo);
        let local = Workspace::get(cx).local_id();
        places
            .iter()
            .find(|(ws, _)| ws == &local.workspace)
            .or_else(|| places.first())
            .map(|(ws, _)| Scope::local(ws.clone()))
    };
    let Some(scope) = scope.filter(Scope::is_connected) else {
        return;
    };
    let branch = review.branch.clone();
    let action = if merge {
        FixAction::Merge {
            branch,
            head: review.head.clone(),
            force: false,
        }
    } else {
        FixAction::Discard { branch }
    };
    let job = scope.fix_action(cx, [&*entry.repo, task, round, finding].into(), action);
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        cx.update(|cx| report_result(result, merge.then_some("Council fix merged"), cx));
    })
    .detach();
}

pub(crate) fn workspace_label_in(
    scope: Option<&kernel::calls::ScopeId>,
    id: Option<&str>,
    cx: &App,
) -> String {
    let settings = match scope {
        Some(scope) => Settings::in_scope(cx, scope),
        None => Some(Settings::get(cx)),
    };
    settings
        .and_then(|s| s.workspaces.iter().find(|ws| Some(ws.id.as_str()) == id))
        .map_or_else(|| "Default".into(), |ws| ws.name.clone())
}

pub(crate) fn checkout_label_in(
    scope: Option<&kernel::calls::ScopeId>,
    cwd: &str,
    cx: &App,
) -> String {
    let (repo, branch) = if let Some(scope) = scope {
        let w = Workspace::get(cx);
        let name = w.name_of_in(scope, cwd);
        let repo = if name == cwd {
            util::folder_name(name).to_string()
        } else {
            name.to_string()
        };
        let branch = w
            .repo_in(scope, cwd)
            .and_then(|r| r.read(cx).status())
            .and_then(|s| s.branch.as_deref());
        (repo, branch)
    } else {
        let repo = chat::label(cwd, cx);
        let branch = Repo::get(cx, cwd)
            .and_then(Repo::status)
            .and_then(|s| s.branch.as_deref());
        (repo, branch)
    };
    match branch {
        Some(branch) => format!("{repo} · {branch}"),
        None => repo,
    }
}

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
                out.push((m.path.clone(), name, set.name.clone(), set.id.clone()));
            }
        }
    }
    for r in w.repos().iter().filter(|r| r.worktree_of.is_none()) {
        if seen.insert(r.path.clone()) {
            out.push((
                r.path.clone(),
                r.name.clone(),
                "Main checkouts".into(),
                MAIN.into(),
            ));
        }
    }
    out
}

#[derive(Clone)]
pub enum TurnTarget {
    Chat(Entity<chat::Chat>),
    Worker(Entity<Session>),
    Council {
        repo: String,
        task: String,
        round: String,
        scope: ScopeId,
        entry: String,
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
    pub fn stop(&self, window: &mut Window, cx: &mut App) {
        match self {
            TurnTarget::Chat(chat) => chat::stop(chat, window, cx),
            TurnTarget::Worker(session) => {
                let run = session.read(cx);
                let (scope, entry) = (run.workspace().clone(), run.entry_id().to_string());
                chat::confirm_stop(session.clone(), window, cx, move |cx| {
                    stop_agent(&scope, &entry, cx)
                });
            }
            TurnTarget::Fix { session, .. } => {
                let run = session.read(cx);
                stop_agent(run.workspace(), run.entry_id(), cx);
            }
            TurnTarget::Council { scope, entry, .. } => {
                stop_agent(scope, entry, cx);
            }
        }
    }

    pub fn open(&self, window: &mut Window, cx: &mut App) {
        match self {
            TurnTarget::Chat(chat) => chat::show_chat(chat, cx),
            TurnTarget::Worker(session) => chat::foreground_worker(session.clone(), cx),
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

    pub fn focus_key(&self) -> String {
        match self {
            TurnTarget::Chat(chat) => format!("chat:{}", chat.entity_id().as_u64()),
            TurnTarget::Worker(session) => format!("worker:{}", session.entity_id().as_u64()),
            TurnTarget::Council { entry, .. } => format!("council:{entry}"),
            TurnTarget::Fix { session, .. } => format!("fix:{}", session.entity_id().as_u64()),
        }
    }
}

fn stop_agent(scope: &ScopeId, entry: &str, cx: &App) {
    let Some(scope) = chat::route(scope, cx) else {
        return;
    };
    let done = scope.stop_agent(cx, entry.into());
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| chat::say(error, cx));
        }
    })
    .detach();
}

#[derive(Clone)]
pub struct LiveTurn {
    pub title: String,
    pub detail: String,
    pub elapsed: Option<String>,
    pub meta: String,
    pub resources: Option<Usage>,
    pub waiting: bool,
    pub target: TurnTarget,
}

/// The name of the session a chat belongs to, else its place.
pub(crate) fn chat_session(c: &chat::Chat, cx: &App) -> String {
    c.owner()
        .and_then(|(_, id)| session_name(Workspace::get(cx), id))
        .unwrap_or_else(|| chat::label(&c.repo, cx))
}

pub(crate) fn live_turns(cx: &App) -> Vec<LiveTurn> {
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
        let title = c.topic(cx).map_or_else(|| "Chat".into(), util::first_line);
        let detail = active_detail(s).unwrap_or_else(|| chat::label(&repo, cx));
        let elapsed = turn_elapsed(s, cx);
        let session_label = chat_session(c, cx);
        let model = turn_model(s);
        out.push(LiveTurn {
            title,
            detail,
            elapsed,
            meta: format!("{session_label} · {model}"),
            resources: s.resources(cx),
            waiting: s.is_waiting(),
            target: TurnTarget::Chat(chat_entity),
        });
    }

    for worker in kernel::inbox::workers(w.scope().id(), cx) {
        let s = worker.read(cx);
        if !s.is_working() || chats.contains(s.entry_id()) || s.workspace() != w.scope().id() {
            continue;
        }
        let session_label = (s.who.workset.as_ref())
            .and_then(|(_, sid)| session_name(w, sid))
            .unwrap_or_else(|| chat::label(&s.spec.repo, cx));
        out.push(LiveTurn {
            title: format!("{} worker", s.spec.provider.name),
            detail: active_detail(s).unwrap_or_else(|| chat::label(&s.spec.repo, cx)),
            elapsed: turn_elapsed(s, cx),
            meta: format!("{session_label} · {}", turn_model(s)),
            resources: s.resources(cx),
            waiting: s.is_waiting(),
            target: TurnTarget::Worker(worker),
        });
    }

    for council in live::all(cx) {
        let c = council.read(cx);
        if !matches!(c.phase, live::Phase::Preparing | live::Phase::Running) {
            continue;
        }
        let (_, session_label) = repo_session(w, &c.repo);
        for m in c.live.iter().filter(|m| m.status == live::Status::Running) {
            let Some((entry, resources)) = m.activity(cx) else {
                continue;
            };
            let session = m.session.as_ref().map(|s| s.read(cx));
            let detail = session.and_then(active_detail).unwrap_or_else(|| c.title());
            let elapsed = session.and_then(|s| turn_elapsed(s, cx));
            let model = session.map_or(m.model.as_str(), turn_model);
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
                title: m.name.clone(),
                detail,
                elapsed,
                meta: format!("{session_label} · {model}"),
                resources,
                waiting,
                target: TurnTarget::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    round: c.run.clone(),
                    scope: c.scope().clone(),
                    entry: entry.into(),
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
        let (_, session_label) = repo_session(w, &f.repo);
        let detail = active_detail(s).unwrap_or_else(|| f.task.clone());
        let elapsed = turn_elapsed(s, cx);
        out.push(LiveTurn {
            title: format!("fix · {}", f.finding),
            detail,
            elapsed,
            meta: format!("{session_label} · {}", turn_model(s)),
            resources: s.resources(cx),
            waiting: s.is_waiting(),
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

fn turn_model(s: &Session) -> &str {
    s.turn_metrics()
        .and_then(|metrics| metrics.model.as_deref())
        .unwrap_or(s.spec.provider.name)
}

fn turn_elapsed(s: &Session, cx: &App) -> Option<String> {
    let began = s.turn_at()?;
    Some(format_duration(
        cx.background_executor()
            .now()
            .saturating_duration_since(began),
    ))
}

fn run_summary(cx: &App, session_id: &str) -> Option<String> {
    let workspace = Workspace::get(cx).id()?;
    let chats = chat::open(cx);
    let sessions = chats
        .iter()
        .map(|(.., chat)| chat.read(cx))
        .filter(|c| c.owned_by(workspace, session_id))
        .flat_map(|c| &c.sessions)
        .map(|s| s.read(cx));
    if let Some((s, _)) = sessions
        .clone()
        .filter_map(|s| Some((s, s.turn_at()?)))
        .max_by_key(|(_, began)| *began)
    {
        return Some(format!("{} · {}", turn_model(s), turn_elapsed(s, cx)?));
    }

    let (s, record) = sessions
        .filter_map(|s| Some((s, s.last_run()?)))
        .max_by_key(|(_, record)| record.finished_at_ms)?;
    let model = record
        .metrics
        .model
        .as_deref()
        .unwrap_or(s.spec.provider.name);
    Some(format!(
        "{model} · {}",
        format_duration(Duration::from_millis(record.metrics.duration_ms))
    ))
}

fn turn_stat(metrics: &Metrics) -> String {
    let mut parts = vec![format_duration(Duration::from_millis(metrics.duration_ms))];
    if let Some(model) = &metrics.model {
        parts.push(model.clone());
    }
    if metrics.tokens.is_some() {
        parts.push(format!("{} tokens", metrics.total_tokens()));
    }
    parts.extend(
        metrics
            .limit_share
            .iter()
            .map(|share| format!("{:.1}% of {}", share.percent, share.window)),
    );
    parts.join(" · ")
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
    pub merge_summary: Option<String>,
}

fn session_work(id: &str, cx: &App) -> Option<(Signal, String)> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let asks = session_asks(w.id(), id, cx).count();
    if asks > 0 {
        return Some((
            Signal::Wait,
            format!("{asks} ask{}", if asks == 1 { "" } else { "s" }),
        ));
    }
    let plans = kernel::session::plan_loop::plans(scope, cx).filter(|p| p.workset == id);
    let mut working = false;
    for plan in plans {
        use kernel::session::plan_loop::StepState;
        match plan.state {
            StepState::Paused(_) => return Some((Signal::Wait, "Plan paused".into())),
            StepState::Sleeping(_) => return Some((Signal::Wait, "Waiting for quota".into())),
            StepState::Settled(_) => {}
            _ => working = true,
        }
    }
    for c in kernel::chat::all(scope, cx)
        .map(|c| c.read(cx))
        .filter(|c| c.owned_by(&scope.workspace, id))
    {
        match c.state(cx) {
            chat::State::Failed => return Some((Signal::Fail, "Chat failed".into())),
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
    .then(|| (Signal::Pulse, "Working".into()))
}

pub(crate) fn mission_cards(cx: &App) -> (Vec<MissionCard>, Vec<MissionCard>) {
    let w = Workspace::get(cx);
    let mut ready = Vec::new();
    let mut working = Vec::new();

    for set in w.sessions().iter().filter(|s| s.visible()) {
        let work = session_work(&set.id, cx);
        let gone = set.worktrees_gone();
        let usable = set.members.iter().filter(|m| m.state.usable()).count();
        let problems = !gone
            && set.members.iter().any(|m| {
                m.state != MemberState::Ready
                    || Repo::get(cx, &m.path)
                        .and_then(Repo::status)
                        .is_some_and(|s| s.in_progress.is_some())
            });
        let (changed, ahead) = set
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
        let status_part = if gone {
            "worktree removed".into()
        } else if problems {
            "needs attention".into()
        } else if changed > 0 {
            format!("{changed} changed")
        } else {
            "clean".into()
        };
        let line2 = format!("{branch} · {repo_summary} · {status_part}");
        let review_ahead = has_commits_ahead(set, cx);
        let foot_left = if ahead > 0 {
            format!("{ahead} commit{} ahead", if ahead == 1 { "" } else { "s" })
        } else if changed > 0 {
            format!(
                "{changed} file{} touched",
                if changed == 1 { "" } else { "s" }
            )
        } else if review_ahead {
            "Commits ahead of the review base".into()
        } else {
            "Up to date".into()
        };
        let foot_right = run_summary(cx, &set.id).unwrap_or_default();
        let merge_summary = acceptance::loaded_preview(cx, set).map(readiness::summary);

        if work.is_some() || gone || problems || changed > 0 || !review_ahead {
            let (signal, pill_signal, pill_label) = if let Some((signal, label)) = work {
                (signal, signal, label)
            } else if gone {
                (Signal::Wait, Signal::Wait, "Worktree removed".into())
            } else if problems {
                (Signal::Fail, Signal::Fail, "Needs attention".into())
            } else if changed > 0 {
                (Signal::Neutral, Signal::Neutral, "Changes present".into())
            } else {
                (Signal::Neutral, Signal::Neutral, "No activity".into())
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
                merge_summary,
            });
        } else {
            ready.push(MissionCard {
                session_id: set.id.clone(),
                title: set.name.clone(),
                signal: Signal::Ready,
                pill_signal: Signal::Ready,
                pill_label: "Ready for review".into(),
                line2,
                foot_left,
                foot_right,
                merge_summary: Some(
                    merge_summary
                        .unwrap_or_else(|| "Open Review to check merge availability".into()),
                ),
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
    pub repository_detail: String,
    pub changed: usize,
    pub active: bool,
}

pub(crate) fn session_signal(cx: &App, set: Option<&Workset>) -> SessionRowMeta {
    let w = Workspace::get(cx);
    let work = session_work(set.map_or(MAIN, |s| &s.id), cx);
    let main = if set.is_none() { w.repos() } else { &[] };
    let main = main
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .map(|r| (r.path.as_str(), MemberState::Ready));
    let members = set
        .into_iter()
        .flat_map(|s| s.members.iter().map(|m| (m.path.as_str(), m.state)));
    let mut seen = HashSet::new();
    let (mut checked, mut changed) = (0, 0);
    let (mut problems, mut failed) = (false, false);
    for (path, state) in main.chain(members) {
        problems |= state != MemberState::Ready;
        let key = Repo::get(cx, path).map_or(path, |r| r.path.as_str());
        if !seen.insert(key) || !state.usable() {
            continue;
        }
        match CheckoutStatus::read(path, cx) {
            CheckoutStatus::Checked(s) => {
                checked += 1;
                changed += s.changes.len();
                problems |= set.is_some() && s.in_progress.is_some();
            }
            CheckoutStatus::Failed(_) => failed = true,
            _ => {}
        }
    }
    let total = seen.len();
    let listing = (total == 0).then(|| listing_note(cx)).flatten();
    let repo_label = match total {
        0 => listing.unwrap_or("No repos").into(),
        1 => "1 repo".into(),
        n => format!("{n} repos"),
    };
    let gone = set.is_some_and(Workset::worktrees_gone);
    let mut sub_left = if let Some(branch) =
        set.and_then(|s| sessions::shared_branch(s).filter(|b| *b != s.name))
    {
        format!("{branch} · {repo_label}")
    } else {
        repo_label
    };
    let work = if gone {
        Some((Signal::Wait, "Worktree removed".into()))
    } else if problems {
        Some((Signal::Fail, "problem".into()))
    } else {
        work
    };
    let location = sub_left.clone();
    let partial = (checked > 0 && checked < total).then(|| format!("{checked}/{total} checked"));
    let (sub_right, sub_right_signal, repo_active) = if let Some(partial) = &partial {
        let (state, signal) = if failed {
            ("Unavailable", Signal::Fail)
        } else {
            ("Loading…", Signal::Neutral)
        };
        sub_left = if changed > 0 {
            format!("●{changed} · {state}")
        } else {
            state.into()
        };
        (partial.clone(), Some(signal), true)
    } else if total == 0 {
        (String::new(), None, listing.is_some())
    } else if !w.scope().is_connected() {
        ("Host offline".into(), None, true)
    } else if failed {
        ("Status unavailable".into(), Some(Signal::Fail), true)
    } else if checked < total {
        ("Loading status…".into(), None, true)
    } else if changed > 0 {
        (format!("●{changed}"), None, false)
    } else if set.is_some_and(|s| has_commits_ahead(s, cx)) {
        ("Ready for review".into(), Some(Signal::Ready), false)
    } else {
        ("clean".into(), None, false)
    };
    let repository_detail = if gone {
        format!("{location} · Worktree removed")
    } else if problems {
        format!("{location} · Checkout problem")
    } else if sub_right.is_empty() {
        sub_left.clone()
    } else {
        format!("{sub_left} · {sub_right}")
    };
    let active = work.is_some() || repo_active;
    let (sub_left, sub_right, sub_right_signal) = if let Some((signal, label)) = work {
        (partial.unwrap_or(location), label, Some(signal))
    } else {
        (sub_left, sub_right, sub_right_signal)
    };
    SessionRowMeta {
        signal: sub_right_signal.unwrap_or(Signal::Neutral),
        sub_left,
        sub_right,
        sub_right_signal,
        repository_detail,
        changed,
        active,
    }
}

pub(crate) fn session_asks<'a>(
    workspace: Option<&'a str>,
    session: &'a str,
    cx: &'a App,
) -> impl Iterator<Item = &'a Entry> {
    Waiting::get(cx).entries().filter(move |entry| {
        matches!(entry.kind, Kind::Ask { .. })
            && workspace.is_some_and(|ws| waiting::in_session(entry, ws, session, cx))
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

#[derive(Clone)]
pub struct MissionPeekTurn {
    pub who: String,
    pub stat: String,
    pub text: String,
}

#[derive(Clone)]
pub struct MissionPeekRepo {
    pub name: String,
    pub branch: String,
    pub status: String,
    pub files: Vec<String>,
}

#[derive(Clone)]
pub struct MissionPeekData {
    pub card: MissionCard,
    pub meta: String,
    pub summary: String,
    pub gate: String,
    pub council: String,
    pub has_asks: bool,
    pub primary_label: String,
    pub turns: Vec<MissionPeekTurn>,
    pub repos: Vec<MissionPeekRepo>,
}

pub(crate) fn mission_peek_data(cx: &App, card: &MissionCard) -> MissionPeekData {
    let w = Workspace::get(cx);
    let ws = w.id();
    let set = w.sessions().iter().find(|s| s.id == card.session_id);
    let asks = session_asks(ws, &card.session_id, cx).count();
    let has_asks = asks > 0;

    let mut repos = Vec::new();
    let mut council_open = 0usize;
    let mut council_runs = 0usize;
    let mut gate_result = None;
    if let Some(set) = set {
        let rows = acceptance::loaded_preview(cx, set);
        for m in set.members.iter().filter(|m| m.state.usable()) {
            let name = w.name_of(&m.repo);
            let name = if name == m.repo {
                util::folder_name(name).to_string()
            } else {
                name.to_string()
            };
            let st = Repo::get(cx, &m.path).and_then(Repo::status);
            let branch = st
                .and_then(|s| s.branch.as_deref())
                .or(m.branch.as_deref())
                .unwrap_or("(detached)")
                .to_owned();
            let ahead = st.map_or(0, |s| s.ahead);
            let files: Vec<String> = st
                .map(|s| s.changes.iter().map(|c| c.path.clone()).collect())
                .unwrap_or_default();
            let mut status = if st.is_none() {
                "Checkout status unavailable".into()
            } else if st.is_some_and(|s| s.in_progress.is_some()) {
                "Operation in progress".into()
            } else if !files.is_empty() {
                format!(
                    "{} file{} modified{}",
                    files.len(),
                    if files.len() == 1 { "" } else { "s" },
                    if ahead > 0 {
                        format!(" · ↑{ahead}")
                    } else {
                        String::new()
                    }
                )
            } else if ahead > 0 {
                format!("Session checkout clean · ↑{ahead} ahead")
            } else {
                "Session checkout clean".into()
            };
            if let Some(row) = rows.and_then(|rows| rows.iter().find(|row| row.checkout == m.path))
            {
                for step in readiness::next_steps(row) {
                    status.push_str(" · ");
                    status.push_str(&step);
                }
            }
            if let Some(rd) = rounds(cx, &m.path) {
                let sid = Some(card.session_id.as_str());
                council_runs += rd
                    .records
                    .keys()
                    .filter(|(task, round)| rd.belongs_to(task, round, &m.path, sid, cx))
                    .count();
                let gates = rd.records.iter().filter_map(|((task, round), state)| {
                    if !rd.belongs_to(task, round, &m.path, sid, cx) {
                        return None;
                    }
                    match &state.ended {
                        Some(End::Done { gate: Some(gate) }) => Some((state.last, *gate)),
                        _ => None,
                    }
                });
                gate_result = gate_result
                    .into_iter()
                    .chain(gates)
                    .max_by_key(|(at, _)| *at);
                council_open += rd.open_finding_count(&m.path, sid, true, cx);
            }
            repos.push(MissionPeekRepo {
                name,
                branch,
                status,
                files,
            });
        }
    }

    let mut turns = Vec::new();
    for (repo, _, chat_entity) in chat::open(cx) {
        let c = chat_entity.read(cx);
        if !ws.is_some_and(|ws| c.owned_by(ws, &card.session_id)) {
            continue;
        }
        let repo_name = chat::label(&repo, cx);
        let mut prompt = None;
        for (_, item) in c.feed(cx) {
            match item {
                Item::User(text) => prompt = Some(util::clip(&util::first_line(text), 160)),
                Item::Woken => prompt = Some("Woken on new messages".into()),
                Item::End { record, .. } => {
                    if let (Some(text), Some(record)) = (prompt.take(), record) {
                        let turn = MissionPeekTurn {
                            who: repo_name.clone(),
                            stat: turn_stat(&record.metrics),
                            text,
                        };
                        turns.push((record.finished_at_ms, turn));
                    }
                }
                _ => {}
            }
        }
        if let (Some(text), Some(s)) = (prompt, c.current().map(|s| s.read(cx)))
            && let Some(elapsed) = turn_elapsed(s, cx)
        {
            turns.push((
                i64::MAX,
                MissionPeekTurn {
                    who: format!("{repo_name} · Live"),
                    stat: format!("{} · {elapsed}", turn_model(s)),
                    text,
                },
            ));
        }
    }
    turns.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let turns: Vec<_> = turns.into_iter().take(4).map(|(_, turn)| turn).collect();

    let meta = if card.foot_right.is_empty() {
        card.line2.clone()
    } else {
        format!("{} · {}", card.line2, card.foot_right)
    };
    let summary = turns.first().map_or_else(
        || format!("{} — {}.", card.line2, card.foot_left),
        |t| t.text.clone(),
    );
    let gate = if has_asks {
        format!(
            "Waiting on {} item{} before acceptance.",
            asks,
            if asks == 1 { "" } else { "s" }
        )
    } else if let Some(summary) = &card.merge_summary {
        summary.clone()
    } else {
        format!("In progress · {}.", card.foot_left)
    };
    let mut council = if council_runs == 0 {
        "No council run yet".into()
    } else if council_open == 0 {
        format!("{council_runs} round(s) · 0 open findings")
    } else {
        format!("{council_runs} round(s) · {council_open} open finding(s)")
    };
    if let Some((_, gate)) = gate_result {
        council.push_str(match gate {
            Gate::Ship => " · Gate passed",
            Gate::Block => " · Gate blocked",
            Gate::Incomplete => " · Gate incomplete",
        });
    }
    let primary_label = if has_asks {
        "Answer waiting ask".into()
    } else {
        "Open Review".into()
    };

    MissionPeekData {
        card: card.clone(),
        meta,
        summary,
        gate,
        council,
        has_asks,
        primary_label,
        turns,
        repos,
    }
}

pub(crate) fn rework_mission(session_id: &str, window: &mut Window, cx: &mut App) {
    sessions::open_review(session_id, window, cx);
}

const RECENT_EVENT_MAX_AGE: i64 = 3 * 24 * 60 * 60;
const DISMISSED_EVENTS_KEY: &str = "rail.events.dismissed";
const READ_EVENTS_KEY: &str = "rail.events.read";
const MAX_STORED_EVENT_IDS: usize = 200;

#[derive(Clone)]
pub struct CiFailureEvent {
    pub scope: kernel::calls::Scope,
    pub repo: String,
    pub repo_name: String,
    pub session_label: String,
    pub pipeline: Pipeline,
}

#[derive(Clone)]
pub struct CouncilRunEvent {
    pub scope: kernel::calls::Scope,
    pub repo: String,
    pub task: String,
    pub round: String,
    pub first_finding: Option<String>,
}

#[derive(Clone)]
pub enum RailEventKind {
    CiFailure(CiFailureEvent),
    CouncilRun(CouncilRunEvent),
    Log(Logged),
}

#[derive(Clone)]
pub struct RailEvent {
    pub id: String,
    pub at: i64,
    pub signal: Signal,
    pub signal_tip: &'static str,
    pub label: String,
    pub detail: String,
    pub action_tip: &'static str,
    pub read: bool,
    pub kind: RailEventKind,
}

pub struct RailEvents {
    pub recent: Vec<RailEvent>,
    pub older: Vec<RailEvent>,
}

impl RailEvents {
    pub fn contains_id(&self, id: &str, include_older: bool) -> bool {
        self.recent.iter().any(|e| e.id == id)
            || (include_older && self.older.iter().any(|e| e.id == id))
    }
}

#[derive(Default)]
struct EventIdCache {
    generation: u64,
    revision: u64,
    dismissed_list: Vec<String>,
    dismissed: HashSet<String>,
    read_list: Vec<String>,
    read: HashSet<String>,
}

impl Global for EventIdCache {}

impl EventIdCache {
    fn sync(cx: &mut App) {
        let generation = ui_state::generation(cx);
        let stale = cx
            .try_global::<Self>()
            .is_none_or(|cache| cache.generation != generation);
        if !stale {
            return;
        }
        let dismissed_list =
            ui_state::get::<Vec<String>>(DISMISSED_EVENTS_KEY, cx).unwrap_or_default();
        let dismissed = dismissed_list.iter().cloned().collect();
        let read_list = ui_state::get::<Vec<String>>(READ_EVENTS_KEY, cx).unwrap_or_default();
        let read = read_list.iter().cloned().collect();
        let cache = cx.default_global::<Self>();
        cache.generation = generation;
        cache.revision += 1;
        cache.dismissed_list = dismissed_list;
        cache.dismissed = dismissed;
        cache.read_list = read_list;
        cache.read = read;
    }

    fn push_ids(dismiss: bool, ids: &[&str], cx: &mut App) {
        Self::sync(cx);
        let key = if dismiss {
            DISMISSED_EVENTS_KEY
        } else {
            READ_EVENTS_KEY
        };
        let to_save = {
            let cache = cx.global_mut::<Self>();
            let (list, set) = if dismiss {
                (&mut cache.dismissed_list, &mut cache.dismissed)
            } else {
                (&mut cache.read_list, &mut cache.read)
            };
            let mut changed = false;
            for &id in ids {
                if set.insert(id.to_owned()) {
                    list.push(id.to_owned());
                    changed = true;
                }
            }
            if !changed {
                return;
            }
            if list.len() > MAX_STORED_EVENT_IDS {
                let drop = list.len() - MAX_STORED_EVENT_IDS;
                for old in list.drain(..drop) {
                    set.remove(&old);
                }
            }
            cache.revision += 1;
            list.clone()
        };
        ui_state::set(key, to_save, cx);
    }
}

pub(crate) fn event_state_rev(cx: &App) -> (u64, u64) {
    (
        ui_state::generation(cx),
        cx.try_global::<EventIdCache>().map_or(0, |c| c.revision),
    )
}

#[derive(Default)]
struct DismissedRailLogs(HashSet<u64>);

impl Global for DismissedRailLogs {}

fn mark_log_read(id: u64, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| {
        if let Some(entry) = a.log.iter_mut().find(|e| e.id == id && e.unread) {
            entry.unread = false;
            a.unread = a.unread.saturating_sub(1);
            cx.notify();
        }
    });
}

pub(crate) fn mark_event_read(event: &RailEvent, cx: &mut App) {
    match &event.kind {
        RailEventKind::Log(log) => mark_log_read(log.id, cx),
        RailEventKind::CiFailure(_) | RailEventKind::CouncilRun(_) => {
            EventIdCache::push_ids(false, &[&event.id], cx);
        }
    }
}

pub(crate) fn dismiss_event(event: &RailEvent, cx: &mut App) {
    match &event.kind {
        RailEventKind::Log(log) => {
            if cx.default_global::<DismissedRailLogs>().0.insert(log.id) {
                cx.default_global::<EventIdCache>().revision += 1;
            }
            mark_log_read(log.id, cx);
        }
        RailEventKind::CiFailure(_) | RailEventKind::CouncilRun(_) => {
            EventIdCache::push_ids(true, &[&event.id], cx);
        }
    }
}

pub(crate) fn clear_read_events(events: &[RailEvent], cx: &mut App) {
    let mut stored = Vec::new();
    let mut logs = Vec::new();
    for event in events.iter().filter(|e| e.read) {
        match &event.kind {
            RailEventKind::Log(log) => logs.push(log.id),
            RailEventKind::CiFailure(_) | RailEventKind::CouncilRun(_) => {
                stored.push(event.id.as_str());
            }
        }
    }
    if !logs.is_empty() {
        let mut changed = false;
        let dismissed = &mut cx.default_global::<DismissedRailLogs>().0;
        for &id in &logs {
            changed |= dismissed.insert(id);
        }
        if changed {
            cx.default_global::<EventIdCache>().revision += 1;
        }
        Activity::global(cx).update(cx, |a, cx| {
            let mut any = false;
            for entry in &mut a.log {
                if entry.unread && logs.contains(&entry.id) {
                    entry.unread = false;
                    a.unread = a.unread.saturating_sub(1);
                    any = true;
                }
            }
            if any {
                cx.notify();
            }
        });
    }
    if !stored.is_empty() {
        EventIdCache::push_ids(true, &stored, cx);
    }
}

fn council_subject(started: Option<&Started>, repo_name: &str, task: &str) -> String {
    match started.map(|s| &s.subject) {
        Some(sub) => match &sub.of {
            Of::Mr { number, title, .. } if title.is_empty() => format!("MR #{number}"),
            Of::Mr { number, title, .. } => format!("#{number} {}", util::clip(title, 36)),
            Of::Issue { number, title, .. } if title.is_empty() => format!("issue #{number}"),
            Of::Issue { number, title, .. } => format!("#{number} {}", util::clip(title, 36)),
            Of::Document { path } => util::folder_name(path).to_owned(),
            Of::Question { text } => util::clip(text, 36),
            Of::Branch if sub.branch.is_empty() => repo_name.to_owned(),
            Of::Branch => format!("{repo_name} ({})", sub.branch),
        },
        None if task.is_empty() => repo_name.to_owned(),
        None => format!("{repo_name} ({task})"),
    }
}

/// A checkout's latest Council gate, or its open findings.
pub(crate) fn council_status(cx: &App, path: &str) -> (String, Signal) {
    let Some(rd) = rounds(cx, path) else {
        return ("No run".into(), Signal::Neutral);
    };
    let w = Workspace::get(cx);
    let key = w.path_key(path);
    let session = Some(
        w.sessions()
            .iter()
            .find(|s| s.visible() && s.members.iter().any(|m| w.path_key(&m.path) == key))
            .map_or(MAIN, |s| s.id.as_str()),
    );
    let mut has_run = false;
    let gate = rd
        .records
        .iter()
        .filter_map(|((task, round), state)| {
            if !rd.belongs_to(task, round, path, session, cx) {
                return None;
            }
            has_run = true;
            match &state.ended {
                Some(End::Done { gate: Some(gate) }) => Some((state.last, *gate)),
                _ => None,
            }
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, gate)| gate);
    let open = rd.open_finding_count(path, session, true, cx);
    match (gate, open) {
        (Some(Gate::Block), _) => ("Gate blocked".into(), Signal::Fail),
        (_, n) if n > 0 => (format!("{n} open"), Signal::Wait),
        (Some(Gate::Ship), _) => ("Gate passed".into(), Signal::Ready),
        (Some(Gate::Incomplete), _) => ("Gate incomplete".into(), Signal::Wait),
        (None, _) if !has_run => ("No run".into(), Signal::Neutral),
        (None, _) => ("No open findings".into(), Signal::Neutral),
    }
}

fn rounds<'a>(cx: &'a App, repo: &str) -> Option<&'a kernel::council::Rounds> {
    if Workspace::get(cx).scope().id().is_local() {
        Waiting::get(cx).rounds(repo, cx)
    } else {
        kernel::council::loaded_rounds(cx, repo)
    }
}

pub(crate) fn right_rail_events(cx: &mut App) -> RailEvents {
    EventIdCache::sync(cx);
    let repos = workspace_repos(cx);
    let w = Workspace::get(cx);
    let repo_keys: HashSet<&str> = repos.iter().map(|(r, _, _, _)| w.path_key(r)).collect();
    let mut archived_keys: HashSet<&str> = HashSet::new();
    let mut main_of: HashMap<&str, &str> = HashMap::new();
    for set in w.sessions() {
        if set.visible() {
            for m in set.members.iter().filter(|m| m.state.usable()) {
                main_of.entry(m.path.as_str()).or_insert(m.repo.as_str());
            }
        } else {
            for m in &set.members {
                archived_keys.insert(w.path_key(&m.path));
            }
        }
    }
    for r in w.repos().iter().filter(|r| r.worktree_of.is_none()) {
        main_of.entry(r.path.as_str()).or_insert(r.path.as_str());
    }
    let now = util::now();
    let cache = cx.global::<EventIdCache>();
    let (dismissed, read_ids) = (&cache.dismissed, &cache.read);
    let mut seen_council: HashSet<(String, String, String)> = HashSet::new();
    let mut attention = Vec::new();
    let mut recent = Vec::new();
    let mut older = Vec::new();

    for (repo, repo_name, session_label, session_id) in &repos {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, repo) {
            let r = res.read(cx);
            if r.error.is_none()
                && let Some(list) = &r.value
            {
                for (p, current) in branch_failures(list) {
                    let id = format!("ci:{repo}:{}", p.id);
                    if dismissed.contains(&id) {
                        continue;
                    }
                    let at = p.finished.or(p.started).unwrap_or(p.created);
                    let read = read_ids.contains(&id);
                    let event = RailEvent {
                        id,
                        at,
                        signal: Signal::Fail,
                        signal_tip: "Needs attention — CI failure",
                        label: format!("CI failed · #{} on {}", p.id, p.ref_),
                        detail: repo_name.clone(),
                        action_tip: "Click to inspect failure log",
                        read,
                        kind: RailEventKind::CiFailure(CiFailureEvent {
                            scope: Workspace::get(cx).scope().clone(),
                            repo: repo.clone(),
                            repo_name: repo_name.clone(),
                            session_label: session_label.clone(),
                            pipeline: p.clone(),
                        }),
                    };
                    if current {
                        attention.push(event);
                    } else if at > 0 && now.saturating_sub(at) > RECENT_EVENT_MAX_AGE {
                        older.push(event);
                    } else {
                        recent.push(event);
                    }
                }
            }
        }

        if let Some(rd) = rounds(cx, repo) {
            let main_repo = main_of.get(repo.as_str()).copied().unwrap_or(repo.as_str());
            let repo_key = w.path_key(repo);
            let main_key = w.path_key(main_repo);
            let runs: HashMap<(&str, &str), _> = rd
                .runs
                .iter()
                .rev()
                .map(|r| ((r.task.as_str(), r.round.as_str()), r))
                .collect();
            for (task, entry) in &rd.tasks {
                let Some(track) = entry.track.as_ref() else {
                    continue;
                };
                let mut by_round: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
                for thread in track
                    .threads
                    .iter()
                    .filter(|t| matches!(t.fate, Fate::Open | Fate::FixReady))
                {
                    let Some((round, id)) = track
                        .rounds
                        .iter()
                        .zip(&thread.marks)
                        .rev()
                        .find_map(|(round, mark)| Some((round, mark.as_ref()?.finding()?)))
                    else {
                        continue;
                    };
                    if runs
                        .get(&(task.as_str(), round.as_str()))
                        .is_some_and(|r| r.findings.iter().any(|f| f.id == id))
                    {
                        by_round.entry(round.as_str()).or_default().push(id);
                    }
                }
                for (round, finding_ids) in by_round {
                    let Some(started) = rd
                        .records
                        .get(&(task.clone(), round.to_owned()))
                        .and_then(|s| s.started.as_ref())
                    else {
                        continue;
                    };
                    if let Some(rec) = started.session.as_deref()
                        && rec != session_id.as_str()
                    {
                        continue;
                    }
                    let subject_repo =
                        (!started.subject.repo.is_empty()).then_some(started.subject.repo.as_str());
                    let subject_key = subject_repo.map(|s| w.path_key(s));
                    if subject_key
                        .is_some_and(|k| !repo_keys.contains(k) && archived_keys.contains(k))
                    {
                        continue;
                    }
                    // Records live in the shared git common dir; emit once on the owning checkout.
                    let owner = match (subject_repo, subject_key) {
                        (Some(sub), Some(sub_key)) if repo_keys.contains(sub_key) => {
                            if sub_key != repo_key {
                                continue;
                            }
                            sub
                        }
                        (other, _) => {
                            if main_key != repo_key
                                && repo_keys.contains(main_key)
                                && rounds(cx, main_repo).is_some()
                            {
                                continue;
                            }
                            other.unwrap_or(main_repo)
                        }
                    };
                    if !seen_council.insert((
                        w.path_key(owner).to_owned(),
                        task.clone(),
                        round.to_owned(),
                    )) {
                        continue;
                    }
                    let id = format!("council:{owner}:{task}:{round}");
                    if dismissed.contains(&id) {
                        continue;
                    }
                    let Some(run) = runs.get(&(task.as_str(), round)) else {
                        continue;
                    };
                    let subject = council_subject(Some(started), repo_name, task);
                    let count = finding_ids.len();
                    let noun = if count == 1 { "finding" } else { "findings" };
                    let at = if run.started_at > 0 {
                        run.started_at / 1000
                    } else {
                        now
                    };
                    let read = read_ids.contains(&id);
                    let detail = if matches!(started.subject.of, Of::Branch) {
                        String::new()
                    } else {
                        repo_name.clone()
                    };
                    let event = RailEvent {
                        id,
                        at,
                        signal: Signal::Wait,
                        signal_tip: "Needs attention — open council findings",
                        label: format!("Council review of {subject}: {count} {noun}"),
                        detail,
                        action_tip: "Click to open findings in Council; resolves when all are fixed or dismissed",
                        read,
                        kind: RailEventKind::CouncilRun(CouncilRunEvent {
                            scope: Workspace::get(cx).scope().clone(),
                            repo: repo.clone(),
                            task: task.clone(),
                            round: round.to_owned(),
                            first_finding: finding_ids.first().map(|s| (*s).to_owned()),
                        }),
                    };
                    attention.push(event);
                }
            }
        }
    }

    let activity = Activity::global(cx).read(cx);
    let dismissed_logs = cx.try_global::<DismissedRailLogs>().map(|g| &g.0);
    for e in activity
        .log
        .iter()
        .rev()
        .filter(|e| !dismissed_logs.is_some_and(|set| set.contains(&e.id)))
        .take(12)
    {
        let (signal, signal_tip, action_tip) = match e.level {
            Level::Error => (
                Signal::Fail,
                "Needs attention — error",
                "Click to inspect error details",
            ),
            Level::Warn => (
                Signal::Wait,
                "Needs attention — warning",
                "Click to inspect warning details",
            ),
            Level::Info => (
                Signal::Neutral,
                "Info — no action needed",
                "Click to read full message",
            ),
        };
        let line = util::clip(e.text.lines().next().unwrap_or_default().trim(), 96);
        let event = RailEvent {
            id: format!("log:{}", e.id),
            at: e.at,
            signal,
            signal_tip,
            label: line,
            detail: String::new(),
            action_tip,
            read: !e.unread,
            kind: RailEventKind::Log(e.clone()),
        };
        if e.at > 0 && now.saturating_sub(e.at) > RECENT_EVENT_MAX_AGE {
            older.push(event);
        } else {
            recent.push(event);
        }
    }

    let rank = |s: Signal| match s {
        Signal::Fail => 0u8,
        Signal::Wait => 1,
        _ => 2,
    };
    attention.sort_by_key(|e| (std::cmp::Reverse(e.at), rank(e.signal)));
    recent.sort_by_key(|e| (std::cmp::Reverse(e.at), rank(e.signal)));
    older.sort_by_key(|e| (std::cmp::Reverse(e.at), rank(e.signal)));
    attention.extend(recent);
    attention.truncate(12);
    older.truncate(12);
    RailEvents {
        recent: attention,
        older,
    }
}

fn branch_failures(list: &[Pipeline]) -> Vec<(&Pipeline, bool)> {
    let mut by_branch = BTreeMap::new();
    for p in list {
        let key = (p.project.path.as_str(), p.ref_.as_str(), p.workflow_id);
        let entry: &mut (&Pipeline, Option<&Pipeline>) = by_branch.entry(key).or_insert((p, None));
        if (p.created, p.id) > (entry.0.created, entry.0.id) {
            entry.0 = p;
        }
        if p.status == PipelineStatus::Failed
            && entry
                .1
                .is_none_or(|f| (p.created, p.id) > (f.created, f.id))
        {
            entry.1 = Some(p);
        }
    }
    by_branch
        .into_values()
        .filter_map(|(latest, failed)| failed.map(|p| (p, latest.id == p.id)))
        .collect()
}

/// Replaceable seam for M6's gate output compressor: pulls failing test/error lines out of a log.
pub(crate) fn compress_ci_log(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let interesting: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            low.contains("failed")
                || low.contains("error[")
                || low.contains("error:")
                || low.contains("panicked at")
                || low.contains("assertion")
                || low.contains("test result:")
        })
        .take(18)
        .collect();
    if !interesting.is_empty() {
        return interesting.join("\n");
    }
    let tail: Vec<&str> = lines
        .into_iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(12)
        .collect();
    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::{api, git::testutil::Sandbox};
    use gpui_kit::TestAppContext;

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
            let row = |cx: &App, left: &str, right: &str, active: bool| {
                let meta = session_signal(cx, None);
                assert_eq!(
                    (meta.sub_left.as_str(), meta.sub_right.as_str(), meta.active),
                    (left, right, active)
                );
            };
            ws.update(cx, |w, cx| w.open_scope(scope.clone(), cx));
            row(cx, "Loading repositories…", "", true);
            listing(vec![], cx);
            row(cx, "No repos", "", false);
            listing(repos, cx);
            row(cx, "2 repos", "Loading status…", true);
            status(&a, Ok(dirty), cx);
            row(cx, "●1 · Loading…", "1/2 checked", true);
            status(&b, Err("Cannot read index".into()), cx);
            row(cx, "●1 · Unavailable", "1/2 checked", true);
            status(&a, Err("Cannot read index".into()), cx);
            row(cx, "2 repos", "Status unavailable", true);
            status(&a, Ok(clean.clone()), cx);
            row(cx, "Unavailable", "1/2 checked", true);
            status(&b, Ok(clean), cx);
            row(cx, "2 repos", "clean", false);
        });
    }

    #[test]
    fn branch_failures_marks_only_latest_per_branch_and_workflow_as_current() {
        use detached_core::types::Project;

        let make = |id, ref_: &str, wf, created, status| Pipeline {
            id,
            workflow_id: wf,
            project: Project {
                host: "gh".into(),
                path: "org/app".into(),
            },
            status,
            ref_: ref_.into(),
            sha: "abc".into(),
            source: "push".into(),
            created,
            started: Some(created),
            finished: Some(created),
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        };
        let list = vec![
            make(1, "feat", Some(10), 100, PipelineStatus::Failed),
            make(2, "feat", Some(20), 200, PipelineStatus::Success),
            make(3, "main", Some(10), 100, PipelineStatus::Failed),
            make(4, "main", Some(10), 200, PipelineStatus::Success),
            make(5, "green", None, 100, PipelineStatus::Success),
        ];
        let got: Vec<(u64, bool)> = branch_failures(&list)
            .into_iter()
            .map(|(p, cur)| (p.id, cur))
            .collect();
        assert_eq!(got, vec![(1, true), (3, false)]);
    }
}
