//! The Agents tool: who works for the mission, and its Councils with what they found.

mod councils;
mod messages;

use std::collections::{HashMap, HashSet};

use detached_core::os::ProcessUsage;
use detached_core::sessions::MAIN;
use detached_core::sessions::tasks::List as TasksList;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Task, Window, prelude::FluentBuilder,
};
use kernel::calls::{ChatAction, CouncilAction, Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::inbox::Messages;
use kernel::resource::Interest;
use kernel::session::Session;
use kernel::session::resources::Usage;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, scroll};
use kit::controls::{Button, button, dot, icon_button};
use kit::patterns::{ListRow, Section, empty, list_row, section};
use kit::tokens::space;

use crate::chat::board::{self, Card, CardKind, Lane};
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::window::confirm;
use crate::{chat, council, util, waiting};
use councils::Councils;

pub(super) const NAME: &str = "team";

pub(super) fn register(cx: &mut App) {
    let tool = ToolSpec {
        name: NAME,
        id: "tab.team",
        title: "Agents",
        icon: Icon::Agent,
        shelf: Shelf::Add(20),
        action: Some("chat.workers"),
        badge: Some(badge),
        view: |_, cx| cx.new(Team::new).into(),
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, tool);
}

/// How many work now.
fn badge(cx: &App) -> Option<Badge> {
    let n = cards(cx).iter().filter(|c| c.lane == Lane::Working).count();
    (n > 0).then_some(Badge::Count(n))
}

fn cards(cx: &App) -> Vec<Card> {
    let w = Workspace::get(cx);
    match w.session_id() {
        MAIN => vec![],
        id => board::cards(w.scope().id(), id, cx),
    }
}

/// Whether anyone works or worked for the mission.
pub(super) fn any(cx: &App) -> bool {
    !cards(cx).is_empty()
}

/// Follows everyone who works for the mission.
pub(super) struct Members {
    scope: ScopeId,
    tasks: Interest<Tasks>,
    followed: HashMap<EntityId, Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Members {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let scope = Workspace::get(cx).scope().clone();
            let tasks = Interest::view(tasks::get(cx, scope.clone()), cx);
            let mut this = Self {
                scope: scope.id().clone(),
                tasks,
                followed: HashMap::new(),
                _subscriptions: vec![
                    chat::observe_open(cx),
                    live::observe_runs(cx),
                    fixes::observe_runs(cx),
                    cx.observe(&Messages::global(cx), |this: &mut Self, _, cx| {
                        this.follow(cx)
                    }),
                    Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
                ],
            };
            this.follow(cx);
            this
        })
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        if self.scope != *scope.id() {
            self.scope = scope.id().clone();
            self.tasks = Interest::view(tasks::get(cx, scope), cx);
        }
        let mut seen = HashSet::new();
        let all: Vec<_> = (cards(cx).iter())
            .filter_map(|card| session_of(card, cx))
            .collect();
        for session in all {
            let id = session.entity_id();
            seen.insert(id);
            (self.followed.entry(id))
                .or_insert_with(|| cx.observe(&session, |_, _, cx| cx.notify()));
        }
        self.followed.retain(|id, _| seen.contains(id));
        cx.notify();
    }

    fn task_list<'a>(&self, cx: &'a App) -> Option<&'a TasksList> {
        let all = self.tasks.loaded(cx)?.value.as_ref()?;
        let id = Workspace::get(cx).session_id();
        (id != MAIN).then(|| all.get(id)).flatten()
    }

    /// Active agents (working, then waiting), with done counted in the heading.
    pub fn group(&self, cx: &App) -> Option<Section> {
        let all = cards(cx);
        let tasks = self.task_list(cx);
        let fix_rows = fixers("mission.fix", cx);
        let working_cards: Vec<_> = all.iter().filter(|c| c.lane == Lane::Working).collect();
        let waiting_cards: Vec<_> = all.iter().filter(|c| c.lane == Lane::NeedsYou).collect();
        let done_count = all.iter().filter(|c| c.lane == Lane::Done).count();
        let planned_count = all.iter().filter(|c| c.lane == Lane::Planned).count();
        let working = working_cards.len() + fix_rows.len();
        let waiting = waiting_cards.len();
        if working == 0 && waiting == 0 && done_count == 0 && planned_count == 0 {
            return None;
        }
        let mut parts = Vec::new();
        if working > 0 {
            parts.push(format!("{working} at work"));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} waiting"));
        }
        if done_count > 0 {
            parts.push(format!("{done_count} done"));
        }
        if parts.is_empty() && planned_count > 0 {
            parts.push(format!("{planned_count} planned"));
        }
        let all_done = working == 0 && waiting == 0 && planned_count == 0 && done_count > 0;
        let active_total = working + waiting;
        let mut rows: Vec<_> = working_cards
            .into_iter()
            .map(|c| worker("mission.worker", c, false, tasks, cx))
            .chain(fix_rows)
            .chain(
                waiting_cards
                    .into_iter()
                    .map(|c| worker("mission.worker", c, false, tasks, cx)),
            )
            .take(super::mission::LIMIT)
            .collect();
        if active_total > super::mission::LIMIT || done_count > 0 || planned_count > 0 {
            rows.push(
                list_row("mission.team.more", "All agents")
                    .on_click(|_, w, cx| panel::open_tool(NAME, w, cx)),
            );
        }
        Some(
            section("mission.team", "Agents")
                .tip("Agents the lead started, and Councils")
                .summary(parts.join(", "))
                .folded(super::mission::folded("agents", all_done, cx))
                .on_fold(|to, w, cx| super::mission::set_folded("agents", to, w, cx))
                .rows(rows),
        )
    }
}

fn brief_header(line: &str) -> bool {
    line.starts_with("Checkout:") || line.starts_with("Mission:")
}

fn clean_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !brief_header(line) && *line != "Worker detached")
}

/// Names an agent by its task, else its chat title, never a `Checkout:` or `Mission:` brief header.
pub(super) fn agent_name(
    task_title: Option<&str>,
    chat_title: Option<&str>,
    brief: Option<&str>,
) -> String {
    task_title
        .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
        .or_else(|| chat_title.and_then(clean_line))
        .or_else(|| brief.and_then(clean_line))
        .unwrap_or("Agent")
        .to_owned()
}

fn task_title_for<'a>(key: &str, tasks: Option<&'a TasksList>) -> Option<&'a str> {
    tasks?.tasks.iter().find_map(|t| {
        let matches = t.by.as_deref() == Some(key)
            || t.run.as_ref().and_then(|r| r.worker.as_deref()) == Some(key);
        matches.then_some(t.title.as_str())
    })
}

fn display_name(card: &Card, tasks: Option<&TasksList>, cx: &App) -> String {
    let task = task_title_for(&card.key, tasks);
    let chat_title = kernel::chat::title_of(&card.key, cx).or_else(|| {
        let chat = card.conversation.as_ref()?;
        chat.tab
            .chat
            .as_ref()
            .and_then(|c| c.read(cx).title(cx))
            .or_else(|| chat.past.as_ref().and_then(|(.., t)| t.as_deref()))
    });
    let scope = Workspace::get(cx).scope().id();
    let dispatch_brief = Messages::in_scope(scope, cx)
        .and_then(|m| m.saved.dispatches.get(&card.key))
        .map(|d| d.brief.as_str());
    let brief = card
        .conversation
        .as_ref()
        .map(|c| c.topic(cx))
        .or(dispatch_brief)
        .unwrap_or(&card.title);
    agent_name(task, chat_title, Some(brief))
}

fn rank(lane: Lane) -> u8 {
    match lane {
        Lane::Working => 0,
        Lane::NeedsYou => 1,
        Lane::Planned => 2,
        Lane::Done => 3,
    }
}

fn session_of(card: &Card, cx: &App) -> Option<Entity<Session>> {
    let chat = card.conversation.as_ref()?;
    let own = || chat.tab.chat.as_ref()?.read(cx).current().cloned();
    chat.worker.clone().or_else(own)
}

/// Where or how long it works, or how it ended.
fn aside(card: &Card, cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    match card.lane {
        Lane::Planned => "later".into(),
        Lane::NeedsYou => "waits".into(),
        Lane::Done if card.status == "Failed" => "failed".into(),
        Lane::Done if card.status == "Cancelled" => "stopped".into(),
        Lane::Done => "done".into(),
        Lane::Working if !scope.is_local() => waiting::machine_name(Some(scope), cx),
        Lane::Working => card
            .started
            .map(|ms| util::ago(ms / 1000, util::now()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "now".into()),
    }
}

/// `acts` adds what it does now under the row instead of in its tooltip.
fn worker(
    group: &'static str,
    card: &Card,
    acts: bool,
    tasks: Option<&TasksList>,
    cx: &App,
) -> ListRow {
    let (tone, word) = match card.lane {
        Lane::NeedsYou => (Tone::Waits, "Waits for you"),
        Lane::Working => (Tone::Runs, "Works"),
        Lane::Done if card.status == "Failed" => (Tone::Bad, "Failed"),
        Lane::Planned | Lane::Done => (Tone::Dim, "Done"),
    };
    let id = gpui_kit::SharedString::from(format!("{group}.{}", card.key));
    let (title, aside_text) = match (&card.kind, acts) {
        (
            CardKind::Council {
                repo, task, run, ..
            },
            false,
        ) => {
            let progress = (card.lane == Lane::Working).then(|| {
                let scope = Workspace::get(cx).scope().id();
                live::find_in(scope, cx, repo, task, run).map(|c| {
                    match crate::council::council_progress(c.read(cx)) {
                        (_, 0) => "preparing".into(),
                        (done, all) => format!("{done} of {all} done"),
                    }
                })
            });
            let right = progress.flatten().unwrap_or_else(|| aside(card, cx));
            ("Council".into(), right)
        }
        (CardKind::Council { .. }, true) => (card.title.clone(), aside(card, cx)),
        _ => (display_name(card, tasks, cx), aside(card, cx)),
    };
    let doing = match card.lane {
        Lane::NeedsYou => card.ask.as_deref().or(Some(card.status.as_str())),
        Lane::Working => card.step.as_deref().or(Some(card.status.as_str())),
        Lane::Planned | Lane::Done => card.report.as_deref().or(Some(card.status.as_str())),
    };
    let doing = doing.and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()));
    let tip = match doing.filter(|&d| !acts && d != title) {
        Some(d) => format!("{title}\n{d}"),
        None => title.clone(),
    };
    let row = list_row(id, title)
        .tip(tip)
        .leading(dot(tone, word))
        .aside(aside_text.clone());
    let now = card.step.as_ref().and(doing);
    let now = now.filter(|&d| !acts && card.lane == Lane::Working && d != aside_text);
    let row = match now {
        Some(d) => row.beside(d.to_owned()),
        None => row,
    };
    let act = doing.filter(|_| acts).map(str::to_owned);
    let used =
        (acts && card.tokens > 0).then(|| format!("{} tokens", kit::fmt::tokens(card.tokens)));
    let load = session_of(card, cx).filter(|_| acts);
    let load = load.and_then(|s| Some(load_text(&s.read(cx).resources(cx)?)));
    let under: Vec<_> = act
        .into_iter()
        .chain(card.repo.clone())
        .chain(used)
        .chain(load)
        .collect();
    let row = match acts {
        true => row.under(under.join(" · ")),
        false => row,
    };
    let opened = card.clone();
    let row = row.on_click(move |_, w, cx| open(&opened, w, cx));
    match card.lane {
        Lane::Working | Lane::NeedsYou => row.action(stopper(card.clone())),
        Lane::Planned | Lane::Done => row,
    }
}

fn load_text(load: &Usage) -> String {
    let ProcessUsage {
        cpu_percent,
        memory_bytes,
        partial,
        ..
    } = load.process;
    let memory = if memory_bytes == 0 && partial {
        "unavailable".into()
    } else if memory_bytes >= 1 << 30 {
        format!("{:.1} GiB", memory_bytes as f64 / (1_u64 << 30) as f64)
    } else if memory_bytes > 0 && memory_bytes < 1 << 20 {
        "<1 MiB".into()
    } else {
        format!("{:.0} MiB", memory_bytes as f64 / (1_u64 << 20) as f64)
    };
    let partial = if partial { "Partial · " } else { "" };
    let shared = if load.shared { "Shared · " } else { "" };
    let cpu = cpu_percent.map_or_else(String::new, |cpu| format!("CPU {cpu}% · "));
    format!("{partial}{shared}{cpu}Memory {memory}")
}

fn open(card: &Card, window: &mut Window, cx: &mut App) {
    if let Some(chat) = &card.conversation {
        chat.open(cx);
    } else if let Some(doc) = council_doc(card) {
        panel::open_doc(doc, window, cx);
    } else {
        panel::open_tool(NAME, window, cx);
    }
}

fn council_doc(card: &Card) -> Option<Doc> {
    let CardKind::Council {
        repo, task, run, ..
    } = &card.kind
    else {
        return None;
    };
    Some(Doc::Council {
        repo: repo.clone(),
        task: task.clone(),
        round: run.clone(),
    })
}

fn stopper(card: Card) -> Button {
    icon_button("stop", Icon::Stop, "Stop").on_click(move |_, w, cx| stop(&card, w, cx))
}

fn report(done: Task<detached_core::error::Result<()>>, cx: &App) {
    super::mission::acts::report(done, cx);
}

/// Stops a worker or a Council; a worker that others depend on asks first.
fn stop(card: &Card, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    if let CardKind::Council {
        repo, task, run, ..
    } = &card.kind
    {
        let all = live::all_in(scope.id(), cx).into_iter();
        let mut all = all.map(|live| live.read(cx));
        if let Some(live) = all.find(|r| r.repo == *repo && r.task == *task && r.run == *run) {
            report(scope.council_action(cx, live.id(), CouncilAction::Stop), cx);
        }
        return;
    }
    let Some(session) = session_of(card, cx) else {
        return;
    };
    let chat = card.conversation.as_ref().and_then(|c| c.tab.chat.clone());
    let with = kernel::inbox::stop_preview(cx, session.read(cx));
    if with.is_empty() {
        halt(&scope, chat, &session, cx);
        return;
    }
    let title = "Stop it with the agents under it?";
    let answer = confirm("team.stop", title, with.join("\n"), ("Stop all", |_, _| ()));
    let answer = answer.answer(window, cx);
    crate::spawn_window(window, cx, async move |cx| {
        if answer.await.is_ok() {
            cx.update(|_, cx| {
                if kernel::inbox::stop_preview(cx, session.read(cx)) == with {
                    halt(&scope, chat, &session, cx);
                } else {
                    let words = "Others joined meanwhile. Stop it again to see them.";
                    kernel::activity::say(words, true, cx);
                }
            })
            .ok();
        }
    })
    .detach();
}

fn halt(scope: &Scope, chat: Option<Entity<chat::Chat>>, session: &Entity<Session>, cx: &mut App) {
    let entry = session.read(cx).entry_id().to_owned();
    match chat {
        Some(chat) => chat::command(&chat, ChatAction::Stop { entry }, cx),
        None => report(scope.stop_agent(cx, entry), cx),
    }
}

/// Agents that repair what a Council found.
fn fixers(group: &'static str, cx: &App) -> Vec<ListRow> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let session = w.session_id();
    let rows = fixes::all_in(scope, cx);
    rows.filter(|fix| {
        let f = fix.read(cx);
        f.phase.active() && kernel::council::owner::fix_mission(scope, f, cx).0 == session
    })
    .enumerate()
    .map(|(i, fix)| {
        let f = fix.read(cx);
        let at = (
            f.repo.clone(),
            f.task.clone(),
            f.run.clone(),
            f.finding.clone(),
        );
        list_row((group, i), f.task.clone())
            .leading(dot(Tone::Runs, "Works"))
            .aside("repairs")
            .on_click(move |_, _, cx| {
                let (repo, task, round, id) = &at;
                council::show_finding(repo, task, round, Some(id), cx);
            })
    })
    .collect()
}

struct Team {
    members: Entity<Members>,
    councils: Councils,
    _subscriptions: [Subscription; 2],
}

impl Team {
    fn new(cx: &mut Context<Self>) -> Self {
        let members = Members::new(cx);
        let mut councils = Councils::default();
        councils.follow(cx);
        Self {
            _subscriptions: [
                cx.observe(&members, |_, _, cx| cx.notify()),
                Workspace::observe(cx, |this: &mut Self, cx| {
                    this.councils.follow(cx);
                    cx.notify();
                }),
            ],
            councils,
            members,
        }
    }
}

impl Render for Team {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut all = cards(cx);
        all.sort_by_key(|card| rank(card.lane));
        let tasks = self.members.read(cx).task_list(cx);
        let mut workers = Vec::new();
        let mut councils = Vec::new();
        for card in &all {
            let row = worker("team.worker", card, true, tasks, cx);
            match card.kind {
                CardKind::Council { .. } => councils.push(row),
                _ => workers.push(row),
            }
        }
        workers.extend(fixers("team.fix", cx));
        let found = self.councils.findings(cx);
        let messages = messages::rows(cx);
        let bare =
            workers.is_empty() && councils.is_empty() && found.is_empty() && messages.is_empty();
        let ask = || {
            button("team.council", "Ask a Council").on_click(|_, w, cx| {
                panel::open_tool("council", w, cx);
            })
        };
        column()
            .id("team")
            .test_support()
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .when(bare, |d| {
                d.child(empty("Nobody works for this mission yet.").button(ask()))
            })
            .when(!bare, |d| {
                let councils = councils.into_iter().chain(found);
                let groups = column()
                    .gap(space::LG)
                    .pb(space::MD)
                    .when(!workers.is_empty(), |d| {
                        d.child(section("team.workers", "Workers").rows(workers))
                    })
                    .when(!messages.is_empty(), |d| {
                        d.child(section("team.messages", "Messages").rows(messages))
                    })
                    .child(
                        section("team.councils", "Councils")
                            .action(ask())
                            .rows(councils),
                    );
                d.child(scroll("team.all", groups))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_of_an_agent_is_told_with_its_flags() {
        let told = |cpu_percent, memory_bytes, partial, shared| {
            load_text(&Usage {
                process: ProcessUsage {
                    cpu_percent,
                    memory_bytes,
                    partial,
                },
                shared,
            })
        };
        assert_eq!(
            told(Some(42), 64 << 20, false, false),
            "CPU 42% · Memory 64 MiB"
        );
        assert_eq!(
            told(None, 0, true, true),
            "Partial · Shared · Memory unavailable"
        );
        assert_eq!(
            told(Some(12), 3 << 29, false, false),
            "CPU 12% · Memory 1.5 GiB"
        );
    }

    #[test]
    fn agent_name_prefers_task_then_chat_and_skips_brief_headers() {
        assert_eq!(
            agent_name(
                Some("Search finds words"),
                Some("Other title"),
                Some("Checkout: /repo\nMission: Work\n\nBody"),
            ),
            "Search finds words"
        );
        assert_eq!(
            agent_name(
                None,
                Some("The docs describe the index"),
                Some("Checkout: /repo"),
            ),
            "The docs describe the index"
        );
        assert_eq!(
            agent_name(
                None,
                Some("Checkout: /repo"),
                Some("Checkout: /repo\nMission: Retry\n\nIndex the markdown files"),
            ),
            "Index the markdown files"
        );
        assert_eq!(
            agent_name(None, None, Some("Checkout: /repo\nMission: Retry")),
            "Agent"
        );
        assert_eq!(
            agent_name(None, Some("Worker detached"), Some("Worker detached")),
            "Agent"
        );
    }
}
