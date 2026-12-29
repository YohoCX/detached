//! What waits for the person in the current mission, between its next step and Agents.

use std::rc::Rc;

use detached_core::sessions::tasks::State as TaskState;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, MouseButton, ParentElement, Window, div,
};
use kernel::council::live;
use kernel::council::owner::council_mission;
use kernel::doc::Doc;
use kernel::waiting::{Entry, Kind, waits_in};
use kernel::workspace::Workspace;
use kit::controls::{Button, State as MarkState, button, mark};
use kit::patterns::{ListRow, Section, list_row, section};

use super::Mission;
use super::tasks::task_title;
use crate::council::council_paused;
use crate::{chat, council, panel, waiting};

/// What the button of a row does: what a click on the row does, or its own.
enum Act {
    Open(&'static str),
    Own(Button),
}

fn wait_row(
    at: usize,
    title: String,
    under: Option<String>,
    tip: String,
    act: Act,
    open: impl Fn(&mut Window, &mut App) + 'static,
) -> ListRow {
    let open = Rc::new(open);
    let btn = match act {
        Act::Open(label) => {
            let open = open.clone();
            button(("mission.wait.open", at), label).on_click(move |_, w, cx| open(w, cx))
        }
        Act::Own(btn) => btn,
    };
    let btn = div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(btn.quiet());
    let row = list_row(("mission.wait", at), title)
        .tip(tip)
        .leading(mark(MarkState::Waiting))
        .trailing(btn)
        .on_click(move |_, w, cx| open(w, cx));
    match under {
        Some(under) => row.under(under),
        None => row,
    }
}

fn tip_with(title: &str, under: Option<&str>) -> String {
    match under {
        Some(under) if under != title => format!("{title}\n{under}"),
        _ => title.to_owned(),
    }
}

fn entry_row(at: usize, entry: &Entry, cx: &App) -> ListRow {
    let (title, under, action) = match &entry.kind {
        Kind::Ask {
            session,
            title,
            question,
            ..
        } => {
            let summary = chat::entry_summary(entry, cx)
                .or_else(|| (!title.is_empty()).then(|| title.clone()))
                .unwrap_or_else(|| {
                    if *question {
                        "Agent has a question"
                    } else {
                        "Permission requested"
                    }
                    .into()
                });
            let who = session
                .upgrade()
                .and_then(|s| kernel::session::task_title(cx, s.entity_id()))
                .unwrap_or_else(|| waiting::checkout_name(entry, cx));
            (summary, Some(who), "Answer")
        }
        Kind::Fix { title, .. } => (
            "Council fix ready".into(),
            (!title.is_empty()).then(|| title.clone()),
            "Open",
        ),
        Kind::Council { count, .. } => (
            format!(
                "Council found {}",
                kit::fmt::count(*count, "finding", "findings")
            ),
            Some(waiting::checkout_name(entry, cx)),
            "Open",
        ),
    };
    let tip = tip_with(&title, under.as_deref());
    let entry = entry.clone();
    wait_row(at, title, under, tip, Act::Open(action), move |w, cx| {
        waiting::open(&entry, Some(w), cx)
    })
}

/// Without those of the chat `beside` the panel, which shows them itself. The task that is being
/// `answered` has its question whole and the field under it.
pub(super) fn group(
    beside: Option<Doc>,
    mut answered: Option<(u32, AnyElement)>,
    cx: &Context<Mission>,
) -> Option<Section> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let session_id = w.session_id();
    let mut rows = Vec::new();
    let mut below = None;

    let beside = match beside {
        Some(Doc::Chat { repo, n }) => chat::find(&repo, n, cx),
        _ => None,
    };
    let told = |entry: &&Entry| beside.is_some() && waiting::entry_chat(entry, cx) == beside;
    for entry in waits_in(&scope.workspace, session_id, cx).filter(|e| !told(e)) {
        rows.push(entry_row(rows.len(), entry, cx));
    }

    for run in live::all_in(scope, cx) {
        let c = run.read(cx);
        if council_mission(scope, c, cx).0 != session_id || !council_paused(c) {
            continue;
        }
        let title = format!("{} is paused", c.title());
        let under = c.state.paused.clone().filter(|s| !s.is_empty());
        let tip = tip_with(&title, under.as_deref());
        let doc = Doc::Council {
            repo: c.repo.clone(),
            task: c.task.clone(),
            round: c.run.clone(),
        };
        rows.push(wait_row(
            rows.len(),
            title,
            under,
            tip,
            Act::Own(council::go_on(("mission.wait.open", rows.len()), &run, cx)),
            move |w, cx| panel::open_doc(doc.clone(), w, cx),
        ));
    }

    if let Some(list) = kernel::workset::tasks::loaded(cx, scope, session_id) {
        let view = cx.entity();
        for task in list.tasks.iter().filter(|t| t.state == TaskState::Waiting) {
            let title = task_title(&task.title);
            let under = task
                .why
                .as_deref()
                .filter(|w| !w.is_empty())
                .map(str::to_owned);
            let tip = tip_with(&title, under.as_deref());
            let id = task.id;
            let view = view.clone();
            let row = wait_row(
                rows.len(),
                title,
                under,
                tip,
                Act::Open("Answer"),
                move |w, cx| {
                    view.update(cx, |this, cx| this.tasks.tell(id, w, cx));
                },
            );
            rows.push(match answered.take_if(|(of, _)| *of == id) {
                Some((_, field)) => {
                    below = Some((rows.len(), field));
                    row.whole()
                }
                None => row,
            });
        }
    }

    (!rows.is_empty()).then(|| {
        let waits = section("mission.waits", "Waits for you").count(rows.len());
        let waits = waits.rows(rows);
        match below {
            Some((at, answer)) => waits.below(at, answer),
            None => waits,
        }
    })
}
