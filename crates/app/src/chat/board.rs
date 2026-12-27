use std::collections::{BTreeMap, HashSet};

use detached_core::council::record::Ending;
use detached_core::inbox::WorkerOutcome;
use detached_core::sessions::Workset;
use gpui_kit::App;
use kernel::calls::ScopeId;
use kernel::chat::State as ChatState;
use kernel::council::live as council;
use kernel::council::owner::council_mission;
use kernel::inbox::View as InboxView;
use kernel::session::{Answer, Item, Session, State};
use kernel::workspace::Workspace;

use super::SessionChat;
use crate::council::{council_paused, council_progress};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Working,
    NeedsYou,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardKind {
    Lead,
    Worker,
    Council {
        repo: String,
        task: String,
        run: String,
        active: usize,
        total: usize,
    },
}

#[derive(Clone)]
pub struct Card {
    pub key: String,
    pub kind: CardKind,
    pub lane: Lane,
    pub title: String,
    pub status: String,
    /// How it ended, once it is done.
    pub ended: Option<Ending>,
    pub repo: Option<String>,
    pub step: Option<String>,
    pub ask: Option<String>,
    pub(crate) detail_shown: Option<String>,
    /// When work began, in Unix milliseconds.
    pub started: Option<i64>,
    pub tokens: u64,
    pub usage: Option<(u64, u64)>,
    pub report: Option<String>,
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

fn ending(outcome: WorkerOutcome) -> Ending {
    match outcome {
        WorkerOutcome::Completed => Ending::Done,
        WorkerOutcome::Failed => Ending::Failed,
        WorkerOutcome::Cancelled => Ending::Cancelled,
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
    let name = w.name_of_in(scope, origin).to_owned();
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

impl<'a> BoardCtx<'a> {
    fn new(scope: &'a ScopeId, workset: &str, cx: &'a App) -> Self {
        let mut sets = Workspace::get(cx).sessions_in(scope).iter();
        let set = sets.find(|s| s.id == workset);
        Self { scope, set }
    }
}

/// The mission's own chats that an agent is open in.
pub fn leads(scope: &ScopeId, workset: &str, cx: &App) -> Vec<Card> {
    let ctx = BoardCtx::new(scope, workset, cx);
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    let chats = super::chats_of(scope, workset, cx);
    let leads = chats.iter().filter(|chat| chat.conductor);
    let leads = leads.filter_map(|chat| {
        let own = chat.tab.chat.as_ref()?.read(cx);
        let card = agent_card(&ctx, chat, own.current()?.read(cx), messages, cx);
        let (status, ended) = match card.lane {
            Lane::Done if own.state(cx) == ChatState::Failed => {
                ("Failed".into(), Some(Ending::Failed))
            }
            Lane::Done => ("Idle".into(), None),
            _ => (card.status, None),
        };
        Some(Card {
            kind: CardKind::Lead,
            repo: None,
            status,
            ended,
            ..card
        })
    });
    leads.collect()
}

pub fn cards(scope: &ScopeId, workset: &str, cx: &App) -> Vec<Card> {
    let ctx = BoardCtx::new(scope, workset, cx);
    let chats = super::chats_of(scope, workset, cx);
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    let chat_keys: HashSet<String> = chats.iter().map(|c| c.key(cx)).collect();
    let mut cards = worker_cards(&ctx, &chats, messages, cx);
    apply_report_cards(&ctx, &mut cards, &chats, messages, cx);
    let mut out: Vec<Card> = cards.into_values().collect();
    out.extend(council_cards(&ctx, workset, &chat_keys, cx));
    out
}

fn worker_cards(
    ctx: &BoardCtx<'_>,
    chats: &[SessionChat],
    messages: Option<&InboxView>,
    cx: &App,
) -> BTreeMap<String, Card> {
    let workers = chats.iter().filter_map(|chat| {
        let worker = chat.worker.as_ref()?.read(cx);
        Some((chat.key(cx), agent_card(ctx, chat, worker, messages, cx)))
    });
    workers.collect()
}

fn agent_card(
    ctx: &BoardCtx<'_>,
    chat: &SessionChat,
    worker: &Session,
    messages: Option<&InboxView>,
    cx: &App,
) -> Card {
    let id = chat.key(cx);
    let dispatch = messages.and_then(|m| m.saved.dispatches.get(&id));
    let repo_path = dispatch.map_or(worker.spec.repo.as_str(), |d| d.checkout.as_str());
    let (lane, status, ask, why_shown) = if worker.is_waiting() {
        let (full, shown) = waiting_reason(worker, repo_path);
        (
            Lane::NeedsYou,
            full.clone(),
            Some(full),
            Some(format!("\"{shown}\"")),
        )
    } else if worker.state == State::Starting {
        (Lane::Working, "Starting".into(), None, None)
    } else if worker.busy() && worker.state != State::Running {
        let raw = worker
            .failure
            .as_ref()
            .map_or("Goes on by itself", |failure| failure.text.as_str());
        let (full, shown) = shorten_pair(raw, repo_path);
        (Lane::Working, full, None, Some(shown))
    } else if worker.busy() {
        (Lane::Working, "Working".into(), None, None)
    } else {
        let how = outcome_label(worker.worker_outcome());
        (Lane::Done, how.into(), None, None)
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
        Lane::Done => None,
    };
    let started = dispatch
        .and_then(|d| d.started_at)
        .map(to_ms)
        .or_else(|| worker.turn_began_ms());
    Card {
        key: id,
        kind: CardKind::Worker,
        lane,
        title: chat.title(cx),
        status,
        ended: (lane == Lane::Done).then(|| ending(worker.worker_outcome())),
        repo: Some(repo_label(repo_path, ctx.scope, ctx.set, cx)),
        step,
        ask,
        detail_shown,
        started,
        tokens: worker.tokens,
        usage: worker.usage,
        report: None,
        conversation: Some(chat.clone()),
        conductor: dispatch.map(|d| d.conductor.clone()),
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
                ended: None,
                repo,
                step: None,
                ask: None,
                detail_shown: None,
                started: dispatch.and_then(|d| d.started_at).map(to_ms),
                tokens: 0,
                usage: None,
                report: None,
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
            card.ended = Some(ending(worker.outcome));
            card.lane = Lane::Done;
            card.ask = None;
            card.detail_shown = None;
        } else {
            if card.lane != Lane::Done || card.status.is_empty() {
                card.status = "Report ready".into();
            }
            card.lane = Lane::Done;
            card.ask = None;
            card.detail_shown = None;
        }
        card.report = Some(report.said().to_owned());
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
            let (lane, status, ask, detail_shown, report) =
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
                    let failed = Ending::Failed.word().into();
                    (Lane::Done, failed, None, None, Some(err.clone()))
                } else if matches!(c.phase, council::Phase::Ended) {
                    let status = c.state.ending().map_or("Ended", Ending::word).into();
                    let words = council::ended(&c.state);
                    (Lane::Done, status, None, None, Some(words))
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
                ended: match c.phase {
                    council::Phase::Failed(_) => Some(Ending::Failed),
                    _ => c.state.ending(),
                },
                repo: Some(repo_label(&c.repo, ctx.scope, ctx.set, cx)),
                step: Some(step),
                ask,
                detail_shown,
                started: (c.state.at > 0).then_some(c.state.at),
                tokens: c.tokens(cx),
                usage: None,
                report,
                conversation: None,
                conductor,
            })
        })
        .collect();
    councils.sort_by(|a, b| a.key.cmp(&b.key));
    councils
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
