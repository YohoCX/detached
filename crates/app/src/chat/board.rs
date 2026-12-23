use std::collections::{BTreeMap, HashSet};

use detached_core::council::record::End as CouncilEnd;
use detached_core::inbox::WorkerOutcome;
use detached_core::sessions::Workset;
use gpui_kit::App;
use kernel::calls::ScopeId;
use kernel::council::live as council;
use kernel::council::owner::council_mission;
use kernel::inbox::View as InboxView;
use kernel::session::plan_loop::{StepState, plans};
use kernel::session::{Answer, Item, Session, State};
use kernel::workset::{self, AssignmentKind, MissionStage};
use kernel::workspace::Workspace;

use super::SessionChat;
use crate::council::{council_paused, council_progress};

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

#[derive(Clone)]
pub struct Card {
    pub key: String,
    pub kind: CardKind,
    pub lane: Lane,
    pub title: String,
    pub status: String,
    pub repo: Option<String>,
    pub step: Option<String>,
    pub ask: Option<String>,
    pub(crate) detail_shown: Option<String>,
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

const CARD_DETAIL_MAX: usize = 52;

fn shorten_pair(text: &str, checkout: &str) -> (String, String) {
    let full = crate::util::short_text_paths(text, Some(checkout), None);
    let shown = if full.chars().count() > CARD_DETAIL_MAX {
        crate::util::short_text_paths(text, Some(checkout), Some(CARD_DETAIL_MAX))
    } else {
        full.clone()
    };
    (full, shown)
}

fn tool_title_pair(
    tool: &detached_core::backend::Tool,
    checkout: &str,
) -> Option<(String, String)> {
    let full = super::tool_title_in(tool, Some(checkout), None)?;
    let shown = if full.chars().count() > CARD_DETAIL_MAX {
        super::tool_title_in(tool, Some(checkout), Some(CARD_DETAIL_MAX))
            .unwrap_or_else(|| full.clone())
    } else {
        full.clone()
    };
    Some((full, shown))
}

fn waiting_reason(worker: &Session, checkout: &str) -> (String, String) {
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
                    .map(|q| (q.to_owned(), q.to_owned()))
                    .or_else(|| tool_title_pair(tool, checkout))
                    .unwrap_or_else(|| {
                        ("Waiting for approval".into(), "Waiting for approval".into())
                    }),
            ),
            _ => None,
        })
        .unwrap_or_else(|| ("Waiting for approval".into(), "Waiting for approval".into()))
}

fn last_tool_title(worker: &Session, checkout: &str) -> Option<(String, String)> {
    worker.items.iter().rev().find_map(|item| match item {
        Item::Tool(t) => tool_title_pair(t, checkout),
        _ => None,
    })
}

struct BoardCtx<'a> {
    scope: &'a ScopeId,
    set: Option<&'a Workset>,
}

pub fn cards(scope: &ScopeId, workset: &str, cx: &App) -> Vec<Card> {
    let w = Workspace::get(cx);
    let ctx = BoardCtx {
        scope,
        set: w.sessions_in(scope).iter().find(|s| s.id == workset),
    };
    let chats = super::chats_of(scope, workset, cx);
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    let chat_keys: HashSet<String> = chats.iter().map(|c| c.key(cx)).collect();
    let primary_conductor = chats.iter().find(|c| c.conductor).map(|c| c.key(cx));
    let mut cards = worker_cards(&ctx, &chats, messages, cx);
    apply_plan_cards(&ctx, &mut cards, workset, cx);
    apply_report_cards(&ctx, &mut cards, &chats, messages, cx);
    let mut out: Vec<Card> = cards.into_values().collect();
    out.extend(council_cards(&ctx, workset, &chat_keys, cx));
    out.extend(planned_cards(
        &ctx,
        workset,
        primary_conductor.as_deref(),
        cx,
    ));
    out
}

fn worker_cards(
    ctx: &BoardCtx<'_>,
    chats: &[SessionChat],
    messages: Option<&InboxView>,
    cx: &App,
) -> BTreeMap<String, Card> {
    let mut cards = BTreeMap::new();
    for chat in chats {
        let id = chat.key(cx);
        let Some(worker_entity) = &chat.worker else {
            continue;
        };
        let worker = worker_entity.read(cx);
        let dispatch = messages.and_then(|m| m.saved.dispatches.get(&id));
        let repo_path = dispatch.map_or(worker.spec.repo.as_str(), |d| d.checkout.as_str());
        let (lane, status, ask, why_shown, outcome) = if worker.is_waiting() {
            let (full, shown) = waiting_reason(worker, repo_path);
            (
                Lane::NeedsYou,
                full.clone(),
                Some(full),
                Some(format!("\"{shown}\"")),
                None,
            )
        } else if worker.state == State::Starting {
            (Lane::Working, "Starting".into(), None, None, None)
        } else if worker.busy() && worker.state != State::Running {
            let raw = worker
                .failure
                .as_ref()
                .map_or("Goes on by itself", |failure| failure.text.as_str());
            let (full, shown) = shorten_pair(raw, repo_path);
            (Lane::Working, full, None, Some(shown), None)
        } else if worker.busy() {
            (Lane::Working, "Working".into(), None, None, None)
        } else {
            let out = worker.worker_outcome();
            (Lane::Done, outcome_label(out).into(), None, None, Some(out))
        };
        let held = why_shown.clone().filter(|_| lane == Lane::Working);
        let held = held.map(|shown| (status.clone(), shown));
        let did = || last_tool_title(worker, repo_path);
        let (step, step_shown) = match held.or_else(did).or_else(|| {
            dispatch
                .and_then(|d| d.activity.as_ref().map(|a| a.title.trim()))
                .filter(|t| !t.is_empty())
                .map(|t| shorten_pair(t, repo_path))
        }) {
            Some((full, shown)) => (Some(full), Some(shown)),
            None => (None, None),
        };
        let detail_shown = match lane {
            Lane::NeedsYou => why_shown,
            Lane::Working => step_shown,
            Lane::Planned | Lane::Done => None,
        };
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
                repo: Some(repo_label(repo_path, ctx.scope, ctx.set, cx)),
                step,
                ask,
                detail_shown,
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
    cards
}

fn apply_plan_cards(
    ctx: &BoardCtx<'_>,
    cards: &mut BTreeMap<String, Card>,
    workset: &str,
    cx: &App,
) {
    for plan in plans(ctx.scope, cx).filter(|plan| plan.workset == workset) {
        let Some(id) = &plan.step.worker else {
            continue;
        };
        let kind = CardKind::Loop {
            step: plan.step.index,
            total: plan.total,
        };
        let update = match &plan.state {
            StepState::Paused(reason) => {
                let (full, shown) = shorten_pair(reason, &plan.repo);
                Some((Lane::NeedsYou, full.clone(), Some(full), Some(shown)))
            }
            StepState::Sleeping(_) => Some((
                Lane::Working,
                "Waits for a limit".into(),
                Some("Waits for a limit".into()),
                None,
            )),
            StepState::Checking => Some((
                Lane::Working,
                "Checking changes".into(),
                Some("Checking changes".into()),
                None,
            )),
            StepState::Stopping => Some((
                Lane::Working,
                "Stopping".into(),
                Some("Stopping".into()),
                None,
            )),
            StepState::Settled(_) => continue,
            _ if cards.contains_key(id) => None,
            _ => Some((Lane::Working, "Working".into(), None, None)),
        };
        let card = cards.entry(id.clone()).or_insert_with(|| Card {
            key: id.clone(),
            kind: kind.clone(),
            lane: Lane::Working,
            title: crate::util::short_text_paths(&plan.step.item, Some(&plan.repo), None),
            status: String::new(),
            repo: Some(repo_label(&plan.repo, ctx.scope, ctx.set, cx)),
            step: None,
            ask: None,
            detail_shown: None,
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
            card.repo = Some(repo_label(&plan.repo, ctx.scope, ctx.set, cx));
        }
        if let Some((lane, status, step, detail_shown)) = update {
            card.lane = lane;
            card.status = status;
            if let Some(step) = step {
                card.step = Some(step);
            }
            card.detail_shown = detail_shown;
            if lane != Lane::Done {
                card.outcome = None;
            }
            if lane != Lane::NeedsYou {
                card.ask = None;
            }
        }
    }
}

fn apply_report_cards(
    ctx: &BoardCtx<'_>,
    cards: &mut BTreeMap<String, Card>,
    chats: &[SessionChat],
    messages: Option<&InboxView>,
    cx: &App,
) {
    let reports = super::worker_reports(ctx.scope, chats, cx);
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
                .map(|d| repo_label(&d.checkout, ctx.scope, ctx.set, cx))
                .or_else(|| {
                    conversation
                        .as_ref()
                        .map(|c| repo_label(&c.tab.repo, ctx.scope, ctx.set, cx))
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
                detail_shown: None,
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
            card.detail_shown = None;
        } else if !matches!(card.kind, CardKind::Loop { .. }) {
            if card.lane != Lane::Done || card.status.is_empty() {
                card.status = "Report ready".into();
            }
            card.lane = Lane::Done;
            card.ask = None;
            card.detail_shown = None;
        }
        card.report = Some(report.text.clone());
    }
}

fn council_cards(
    ctx: &BoardCtx<'_>,
    workset: &str,
    chat_keys: &HashSet<String>,
    cx: &App,
) -> Vec<Card> {
    let mut councils: Vec<Card> = council::all_in(ctx.scope, cx)
        .into_iter()
        .filter_map(|run| {
            let c = run.read(cx);
            if council_mission(ctx.scope, c, cx).0 != workset {
                return None;
            }
            let total = c.live.len();
            let active = c
                .live
                .iter()
                .filter(|l| matches!(l.status, council::Status::Running))
                .count();
            let (lane, status, ask, detail_shown, outcome) =
                if let Some(reason) = c.state.paused.as_ref().filter(|_| council_paused(c)) {
                    let (full, shown) = shorten_pair(reason, &c.repo);
                    (
                        Lane::NeedsYou,
                        full.clone(),
                        Some(full),
                        Some(format!("\"{shown}\"")),
                        None,
                    )
                } else if let council::Phase::Failed(err) = &c.phase {
                    (
                        Lane::Done,
                        err.clone(),
                        None,
                        None,
                        Some(WorkerOutcome::Failed),
                    )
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
                    (Lane::Done, status, None, None, Some(outcome))
                } else {
                    let status = c.state.paused.clone();
                    let status = status.unwrap_or_else(|| "Running".into());
                    (Lane::Working, status, None, None, None)
                };
            let (done, all) = council_progress(c);
            let step = match all {
                0 => "Preparing".into(),
                _ => format!("{done} of {all} done"),
            };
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
                repo: Some(repo_label(&c.repo, ctx.scope, ctx.set, cx)),
                step: Some(step),
                ask,
                detail_shown,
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
    councils
}

fn planned_cards(
    ctx: &BoardCtx<'_>,
    workset: &str,
    primary_conductor: Option<&str>,
    cx: &App,
) -> Vec<Card> {
    let mut out = Vec::new();
    if let Some(mission) = workset::mission_view(cx, ctx.scope, workset)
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
                    .map(|r| repo_label(r, ctx.scope, ctx.set, cx)),
                step: None,
                ask: None,
                detail_shown: None,
                started: None,
                tokens: 0,
                usage: None,
                report: None,
                outcome: None,
                conversation: None,
                conductor: primary_conductor.map(str::to_owned),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_core::backend::Tool;

    #[test]
    fn card_detail_preserves_commands_and_elides_paths_before_quoting() {
        let checkout = "/Users/me/repo";
        let cmd = Tool {
            kind: Some("Bash".into()),
            title: Some("./gradlew test".into()),
            ..Tool::default()
        };
        assert_eq!(
            tool_title_pair(&cmd, checkout),
            Some(("./gradlew test".into(), "./gradlew test".into()))
        );

        let run_ask = Tool {
            kind: Some("other".into()),
            title: Some("Run /Users/me/scripts/very-long-build-and-deploy-script.sh".into()),
            ..Tool::default()
        };
        assert_eq!(
            tool_title_pair(&run_ask, checkout),
            Some((
                "Run /Users/me/scripts/very-long-build-and-deploy-script.sh".into(),
                "Run /Users/me/scripts/very-long-build-and-deploy-script.sh".into(),
            ))
        );

        let win_ask = Tool {
            kind: Some("read".into()),
            title: Some(r"D:\Shared\very\deep\folder\nested\extra\tools\check.exe".into()),
            ..Tool::default()
        };
        let (full, shown) = tool_title_pair(&win_ask, checkout).unwrap();
        assert_eq!(
            full,
            r"D:\Shared\very\deep\folder\nested\extra\tools\check.exe"
        );
        assert!(shown.starts_with(r"D:\"), "{shown}");
        assert!(shown.ends_with(r"\check.exe"), "{shown}");
        assert!(shown.contains('…'), "{shown}");
        assert!(!shown.contains('/'), "{shown}");
    }
}
