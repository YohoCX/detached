use std::rc::Rc;

use gpui_kit::{App, Context, Entity, KeyDownEvent, PromptLevel, Task, Window};
use kernel::calls::{ChatAction, CouncilAction, ScopeId};
use kernel::council::live as council;
use kernel::doc::Doc;
use kernel::session::plan_loop::{self, StepState};
use kernel::session::{Answer, Item, Session};
use kernel::waiting::{Kind as WaitingKind, Waiting};

use super::super::Overview;
use super::{NoteOpen, QuickLookItem, Snapshot, State, ask_sheet, card_session, open_quick_look};
use crate::chat::board::{Card, CardKind};
use crate::{chat, dock, keymap};

pub(in super::super) fn handle_key(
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

pub(super) fn open_card(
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

pub(super) fn card_quick_look(card: &Card, cx: &App) -> QuickLookItem {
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
        kernel::activity::say("Nothing waiting on this card", false, cx);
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
        crate::spawn_window(window, cx, async move |cx| {
            if matches!(answer.await, Ok(1)) {
                let _ = cx.update(|_, cx| {
                    let run = live_run.read(cx);
                    if let Some(scope) = chat::route(run.scope(), cx) {
                        report_stop(scope.council_action(cx, run.id(), CouncilAction::Stop), cx);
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
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(answer.await, Ok(1)) {
            let _ = cx.update(|_, cx| {
                if kernel::inbox::stop_preview(cx, session.read(cx)) != affected {
                    kernel::activity::say(
                        "The group changed. Open Stop to review its current workers and steps.",
                        true,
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
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}
