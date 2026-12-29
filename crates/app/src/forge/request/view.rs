//! How the form of new merge requests looks.

use detached_core::types::Branches;
use gpui_kit::{
    App, AsyncWindowContext, Context, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{code, column, row, small};
use kit::controls::{Button, button, checkbox, field, select, tip};
use kit::input::Enter;
use kit::patterns::{said, sheet};
use kit::tokens::space;
use kit::{TestSupportExt, Tone};

use super::super::named;
use super::{COMMIT, FORM, Form, JiraMove, Line, Way, uncommitted, unready};
use crate::repos::status::not_committed;
use crate::repos::{Chosen, branch_button, branch_pick};
use crate::{files, window};

impl Form {
    fn change(&mut self, f: impl FnOnce(&mut Self), cx: &mut Context<Self>) {
        if !self.pending {
            f(self);
            self.keep(cx);
        }
        cx.notify();
    }

    /// What is in the way of its request, or what is not known yet.
    fn not(&self, line: &Line, cx: &App) -> Option<String> {
        match self.way(line, cx) {
            Way::Work(row) => match uncommitted(&line.repo, cx) {
                0 => unready(row),
                n => Some(not_committed(n)),
            },
            Way::No(why) => Some(why),
            Way::Reading => Some("Reading…".into()),
            Way::Unread => line.ticked.then(|| "Reading…".into()),
            Way::Pushed(_) => None,
        }
    }

    fn line(&self, at: usize, alone: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let line = &self.lines[at];
        let name = Workspace::get(cx).name_of(&line.repo).to_owned();
        let off = match self.way(line, cx) {
            Way::Work(row) => !row.can_publish(),
            Way::No(_) => true,
            _ => false,
        };
        let name = match alone {
            true => small(name).strong().into_any_element(),
            false => checkbox(("mr.repo", at), name)
                .checked(line.ticked && !off)
                .disabled(off || self.pending)
                .on_change(cx.processor(move |this: &mut Self, on, _, cx| {
                    let tick = |this: &mut Self| {
                        if let Some(line) = this.lines.get_mut(at) {
                            line.ticked = on;
                        }
                    };
                    this.change(tick, cx);
                }))
                .into_any_element(),
        };
        let branch = Repo::get(cx, &line.repo).and_then(Repo::branch);
        let branch = branch.unwrap_or_default();
        let (from, into) = match self.way(line, cx) {
            Way::Pushed(new) => (
                format!("{}:{}", new.source_project.path, new.source_branch),
                Some(new.target_project.path.clone()),
            ),
            _ => (branch, None),
        };
        let says = match &into {
            Some(into) => format!("{from} into {into}"),
            None => from.clone(),
        };
        let end = |id: &'static str, path: String| {
            let words = code(path.clone()).dim();
            (div().id((id, at)).min_w_0())
                .tooltip(tip(path))
                .child(words)
        };
        let route = row()
            .id(("mr.from", at))
            .test_support()
            .min_w_0()
            .aria_label(says)
            .child(end("mr.from.source", from).flex_shrink(1e6))
            .child(div().flex_none().child(small("into").faint()))
            .children(into.map(|into| end("mr.from.target", into)))
            .children(self.target_button(at, cx));
        let error = line.error.clone();
        let error = error.map(|e| said(("mr.error", at), e, Tone::Bad));
        let not = self.not(line, cx);
        let not = not.map(|not| said(("mr.not", at), not, Tone::Dim));
        column().gap(space::XS).child(name).child(
            column()
                .gap(space::XS)
                .when(!alone, |d| d.pl(space::XL))
                .child(route)
                .children(not)
                .children(error),
        )
    }

    fn target_button(&self, at: usize, cx: &mut Context<Self>) -> Option<Button> {
        let line = &self.lines[at];
        let target = self.target(line, cx)?;
        let old = matches!(self.way(line, cx), Way::Work(_)) && self.scope.is_older();
        let button = branch_button(("mr.target", at), &target)
            .quiet()
            .disabled(self.pending || old)
            .on_click(cx.listener(move |this, _, window, cx| this.pick_target(at, window, cx)));
        Some(match old {
            true => button.tip("Update Detached on that machine to choose another branch"),
            false => button.tip("The branch it goes into"),
        })
    }

    fn pick_target(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.lines[at].repo.clone();
        let names = |b: &Branches, _: &App| {
            let mut names: Vec<_> = b.remote.iter().map(|b| b.name.clone()).collect();
            names.sort();
            names.dedup();
            names
        };
        let title = format!("Merge {} into", Workspace::get(cx).name_of(&repo));
        let pick = branch_pick(title, &self.scope, Some(&repo), names);
        let now = self.target(&self.lines[at], cx).unwrap_or_default();
        let form = cx.entity();
        let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
            form.update(cx, |this, cx| {
                let line = this.lines.iter_mut().position(|line| line.repo == repo);
                if let Some(at) = line {
                    this.change(|this| this.lines[at].target = Some(to.name()), cx);
                }
            });
        };
        pick.here(Chosen::Branch(now))
            .other("Find a branch or type its name")
            .open(on_pick, window, cx);
    }

    /// Asks the agent for the commits that are missing.
    fn commit(&self, cx: &Context<Self>) -> Button {
        button("mr.commit", "Ask the agent to commit").on_click(cx.listener(|_, _, window, cx| {
            let told = files::tell(COMMIT.into(), cx);
            let sink = async move |cx: &mut AsyncWindowContext| {
                if told.await {
                    let _ = cx.update(|window, cx| window::sink(window, cx));
                }
            };
            crate::spawn_window(window, cx, sink).detach();
        }))
    }

    fn jira_line(&self, to: &JiraMove, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let edit = |f: fn(&mut JiraMove, usize)| {
            cx.processor(move |this: &mut Self, n: usize, _, cx| {
                if let Some(to) = this.jira_move.as_mut().filter(|_| !this.pending) {
                    f(to, n);
                }
                cx.notify();
            })
        };
        let (on, pick) = (edit(|to, n| to.enabled = n == 1), edit(|to, n| to.to = n));
        let moves = checkbox("mr.jiraMove", format!("Move {} to", to.key))
            .checked(to.enabled)
            .disabled(self.pending)
            .on_change(move |checked, window, cx| on(usize::from(checked), window, cx));
        let states = to.transitions.iter().map(crate::jira::transition_label);
        row().id("mr.jira").test_support().child(moves).child(
            select("mr.jiraTransition", "Next state", states)
                .picked(to.to)
                .disabled(self.pending)
                .on_pick(pick),
        )
    }
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale(cx) {
            window.defer(cx, |window, cx| {
                if window::afloat(window, cx) == Some(FORM) {
                    window::sink(window, cx);
                }
            });
            return div();
        }
        self.follow(window, cx);
        let lines = 0..self.lines.len();
        let listed: Vec<_> = lines
            .filter(|at| self.listed(&self.lines[*at], cx))
            .collect();
        let several = (self.lines.iter())
            .filter(|line| match self.pending {
                true => line.ticked,
                false => self.goes(line, cx),
            })
            .count()
            > 1;
        let waits = self.rows.is_some()
            && (listed.iter()).any(|at| uncommitted(&self.lines[*at].repo, cx) > 0);
        let alone = listed.len() == 1;
        let lines: Vec<_> = (listed.into_iter())
            .map(|at| self.line(at, alone, cx))
            .collect();
        let draft = checkbox("mr.draft", "Draft")
            .checked(self.draft)
            .disabled(self.pending)
            .on_change(cx.processor(|this: &mut Self, on, _, cx| {
                this.change(|this| this.draft = on, cx);
            }));
        let cancel = match self.pending {
            true => button("mr.cancel", "Hide"),
            false => button("mr.cancel", "Cancel"),
        };
        let cancel = cancel.on_click(cx.listener(|this, _, window, cx| {
            if !this.pending {
                ui_state::remove(&this.key, cx);
            }
            window::sink(window, cx);
        }));
        let create = button("mr.submit", "Create")
            .main()
            .busy(self.pending)
            .grey(self.lacks(cx))
            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)));
        let name = match several {
            true => "New merge requests",
            false => "New merge request",
        };
        let jira = self.jira_move.as_ref();
        let face = sheet(FORM, name, |window, cx| window::sink(window, cx))
            .wide()
            .first(&self.title.focus_handle(cx))
            .children(lines)
            .child(named(
                "Title",
                field("mr.title", &self.title, "Title").disabled(self.pending),
            ))
            .child(named(
                "Description",
                field("mr.description", &self.text, "Description").disabled(self.pending),
            ))
            .child(draft)
            .children(jira.map(|to| self.jira_line(to, cx)))
            .children(self.jira_error.as_ref().map(|(key, err)| {
                said(
                    "mr.jira.error",
                    format!("Transitions for {key} could not be read: {err}"),
                    Tone::Bad,
                )
            }));
        let face = match waits {
            true => face.act(self.commit(cx)),
            false => face,
        };
        let submit = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.create(window, cx);
            cx.stop_propagation();
        };
        div()
            .capture_action(cx.listener(move |this, enter: &Enter, window, cx| {
                if enter.secondary {
                    submit(this, window, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" && e.keystroke.modifiers.secondary(cx) {
                    submit(this, window, cx);
                }
            }))
            .child(face.act(cancel).act(create))
    }
}
