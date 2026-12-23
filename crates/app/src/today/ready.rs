//! Missions whose work is done, each with its next step.

use detached_core::processes::gate::Status;
use detached_core::sessions::Workset;
use detached_core::sessions::acceptance::{Action, Outcome, Row, Selection};
use gpui_kit::{
    App, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    Styled, div,
};
use kernel::workset::acceptance;
use kernel::workspace::Workspace;
use kit::basis::row;
use kit::controls::{Button, State, button, mark};
use kit::patterns::{ListRow, list_row, section};
use kit::tokens::space;

use super::page::Today;
use super::readiness::{can_merge, next_steps};
use super::state::is_ready;
use crate::sessions::{self, Step};

fn repos(set: &Workset, cx: &App) -> String {
    let w = Workspace::get(cx);
    let names = set.members.iter().filter(|m| m.state.usable());
    let names: Vec<_> = names
        .map(|m| match w.name_of(&m.repo) {
            name if name == m.repo => crate::util::folder_name(name),
            name => name,
        })
        .collect();
    names.join(", ")
}

/// Whether it can go, in words.
fn how(rows: Option<&[Row]>) -> String {
    let Some(rows) = rows else {
        return "looking at its branches".into();
    };
    if let Some(step) = rows.iter().flat_map(next_steps).next() {
        return step;
    }
    match rows.iter().all(|r| matches!(r.gate, Ok(Status::Passed))) {
        true => "checks passed".into(),
        false => "can be merged".into(),
    }
}

impl Today {
    pub(super) fn ready(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sets = Workspace::get(cx).sessions().iter();
        let sets: Vec<_> = sets.filter(|set| is_ready(set, cx)).cloned().collect();
        let rows: Vec<_> = sets.iter().map(|set| self.ready_row(set, cx)).collect();
        (!rows.is_empty()).then(|| section("today.ready", "Ready to ship").rows(rows))
    }

    fn ready_row(&self, set: &Workset, cx: &mut Context<Self>) -> ListRow {
        let step = self.steps.get(&set.id).and_then(|step| step.get(cx));
        let (under, end) = match step {
            Some(step) if step.local => self.merge(set, cx),
            step => next(set, step, cx),
        };
        let end = row()
            .gap(space::XS)
            // A press on a button is not one on the row.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(end);
        let id = set.id.clone();
        list_row(
            SharedString::from(format!("today.ready.{id}")),
            set.name.clone(),
        )
        .under(under)
        .leading(mark(State::Ready))
        .trailing(div().child(end))
        .on_click(move |_, window, cx| sessions::resume(&id, window, cx))
    }

    /// The words and the buttons of a mission that goes into the local main.
    fn merge(&self, set: &Workset, cx: &mut Context<Self>) -> (String, Vec<Button>) {
        let scope = Workspace::get(cx).scope().clone();
        let run = acceptance::run(cx, scope.id(), &set.id);
        let running = run.read(cx).running;
        let failed = run
            .read(cx)
            .results
            .iter()
            .find_map(|(_, _, out)| match out {
                Outcome::Failed(why) => Some(why.clone()),
                _ => None,
            });
        let rows = acceptance::loaded_preview(cx, set);
        let go: Vec<Selection> = rows
            .into_iter()
            .flatten()
            .filter(|r| can_merge(r))
            .filter_map(Row::selection)
            .collect();
        let asked = self.confirm.as_ref() == Some(&set.id) && !go.is_empty();
        let under = match (failed, asked) {
            (_, true) => format!("Merge into the main branch of {}?", repos(set, cx)),
            (Some(why), _) => why,
            _ => format!("{} · {}", repos(set, cx), how(rows)),
        };
        let id = set.id.clone();
        let merge = button(SharedString::from(format!("today.merge.{id}")), "Merge")
            .busy(running)
            .disabled(go.is_empty())
            .on_click(cx.listener(move |this, _, _, cx| {
                if go.len() > 1 && this.confirm.take().as_ref() != Some(&id) {
                    this.confirm = Some(id.clone());
                } else {
                    this.confirm = None;
                    ship(&id, go.clone(), cx);
                }
                cx.notify();
            }));
        if !asked {
            return (under, vec![merge]);
        }
        let back = button("today.merge.back", "Not now").quiet();
        let back = back.on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            cx.notify();
        }));
        (under, vec![merge.main(), back])
    }
}

/// The next step in the words of the mission's panel, which the button opens to take it there.
fn next(set: &Workset, step: Option<Step>, cx: &App) -> (String, Vec<Button>) {
    let Some(step) = step else {
        return (repos(set, cx), vec![]);
    };
    let id = set.id.clone();
    let open = |name| {
        let open = button(SharedString::from(format!("today.next.{id}")), name);
        open.on_click(move |_, window, cx| {
            sessions::resume(&id, window, cx);
            sessions::open_mission(window, cx);
        })
    };
    let under = format!("{} · {}", repos(set, cx), step.words);
    (under, step.button.map(open).into_iter().collect())
}

fn ship(id: &str, rows: Vec<Selection>, cx: &App) {
    let scope = Workspace::get(cx).scope();
    let done = scope.accept_session(cx, id.to_owned(), rows, Action::Merge);
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}
