//! The sheet of a finish, and that of the finished work before.

use detached_core::sessions::finish::{Job, Outcome, Record, Target};
use gpui_kit::{
    App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, small};
use kit::controls::{button, checkbox, dot, field};
use kit::patterns::{ListRow, Sheet as Over, banner, empty, list_row, section, sheet};
use kit::tokens::{ICON_SMALL, space};

use super::left::Left;
use super::{FIELDS, Finish, Sheet, close, plan};
use crate::util;

impl Render for Finish {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.0.clone().filter(|sheet| sheet.read(cx).shown);
        div().children(shown)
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
        let over = match &self.target {
            Some(target) => self.asks(target, cx),
            None => self.before(cx),
        };
        over.child(column().gap(space::MD).children(fault))
    }
}

impl Sheet {
    fn title(&self, target: &Target, cx: &App) -> String {
        let sets = Workspace::get(cx).sessions_in(self.scope.id());
        match target {
            Target::Workspace => format!("Finish every mission of {}", self.workspace),
            Target::Session(id) => {
                let set = sets.iter().find(|set| set.id == *id);
                format!("Finish {}", set.map_or("the mission", |set| &set.name))
            }
        }
    }

    fn asks(&self, target: &Target, cx: &Context<Self>) -> Over {
        let pending = self.pending();
        let rows: Vec<_> = match &pending {
            Some(record) => record.jobs.iter().enumerate().map(done(record)).collect(),
            None => {
                let left = self.left(cx);
                let sets = matches!(target, Target::Workspace)
                    .then(|| plan::missions(self.scope.id(), target, cx))
                    .unwrap_or_default();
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
        let what = match (&pending, rows.is_empty()) {
            (Some(_), _) => "It stopped on the way.",
            (None, true) => "Nothing is left. The mission goes to History.",
            (None, false) => "This is still left:",
        };
        sheet("work.finish.sheet", self.title(target, cx), |_, cx| {
            close(cx)
        })
        .child(small(what).dim())
        .child(column().gap_0().children(rows))
        .when(self.stock.trees() > 0, |d| d.child(trees))
        .map(|d| match (&pending, self.says) {
            (Some(_), _) => d,
            (None, false) => d.child(div().flex().child(words)),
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
                .on_click(|_, _, cx| close(cx)),
        )
        .act(
            button("work.finish.start", name)
                .main()
                .disabled(self.busy || self.history.is_none())
                .on_click(cx.listener(|sheet, _, w, cx| sheet.run(w, cx))),
        )
    }

    fn before(&self, cx: &Context<Self>) -> Over {
        let over = sheet("work.finish.sheet", "Finished before", |_, cx| close(cx)).wide();
        let Some(history) = &self.history else {
            return over;
        };
        let all = history.iter().rev().map(|record| {
            let rows = record.jobs.iter().enumerate().map(done(record));
            let words = [
                ("Goal", &record.summary.goal),
                ("Result", &record.summary.outcome),
                ("Checks", &record.summary.checks),
                ("What remains", &record.summary.remaining),
            ];
            let words = words.into_iter().filter(|(_, text)| !text.is_empty());
            let words = words.map(|(name, text)| small(format!("{name}: {text}")).dim().wraps());
            let state = match (record.completed, record.stopped_work) {
                (Some(_), true) => "finished, its work was stopped",
                (Some(_), false) => "finished",
                (None, _) => "stopped on the way",
            };
            let age = util::age(util::now() - record.at);
            let target = record.target.clone();
            let id = SharedString::from(format!("work.history.{}", record.id));
            let go_on = SharedString::from(format!("work.history.resume.{}", record.id));
            let part = section(id, format!("{}, {state} {age} ago", name(record)))
                .rows(rows)
                .when(record.completed.is_none(), |s| {
                    let go_on =
                        button(go_on, "Go on").on_click(cx.listener(move |sheet, _, _, cx| {
                            sheet.target = Some(target.clone());
                            cx.notify();
                        }));
                    s.action(go_on)
                });
            column().gap(space::XS).child(part).children(words)
        });
        let all: Vec<_> = all.collect();
        if all.is_empty() {
            return over.child(empty("Nothing was finished yet."));
        }
        over.child(column().gap(space::LG).children(all))
    }
}

fn name(record: &Record) -> String {
    let names = record.jobs.iter().filter_map(|job| match job {
        Job::Archive { name, .. } => Some(name.as_str()),
        _ => None,
    });
    let names: Vec<_> = names.collect();
    match names.is_empty() {
        true => "A mission".into(),
        false => names.join(", "),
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
fn done(record: &Record) -> impl Fn((usize, &Job)) -> ListRow + '_ {
    |(i, job)| {
        let id = SharedString::from(format!("work.history.job.{}.{i}", record.id));
        let row = list_row(id, plan::label(job));
        let row = match record.results.get(&job.key()) {
            Some(Outcome::Confirmed(how)) => {
                row.leading(dot(Tone::Good, "Done")).aside(how.clone())
            }
            Some(Outcome::Failed(why)) => row.leading(dot(Tone::Bad, "Failed")).under(why.clone()),
            None => row.leading(dot(Tone::Dim, "Not yet")),
        };
        match job {
            Job::Archive { session, .. } if record.completed.is_some() => {
                let session = session.clone();
                row.on_click(move |_, window, cx| {
                    close(cx);
                    crate::sessions::archive::open_session(&session, window, cx);
                })
            }
            _ => row,
        }
    }
}
