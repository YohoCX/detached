use std::cmp::Reverse;
use std::collections::HashMap;
use std::rc::Rc;

use detached_core::inbox::WorkerOutcome;
use detached_core::sessions::tasks::Task as SessionTask;
use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, PromptLevel, Role, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, relative,
};
use kernel::activity::Activity;
use kernel::calls::{ChatAction, CouncilAction, ScopeId};
use kernel::council::live as council;
use kernel::doc::Doc;
use kernel::inbox::Messages;
use kernel::session::plan_loop::{self, StepState};
use kernel::session::{Answer, Item, Session};
use kernel::waiting::{Kind as WaitingKind, Waiting};
use kernel::workset::{AssignmentKind, MissionStage, MissionView};

use super::Overview;
use crate::chat::board::{self, Card, CardKind, Lane};
use crate::shell::popups::{NoteOpen, QuickLookItem, ask_sheet, open_quick_look};
use crate::{chat, dock, keymap, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Signal, radius, space, text, theme, tree};

const LANES: [Lane; 4] = [Lane::Planned, Lane::Working, Lane::NeedsYou, Lane::Done];

#[derive(Default)]
pub(super) struct State {
    pub(super) lane: usize,
    pub(super) selected: Option<String>,
    pub(super) index: usize,
    pub(super) conductor_filter: Option<String>,
    pub(super) done_expanded: bool,
    watches: HashMap<EntityId, Subscription>,
}

pub(super) struct Snapshot {
    pub(super) conductors: Vec<chat::SessionChat>,
    pub(super) multi_conductor: bool,
    pub(super) filter: Option<String>,
    pub(super) lanes: [Vec<Card>; 4],
    pub(super) rail_cards: Vec<Card>,
    pub(super) done_total: usize,
    pub(super) total_cards: usize,
}

impl Snapshot {
    pub(super) fn build(
        scope: &ScopeId,
        workset: &str,
        chats: &[chat::SessionChat],
        state: &State,
        cx: &App,
    ) -> Self {
        let conductors: Vec<_> = chats.iter().filter(|c| c.conductor).cloned().collect();
        let multi_conductor = conductors.len() > 1;
        let filter = state
            .conductor_filter
            .as_ref()
            .filter(|cid| conductors.iter().any(|c| c.key(cx) == **cid))
            .cloned();
        let all = board::cards(scope, workset, cx);
        let total_cards = all.len();
        let mut lanes: [Vec<Card>; 4] = Default::default();
        for card in all {
            if let Some(cid) = &filter
                && card.conductor.as_deref() != Some(cid.as_str())
            {
                continue;
            }
            let idx = match card.lane {
                Lane::Planned => 0,
                Lane::Working => 1,
                Lane::NeedsYou => 2,
                Lane::Done => 3,
            };
            lanes[idx].push(card);
        }
        lanes[3].sort_by(|a, b| {
            Reverse(a.started)
                .cmp(&Reverse(b.started))
                .then(a.key.cmp(&b.key))
        });
        let rail_cards = lanes[1]
            .iter()
            .chain(&lanes[2])
            .chain(&lanes[3])
            .cloned()
            .collect();
        let done_total = lanes[3].len();
        if !state.done_expanded {
            lanes[3].clear();
        }
        Self {
            conductors,
            multi_conductor,
            filter,
            lanes,
            rail_cards,
            done_total,
            total_cards,
        }
    }

    pub(super) fn lane_len(&self, lane: usize) -> usize {
        if lane == 0 {
            self.conductors.len()
        } else {
            self.lanes.get(lane - 1).map_or(0, Vec::len)
        }
    }

    fn item_key(&self, lane: usize, idx: usize, cx: &App) -> Option<String> {
        if lane == 0 {
            self.conductors.get(idx).map(|c| c.key(cx))
        } else {
            self.lanes.get(lane - 1)?.get(idx).map(|c| c.key.clone())
        }
    }

    fn find_key(&self, key: &str, lane_hint: usize, cx: &App) -> Option<(usize, usize)> {
        if lane_hint == 0
            && let Some(i) = self.conductors.iter().position(|c| c.key(cx) == key)
        {
            return Some((0, i));
        }
        if lane_hint > 0
            && let Some(cards) = self.lanes.get(lane_hint - 1)
            && let Some(i) = cards.iter().position(|c| c.key == key)
        {
            return Some((lane_hint, i));
        }
        for (li, cards) in self.lanes.iter().enumerate() {
            if let Some(i) = cards.iter().position(|c| c.key == key) {
                return Some((li + 1, i));
            }
        }
        self.conductors
            .iter()
            .position(|c| c.key(cx) == key)
            .map(|i| (0, i))
    }

    pub(super) fn resolve(&self, state: &State, cx: &App) -> Option<(usize, usize)> {
        if let Some(key) = &state.selected
            && let Some(pos) = self.find_key(key, state.lane, cx)
        {
            return Some(pos);
        }
        let len = self.lane_len(state.lane);
        if state.selected.is_some() && len > 0 {
            return Some((state.lane, state.index.min(len - 1)));
        }
        for lane in [1, 2, 3, 4, 0] {
            if self.lane_len(lane) > 0 {
                return Some((lane, 0));
            }
        }
        None
    }

    fn first_for_conductor(&self, cid: &str) -> Option<(usize, usize)> {
        for lane in [3, 2, 1, 4] {
            if let Some(i) = self.lanes[lane - 1]
                .iter()
                .position(|c| c.conductor.as_deref() == Some(cid))
            {
                return Some((lane, i));
            }
        }
        None
    }
}

impl State {
    pub(super) fn observe(&mut self, snap: &Snapshot, cx: &mut Context<Overview>) {
        let mut live: HashMap<EntityId, &Entity<Session>> = HashMap::new();
        for cards in &snap.lanes {
            for card in cards {
                if let Some(worker) = card.conversation.as_ref().and_then(|c| c.worker.as_ref()) {
                    live.insert(worker.entity_id(), worker);
                }
            }
        }
        self.watches.retain(|id, _| live.contains_key(id));
        for (id, worker) in live {
            self.watches
                .entry(id)
                .or_insert_with(|| cx.observe(worker, |_, _, cx| cx.notify()));
        }
    }

    pub(super) fn select(&mut self, lane: usize, idx: usize, snap: &Snapshot, cx: &App) {
        self.lane = lane;
        self.index = idx;
        self.selected = snap.item_key(lane, idx, cx);
        if lane == 0 && snap.multi_conductor {
            self.conductor_filter = self.selected.clone();
        }
    }

    pub(super) fn focus_from_action(
        &mut self,
        conductor: Option<String>,
        scope: &ScopeId,
        workset: &str,
        chats: &[chat::SessionChat],
        cx: &App,
    ) {
        let multi = chats.iter().filter(|c| c.conductor).count() > 1;
        if let Some(cid) = conductor {
            if multi && chats.iter().any(|c| c.conductor && c.key(cx) == cid) {
                self.conductor_filter = Some(cid.clone());
            }
            let snap = Snapshot::build(scope, workset, chats, self, cx);
            if let Some((lane, idx)) = snap.first_for_conductor(&cid) {
                self.lane = lane;
                self.index = idx;
                self.selected = snap.item_key(lane, idx, cx);
                return;
            }
            if let Some((lane, idx)) = snap.find_key(&cid, 0, cx) {
                self.lane = lane;
                self.index = idx;
                self.selected = snap.item_key(lane, idx, cx);
                return;
            }
        }
        let snap = Snapshot::build(scope, workset, chats, self, cx);
        for lane in [2, 3, 1, 4, 0] {
            if snap.lane_len(lane) > 0 {
                self.lane = lane;
                self.index = 0;
                self.selected = snap.item_key(lane, 0, cx);
                return;
            }
        }
    }
}

pub(super) fn handle_key(
    overview: &mut Overview,
    e: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<Overview>,
) {
    if !keymap::navigating(window) || crate::shell::overlay_active(window, cx).is_some() {
        return;
    }
    let m = &e.keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return;
    }
    let Some(named) = overview.named.as_mut() else {
        return;
    };
    let scope = named.scope.clone();
    let workset = named.session.clone();
    let key = e.keystroke.key.as_str();
    let shift = m.shift;

    if (key == "i" && !shift) || key == "/" {
        let prompt = named.prompt.clone();
        prompt.update(cx, |input, cx| input.focus(window, cx));
        cx.stop_propagation();
        return;
    }
    if key == "o" && !shift {
        named.board.done_expanded = !named.board.done_expanded;
        cx.stop_propagation();
        cx.notify();
        return;
    }
    if key == "escape" && !shift {
        if named.board.conductor_filter.take().is_some() {
            cx.stop_propagation();
            cx.notify();
        }
        return;
    }

    let chats = chat::chats_of(&scope, &workset, cx);
    let snap = Snapshot::build(&scope, &workset, &chats, &named.board, cx);
    let current = snap.resolve(&named.board, cx);

    let handled = match (key, shift) {
        ("h" | "left", false) => step_lane(&mut named.board, &snap, current, -1, cx),
        ("l" | "right", false) => step_lane(&mut named.board, &snap, current, 1, cx),
        ("j" | "down", false) => step_card(&mut named.board, &snap, current, 1, cx),
        ("k" | "up", false) => step_card(&mut named.board, &snap, current, -1, cx),
        ("g", false) => jump_card(&mut named.board, &snap, current, false, cx),
        ("g", true) | ("G", _) => jump_card(&mut named.board, &snap, current, true, cx),
        ("enter", false) => {
            if let Some((lane, idx)) = current {
                open_selected(lane, idx, &snap, window, cx);
                true
            } else {
                false
            }
        }
        ("space", false) => {
            if let Some((lane, idx)) = current {
                quick_look_selected(lane, idx, &snap, cx.entity(), window, cx);
                true
            } else {
                false
            }
        }
        ("a", false) => {
            if let Some((lane, idx)) = current {
                answer_selected(lane, idx, &scope, &snap, window, cx);
                true
            } else {
                false
            }
        }
        ("s", false) => {
            if let Some((lane, idx)) = current {
                stop_selected(lane, idx, &scope, &snap, window, cx);
                true
            } else {
                false
            }
        }
        _ => false,
    };
    if handled {
        cx.stop_propagation();
        cx.notify();
    }
}

fn step_lane(
    state: &mut State,
    snap: &Snapshot,
    current: Option<(usize, usize)>,
    dir: isize,
    cx: &App,
) -> bool {
    let Some((lane, idx)) = current else {
        return false;
    };
    let mut next = lane as isize + dir;
    while (0..=4).contains(&next) {
        let len = snap.lane_len(next as usize);
        if len > 0 {
            state.select(next as usize, idx.min(len - 1), snap, cx);
            return true;
        }
        next += dir;
    }
    state.select(lane, idx, snap, cx);
    true
}

fn step_card(
    state: &mut State,
    snap: &Snapshot,
    current: Option<(usize, usize)>,
    dir: isize,
    cx: &App,
) -> bool {
    let Some((lane, idx)) = current else {
        return false;
    };
    let len = snap.lane_len(lane);
    if len == 0 {
        return false;
    }
    let next = (idx as isize + dir).clamp(0, len as isize - 1) as usize;
    state.select(lane, next, snap, cx);
    true
}

fn jump_card(
    state: &mut State,
    snap: &Snapshot,
    current: Option<(usize, usize)>,
    last: bool,
    cx: &App,
) -> bool {
    let Some((lane, _)) = current else {
        return false;
    };
    let len = snap.lane_len(lane);
    if len == 0 {
        return false;
    }
    state.select(lane, if last { len - 1 } else { 0 }, snap, cx);
    true
}

fn open_selected(lane: usize, idx: usize, snap: &Snapshot, window: &mut Window, cx: &mut App) {
    if lane == 0 {
        if let Some(chat) = snap.conductors.get(idx) {
            chat.open(cx);
        }
        return;
    }
    let Some(card) = snap.lanes.get(lane - 1).and_then(|c| c.get(idx)) else {
        return;
    };
    let ql = card.report.is_some().then(|| card_quick_look(card, cx));
    open_card(
        card.conversation.as_ref(),
        &card.kind,
        ql.as_ref(),
        window,
        cx,
    );
}

fn open_card(
    conversation: Option<&chat::SessionChat>,
    kind: &CardKind,
    report_ql: Option<&QuickLookItem>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(chat) = conversation {
        chat.open(cx);
    } else if let CardKind::Council {
        repo, task, run, ..
    } = kind
    {
        dock::open_doc(
            Doc::Council {
                repo: repo.clone(),
                task: task.clone(),
                round: run.clone(),
            },
            true,
            window,
            cx,
        );
    } else if let Some(item) = report_ql {
        open_quick_look(vec![item.clone()], 0, None, window, cx);
    }
}

fn quick_look_selected(
    lane: usize,
    idx: usize,
    snap: &Snapshot,
    overview: Entity<Overview>,
    window: &mut Window,
    cx: &mut App,
) {
    let (items, keys): (Vec<QuickLookItem>, Vec<String>) = if lane == 0 {
        (
            snap.conductors
                .iter()
                .map(|c| conductor_quick_look(c, cx))
                .collect(),
            snap.conductors.iter().map(|c| c.key(cx)).collect(),
        )
    } else {
        let cards = &snap.lanes[lane - 1];
        (
            cards.iter().map(|c| card_quick_look(c, cx)).collect(),
            cards.iter().map(|c| c.key.clone()).collect(),
        )
    };
    if items.is_empty() {
        return;
    }
    let on_select = Rc::new(move |next: usize, _: &mut Window, cx: &mut App| {
        if let Some(key) = keys.get(next).cloned() {
            overview.update(cx, |this, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.board.lane = lane;
                    named.board.index = next;
                    named.board.selected = Some(key);
                    cx.notify();
                }
            });
        }
    });
    open_quick_look(items, idx, Some(on_select), window, cx);
}

fn conductor_quick_look(chat: &chat::SessionChat, cx: &App) -> QuickLookItem {
    let open = chat.clone();
    let body = chat
        .tab
        .chat
        .as_ref()
        .and_then(|c| c.read(cx).current())
        .and_then(|s| last_turn_markdown(s.read(cx)))
        .unwrap_or_else(|| format!("State: {:?}", chat.state(cx)));
    QuickLookItem::Note {
        title: chat.title(cx),
        subtitle: format!("Conductor · {:?}", chat.state(cx)),
        body,
        open: Some(NoteOpen(Rc::new(move |_, cx| open.open(cx)))),
    }
}

fn card_quick_look(card: &Card, cx: &App) -> QuickLookItem {
    let (subtitle, body) = if let Some(report) = &card.report {
        (format!("Report · {}", card.status), report.clone())
    } else if let Some(session) = card_session(card, cx)
        && let Some(turn) = last_turn_markdown(session.read(cx))
    {
        (format!("Last turn · {}", card.status), turn)
    } else {
        let mut lines = vec![card.status.clone()];
        if let Some(step) = &card.step
            && step != &card.status
        {
            lines.push(step.clone());
        }
        if let Some(ask) = &card.ask
            && ask != &card.status
        {
            lines.push(format!("> {ask}"));
        }
        if let Some(repo) = &card.repo {
            lines.push(format!("`{repo}`"));
        }
        (card.status.clone(), lines.join("\n\n"))
    };
    let open = if let Some(chat) = card.conversation.clone() {
        Some(NoteOpen(Rc::new(move |_, cx| chat.open(cx))))
    } else if let CardKind::Council {
        repo, task, run, ..
    } = &card.kind
    {
        let doc = Doc::Council {
            repo: repo.clone(),
            task: task.clone(),
            round: run.clone(),
        };
        Some(NoteOpen(Rc::new(move |w, cx| {
            dock::open_doc(doc.clone(), true, w, cx);
        })))
    } else {
        None
    };
    QuickLookItem::Note {
        title: card.title.clone(),
        subtitle,
        body,
        open,
    }
}

fn last_turn_markdown(session: &Session) -> Option<String> {
    let start = session
        .items
        .iter()
        .rposition(|item| matches!(item, Item::User(_) | Item::Woken))
        .unwrap_or(0);
    let mut parts = Vec::new();
    for item in &session.items[start..] {
        match item {
            Item::Text(text) if !text.trim().is_empty() => parts.push(text.trim().to_owned()),
            Item::Ask {
                tool,
                questions,
                answer: Answer::Waiting,
                ..
            } => {
                if let Some(q) = questions
                    .iter()
                    .map(|q| q.question.trim())
                    .find(|q| !q.is_empty())
                {
                    parts.push(format!("**Waiting:** {q}"));
                } else if let Some(title) =
                    chat::tool_title_in(tool, Some(&session.spec.repo), None)
                {
                    parts.push(format!("**Waiting:** {title}"));
                }
            }
            Item::Tool(tool) => {
                if let Some(title) = chat::tool_title_in(tool, Some(&session.spec.repo), None) {
                    parts.push(format!("- {title}"));
                }
            }
            _ => {}
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn answer_selected(
    lane: usize,
    idx: usize,
    scope: &ScopeId,
    snap: &Snapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let key = if lane == 0 {
        snap.conductors
            .get(idx)
            .and_then(|c| chat_ask_key(scope, c, cx))
    } else {
        snap.lanes
            .get(lane - 1)
            .and_then(|cards| cards.get(idx))
            .and_then(|card| card_ask_key(scope, card, cx))
    };
    if let Some(key) = key {
        ask_sheet::open(Some(key), window, cx);
    } else {
        Activity::global(cx).update(cx, |a, cx| a.say("Nothing waiting on this card", false, cx));
    }
}

fn session_ask_key(scope: &ScopeId, session: &Entity<Session>, cx: &App) -> Option<String> {
    let waiting = Waiting::get(cx);
    if let Some(ask_id) = session
        .read(cx)
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Ask {
                id,
                answer: Answer::Waiting,
                ..
            } => Some(id.as_str()),
            _ => None,
        })
        && let Some(entry) = waiting.ask_in(scope, ask_id)
    {
        return Some(crate::waiting::key(entry));
    }
    let target = session.entity_id();
    waiting
        .entries()
        .find(|entry| matches!(&entry.kind, WaitingKind::Ask { session, .. } if session.entity_id() == target))
        .map(crate::waiting::key)
}

fn chat_ask_key(scope: &ScopeId, chat: &chat::SessionChat, cx: &App) -> Option<String> {
    if let Some(worker) = &chat.worker
        && let Some(key) = session_ask_key(scope, worker, cx)
    {
        return Some(key);
    }
    let entity = chat.tab.chat.as_ref()?;
    if let Some(current) = entity.read(cx).current()
        && let Some(key) = session_ask_key(scope, current, cx)
    {
        return Some(key);
    }
    (entity.read(cx).state(cx) == chat::State::Failed)
        .then(|| scope.ui_key("needs.failed", &[entity.read(cx).id()]))
}

fn card_ask_key(scope: &ScopeId, card: &Card, cx: &App) -> Option<String> {
    if let Some(chat) = &card.conversation
        && let Some(key) = chat_ask_key(scope, chat, cx)
    {
        return Some(key);
    }
    if matches!(card.kind, CardKind::Loop { .. })
        && let Some(plan) = plan_loop::plans(scope, cx).find(|p| {
            p.step.worker.as_deref() == Some(card.key.as_str())
                && matches!(p.state, StepState::Paused(_) | StepState::Sleeping(_))
        })
    {
        return Some(scope.ui_key("room.plan", &[&plan.step.plan]));
    }
    None
}

fn card_session(card: &Card, cx: &App) -> Option<Entity<Session>> {
    let chat = card.conversation.as_ref()?;
    chat.worker
        .clone()
        .or_else(|| chat.tab.chat.as_ref()?.read(cx).current().cloned())
}

fn stop_selected(
    lane: usize,
    idx: usize,
    scope: &ScopeId,
    snap: &Snapshot,
    window: &mut Window,
    cx: &mut App,
) {
    if lane == 0 {
        let Some(conductor) = snap.conductors.get(idx) else {
            return;
        };
        let Some(chat_entity) = conductor.tab.chat.clone() else {
            return;
        };
        let Some(session) = chat_entity.read(cx).current().cloned() else {
            return;
        };
        if !session.read(cx).busy() {
            return;
        }
        confirm_stop_session(conductor.title(cx), Some(chat_entity), session, window, cx);
        return;
    }
    let Some(card) = snap.lanes.get(lane - 1).and_then(|c| c.get(idx)) else {
        return;
    };
    if let CardKind::Council {
        repo, task, run, ..
    } = &card.kind
    {
        let Some(live_run) = council::all_in(scope, cx).into_iter().find(|r| {
            let r = r.read(cx);
            r.repo == *repo && r.task == *task && r.run == *run
        }) else {
            return;
        };
        if !matches!(
            live_run.read(cx).phase,
            council::Phase::Preparing | council::Phase::Running
        ) || chat::route(live_run.read(cx).scope(), cx).is_none()
        {
            return;
        }
        let title = format!("Stop {}?", card.title);
        let answer = window.prompt(PromptLevel::Warning, &title, None, &["Cancel", "Stop"], cx);
        window
            .spawn(cx, async move |cx| {
                if matches!(answer.await, Ok(1)) {
                    let _ = cx.update(|_, cx| {
                        let run = live_run.read(cx);
                        if let Some(scope) = chat::route(run.scope(), cx) {
                            report_stop(
                                scope.council_action(cx, run.id(), CouncilAction::Stop),
                                cx,
                            );
                        }
                    });
                }
            })
            .detach();
        return;
    }
    let Some(session) = card_session(card, cx) else {
        return;
    };
    if !session.read(cx).busy() {
        return;
    }
    let chat_entity = card.conversation.as_ref().and_then(|c| c.tab.chat.clone());
    confirm_stop_session(card.title.clone(), chat_entity, session, window, cx);
}

fn confirm_stop_session(
    title: String,
    chat_entity: Option<Entity<chat::Chat>>,
    session: Entity<Session>,
    window: &mut Window,
    cx: &mut App,
) {
    let affected = kernel::inbox::stop_preview(cx, session.read(cx));
    let heading = if affected.is_empty() {
        format!("Stop {title}?")
    } else {
        "Stop this group?".into()
    };
    let detail = (!affected.is_empty()).then(|| affected.join("\n"));
    let confirm = if affected.is_empty() {
        "Stop"
    } else {
        "Stop group"
    };
    let answer = window.prompt(
        PromptLevel::Warning,
        &heading,
        detail.as_deref(),
        &["Cancel", confirm],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if matches!(answer.await, Ok(1)) {
                let _ = cx.update(|_, cx| {
                    if kernel::inbox::stop_preview(cx, session.read(cx)) != affected {
                        chat::say(
                            "The group changed. Open Stop to review its current workers and steps.",
                            cx,
                        );
                        return;
                    }
                    if let Some(chat_entity) = chat_entity {
                        let entry = session.read(cx).entry_id().to_owned();
                        chat::command(&chat_entity, ChatAction::Stop { entry }, cx);
                    } else {
                        let run = session.read(cx);
                        if let Some(scope) = chat::route(run.workspace(), cx) {
                            report_stop(scope.stop_agent(cx, run.entry_id().to_owned()), cx);
                        }
                    }
                });
            }
        })
        .detach();
}

fn report_stop(done: Task<detached_core::error::Result<()>>, cx: &App) {
    cx.spawn(async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| chat::say(error, cx));
        }
    })
    .detach();
}

pub(super) fn mission_block(
    session_name: &str,
    mission: Option<&MissionView>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let (stage_label, stage_signal) = match mission.map(|m| &m.stage) {
        Some(MissionStage::Approved(rev)) => (format!("r{rev} ✓"), Signal::Ready),
        Some(MissionStage::Awaiting) => ("Awaiting approval".into(), Signal::Wait),
        _ => ("Draft".into(), Signal::Neutral),
    };
    let goal = mission
        .map(|m| m.goal.trim())
        .filter(|g| !g.is_empty())
        .map(str::to_owned);
    let goal_tip = goal.clone();
    ui::card(div(), cx)
        .id("room.mission")
        .test_support()
        .aria_label(format!("{session_name} · {stage_label}"))
        .flex()
        .flex_col()
        .gap(space::XXS)
        .px(space::MD)
        .py(space::SM)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(session_name.to_owned()),
                )
                .child(
                    div()
                        .id("room.mission.stage")
                        .test_support()
                        .aria_label(stage_label.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .px(space::SM)
                        .py(space::XXS)
                        .rounded(radius::PILL)
                        .bg(t.card_inset)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(match stage_signal {
                            Signal::Ready => t.ready,
                            Signal::Wait => t.wait,
                            _ => t.muted,
                        })
                        .child(ui::signal_dot(stage_signal, cx))
                        .child(stage_label),
                ),
        )
        .when_some(goal, |d, goal| {
            let tip = goal_tip.unwrap_or_default();
            d.child(
                div()
                    .id("room.mission.goal")
                    .test_support()
                    .aria_label(goal.clone())
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(goal),
            )
        })
        .into_any_element()
}

pub(super) fn conductor_summary(
    scope: &ScopeId,
    chats: &[chat::SessionChat],
    snap: &Snapshot,
    selected: Option<(usize, usize)>,
    watches_count: usize,
    inbox_count: usize,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    let t = theme(cx);
    let now = util::now();
    let messages = Messages::in_scope(scope, cx);
    let last_report = messages.and_then(|m| {
        chats
            .iter()
            .filter(|chat| snap.filter.as_deref().is_none_or(|cid| chat.key(cx) == cid))
            .filter_map(|chat| {
                let id = chat.key(cx);
                m.saved
                    .inboxes
                    .get(&id)?
                    .messages
                    .iter()
                    .rev()
                    .find(|msg| msg.report && msg.from != id)
                    .map(|msg| {
                        let at = m.saved.dispatches.get(&msg.from).and_then(|d| {
                            d.stop
                                .as_ref()
                                .map(|s| s.at)
                                .or_else(|| d.activity.as_ref().map(|a| a.at))
                                .or(d.started_at)
                        });
                        (msg.from.clone(), msg, at)
                    })
            })
            .max_by_key(|(_, _, at)| at.map(|t| if t >= 100_000_000_000 { t } else { t * 1000 }))
    });

    let conductor_cards: Vec<AnyElement> = snap
        .conductors
        .iter()
        .enumerate()
        .map(|(idx, chat)| {
            let key = chat.key(cx);
            let is_selected = selected == Some((0, idx));
            let is_filtered = snap.filter.as_deref() == Some(key.as_str());
            let (state_text, full_state, signal) = conductor_state(chat, now, cx);
            let title = chat.title(cx);
            let tip = conductor_tooltip_data(chat, &title, &full_state, cx);
            let open_chat = chat.clone();
            let filter_key = key.clone();
            let multi = snap.multi_conductor;
            let aria = format!("{title} · {state_text}");
            ui::card_button(("room.conductor", idx), cx)
                .test_support()
                .role(Role::Button)
                .aria_label(aria)
                .aria_selected(is_selected || is_filtered)
                .w_full()
                .min_w_0()
                .h(room_size::row())
                .gap(space::SM)
                .px(space::SM)
                .when(is_selected || is_filtered, |d| {
                    d.bg(t.selected).shadow(vec![ui::marker(cx)])
                })
                .tooltip(move |w, cx| render_agent_tooltip(&tip, w, cx))
                .on_hint_click(cx.listener(move |this, _, window, cx| {
                    if let Some(named) = this.named.as_mut() {
                        named.board.lane = 0;
                        named.board.index = idx;
                        named.board.selected = Some(filter_key.clone());
                        if multi {
                            if named.board.conductor_filter.as_deref() == Some(filter_key.as_str())
                            {
                                open_chat.open(cx);
                            } else {
                                named.board.conductor_filter = Some(filter_key.clone());
                                window.focus(&this.focus, cx);
                            }
                        } else {
                            open_chat.open(cx);
                        }
                        cx.notify();
                    }
                }))
                .child(div().flex_none().child(ui::signal_dot(signal, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(match signal {
                            Signal::Wait => t.wait,
                            Signal::Fail => t.fail,
                            _ => t.muted,
                        })
                        .child(state_text),
                )
                .into_any_element()
        })
        .collect();

    let report_row = last_report.map(|(worker_id, msg, started)| {
        let brief = msg
            .worker
            .as_ref()
            .map(|w| w.brief.as_str())
            .filter(|b| !b.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| chat::name_of(&worker_id, cx));
        let mark = match msg.worker.as_ref().map(|w| w.outcome) {
            Some(WorkerOutcome::Completed) => "✓",
            Some(WorkerOutcome::Failed) => "✗",
            Some(WorkerOutcome::Cancelled) => "–",
            None => "•",
        };
        let age = started.map(|at| {
            let secs = if at >= 100_000_000_000 { at / 1000 } else { at };
            util::ago(secs, now)
        });
        let summary = match &age {
            Some(age) => format!("Last report: {} {mark} {age}", util::clip(&brief, 36)),
            None => format!("Last report: {} {mark}", util::clip(&brief, 36)),
        };
        let body = msg.text.clone();
        let subtitle = match age {
            Some(age) => format!("Report · {age}"),
            None => "Report".into(),
        };
        ui::pressable("room.conductor.lastReport")
            .test_support()
            .role(Role::Button)
            .aria_label(summary.clone())
            .w_full()
            .min_w_0()
            .px(space::SM)
            .py(space::XXS)
            .rounded(radius::ITEM)
            .text_size(text::label())
            .text_color(t.muted)
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click(move |_, w, cx| {
                open_quick_look(
                    vec![QuickLookItem::Note {
                        title: brief.clone(),
                        subtitle: subtitle.clone(),
                        body: body.clone(),
                        open: None,
                    }],
                    0,
                    None,
                    w,
                    cx,
                );
            })
            .child(div().min_w_0().truncate().child(summary))
    });

    let show_counts = watches_count > 0 || inbox_count > 0;
    if conductor_cards.is_empty() && report_row.is_none() && !show_counts {
        return None;
    }

    let counts_row = show_counts.then(|| {
        let counts_text = format!("Watches {watches_count} · Inbox {inbox_count}");
        div()
            .id("room.conductor.counts")
            .test_support()
            .aria_label(counts_text.clone())
            .px(space::SM)
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(counts_text)
    });

    Some(
        div()
            .id("room.conductor.state")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XS)
            .children(conductor_cards)
            .children(report_row)
            .children(counts_row)
            .into_any_element(),
    )
}

fn conductor_state(chat: &chat::SessionChat, now: i64, cx: &App) -> (String, String, Signal) {
    match chat.state(cx) {
        chat::State::Working => {
            let elapsed = chat
                .tab
                .chat
                .as_ref()
                .and_then(|c| c.read(cx).current())
                .and_then(|s| s.read(cx).turn_began_ms())
                .map(|ms| format_elapsed(now, ms));
            let label = match elapsed {
                Some(dur) => format!("Working {dur}"),
                None => "Working".into(),
            };
            (label.clone(), label, Signal::Pulse)
        }
        chat::State::Waiting => {
            let ask = chat
                .tab
                .chat
                .as_ref()
                .and_then(|c| c.read(cx).current())
                .and_then(|s| {
                    let s = s.read(cx);
                    s.items.iter().rev().find_map(|item| match item {
                        Item::Ask {
                            tool,
                            questions,
                            answer: Answer::Waiting,
                            ..
                        } => questions
                            .iter()
                            .map(|q| q.question.trim())
                            .find(|q| !q.is_empty())
                            .map(str::to_owned)
                            .or_else(|| chat::tool_title_in(tool, Some(&s.spec.repo), Some(48))),
                        _ => None,
                    })
                });
            let full = match ask {
                Some(q) => format!("Waiting · {}", util::clip(&q, 64)),
                None => "Waiting for you".into(),
            };
            ("Waiting".into(), full, Signal::Wait)
        }
        chat::State::Failed => ("Failed".into(), "Failed".into(), Signal::Fail),
        chat::State::Stopped => ("Stopped".into(), "Stopped".into(), Signal::Neutral),
        chat::State::Idle | chat::State::Done => ("Idle".into(), "Idle".into(), Signal::Neutral),
    }
}

#[derive(Clone)]
pub(super) struct AgentTooltip {
    pub(super) title: String,
    pub(super) provider_model: Option<String>,
    pub(super) repo_branch: Option<String>,
    pub(super) resources: Option<String>,
    pub(super) tokens_cost: Option<String>,
    pub(super) started_at: Option<String>,
    pub(super) detail: Option<String>,
}

pub(super) fn render_agent_tooltip(
    tip: &AgentTooltip,
    w: &mut Window,
    cx: &mut App,
) -> gpui_kit::AnyView {
    let tip = tip.clone();
    Tooltip::element(move |_, cx| {
        let t = theme(cx);
        let line = |text: String, is_mono: bool| {
            let d = div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(text.clone().test_text(text));
            if is_mono { d.font_family(mono(cx)) } else { d }
        };
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(tip.title.clone().test_text(tip.title.clone())),
            )
            .when_some(tip.provider_model.clone(), |d, pm| d.child(line(pm, false)))
            .when_some(tip.repo_branch.clone(), |d, rb| d.child(line(rb, true)))
            .when_some(tip.resources.clone(), |d, res| {
                d.child(
                    div()
                        .id("room.agent.resources")
                        .test_support()
                        .aria_label(res.clone())
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(res.clone().test_text(res)),
                )
            })
            .when_some(tip.tokens_cost.clone(), |d, tc| d.child(line(tc, true)))
            .when_some(tip.started_at.clone(), |d, st| d.child(line(st, false)))
            .when_some(tip.detail.clone(), |d, det| d.child(line(det, false)))
    })
    .build(w, cx)
}

fn conductor_tooltip_data(
    chat: &chat::SessionChat,
    title: &str,
    full_state: &str,
    cx: &App,
) -> AgentTooltip {
    let live = chat.tab.chat.as_ref().map(|c| c.read(cx));
    let session = live.and_then(|c| c.current()).map(|s| s.read(cx));
    let provider_model = session
        .map(session_provider_model)
        .or_else(|| {
            live.map(|c| {
                match c
                    .model
                    .as_deref()
                    .filter(|m| !m.is_empty() && *m != "default")
                {
                    Some(m) => format!("{} · {m}", c.provider.name),
                    None => c.provider.name.to_owned(),
                }
            })
        })
        .or_else(|| chat.past.as_ref().map(|(p, ..)| p.name.to_owned()));
    let resources = session
        .and_then(|s| s.resources(cx))
        .map(|u| ui::format_usage(&u));
    let tokens_cost = session.and_then(|s| format_tokens_cost(s.tokens, s.cost));
    let started_at = session
        .and_then(|s| s.turn_began_ms())
        .map(format_started_at);
    let detail =
        (full_state != "Idle" && !full_state.starts_with("Working")).then(|| full_state.to_owned());
    AgentTooltip {
        title: title.to_owned(),
        provider_model,
        repo_branch: None,
        resources,
        tokens_cost,
        started_at,
        detail,
    }
}

pub(super) type WorkerOpen = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct RailWorker {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) signal: Signal,
    pub(super) trailing: String,
    pub(super) folded: bool,
    pub(super) tooltip: AgentTooltip,
    pub(super) open: WorkerOpen,
}

pub(super) fn partition_rail_workers(
    scope: &ScopeId,
    snap: &Snapshot,
    tasks: &[SessionTask],
    cx: &App,
) -> (HashMap<u32, RailWorker>, Vec<RailWorker>) {
    let now = util::now();
    let messages = Messages::in_scope(scope, cx);
    let plans: Vec<_> = plan_loop::plans(scope, cx).collect();
    let mut by_task: HashMap<u32, RailWorker> = HashMap::new();
    let mut unmatched: Vec<RailWorker> = Vec::new();

    for card in &snap.rail_cards {
        let matched_task = match_task_for_card(card, &plans, tasks);
        let name = matched_task
            .map(|t| t.title.clone())
            .unwrap_or_else(|| worker_task_name(card, messages, &plans, cx));
        let worker = build_rail_worker(scope, card, name, now, cx);
        if let Some(task) = matched_task {
            let replace = by_task
                .get(&task.id)
                .is_none_or(|prev| prev.folded && !worker.folded);
            if replace {
                by_task.insert(task.id, worker);
            }
        } else {
            unmatched.push(worker);
        }
    }

    (by_task, unmatched)
}

fn match_task_for_card<'a>(
    card: &Card,
    plans: &[&plan_loop::StepView],
    tasks: &'a [SessionTask],
) -> Option<&'a SessionTask> {
    let matching = || {
        tasks
            .iter()
            .filter(|t| t.by.as_deref() == Some(card.key.as_str()))
    };
    if let Some(task) = matching().find(|t| !t.done).or_else(|| matching().next()) {
        return Some(task);
    }
    if let CardKind::Loop { step, .. } = card.kind
        && let Some(plan) = plans
            .iter()
            .find(|p| p.step.worker.as_deref() == Some(card.key.as_str()))
    {
        let by_key = format!("loop:{}", plan.step.plan);
        let loop_tasks: Vec<_> = tasks
            .iter()
            .filter(|t| t.by.as_deref() == Some(by_key.as_str()))
            .collect();
        return loop_tasks
            .iter()
            .copied()
            .find(|t| !t.done && t.title == plan.step.item)
            .or_else(|| {
                loop_tasks
                    .iter()
                    .copied()
                    .find(|t| t.title == plan.step.item)
            })
            .or_else(|| step.checked_sub(1).and_then(|i| loop_tasks.get(i).copied()));
    }
    None
}

fn worker_task_name(
    card: &Card,
    messages: Option<&kernel::inbox::View>,
    plans: &[&plan_loop::StepView],
    cx: &App,
) -> String {
    let first = |s: &str| {
        s.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_owned)
    };
    if let Some(dispatch) = messages.and_then(|m| m.saved.dispatches.get(&card.key))
        && let Some(line) = first(&dispatch.brief)
    {
        return line;
    }
    if let Some(plan) = plans
        .iter()
        .find(|p| p.step.worker.as_deref() == Some(card.key.as_str()))
        && let Some(line) = first(&plan.step.item)
    {
        return util::short_text_paths(&line, Some(&plan.repo), None);
    }
    if let Some(chat) = &card.conversation
        && let Some(line) = first(chat.topic(cx))
    {
        return line;
    }
    if let Some(line) = first(&card.title) {
        return line;
    }
    card.repo
        .as_deref()
        .and_then(|r| r.split(" · ").next())
        .map(str::to_owned)
        .unwrap_or_else(|| "Worker".into())
}

fn build_rail_worker(scope: &ScopeId, card: &Card, name: String, now: i64, cx: &App) -> RailWorker {
    let (signal, trailing, folded) = match card.lane {
        Lane::Working => {
            let dur = card
                .started
                .map(|ms| format_elapsed(now, ms))
                .unwrap_or_else(|| "working".into());
            (Signal::Pulse, dur, false)
        }
        Lane::NeedsYou => (Signal::Wait, "waiting".into(), false),
        Lane::Done => match card.outcome {
            Some(WorkerOutcome::Failed) => (Signal::Fail, "failed".into(), false),
            Some(WorkerOutcome::Cancelled) => (Signal::Neutral, "cancelled".into(), true),
            Some(WorkerOutcome::Completed) | None => (Signal::Ready, "done".into(), true),
        },
        Lane::Planned => (Signal::Neutral, "planned".into(), true),
    };

    let session_entity = card_session(card, cx);
    let session = session_entity.as_ref().map(|s| s.read(cx));

    let (provider_model, resources, cost) = match &card.kind {
        CardKind::Council {
            repo,
            task,
            run,
            active,
            total,
        } => {
            let live = council::all_in(scope, cx).into_iter().find(|r| {
                let r = r.read(cx);
                r.repo == *repo && r.task == *task && r.run == *run
            });
            let pm = Some(format!("Council · {active}/{total} seats"));
            let res = live.and_then(|r| council_resources(r.read(cx), cx));
            (pm, res, None)
        }
        _ => {
            let pm = session.map(session_provider_model);
            let res = session
                .and_then(|s| s.resources(cx))
                .map(|u| ui::format_usage(&u));
            let cost = session.and_then(|s| s.cost);
            (pm, res, cost)
        }
    };

    let tokens = session
        .map(|s| s.tokens.max(card.tokens))
        .unwrap_or(card.tokens);
    let tokens_cost = format_tokens_cost(tokens, cost);
    let started_at = card.started.map(format_started_at);
    let detail = match card.lane {
        Lane::NeedsYou => card.ask.clone().or_else(|| Some(card.status.clone())),
        Lane::Done if card.outcome == Some(WorkerOutcome::Failed) => {
            (!card.status.is_empty() && card.status != "Failed").then(|| card.status.clone())
        }
        _ => None,
    };

    let tooltip = AgentTooltip {
        title: name.clone(),
        provider_model,
        repo_branch: card.repo.clone(),
        resources,
        tokens_cost,
        started_at,
        detail,
    };

    let click_chat = card.conversation.clone();
    let click_kind = card.kind.clone();
    let click_ql = card.report.is_some().then(|| card_quick_look(card, cx));
    let open: WorkerOpen = Rc::new(move |window, cx| {
        open_card(
            click_chat.as_ref(),
            &click_kind,
            click_ql.as_ref(),
            window,
            cx,
        );
    });

    RailWorker {
        key: card.key.clone(),
        name,
        signal,
        trailing,
        folded,
        tooltip,
        open,
    }
}

fn council_resources(run: &council::Council, cx: &App) -> Option<String> {
    let mut mem = 0u64;
    let mut cpu = 0u32;
    let mut has_cpu = false;
    let mut any = false;
    let mut partial = false;
    let mut shared = false;
    for seat in &run.live {
        if let Some((_, Some(u))) = seat.activity(cx) {
            any = true;
            mem = mem.saturating_add(u.process.memory_bytes);
            if let Some(c) = u.process.cpu_percent {
                cpu = cpu.saturating_add(c);
                has_cpu = true;
            }
            partial |= u.process.partial;
            shared |= u.shared;
        }
    }
    if !any {
        return None;
    }
    let usage = kernel::session::resources::Usage {
        process: detached_core::os::ProcessUsage {
            memory_bytes: mem,
            cpu_percent: has_cpu.then_some(cpu),
            partial,
        },
        shared,
    };
    Some(ui::format_usage(&usage))
}

pub(super) fn workers_section(
    workers: &[RailWorker],
    extra_running: Vec<AnyElement>,
    done_open: bool,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    let active: Vec<&RailWorker> = workers.iter().filter(|w| !w.folded).collect();
    let done: Vec<&RailWorker> = workers.iter().filter(|w| w.folded).collect();
    if active.is_empty() && done.is_empty() && extra_running.is_empty() {
        return None;
    }
    let t = theme(cx);
    let done_block = (!done.is_empty()).then(|| {
        let label = format!("{} done", done.len());
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(
                ui::pressable("room.workers.done")
                    .test_support()
                    .role(Role::Button)
                    .tab_index(0)
                    .aria_label(label.clone())
                    .aria_expanded(done_open)
                    .w_full()
                    .min_w_0()
                    .gap(space::XS)
                    .px(space::XS)
                    .py(space::XXS)
                    .rounded(radius::ITEM)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(named) = this.named.as_mut() {
                            named.rail_done_open = !named.rail_done_open;
                            cx.notify();
                        }
                    }))
                    .child(tree::chevron(done_open))
                    .child(label),
            )
            .when(done_open, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XXS)
                        .pl(space::SM)
                        .children(done.iter().map(|w| worker_row(w, cx))),
                )
            })
    });

    Some(
        div()
            .id("room.workers")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(super::section_label("overview.running", "Workers", cx))
            .children(active.iter().map(|w| worker_row(w, cx)))
            .children(extra_running)
            .children(done_block)
            .into_any_element(),
    )
}

fn worker_row(worker: &RailWorker, cx: &App) -> AnyElement {
    let t = theme(cx);
    let tip = worker.tooltip.clone();
    let open = worker.open.clone();
    let status_color = match worker.signal {
        Signal::Wait => t.wait,
        Signal::Fail => t.fail,
        _ => t.muted,
    };
    ui::pressable(SharedString::from(format!("room.worker.{}", worker.key)))
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(format!("{} · {}", worker.name, worker.trailing))
        .w_full()
        .min_w_0()
        .h(room_size::row())
        .gap(space::SM)
        .px(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .tooltip(move |w, cx| render_agent_tooltip(&tip, w, cx))
        .on_hint_click(move |_, w, cx| open(w, cx))
        .child(div().flex_none().child(ui::signal_dot(worker.signal, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::small())
                .text_color(if worker.folded { t.muted } else { t.fg })
                .child(worker.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(status_color)
                .child(worker.trailing.clone()),
        )
        .into_any_element()
}

pub(super) fn session_provider_model(session: &Session) -> String {
    let provider = session.spec.provider.name;
    let model = session
        .turn_metrics()
        .and_then(|m| m.model.as_deref())
        .or_else(|| session.option("model"))
        .or(session.spec.model.as_deref())
        .or_else(|| {
            session.items.iter().rev().find_map(|item| match item {
                Item::End { config, record, .. } => record
                    .as_ref()
                    .and_then(|r| r.metrics.model.as_deref())
                    .or(config.model.as_deref()),
                _ => None,
            })
        })
        .filter(|m| !m.is_empty() && *m != "default");
    match model {
        Some(m) => format!("{provider} · {m}"),
        None => provider.to_owned(),
    }
}

pub(super) fn format_tokens_cost(tokens: u64, cost: Option<f64>) -> Option<String> {
    let tk = (tokens > 0).then(|| format_tokens(tokens));
    let usd = cost.filter(|c| *c > 0.0).map(|c| {
        if c < 0.01 {
            format!("${c:.4}")
        } else {
            format!("${c:.2}")
        }
    });
    match (tk, usd) {
        (Some(t), Some(c)) => Some(format!("{t} · {c}")),
        (Some(t), None) => Some(t),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

pub(super) fn format_elapsed(now_secs: i64, started_ms: i64) -> String {
    let secs = (now_secs - started_ms / 1000).max(0);
    if secs < 60 {
        format!("{secs}s")
    } else {
        util::age(secs)
    }
}

pub(super) fn format_started_at(started_ms: i64) -> String {
    format!("Started {}", util::when(started_ms / 1000))
}

pub(super) fn board_view(
    snap: &Snapshot,
    selected: Option<(usize, usize)>,
    narrow: bool,
    stacked: bool,
    done_expanded: bool,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let now = util::now();
    let filter_bar = snap.filter.as_ref().map(|cid| {
        let name = chat::name_of(cid, cx);
        let label = format!("Conductor: {name}");
        div()
            .id("room.board.filter")
            .test_support()
            .aria_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.fg)
                    .child(label),
            )
            .child(
                ui::quiet_button("room.board.filter.clear", "All conductors (Esc)", cx)
                    .test_support()
                    .h(room_size::chip())
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(named) = this.named.as_mut() {
                            named.board.conductor_filter = None;
                            cx.notify();
                        }
                    })),
            )
    });

    let mut active_lanes = Vec::new();
    let mut empty_pills = Vec::new();
    for (li, lane) in LANES[..3].iter().enumerate() {
        if snap.lanes[li].is_empty() {
            empty_pills.push(render_empty_pill(*lane, cx));
        } else {
            active_lanes.push(render_lane(
                li + 1,
                *lane,
                &snap.lanes[li],
                selected,
                snap.multi_conductor,
                stacked,
                now,
                cx,
            ));
        }
    }
    if snap.done_total == 0 {
        empty_pills.push(render_empty_pill(Lane::Done, cx));
    }

    let empty_strip = (!empty_pills.is_empty()
        && (!stacked || (active_lanes.is_empty() && snap.done_total == 0)))
        .then(|| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .children(empty_pills)
        });

    let done_section = (snap.done_total > 0).then(|| {
        render_done_section(
            &snap.lanes[3],
            snap.done_total,
            selected,
            snap.multi_conductor,
            stacked,
            done_expanded,
            active_lanes.is_empty(),
            now,
            cx,
        )
    });

    let lanes_container = if stacked {
        div()
            .id("room.board.stacked")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!narrow, |d| d.flex_1().min_h_0().overflow_y_scroll())
            .p(space::MD)
            .gap(space::MD)
            .children(empty_strip)
            .children(active_lanes)
            .children(done_section)
    } else {
        let has_active = !active_lanes.is_empty();
        div()
            .id("room.board.lanes")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(space::MD)
            .gap(space::SM)
            .children(empty_strip)
            .when(has_active, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .gap(space::MD)
                        .children(active_lanes),
                )
            })
            .children(done_section)
    };

    let board_this = cx.weak_entity();
    div()
        .id("room.board")
        .test_support()
        .role(Role::Group)
        .aria_label("Workers board")
        .flex()
        .flex_col()
        .min_w_0()
        .when(!narrow, |d| d.flex_1().min_h_0())
        .when(narrow, |d| d.flex_none().w_full())
        .on_prepaint(move |bounds, window, cx| {
            let next_narrow = bounds.size.width < room_size::BOARD_LANES;
            window.defer(cx, move |_, cx| {
                let _ = board_this.update(cx, |this, cx| {
                    if let Some(named) = this.named.as_mut()
                        && named.board_narrow != next_narrow
                    {
                        named.board_narrow = next_narrow;
                        cx.notify();
                    }
                });
            });
        })
        .children(filter_bar)
        .child(lanes_container)
        .into_any_element()
}

fn lane_meta(lane: Lane) -> (&'static str, &'static str, Signal) {
    match lane {
        Lane::Planned => ("room.board.lane.planned", "Planned", Signal::Neutral),
        Lane::Working => ("room.board.lane.working", "Working", Signal::Pulse),
        Lane::NeedsYou => ("room.board.lane.needsYou", "Needs you", Signal::Wait),
        Lane::Done => ("room.board.lane.done", "Done", Signal::Ready),
    }
}

fn render_empty_pill(lane: Lane, cx: &App) -> AnyElement {
    let t = theme(cx);
    let (id, title, _) = lane_meta(lane);
    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · 0"))
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .px(space::SM)
        .py(space::XXS)
        .rounded(radius::ITEM)
        .bg(t.card_inset)
        .child(ui::signal_dot(Signal::Neutral, cx))
        .child(
            div()
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(title.to_uppercase()),
        )
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child("0"),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_lane(
    lane_num: usize,
    lane: Lane,
    cards: &[Card],
    selected: Option<(usize, usize)>,
    multi_conductor: bool,
    stacked: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let (id, title, signal) = lane_meta(lane);
    let total = cards.len();

    let header = div()
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::XS)
        .px(space::XS)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(ui::signal_dot(signal, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title.to_uppercase()),
                ),
        )
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(total.to_string()),
        );

    let items: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .map(|(idx, card)| {
            render_card(
                lane_num,
                idx,
                card,
                selected == Some((lane_num, idx)),
                multi_conductor,
                false,
                now,
                cx,
            )
        })
        .collect();

    let body = div()
        .id(SharedString::from(format!("{id}.list")))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .when(!stacked, |d| d.flex_1().min_h_0().overflow_y_scroll())
        .children(items);

    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {total}"))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .when(!stacked, |d| {
            d.flex_1()
                .min_h_0()
                .p(space::SM)
                .rounded(radius::ITEM)
                .bg(t.card_inset)
        })
        .child(header)
        .child(body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_done_section(
    cards: &[Card],
    total: usize,
    selected: Option<(usize, usize)>,
    multi_conductor: bool,
    stacked: bool,
    expanded: bool,
    fill: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let (id, title, signal) = lane_meta(Lane::Done);
    let label = format!("Done · {total} (o)");
    let toggle = ui::pressable("room.board.done.more")
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_expanded(expanded)
        .w_full()
        .min_w_0()
        .justify_between()
        .gap(space::XS)
        .px(space::SM)
        .py(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .on_hint_click(cx.listener(|this, _, _, cx| {
            if let Some(named) = this.named.as_mut() {
                named.board.done_expanded = !named.board.done_expanded;
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(tree::chevron(expanded))
                .child(ui::signal_dot(signal, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title.to_uppercase()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(format!("{total} · o")),
        );

    let items: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .map(|(idx, card)| {
            render_card(
                4,
                idx,
                card,
                selected == Some((4, idx)),
                multi_conductor,
                true,
                now,
                cx,
            )
        })
        .collect();

    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {total}"))
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::XS)
        .rounded(radius::ITEM)
        .bg(t.card_inset)
        .when(!expanded, |d| d.flex_none())
        .when(expanded && !stacked && fill, |d| d.flex_1().min_h_0())
        .when(expanded && !stacked && !fill, |d| {
            d.flex_initial().min_h_0().max_h(relative(0.45))
        })
        .child(toggle)
        .when(expanded, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{id}.list")))
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(space::XXS)
                    .px(space::XS)
                    .pb(space::XS)
                    .when(!stacked, |d| d.flex_1().min_h_0().overflow_y_scroll())
                    .children(items),
            )
        })
        .into_any_element()
}

struct CardParts {
    glyph: &'static str,
    glyph_color: gpui_kit::Hsla,
    kind_badge: Option<String>,
    detail: String,
    age: Option<String>,
    tooltip: String,
    conductor_chip: Option<AnyElement>,
}

fn card_parts(
    card: &Card,
    multi_conductor: bool,
    one_line: bool,
    now: i64,
    cx: &Context<Overview>,
) -> CardParts {
    let t = theme(cx);
    let key = &card.key;
    let (glyph, glyph_color) = match card.lane {
        Lane::Planned => ("□", t.muted),
        Lane::Working => ("▣", t.accent),
        Lane::NeedsYou => ("▣", t.wait),
        Lane::Done => match card.outcome {
            Some(WorkerOutcome::Completed) => ("✓", t.ready),
            Some(WorkerOutcome::Failed) => ("✗", t.fail),
            _ => ("–", t.muted),
        },
    };
    let kind_badge = match &card.kind {
        CardKind::Loop { step, total } => Some(format!("Loop {step}/{total}")),
        CardKind::Council { active, total, .. } => Some(format!("Council {active}/{total}")),
        CardKind::Planned(AssignmentKind::Loop { steps }) => Some(format!("Loop · {steps} steps")),
        _ => None,
    };
    let detail_full = match card.lane {
        Lane::NeedsYou => card
            .ask
            .as_deref()
            .map(|a| format!("\"{a}\""))
            .unwrap_or_else(|| card.status.clone()),
        Lane::Working => card.step.clone().unwrap_or_else(|| card.status.clone()),
        Lane::Planned => card.status.clone(),
        Lane::Done => match card
            .report
            .as_deref()
            .and_then(|r| r.lines().map(str::trim).find(|l| !l.is_empty()))
        {
            Some(line) => format!("{} · {}", card.status, util::clip(line, 64)),
            None => card.status.clone(),
        },
    };
    let detail = card
        .detail_shown
        .clone()
        .unwrap_or_else(|| detail_full.clone());
    let age = card
        .started
        .map(|started_ms| util::age((now - started_ms / 1000).max(0)));

    let mut meta_parts = Vec::new();
    if let Some(badge) = &kind_badge {
        meta_parts.push(badge.clone());
    }
    if let Some(repo) = &card.repo {
        meta_parts.push(repo.clone());
    }
    if let Some(age) = &age {
        meta_parts.push(age.clone());
    }
    if card.tokens > 0 {
        meta_parts.push(format_tokens(card.tokens));
    }
    if let Some(cid) = &card.conductor {
        meta_parts.push(format!("Conductor: {}", chat::name_of(cid, cx)));
    }
    let mut tip_lines = vec![card.title.clone()];
    if !detail_full.is_empty() {
        tip_lines.push(detail_full);
    }
    if !meta_parts.is_empty() {
        tip_lines.push(meta_parts.join(" · "));
    }
    let tooltip = tip_lines.join("\n");

    let conductor_chip = multi_conductor
        .then_some(card.conductor.as_ref())
        .flatten()
        .map(|cid| {
            let name = chat::name_of(cid, cx);
            let filter_id = cid.clone();
            ui::pressable_shrink(SharedString::from(format!(
                "room.board.card.conductor.{key}"
            )))
            .test_support()
            .role(Role::Button)
            .aria_label(name.clone())
            .max_w(relative(0.4))
            .px(space::XS)
            .py(space::XXS)
            .rounded(radius::BADGE)
            .bg(if one_line { t.card } else { t.card_inset })
            .text_size(text::label())
            .text_color(t.muted)
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.board.conductor_filter = Some(filter_id.clone());
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
            }))
            .child(div().min_w_0().truncate().child(name))
            .into_any_element()
        });

    CardParts {
        glyph,
        glyph_color,
        kind_badge,
        detail,
        age,
        tooltip,
        conductor_chip,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_card(
    lane_num: usize,
    idx: usize,
    card: &Card,
    is_selected: bool,
    multi_conductor: bool,
    one_line: bool,
    now: i64,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let key = card.key.clone();
    let parts = card_parts(card, multi_conductor, one_line, now, cx);
    let tip = SharedString::from(parts.tooltip);
    let click_key = key.clone();
    let click_chat = card.conversation.clone();
    let click_kind = card.kind.clone();
    let click_ql = card.report.is_some().then(|| card_quick_look(card, cx));

    let glyph = div()
        .flex_none()
        .text_size(text::small())
        .text_color(parts.glyph_color)
        .child(parts.glyph);
    let title = div()
        .id(SharedString::from(format!("room.board.card.title.{key}")))
        .test_support()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.fg)
        .child(card.title.clone());
    let status = div()
        .id(SharedString::from(format!("room.board.card.status.{key}")))
        .test_support()
        .min_w_0()
        .truncate()
        .text_size(text::label())
        .text_color(if card.lane == Lane::NeedsYou {
            t.wait
        } else {
            t.muted
        })
        .when(one_line, |d| d.flex_initial().max_w(relative(0.4)))
        .when(!one_line, |d| d.flex_1())
        .child(parts.detail.clone());
    let age = parts.age.map(|age| {
        div()
            .flex_none()
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(age)
    });

    let base = if one_line {
        div().rounded(radius::ITEM).items_center().gap(space::SM)
    } else {
        ui::card(div(), cx)
            .flex_col()
            .overflow_hidden()
            .gap(space::XXS)
    };
    let hover_bg = if one_line { t.hover } else { t.card_hover };

    let el = base
        .id(SharedString::from(format!("room.board.card.{key}")))
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(card.title.clone())
        .aria_description(parts.detail)
        .aria_selected(is_selected)
        .tooltip(move |w, cx| {
            let tip = tip.clone();
            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(w, cx)
        })
        .flex()
        .flex_none()
        .w_full()
        .min_w_0()
        .px(space::SM)
        .py(space::XS)
        .cursor_pointer()
        .when(is_selected, |d| {
            d.bg(t.selected).shadow(vec![ui::marker(cx)])
        })
        .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .on_hint_click(cx.listener(move |this, _, window, cx| {
            if let Some(named) = this.named.as_mut() {
                named.board.lane = lane_num;
                named.board.index = idx;
                named.board.selected = Some(click_key.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }
            open_card(
                click_chat.as_ref(),
                &click_kind,
                click_ql.as_ref(),
                window,
                cx,
            );
        }));
    let el = if one_line {
        el.child(glyph)
            .child(title)
            .child(status)
            .children(age)
            .children(parts.conductor_chip)
    } else {
        el.child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .child(glyph)
                .child(title)
                .when_some(parts.kind_badge, |d, badge| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(badge),
                    )
                })
                .children(age),
        )
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .child(status)
                .children(parts.conductor_chip),
        )
    };
    el.into_any_element()
}

fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M tk", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}k tk", n / 1_000)
    } else {
        format!("{n} tk")
    }
}

pub(super) fn conductor_for_chat(chat: &chat::Chat, cx: &App) -> Option<String> {
    let conv = chat.conversation(cx)?;
    let scope = chat.scope();
    if let Some(messages) = Messages::in_scope(scope, cx)
        && let Some(dispatch) = messages.saved.dispatches.get(conv)
    {
        return Some(dispatch.conductor.clone());
    }
    if let Some(plan) = plan_loop::plans(scope, cx).find(|p| p.step.worker.as_deref() == Some(conv))
    {
        return Some(plan.conductor.clone());
    }
    Some(conv.to_owned())
}
