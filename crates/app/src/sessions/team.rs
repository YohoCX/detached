//! The Agents tool: who works for the mission, and its Councils with what they found.

pub(super) mod councils;
mod load;
mod messages;

use std::collections::{HashMap, HashSet};

use detached_core::council::record::Ending;
use detached_core::sessions::MAIN;
use detached_core::sessions::tasks::List as TasksList;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Task, Window, prelude::FluentBuilder,
};
use kernel::calls::{ChatAction, Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::Doc;
use kernel::inbox::Messages;
use kernel::resource::Interest;
use kernel::session::resources::Load;
use kernel::session::{Session, observe_summary};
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
use crate::{chat, council, remote, util};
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

fn leads(cx: &App) -> Vec<Card> {
    let w = Workspace::get(cx);
    match w.session_id() {
        MAIN => vec![],
        id => board::leads(w.scope().id(), id, cx),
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
        let all: Vec<_> = (cards(cx).iter().chain(&leads(cx)))
            .filter_map(|card| session_of(card, cx))
            .collect();
        for session in all {
            let id = session.entity_id();
            seen.insert(id);
            (self.followed.entry(id)).or_insert_with(|| observe_summary(&session, cx));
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
        let mut all = cards(cx);
        all.retain(|c| c.kind == CardKind::Worker);
        let tasks = self.task_list(cx);
        let fix_rows = fixers("mission.fix", cx);
        let working_cards: Vec<_> = all.iter().filter(|c| c.lane == Lane::Working).collect();
        let waiting_cards: Vec<_> = all.iter().filter(|c| c.lane == Lane::NeedsYou).collect();
        let done_count = all.iter().filter(|c| c.lane == Lane::Done).count();
        let working = working_cards.len() + fix_rows.len();
        let waiting = waiting_cards.len();
        if working == 0 && waiting == 0 && done_count == 0 {
            return None;
        }
        let mut parts = Vec::new();
        if working > 0 {
            parts.push(format!("{working} at work"));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} waiting"));
        }
        for end in ENDS {
            let ended = all.iter().filter(|c| c.lane == Lane::Done);
            match ended.filter(|c| how_ended(c) == end).count() {
                0 => {}
                n => parts.push(format!("{n} {end}")),
            }
        }
        let all_done = working == 0 && waiting == 0 && done_count > 0;
        let active_total = working + waiting;
        let mut rows: Vec<_> = working_cards
            .into_iter()
            .map(|c| worker("mission.worker", c, None, tasks, cx))
            .chain(fix_rows)
            .chain(
                waiting_cards
                    .into_iter()
                    .map(|c| worker("mission.worker", c, None, tasks, cx)),
            )
            .take(super::mission::LIMIT)
            .collect();
        if active_total > super::mission::LIMIT || done_count > 0 {
            rows.push(
                list_row("mission.team.more", "All agents")
                    .on_click(|_, w, cx| panel::open_tool(NAME, w, cx)),
            );
        }
        Some(
            section("mission.team", "Agents")
                .tip("Agents the lead started")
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
        Lane::Done => 2,
    }
}

fn session_of(card: &Card, cx: &App) -> Option<Entity<Session>> {
    let chat = card.conversation.as_ref()?;
    let own = || chat.tab.chat.as_ref()?.read(cx).current().cloned();
    chat.worker.clone().or_else(own)
}

const ENDS: [&str; 5] = ["failed", "incomplete", "interrupted", "stopped", "done"];

fn how_ended(card: &Card) -> &'static str {
    match card.ended {
        Some(Ending::Failed) => ENDS[0],
        Some(Ending::Incomplete) => ENDS[1],
        Some(Ending::Interrupted) => ENDS[2],
        Some(Ending::Cancelled) => ENDS[3],
        _ => ENDS[4],
    }
}

/// Where or how long it works, or how it ended.
fn aside(card: &Card, cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    match card.lane {
        Lane::NeedsYou => "waits".into(),
        Lane::Done if card.kind == CardKind::Lead => card.status.to_lowercase(),
        Lane::Done => how_ended(card).into(),
        Lane::Working if !scope.is_local() => remote::machine_name(&scope.machine, cx).into(),
        Lane::Working => card
            .started
            .map(|ms| util::ago(ms / 1000, util::now()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "now".into()),
    }
}

/// `team` adds what it does now and what it uses under the row instead of in its tooltip.
fn worker(
    group: &'static str,
    card: &Card,
    team: Option<&Team>,
    tasks: Option<&TasksList>,
    cx: &App,
) -> ListRow {
    let (tone, word) = match card.lane {
        Lane::NeedsYou => (Tone::Waits, "Waits for you"),
        Lane::Working => (Tone::Runs, "Works"),
        Lane::Done if card.ended == Some(Ending::Failed) => (Tone::Bad, "Failed"),
        Lane::Done if card.ended == Some(Ending::Incomplete) => (Tone::Waits, "Incomplete"),
        Lane::Done => (Tone::Dim, "Done"),
    };
    let acts = team.is_some();
    let id = gpui_kit::SharedString::from(format!("{group}.{}", card.key));
    let title = match card.kind {
        CardKind::Lead => "Lead".into(),
        CardKind::Council { .. } => card.title.clone(),
        CardKind::Worker => display_name(card, tasks, cx),
    };
    let aside_text = aside(card, cx);
    let doing = match card.lane {
        Lane::NeedsYou => card.ask.as_deref().or(Some(card.status.as_str())),
        Lane::Working => card.step.as_deref().or(Some(card.status.as_str())),
        Lane::Done if card.kind == CardKind::Lead => None,
        Lane::Done => card.report.as_deref().or(Some(card.status.as_str())),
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
    let load = team.and_then(|team| team.load(session_of(card, cx)?.read(cx), cx));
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
        Lane::Working | Lane::NeedsYou if card.kind != CardKind::Lead => {
            row.action(stopper(card.clone()))
        }
        _ => row,
    }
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
        let live = live::find_in(scope.id(), cx, repo, task, run);
        if let Some(id) = live.map(|live| live.read(cx).id()) {
            councils::stop(id, cx);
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
    /// Of the mission it is about.
    uses: Option<((ScopeId, String), Interest<Load>)>,
    /// Whether the last reading of what they use was drawn.
    drawn: bool,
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
            uses: None,
            drawn: false,
        }
    }
}

impl Render for Team {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.read_uses(cx);
        let mut all = cards(cx);
        all.sort_by_key(|card| rank(card.lane));
        let tasks = self.members.read(cx).task_list(cx);
        let leads = leads(cx);
        let row = |card: &Card| worker("team.worker", card, Some(self), tasks, cx);
        let mut workers: Vec<_> = leads
            .iter()
            .map(|card| match leads.len() {
                1 => row(card),
                _ => row(card).beside(card.title.clone()),
            })
            .collect();
        let mut councils = Vec::new();
        for card in &all {
            match card.kind {
                CardKind::Council { .. } => councils.push(row(card)),
                _ => workers.push(row(card)),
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
                        let agents = section("team.workers", "Agents").rows(workers);
                        d.child(match self.sum(cx) {
                            Some((sum, tip)) => agents.summary(sum).tip(tip),
                            None => agents,
                        })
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
