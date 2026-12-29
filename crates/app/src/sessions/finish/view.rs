//! The sheet of a finish.

use detached_core::sessions::finish::{Job, Outcome, Record, Target};
use gpui_kit::{
    App, Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, small};
use kit::controls::{button, checkbox, dot, field};
use kit::patterns::{ListRow, Sheet as Over, banner, list_row, sheet};
use kit::tokens::{ICON_SMALL, space};

use super::left::Left;
use super::{FIELDS, Finish, Sheet, plan};

impl Render for Finish {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.0.iter().find(|sheet| sheet.read(cx).shown);
        div().children(shown.cloned())
    }
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fault = self.error.clone().map(|why| {
            let again = button("work.finish.reload", "Try again")
                .on_click(cx.listener(|sheet, _, w, cx| sheet.read(w, cx)));
            banner("work.finish.error", why)
                .tone(Tone::Bad)
                .when(self.history.is_none(), |b| b.button(again))
        });
        self.asks(cx).child(column().gap(space::MD).children(fault))
    }
}

impl Sheet {
    fn title(&self, cx: &App) -> String {
        let sets = Workspace::get(cx).sessions_in(self.scope.id());
        match &self.target {
            Target::Workspace => format!("Finish every mission of {}", self.workspace),
            Target::Session(id) => {
                let set = sets.iter().find(|set| set.id == *id);
                format!("Finish {}", set.map_or("the mission", |set| &set.name))
            }
        }
    }

    fn asks(&self, cx: &Context<Self>) -> Over {
        let pending = self.pending();
        let rows: Vec<_> = match &pending {
            Some(record) => {
                let row = done(self.scope.id(), record, cx);
                record.jobs.iter().enumerate().map(row).collect()
            }
            None => {
                let left = self.left(cx);
                let sets = match self.target {
                    Target::Workspace => plan::missions(self.scope.id(), &self.target, cx),
                    Target::Session(_) => Vec::new(),
                };
                let sets = sets.into_iter().map(|set| Left {
                    icon: Icon::Check,
                    repo: None,
                    what: set.name.clone().into(),
                    then: "goes to History",
                });
                left.into_iter()
                    .chain(sets)
                    .enumerate()
                    .map(|(i, left)| row(i, left))
                    .collect()
            }
        };
        let words = button("work.finish.words", "Add a note for History")
            .quiet()
            .icon(Icon::Edit)
            .on_click(cx.listener(|sheet, _, _, cx| {
                sheet.says = true;
                cx.notify();
            }));
        let trees = checkbox("work.finish.trees", "Remove the worktrees without changes")
            .checked(self.remove)
            .on_change({
                let sheet = cx.entity();
                move |on, _, cx| {
                    sheet.update(cx, |sheet, cx| {
                        sheet.remove = on;
                        cx.notify();
                    })
                }
            });
        let name = match (self.busy, &pending) {
            (true, _) => "Finishing…",
            (false, Some(_)) => "Go on",
            (false, None) => "Finish",
        };
        let idle = pending.is_none() && rows.is_empty() && self.target == Target::Workspace;
        let what = match (&pending, rows.is_empty()) {
            _ if idle => "There are no missions to finish.",
            (Some(_), _) if !self.busy => "It stopped on the way.",
            (None, true) if self.history.is_none() && self.error.is_some() => {
                "What is left could not be read."
            }
            (None, true) if self.history.is_none() || !self.stock.ready(&self.scope, cx) => {
                "Still looking at what is left…"
            }
            (None, true) => "Nothing is left. The mission goes to History.",
            _ => "This is still left:",
        };
        let this = cx.entity();
        sheet("work.finish.sheet", self.title(cx), move |_, cx| {
            this.update(cx, |sheet, cx| {
                // A finish cut off leaves the mission half done.
                if !sheet.busy {
                    sheet.close(cx);
                }
            });
        })
        .child(small(what).dim())
        .child(column().gap_0().mx(-space::SM).children(rows))
        .when(self.stock.trees() > 0, |d| d.child(trees))
        .children(self.goes(cx).map(|goes| small(goes).dim().wraps()))
        .map(|d| match (&pending, self.says) {
            _ if idle => d,
            (Some(_), _) => d,
            (None, false) => d.child(div().flex().ml(-space::WORDS).child(words)),
            (None, true) => {
                let fields = self.words.iter().zip(FIELDS).enumerate();
                d.child(column().children(
                    fields.map(|(i, (state, name))| field(("work.finish.summary", i), state, name)),
                ))
            }
        })
        .act(
            button("work.finish.back", "Cancel")
                .quiet()
                .disabled(self.busy)
                .on_click(cx.listener(|sheet, _, _, cx| sheet.cancel(cx))),
        )
        .act(
            button("work.finish.start", name)
                .main()
                .busy(pending.is_none() && !self.stock.compared(cx))
                .disabled(self.busy || self.history.is_none())
                .grey(idle.then_some("Nothing is picked"))
                .on_click(cx.listener(|sheet, _, w, cx| sheet.run(w, cx))),
        )
    }
}

fn row(i: usize, left: Left) -> ListRow {
    let row = list_row(("work.finish.left", i), left.what)
        .leading(left.icon.size(ICON_SMALL))
        .aside(left.then);
    match left.repo {
        Some(repo) => row.folder(format!("{repo} ")),
        None => row,
    }
}

/// A job of a finish that began, with how it ended.
fn done<'a>(
    scope: &'a ScopeId,
    record: &'a Record,
    cx: &'a App,
) -> impl Fn((usize, &Job)) -> ListRow + 'a {
    move |(i, job)| {
        let row = list_row(("work.finish.job", i), plan::label(job));
        let row = match plan::owner(scope, &record.target, job, &record.jobs, cx) {
            Some(name) => row.folder(format!("{name} ")),
            None => row,
        };
        match record.results.get(&job.key()) {
            Some(Outcome::Confirmed(how)) => {
                row.leading(dot(Tone::Good, "Done")).aside(how.clone())
            }
            Some(Outcome::Failed(why)) => row.leading(dot(Tone::Bad, "Failed")).under(why.clone()),
            None => row.leading(dot(Tone::Dim, "Not yet")),
        }
    }
}
