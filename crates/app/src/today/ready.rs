//! Missions whose work is done, each with its next step.

use detached_core::processes::gate::Status;
use detached_core::sessions::Workset;
use detached_core::sessions::acceptance::{Merge, Row};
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
use crate::forge;
use crate::repos::branches::readiness::{needs_sharing, next_steps};
use crate::repos::{land, lands};
use crate::sessions::{self, Step, is_ready};

fn repos(set: &Workset, cx: &App) -> String {
    let there = set.members.iter().filter(|m| m.state.usable());
    names(there.map(|m| m.repo.as_str()), cx)
}

fn names<'a>(repos: impl Iterator<Item = &'a str>, cx: &App) -> String {
    let w = Workspace::get(cx);
    let names: Vec<_> = repos.map(|repo| w.name_of(repo)).collect();
    names.join(", ")
}

/// Whether it can go, in words.
fn how(rows: Option<&[Row]>) -> String {
    let Some(rows) = rows else {
        return "looking at its branches".into();
    };
    let merged = |r: &Row| {
        r.commit.is_ok() && matches!(r.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged))
    };
    let mut left = rows.iter().filter(|r| !merged(r));
    if let Some(step) = left.clone().flat_map(next_steps).next() {
        return step;
    }
    match left.all(|r| matches!(r.gate, Ok(Status::Passed))) {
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
        let run = acceptance::peek(cx, scope.id(), &set.id);
        let running = run.is_some_and(|run| run.running);
        let rows = acceptance::loaded_preview(cx, set);
        let failed = run.and_then(|run| run.failure(rows)).map(str::to_owned);
        let go: Vec<_> = rows.into_iter().flatten().filter_map(lands).collect();
        let asked = self.confirm.as_ref() == Some(&set.id) && !go.is_empty();
        let under = match (failed, asked) {
            (_, true) => {
                let go = rows.into_iter().flatten().filter(|r| lands(r).is_some());
                let go = names(go.map(|r| r.repo.as_str()), cx);
                format!("Merge into the main branch of {go}?")
            }
            (Some(why), _) => why,
            _ => format!("{} · {}", repos(set, cx), how(rows)),
        };
        let id = set.id.clone();
        let no_merge = (!running && go.is_empty()).then(|| match rows {
            None => "Looking at its branches…".into(),
            Some(rows) => rows
                .iter()
                .flat_map(next_steps)
                .next()
                .unwrap_or_else(|| "Nothing can be merged yet".into()),
        });
        let merge = button(SharedString::from(format!("today.merge.{id}")), "Merge")
            .busy(running)
            .grey(no_merge)
            .on_click(cx.listener(move |this, _, _, cx| {
                if go.len() > 1 && this.confirm.take().as_ref() != Some(&id) {
                    this.confirm = Some(id.clone());
                } else {
                    this.confirm = None;
                    land(&scope, &id, go.clone(), cx);
                }
                cx.notify();
            }));
        let check = rows.into_iter().flatten().find(|r| needs_sharing(r));
        let check = check.map(|row| {
            let at = row.checkout.clone();
            button(
                SharedString::from(format!("today.check.{}", set.id)),
                "Look at the check",
            )
            .on_click(move |_, window, cx| crate::settings::show_check(&at, window, cx))
        });
        if !asked {
            return (under, check.into_iter().chain([merge]).collect());
        }
        let back = button("today.merge.back", "Not now").quiet();
        let back = back.on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            cx.notify();
        }));
        (under, vec![merge.main(), back])
    }
}

/// The next step in the words of the mission's panel, which the button opens to take it there; a
/// merge request is merged on its own page.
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
    let merge = step.request.map(|(repo, number)| {
        button(
            SharedString::from(format!("today.next.{}", set.id)),
            "Merge",
        )
        .on_click(move |_, window, cx| forge::show_mr(cx, window, repo.clone(), number))
    });
    let buttons = step.button.map(open).into_iter().chain(merge);
    (under, buttons.collect())
}
