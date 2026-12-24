//! Which repository is added, on which branch and from where.

use detached_core::git::worktree::Preview;
use detached_core::sessions::Request;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Div, IntoElement, ParentElement, SharedString, Styled, div};
use kit::basis::{column, row, tiny};
use kit::controls::{Button, MenuButton, button, checkbox, field, item, menu, menu_button};
use kit::tokens::{sheet, space};

use super::super::{Dialog, Form, Row, Sheet, existing, valid};
use super::{beneath, named, quiet, warning};
use crate::util::shorten_home;

impl Sheet {
    pub(super) fn form(&self, f: &Form, cx: &Context<Self>) -> Div {
        let branch = self.branch.read(cx).value();
        let rows = f
            .rows
            .iter()
            .map(|row| self.repository(f, row, &branch, cx));
        column()
            .gap(space::MD)
            .child(named("sessions.new.branch", "Branch", &self.branch))
            .child(match f.rows.is_empty() {
                true => quiet("No other repository in this workspace.").into_any_element(),
                false => column().gap(space::XS).children(rows).into_any_element(),
            })
    }

    pub(super) fn add_button(&self, f: &Form, cx: &Context<Self>) -> Button {
        let label = match f.rows.iter().find(|r| r.checked) {
            Some(row) => format!("Add {}", row.repo.name),
            None => "Add repository".into(),
        };
        self.act("sessions.create.submit", label, Self::submit, cx)
            .main()
            .shrinks(sheet::USUAL / 2.)
            .disabled(self.busy || !valid(f))
    }

    fn repository(&self, f: &Form, of: &Row, branch: &str, cx: &Context<Self>) -> Div {
        let i = of.i;
        let request = of.request(branch, cx);
        let looks =
            of.checked && !of.adopt && of.preview.is_none() && !request.branch.trim().is_empty();
        let name = checkbox(("sessions.repository", i), of.repo.name.clone())
            .checked(of.checked)
            .disabled(self.busy)
            .tip(of.repo.path.clone())
            .on_change({
                let sheet = cx.entity();
                move |on, _, cx| sheet.update(cx, |s, cx| s.pick(i, on, cx))
            });
        let failed = f.failures.get(&of.repo.path);
        column()
            .gap(space::XS)
            .child(
                row()
                    .child(div().flex_1().min_w_0().child(name))
                    .when(looks, |d| d.child(tiny("Checking…").dim()))
                    .when(of.checked && !of.adopt, |d| {
                        d.child(self.customize(i, of.customize, cx))
                    }),
            )
            .when(of.checked, |d| {
                let failed = failed.map(|e| warning(("sessions.creationError", i), e.clone()));
                d.child(self.chosen(f, of, &request, cx).children(failed))
            })
    }

    /// One repository is added at a time.
    fn pick(&mut self, i: usize, on: bool, cx: &mut Context<Self>) {
        if let Some(Dialog::Form(f)) = &mut self.dialog {
            for row in &mut f.rows {
                (row.checked, row.adopt) = (row.i == i && on, false);
            }
        }
        self.preview(cx);
    }

    fn chosen(&self, f: &Form, of: &Row, request: &Request, cx: &Context<Self>) -> Div {
        let i = of.i;
        let there = existing(f, &of.repo.path, &request.branch).map(|c| {
            let label = match of.adopt {
                true => "A new worktree".into(),
                false => format!("Use the worktree at {}", shorten_home(&c.path)),
            };
            self.row_act(("sessions.useWorktree", i), label, cx, move |s, cx| {
                if let Some(Dialog::Form(f)) = &mut s.dialog {
                    f.rows[i].adopt = !f.rows[i].adopt;
                }
                s.preview(cx);
            })
        });
        beneath().children(there).when(!of.adopt, |d| {
            let own = of.customize.then(|| self.customized(of, request));
            d.children(own).children(self.refusal(of))
        })
    }

    fn customize(&self, i: usize, open: bool, cx: &Context<Self>) -> Button {
        let label = if open { "Done" } else { "Options" };
        self.row_act(("sessions.customize", i), label, cx, move |s, cx| {
            if let Some(Dialog::Form(f)) = &mut s.dialog {
                f.rows[i].customize = !f.rows[i].customize;
                cx.notify();
            }
        })
        .quiet()
    }

    fn row_act(
        &self,
        id: (&'static str, usize),
        label: impl Into<SharedString>,
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Button {
        button(id, label)
            .shrinks(sheet::USUAL)
            .disabled(self.busy)
            .on_click(cx.listener(move |s, _, _, cx| act(s, cx)))
    }

    fn customized(&self, of: &Row, request: &Request) -> Div {
        let i = of.i;
        let plan = of.preview.as_ref().and_then(|p| p.as_ref().ok());
        let from = plan.is_none_or(|p| p.new_branch).then(|| {
            let picker = plan.map(|p| self.base_picker(of, p, request));
            let name = div().flex_1().child(tiny("Start from").dim());
            column()
                .w_full()
                .gap(space::XS)
                .child(row().child(name).children(picker))
                .child(field(("sessions.base", i), &of.base, "Start from"))
        });
        let says = plan.map(|p| {
            let lines = [
                Some(plain(&p.decision)),
                Some(shorten_home(&p.path.display().to_string())),
                recipe_text(p),
            ];
            let lines = lines.into_iter().flatten();
            column()
                .gap_0()
                .children(lines.map(|line| tiny(line).dim().wraps()))
        });
        column()
            .w_full()
            .child(named(
                ("sessions.override", i),
                "Another branch here",
                &of.branch,
            ))
            .children(from)
            .children(says)
    }

    fn refusal(&self, of: &Row) -> Option<impl IntoElement + use<>> {
        let Some(Err(error)) = &of.preview else {
            return None;
        };
        let refused = warning(("sessions.refusal", of.i), error.clone());
        let repo = of.repo.path.clone();
        let trust = button(("sessions.trust", of.i), "Trust…")
            .disabled(self.busy)
            .on_click(move |_, _, cx| crate::settings::open_repo(cx, "sharing", repo.clone()));
        Some(match error.contains("Accept the worktree recipe") {
            true => refused.button(trust),
            false => refused,
        })
    }

    fn base_picker(&self, of: &Row, p: &Preview, request: &Request) -> MenuButton {
        let short = |b: &str| b.trim_start_matches("refs/remotes/").to_owned();
        let caption = match &request.base {
            Some(base) => plain(&short(base)),
            None => plain(p.decision.trim_start_matches("New branch from ")),
        };
        let caption = match caption.as_str() {
            "the main checkout" => "The main checkout".into(),
            _ => caption,
        };
        let own = [
            ("The usual one".to_owned(), String::new()),
            ("The main checkout".into(), "HEAD".into()),
        ];
        let all: Vec<_> = (own.into_iter())
            .chain(p.bases.iter().map(|b| (short(b), b.clone())))
            .collect();
        let base = of.base.clone();
        let button = button(("sessions.basePicker", of.i), caption)
            .quiet()
            .opens()
            .shrinks(sheet::USUAL)
            .disabled(self.busy);
        menu_button(button, move |_| {
            all.iter()
                .enumerate()
                .fold(menu(), |menu, (n, (name, value))| {
                    let (base, value) = (base.clone(), value.clone());
                    menu.item(item(("sessions.base.pick", n), name.clone()).on_click(
                        move |window, cx| {
                            base.update(cx, |input, cx| input.set_value(&value, window, cx))
                        },
                    ))
                })
        })
    }
}

/// What git calls HEAD is where the main checkout stands.
fn plain(words: &str) -> String {
    match words.strip_suffix("HEAD") {
        Some(start) if start.is_empty() || start.ends_with(' ') => {
            format!("{start}the main checkout")
        }
        _ => words.to_owned(),
    }
}

fn recipe_text(p: &Preview) -> Option<String> {
    let copies = &p.recipe.copies;
    let copies = (!copies.is_empty()).then(|| format!("copies {}", copies.join(", ")));
    let runs = (p.recipe.install.as_ref()).map(|install| format!("runs {install}"));
    let steps: Vec<_> = copies.into_iter().chain(runs).collect();
    (!steps.is_empty()).then(|| kit::fmt::capitalize(&steps.join(", ")))
}
