//! The Team tool: who works for the mission, and its Councils with what they found.

mod councils;
mod messages;

use std::collections::{HashMap, HashSet};

use detached_core::os::ProcessUsage;
use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    PromptLevel, Render, Styled, Subscription, Task, Window, prelude::FluentBuilder,
};
use kernel::calls::{ChatAction, CouncilAction, Scope};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::inbox::Messages;
use kernel::session::Session;
use kernel::session::resources::Usage;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, scroll};
use kit::controls::{Button, button, dot, icon_button};
use kit::patterns::{ListRow, Section, empty, list_row, section};
use kit::tokens::space;

use crate::chat::board::{self, Card, CardKind, Lane};
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::{chat, council, util, waiting};
use councils::Councils;

pub(super) const NAME: &str = "team";

/// Those who ended show in the mission until there are more of them.
const ENDED: usize = 3;

pub(super) fn register(cx: &mut App) {
    let tool = ToolSpec {
        name: NAME,
        id: "tab.team",
        title: "Team",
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

/// Follows everyone who works for the mission.
pub(super) struct Members {
    followed: HashMap<EntityId, Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Members {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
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

    /// Who works, with the last ones who are done; none when nobody ever did.
    pub fn group(&self, cx: &App) -> Option<Section> {
        let mut all = cards(cx);
        all.sort_by_key(|card| rank(card.lane));
        let ended = all.iter().filter(|c| c.lane == Lane::Done).count();
        let more = ended.saturating_sub(ENDED);
        all.truncate(all.len() - more);
        let rows = all
            .iter()
            .map(|card| worker("mission.worker", card, false, cx));
        let mut rows: Vec<_> = rows.chain(fixers("mission.fix", cx)).collect();
        if more > 0 {
            let all = list_row("mission.team.more", format!("{more} more done"))
                .leading(dot(Tone::Dim, "Done"))
                .on_click(|_, w, cx| panel::open_tool(NAME, w, cx));
            rows.push(all);
        }
        (!rows.is_empty()).then(|| section("mission.team", "Team").rows(rows))
    }
}

fn rank(lane: Lane) -> u8 {
    match lane {
        Lane::NeedsYou => 0,
        Lane::Working => 1,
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
        Lane::Working => {
            let began = card.started.map(|ms| util::ago(ms / 1000, util::now()));
            began.unwrap_or_else(|| "works".into())
        }
    }
}

/// `acts` adds what it does now.
fn worker(group: &'static str, card: &Card, acts: bool, cx: &App) -> ListRow {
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
        _ => (util::first_line(&card.title), aside(card, cx)),
    };
    let row = list_row(id, title)
        .leading(dot(tone, word))
        .aside(aside_text);
    let act = match card.lane {
        Lane::NeedsYou => card.ask.as_ref().or(Some(&card.status)),
        Lane::Working => card.step.as_ref().or(Some(&card.status)),
        Lane::Planned | Lane::Done => card.report.as_ref().or(Some(&card.status)),
    };
    let act = act.filter(|_| acts).map(|act| util::first_line(act));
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
    let answer = window.prompt(
        PromptLevel::Warning,
        "Stop them all?",
        Some(&with.join("\n")),
        &["Cancel", "Stop all"],
        cx,
    );
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(answer.await, Ok(1)) {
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
    _members: Entity<Members>,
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
            _members: members,
        }
    }
}

impl Render for Team {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut all = cards(cx);
        all.sort_by_key(|card| rank(card.lane));
        let mut workers = Vec::new();
        let mut councils = Vec::new();
        for card in &all {
            let row = worker("team.worker", card, true, cx);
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
}
