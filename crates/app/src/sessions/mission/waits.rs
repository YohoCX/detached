//! What waits for the person in the current mission, between its next step and Agents.

use std::rc::Rc;

use detached_core::sessions::tasks::State as TaskState;
use gpui_kit::{App, Context, InteractiveElement, MouseButton, ParentElement, Window, div};
use kernel::council::live;
use kernel::council::owner::council_mission;
use kernel::doc::Doc;
use kernel::session::plan_loop::{self, StepState};
use kernel::waiting::{Entry, Kind, waits_in};
use kernel::workspace::Workspace;
use kit::controls::{State as MarkState, button, mark};
use kit::patterns::{ListRow, Section, list_row, section};

use super::super::api;
use super::Mission;
use super::tasks::task_title;
use crate::council::council_paused;
use crate::{chat, panel, waiting};

fn wait_row(
    at: usize,
    title: String,
    under: Option<String>,
    tip: String,
    action: &'static str,
    open: impl Fn(&mut Window, &mut App) + 'static,
) -> ListRow {
    let open = Rc::new(open);
    let open_btn = open.clone();
    let btn = button(("mission.wait.open", at), action)
        .quiet()
        .on_click(move |_, w, cx| open_btn(w, cx));
    let btn = div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(btn);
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
    wait_row(at, title, under, tip, action, move |_, cx| {
        waiting::open(&entry, cx)
    })
}

/// Without those of the chat `beside` the panel, which shows them itself.
pub(super) fn group(beside: Option<Doc>, cx: &Context<Mission>) -> Option<Section> {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let session_id = w.session_id();
    let mut rows = Vec::new();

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
            "Open",
            move |w, cx| panel::open_doc(doc.clone(), w, cx),
        ));
    }

    for plan in plan_loop::plans(scope, cx) {
        let StepState::Paused(why) = &plan.state else {
            continue;
        };
        if plan.workset != session_id {
            continue;
        }
        let title = format!("Step {} of {} is paused", plan.step.index, plan.total);
        let under = (!why.is_empty()).then(|| why.clone());
        let tip = tip_with(&title, under.as_deref());
        let (plan_scope, conductor) = (scope.clone(), plan.conductor.clone());
        let id = session_id.to_owned();
        rows.push(wait_row(
            rows.len(),
            title,
            under,
            tip,
            "Open",
            move |w, cx| {
                let found = kernel::chat::all(&plan_scope, cx)
                    .find(|c| c.read(cx).shows(&conductor, cx))
                    .cloned();
                match found {
                    Some(chat) => chat::show_chat(&chat, cx),
                    None => api::resume(&id, w, cx),
                }
            },
        ));
    }

    if let Some(list) = kernel::workset::tasks::loaded(cx, scope, session_id) {
        let view = cx.entity();
        for task in list.tasks.iter().filter(|t| t.state == TaskState::Waiting) {
            let title = task_title(&task.title);
            let under = task.why.clone().filter(|w| !w.is_empty());
            let tip = tip_with(&title, under.as_deref());
            let id = task.id;
            let view = view.clone();
            rows.push(wait_row(
                rows.len(),
                title,
                under,
                tip,
                "Answer",
                move |w, cx| {
                    view.update(cx, |this, cx| this.tasks.tell(id, w, cx));
                },
            ));
        }
    }

    (!rows.is_empty()).then(|| {
        section("mission.waits", "Waits for you")
            .count(rows.len())
            .rows(rows)
    })
}
