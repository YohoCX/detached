//! Read-only data feeds for the Stillness shell (left rail, right rail, Overview, title bar).

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use detached_core::backend::{Question, Tool};
use detached_core::council::Finding;
use detached_core::council::record::{End, Gate};
use detached_core::council::track::Fate;
use detached_core::run_record::Metrics;
use detached_core::sessions::{MAIN, MemberState, Workset};
use detached_core::types::{Pipeline, PipelineStatus};
use gpui_kit::{App, Entity, Window};
use kernel::activity::{Activity, Level, Logged};
use kernel::calls::{FixAction, Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::session::resources::Usage;
use kernel::session::{self, Answer, Item, Session, State as RunState};
use kernel::settings::Settings;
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
    cx.spawn(async move |cx| {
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
}

fn stop_agent(scope: &ScopeId, entry: &str, cx: &App) {
    let Some(scope) = chat::route(scope, cx) else {
        return;
    };
    let done = scope.stop_agent(cx, entry.into());
    cx.spawn(async move |cx| {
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
            Some(util::clip(&chat::tool_summary(tool), 64)).filter(|t| !t.is_empty())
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
    let repo_label = match total {
        0 => listing_note(cx).unwrap_or("No repos").into(),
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
    let (sub_right, sub_right_signal) = if let Some(partial) = &partial {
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
        (partial.clone(), Some(signal))
    } else if total == 0 {
        (String::new(), None)
    } else if !w.scope().is_connected() {
        ("Host offline".into(), None)
    } else if failed {
        ("Status unavailable".into(), Some(Signal::Fail))
    } else if checked < total {
        ("Loading status…".into(), None)
    } else if changed > 0 {
        (format!("●{changed}"), None)
    } else if set.is_some_and(|s| has_commits_ahead(s, cx)) {
        ("Ready for review".into(), Some(Signal::Ready))
    } else {
        ("clean".into(), None)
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

#[derive(Clone)]
pub struct CiFailureEvent {
    pub scope: kernel::calls::Scope,
    pub repo: String,
    pub repo_name: String,
    pub session_label: String,
    pub pipeline: Pipeline,
}

#[derive(Clone)]
pub struct CouncilFindingEvent {
    pub scope: kernel::calls::Scope,
    pub repo: String,
    pub repo_name: String,
    pub session_label: String,
    pub task: String,
    pub round: String,
    pub finding: Finding,
    pub verified: bool,
}

#[derive(Clone)]
pub enum RailEventKind {
    CiFailure(CiFailureEvent),
    CouncilFinding(CouncilFindingEvent),
    Log(Logged),
}

#[derive(Clone)]
pub struct RailEvent {
    pub id: String,
    pub at: i64,
    pub signal: Signal,
    pub label: String,
    pub detail: String,
    pub kind: RailEventKind,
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

pub(crate) fn right_rail_events(cx: &App) -> Vec<RailEvent> {
    let repos = workspace_repos(cx);
    let now = util::now();
    let mut structured = Vec::new();

    for (repo, repo_name, session_label, session_id) in &repos {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, repo) {
            let r = res.read(cx);
            if r.error.is_none()
                && let Some(list) = &r.value
                && let Some(p) = list.iter().find(|p| p.status == PipelineStatus::Failed)
            {
                let at = p.finished.or(p.started).unwrap_or(p.created);
                let label = format!("CI failed · #{} on {}", p.id, p.ref_);
                structured.push(RailEvent {
                    id: format!("ci:{repo}:{}", p.id),
                    at,
                    signal: Signal::Fail,
                    label,
                    detail: format!("{session_label} · {repo_name}"),
                    kind: RailEventKind::CiFailure(CiFailureEvent {
                        scope: Workspace::get(cx).scope().clone(),
                        repo: repo.clone(),
                        repo_name: repo_name.clone(),
                        session_label: session_label.clone(),
                        pipeline: p.clone(),
                    }),
                });
            }
        }

        if let Some(rd) = rounds(cx, repo) {
            for (task, entry) in &rd.tasks {
                let Some(track) = entry.track.as_ref() else {
                    continue;
                };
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
                    if !rd.belongs_to(task, round, repo, Some(session_id), cx) {
                        continue;
                    }
                    let Some(run) = rd
                        .runs
                        .iter()
                        .find(|r| r.task == *task && r.round == *round)
                    else {
                        continue;
                    };
                    let Some(finding) = run.findings.iter().find(|f| f.id == id) else {
                        continue;
                    };
                    let verified = rd
                        .records
                        .get(&(task.clone(), round.clone()))
                        .and_then(|s| s.found(id))
                        .is_some_and(|f| f.verdict.is_some());
                    let label = format!(
                        "Council finding {} — {}:{}",
                        finding.id, finding.file, finding.line
                    );
                    structured.push(RailEvent {
                        id: format!("council:{repo}:{task}:{round}:{id}"),
                        at: if run.started_at > 0 {
                            run.started_at / 1000
                        } else {
                            now
                        },
                        signal: Signal::Wait,
                        label,
                        detail: util::clip(&finding.title, 72),
                        kind: RailEventKind::CouncilFinding(CouncilFindingEvent {
                            scope: Workspace::get(cx).scope().clone(),
                            repo: repo.clone(),
                            repo_name: repo_name.clone(),
                            session_label: session_label.clone(),
                            task: task.clone(),
                            round: round.clone(),
                            finding: finding.clone(),
                            verified,
                        }),
                    });
                }
            }
        }
    }

    let activity = Activity::global(cx).read(cx);
    let logs: Vec<RailEvent> = activity
        .log
        .iter()
        .rev()
        .take(8)
        .enumerate()
        .map(|(idx, e)| {
            let signal = match e.level {
                Level::Error => Signal::Fail,
                Level::Warn => Signal::Wait,
                Level::Info => Signal::Neutral,
            };
            let line = util::clip(e.text.lines().next().unwrap_or_default().trim(), 96);
            RailEvent {
                id: format!("log:{}:{idx}", e.at),
                at: e.at,
                signal,
                label: line,
                detail: String::new(),
                kind: RailEventKind::Log(e.clone()),
            }
        })
        .collect();

    structured.extend(logs);
    structured.truncate(12);
    structured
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
            let row = |cx: &App, left: &str, right: &str| {
                let meta = session_signal(cx, None);
                assert_eq!(
                    (meta.sub_left.as_str(), meta.sub_right.as_str()),
                    (left, right)
                );
            };
            ws.update(cx, |w, cx| w.open_scope(scope.clone(), cx));
            row(cx, "Loading repositories…", "");
            listing(vec![], cx);
            row(cx, "No repos", "");
            listing(repos, cx);
            row(cx, "2 repos", "Loading status…");
            status(&a, Ok(dirty), cx);
            row(cx, "●1 · Loading…", "1/2 checked");
            status(&b, Err("Cannot read index".into()), cx);
            row(cx, "●1 · Unavailable", "1/2 checked");
            status(&a, Err("Cannot read index".into()), cx);
            row(cx, "2 repos", "Status unavailable");
            status(&a, Ok(clean.clone()), cx);
            row(cx, "Unavailable", "1/2 checked");
            status(&b, Ok(clean), cx);
            row(cx, "2 repos", "clean");
        });
    }
}
