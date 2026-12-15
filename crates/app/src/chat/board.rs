use std::collections::{BTreeMap, HashSet};

use detached_core::council::record::End as CouncilEnd;
use detached_core::inbox::WorkerOutcome;
use detached_core::sessions::{MAIN, Workset};
use gpui_kit::App;
use kernel::calls::ScopeId;
use kernel::council::live as council;
use kernel::session::plan_loop::{StepState, plans};
use kernel::session::{Answer, Item, Session, State};
use kernel::workset::{self, AssignmentKind, MissionStage};
use kernel::workspace::Workspace;

use super::SessionChat;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Planned,
    Working,
    NeedsYou,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardKind {
    Worker,
    Loop {
        step: usize,
        total: usize,
    },
    Council {
        repo: String,
        task: String,
        run: String,
        active: usize,
        total: usize,
    },
    Planned(AssignmentKind),
}

pub struct Card {
    pub key: String,
    pub kind: CardKind,
    pub lane: Lane,
    pub title: String,
    pub status: String,
    pub repo: Option<String>,
    pub step: Option<String>,
    pub ask: Option<String>,
    /// When work began, in Unix milliseconds.
    pub started: Option<i64>,
    pub tokens: u64,
    pub usage: Option<(u64, u64)>,
    pub report: Option<String>,
    pub outcome: Option<WorkerOutcome>,
    pub(crate) conversation: Option<SessionChat>,
    pub conductor: Option<String>,
}

impl Card {
    pub fn has_conversation(&self) -> bool {
        self.conversation.is_some()
    }
}

pub fn outcome_label(outcome: WorkerOutcome) -> &'static str {
    match outcome {
        WorkerOutcome::Completed => "Succeeded",
        WorkerOutcome::Failed => "Failed",
        WorkerOutcome::Cancelled => "Cancelled",
    }
}

fn to_ms(t: i64) -> i64 {
    if t < 100_000_000_000 {
        t.saturating_mul(1000)
    } else {
        t
    }
}

fn repo_label(path: &str, scope: &ScopeId, set: Option<&Workset>, cx: &App) -> String {
    let w = Workspace::get(cx);
    let member = set.and_then(|s| s.members.iter().find(|m| m.path == path || m.repo == path));
    let origin = member.map_or(path, |m| m.repo.as_str());
    let name = w
        .repos_in(scope)
        .iter()
        .find(|r| r.path == origin || r.path == path)
        .map_or_else(
            || crate::util::folder_name(origin).to_owned(),
            |r| r.name.clone(),
        );
    let branch = member.and_then(|m| m.branch.as_deref()).or_else(|| {
        w.repo_in(scope, path).and_then(|r| {
            r.read(cx)
                .status
                .as_ref()
                .and_then(|s| s.as_ref().ok())
                .and_then(|s| s.branch.as_deref())
        })
    });
    match branch.filter(|b| !b.is_empty()) {
        Some(branch) => format!("{name} · {branch}"),
        None => name,
    }
}

fn waiting_reason(worker: &Session) -> &str {
    worker
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Ask {
                tool,
                answer: Answer::Waiting,
                questions,
                ..
            } => Some(
                questions
                    .iter()
                    .map(|q| q.question.trim())
                    .find(|q| !q.is_empty())
                    .or_else(|| {
                        tool.title
                            .as_deref()
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                    })
                    .unwrap_or("Waiting for approval"),
            ),
            _ => None,
        })
        .unwrap_or("Waiting for approval")
}

fn last_tool_title(worker: &Session) -> Option<String> {
    worker.items.iter().rev().find_map(|item| match item {
        Item::Tool(t) => t
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        _ => None,
    })
}

pub fn cards(scope: &ScopeId, workset: &str, cx: &App) -> Vec<Card> {
    let w = Workspace::get(cx);
    let set = w.sessions_in(scope).iter().find(|s| s.id == workset);
    let chats = super::chats_of(scope, workset, cx);
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    let reports = super::worker_reports(scope, &chats, cx);
    let workset_plans: Vec<_> = plans(scope, cx)
        .filter(|plan| plan.workset == workset)
        .collect();
    let chat_keys: HashSet<String> = chats.iter().map(|c| c.key(cx)).collect();
    let primary_conductor = chats.iter().find(|c| c.conductor).map(|c| c.key(cx));
    let mut cards: BTreeMap<String, Card> = BTreeMap::new();

    for chat in &chats {
        let id = chat.key(cx);
        let Some(worker_entity) = &chat.worker else {
            continue;
        };
        let worker = worker_entity.read(cx);
        let dispatch = messages.and_then(|m| m.saved.dispatches.get(&id));
        let (lane, status, ask, outcome) = if worker.is_waiting() {
            let reason = waiting_reason(worker).to_owned();
            (Lane::NeedsYou, reason.clone(), Some(reason), None)
        } else if worker.state == State::Starting {
            (Lane::Working, "Starting".into(), None, None)
        } else if worker.busy() && worker.state != State::Running {
            let reason = worker
                .failure
                .as_ref()
                .map_or("Waiting to resume", |failure| &failure.text);
            (Lane::NeedsYou, reason.to_owned(), None, None)
        } else if worker.busy() {
            (Lane::Working, "Working".into(), None, None)
        } else {
            let out = worker.worker_outcome();
            (Lane::Done, outcome_label(out).into(), None, Some(out))
        };
        let step = dispatch
            .and_then(|d| d.activity.as_ref().map(|a| a.title.trim()))
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .or_else(|| last_tool_title(worker));
        let repo_path = dispatch.map_or(worker.spec.repo.as_str(), |d| d.checkout.as_str());
        let started = dispatch
            .and_then(|d| d.started_at)
            .map(to_ms)
            .or_else(|| worker.turn_began_ms());
        cards.insert(
            id.clone(),
            Card {
                key: id,
                kind: CardKind::Worker,
                lane,
                title: chat.title(cx),
                status,
                repo: Some(repo_label(repo_path, scope, set, cx)),
                step,
                ask,
                started,
                tokens: worker.tokens,
                usage: worker.usage,
                report: None,
                outcome,
                conversation: Some(chat.clone()),
                conductor: dispatch.map(|d| d.conductor.clone()),
            },
        );
    }

    for plan in &workset_plans {
        let Some(id) = &plan.step.worker else {
            continue;
        };
        let kind = CardKind::Loop {
            step: plan.step.index,
            total: plan.total,
        };
        let update = match &plan.state {
            StepState::Paused(reason) => {
                Some((Lane::NeedsYou, reason.as_str(), Some(reason.as_str())))
            }
            StepState::Sleeping(_) => {
                Some((Lane::NeedsYou, "Waiting to retry", Some("Waiting to retry")))
            }
            StepState::Checking => {
                Some((Lane::Working, "Checking changes", Some("Checking changes")))
            }
            StepState::Stopping => Some((Lane::Working, "Stopping", Some("Stopping"))),
            StepState::Settled(_) => continue,
            _ if cards.contains_key(id) => None,
            _ => Some((Lane::Working, "Working", None)),
        };
        let card = cards.entry(id.clone()).or_insert_with(|| Card {
            key: id.clone(),
            kind: kind.clone(),
            lane: Lane::Working,
            title: plan.step.item.clone(),
            status: String::new(),
            repo: Some(repo_label(&plan.repo, scope, set, cx)),
            step: None,
            ask: None,
            started: None,
            tokens: 0,
            usage: None,
            report: None,
            outcome: None,
            conversation: None,
            conductor: Some(plan.conductor.clone()),
        });
        card.kind = kind;
        if card.conductor.is_none() {
            card.conductor = Some(plan.conductor.clone());
        }
        if card.repo.is_none() {
            card.repo = Some(repo_label(&plan.repo, scope, set, cx));
        }
        if let Some((lane, status, step)) = update {
            card.lane = lane;
            card.status = status.into();
            if let Some(step) = step {
                card.step = Some(step.into());
            }
            if lane != Lane::Done {
                card.outcome = None;
            }
            if lane != Lane::NeedsYou {
                card.ask = None;
            }
        }
    }

    let report_conductor = |worker_id: &str| {
        messages.and_then(|m| {
            m.saved
                .dispatches
                .get(worker_id)
                .map(|d| d.conductor.clone())
                .or_else(|| {
                    chats.iter().find_map(|chat| {
                        let cid = chat.key(cx);
                        m.saved
                            .inboxes
                            .get(&cid)?
                            .messages
                            .iter()
                            .any(|msg| msg.report && msg.from == worker_id)
                            .then_some(cid)
                    })
                })
        })
    };

    for (id, report) in &reports {
        let dispatch = messages.and_then(|m| m.saved.dispatches.get(id));
        let card = cards.entry(id.clone()).or_insert_with(|| {
            let conversation = chats.iter().find(|chat| chat.key(cx) == *id).cloned();
            let title = conversation
                .as_ref()
                .map_or_else(|| format!("Worker {}", report.from), |chat| chat.title(cx));
            let repo = dispatch
                .map(|d| repo_label(&d.checkout, scope, set, cx))
                .or_else(|| {
                    conversation
                        .as_ref()
                        .map(|c| repo_label(&c.tab.repo, scope, set, cx))
                });
            Card {
                key: id.clone(),
                kind: CardKind::Worker,
                lane: Lane::Done,
                title,
                status: String::new(),
                repo,
                step: None,
                ask: None,
                started: dispatch.and_then(|d| d.started_at).map(to_ms),
                tokens: 0,
                usage: None,
                report: None,
                outcome: None,
                conversation,
                conductor: report_conductor(id),
            }
        });
        if card.conductor.is_none() {
            card.conductor = report_conductor(id);
        }
        if let Some(worker) = &report.worker {
            if !worker.brief.is_empty() {
                card.title = worker.brief.clone();
            }
            card.status = outcome_label(worker.outcome).into();
            card.outcome = Some(worker.outcome);
            card.lane = Lane::Done;
            card.ask = None;
        } else if !matches!(card.kind, CardKind::Loop { .. }) {
            if card.lane != Lane::Done || card.status.is_empty() {
                card.status = "Report ready".into();
            }
            card.lane = Lane::Done;
            card.ask = None;
        }
        card.report = Some(report.text.clone());
    }

    let member_repos: HashSet<&str> = set
        .map(|s| s.members.iter().map(|m| m.path.as_str()).collect())
        .unwrap_or_default();
    let mut out: Vec<Card> = cards.into_values().collect();

    let mut councils: Vec<Card> = council::all_in(scope, cx)
        .into_iter()
        .filter_map(|run| {
            let c = run.read(cx);
            let belongs = c.askers.iter().any(|a| chat_keys.contains(a))
                || member_repos.contains(c.repo.as_str())
                || (workset == MAIN && w.repos_in(scope).iter().any(|r| r.path == c.repo));
            if !belongs {
                return None;
            }
            let total = c.live.len();
            let active = c
                .live
                .iter()
                .filter(|l| matches!(l.status, council::Status::Running))
                .count();
            let (lane, status, ask, outcome) = if let Some(reason) = &c.state.paused {
                (Lane::NeedsYou, reason.clone(), Some(reason.clone()), None)
            } else if let council::Phase::Failed(err) = &c.phase {
                (Lane::Done, err.clone(), None, Some(WorkerOutcome::Failed))
            } else if matches!(c.phase, council::Phase::Ended) {
                let status = c
                    .state
                    .ended
                    .as_ref()
                    .map(council::ended)
                    .unwrap_or_else(|| "Ended".into());
                let outcome = match c.state.ended.as_ref() {
                    Some(CouncilEnd::Done { .. }) => WorkerOutcome::Completed,
                    Some(CouncilEnd::Cancelled) => WorkerOutcome::Cancelled,
                    Some(CouncilEnd::Failed { .. } | CouncilEnd::Interrupted) | None => {
                        WorkerOutcome::Failed
                    }
                };
                (Lane::Done, status, None, Some(outcome))
            } else {
                (Lane::Working, "Running".into(), None, None)
            };
            let step = c.state.stage.map_or_else(
                || "Preparing".into(),
                |s| {
                    let (done, all) = c.state.reported(s);
                    format!("{s:?} {done}/{all}")
                },
            );
            let conductor = c
                .askers
                .iter()
                .find(|a| chat_keys.contains(*a))
                .cloned()
                .or_else(|| c.askers.first().cloned());
            Some(Card {
                key: format!("council:{}:{}:{}", c.repo, c.task, c.run),
                kind: CardKind::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    run: c.run.clone(),
                    active,
                    total,
                },
                lane,
                title: c.title(),
                status,
                repo: Some(repo_label(&c.repo, scope, set, cx)),
                step: Some(step),
                ask,
                started: (c.state.at > 0).then_some(c.state.at),
                tokens: c.tokens(cx),
                usage: None,
                report: None,
                outcome,
                conversation: None,
                conductor,
            })
        })
        .collect();
    councils.sort_by(|a, b| a.key.cmp(&b.key));
    out.extend(councils);

    if let Some(mission) = workset::mission_view(cx, scope, workset)
        && matches!(mission.stage, MissionStage::Approved(_))
    {
        for (idx, assignment) in mission.planned.iter().enumerate() {
            out.push(Card {
                key: format!("planned:{idx}"),
                kind: CardKind::Planned(assignment.kind.clone()),
                lane: Lane::Planned,
                title: assignment.title.clone(),
                status: "Approved".into(),
                repo: assignment
                    .repo
                    .as_deref()
                    .map(|r| repo_label(r, scope, set, cx)),
                step: None,
                ask: None,
                started: None,
                tokens: 0,
                usage: None,
                report: None,
                outcome: None,
                conversation: None,
                conductor: primary_conductor.clone(),
            });
        }
    }

    out
}
