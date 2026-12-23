//! The parts of Council's start form.

use detached_core::council::marks::Branch;
use detached_core::council::mode;
use detached_core::council::run::Preview;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{Button, button, field, segmented, select, tip};
use kit::patterns::choice;
use kit::tokens::space;

use super::super::{current_route, start};
use super::{Form, SUBJECTS};
use crate::repos::{RepoScope, repo_menu};
use crate::window;

fn step(id: &'static str, name: &'static str) -> impl ParentElement + IntoElement {
    column()
        .id(id)
        .test_support()
        .min_w_0()
        .gap(space::SM)
        .child(small(name).strong())
}

impl Form {
    /// The subject, and what it is of.
    pub(super) fn subject(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let form = cx.entity();
        let repo = repo_menu(
            "council.form.repo",
            &RepoScope::Pinned(self.repo.clone()),
            false,
            move |next, window, cx| {
                if let RepoScope::Pinned(repo) = next {
                    form.update(cx, |f, cx| f.switch_repo(repo, window, cx));
                }
            },
            cx,
        );
        let form = cx.entity();
        let kinds = select(
            "council.form.subject",
            "What to review",
            SUBJECTS.map(|(name, _)| name),
        )
        .picked(self.kind)
        .on_pick(move |kind, _, cx| {
            form.update(cx, |f, cx| {
                (f.kind, f.mode) = (kind, SUBJECTS[kind].1[0].0);
                f.check(cx);
            });
        });
        let room = |field: AnyElement| div().flex_1().min_w_0().child(field);
        let branch = (self.kind != 1).then(|| {
            let branch = field("council.form.branch", &self.branch, "Branch");
            room(branch.into_any_element())
        });
        let base = (self.kind == 0).then(|| {
            let base = field("council.form.base", &self.base, "Base");
            [
                div().flex_none().child(small("→").faint()),
                room(base.into_any_element()),
            ]
        });
        let item = (self.kind != 0).then(|| {
            let name = match self.kind {
                1 => "MR number",
                2 => "Issue number",
                3 => "Document's path",
                _ => "Your question",
            };
            div().id("council.form.item").test_support().child(field(
                "council.form.item.text",
                &self.item,
                name,
            ))
        });
        step("council.form.step.1", "What to review")
            .child(row().min_w_0().child(kinds).children(repo))
            .child(
                row()
                    .min_w_0()
                    .children(branch)
                    .children(base.into_iter().flatten()),
            )
            .children(item)
    }

    /// The modes of the subject, each with what it does.
    pub(super) fn modes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = SUBJECTS[self.kind].1.iter().enumerate();
        let all = all.map(|(i, &(mode, title, about))| {
            choice(i, title)
                .note(about)
                .picked(mode == self.mode)
                .on_click(cx.listener(move |f, _, _, cx| {
                    f.mode = mode;
                    cx.notify();
                }))
        });
        let all = column()
            .id("council.form.mode")
            .min_w_0()
            .gap(space::XS / 2.)
            .children(all);
        step("council.form.step.2", "How").child(all)
    }

    /// Who finds and who verifies, and under Change the verifier and the budget.
    pub(super) fn who(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let verifies = self.verifies();
        let who = mode::who_for(&providers, self.mode, self.codex, verifies);
        let who = SharedString::from(who);
        let change = button("council.form.change", "Change")
            .quiet()
            .toggles(self.change)
            .on_click(cx.listener(|f, _, _, cx| {
                f.change = !f.change;
                cx.notify();
            }));
        let form = cx.entity();
        let options = mode::VERIFIER_OPTIONS;
        let verifier = self.change && verifies && mode::can_switch_verifier(&providers);
        let verifier = verifier.then(|| {
            let picked = options.iter().position(|(codex, _)| *codex == self.codex);
            segmented("council.form.verifier", "Verifier", options.map(|o| o.1))
                .picked(picked.unwrap_or(0))
                .on_pick(move |n, _, cx| {
                    form.update(cx, |f, cx| {
                        f.codex = options[n].0;
                        cx.notify();
                    });
                })
        });
        let budget = self.change.then(|| {
            let fault = self.budget_of(cx).err().map(|e| {
                div()
                    .id("council.form.budget.error")
                    .test_support()
                    .aria_label(e.clone())
                    .child(small(e).tone(Tone::Bad).wraps())
            });
            column()
                .gap(space::XS)
                .child(div().id("council.form.budget").test_support().child(field(
                    "council.form.budget.text",
                    &self.budget,
                    "Budget",
                )))
                .children(fault)
        });
        let words = div()
            .id("council.form.who")
            .test_support()
            .aria_label(who.clone())
            .tooltip(tip(who.clone()))
            .flex_1()
            .min_w_0()
            .child(small(who).dim());
        step("council.form.step.3", "Who works")
            .child(row().min_w_0().child(words).child(change))
            .children(verifier)
            .children(budget)
    }

    /// The trust of the subject, and what to do about it.
    pub(super) fn access(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = step("council.form.step.4", "What it may do");
        let p = match &self.preview {
            None => return step.child(small("Checking…").faint()),
            Some(Err(e)) => {
                return step.child(
                    div()
                        .id("council.form.error")
                        .test_support()
                        .aria_label(e.clone())
                        .child(small(e.clone()).tone(Tone::Bad).wraps()),
                );
            }
            Some(Ok(p)) => p,
        };
        let why = &p.trust.why;
        let (how, tone) = match p.trust.trusted {
            true => (
                format!("Trusted ({why}): participants work unsandboxed in worktrees of their own"),
                Tone::Ink,
            ),
            false => (
                format!("Untrusted ({why}): a sandboxed, read-only review"),
                Tone::Waits,
            ),
        };
        let theirs: Vec<_> = p.authors.iter().filter(|a| !a.2).collect();
        let authors = format!(
            "{}, {} not by your identities. Authorship can be forged.",
            kit::fmt::count(p.authors.len(), "commit", "commits"),
            theirs.len()
        );
        let theirs = theirs.into_iter().take(5);
        step.child(
            div()
                .id("council.form.trust")
                .test_support()
                .aria_label(how.clone())
                .child(small(how).tone(tone).wraps()),
        )
        .child(tiny(authors).dim().wraps())
        .children(theirs.map(|(sha, who, _)| tiny(format!("{sha} {who}")).faint()))
        .children(self.trust_actions(p, cx))
    }

    fn trust_actions(&self, p: &Preview, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if !p.items.is_empty() && !p.accepted {
            let asks = small("Its agent settings are not accepted:").tone(Tone::Waits);
            out.push(asks.into_any_element());
            let items = p.items.iter().map(|i| tiny(i.clone()).dim().wraps());
            out.extend(items.map(IntoElement::into_any_element));
        }
        let accept = (p.trust.trusted && !p.items.is_empty() && !p.accepted).then(|| {
            let shown = p.clone();
            button("council.form.accept", "Accept these settings").on_click(cx.listener(
                move |f, _, _, cx| {
                    let t = current_route(&f.scope, cx).accept_council(cx, shown.clone());
                    f.after(t, cx);
                },
            ))
        });
        let mark = (!p.trust.trusted && !p.subject.remote && !self.untrusted).then(|| {
            let mark = Branch {
                repo: p.subject.repo.clone(),
                branch: p.subject.branch.clone(),
                head: p.subject.head_sha.clone(),
                ..Default::default()
            };
            button("council.form.mark", "Mark this branch trusted").on_click(cx.listener(
                move |f, _, _, cx| {
                    let t = current_route(&f.scope, cx).mark_council_branch(cx, mark.clone());
                    f.after(t, cx);
                },
            ))
        });
        let only = (p.trust.trusted || self.untrusted).then(|| {
            let label = match self.untrusted {
                true => "Read-only for this run",
                false => "Run it read-only",
            };
            button("council.form.untrusted", label)
                .quiet()
                .toggles(self.untrusted)
                .on_click(cx.listener(|f, _, _, cx| {
                    f.untrusted = !f.untrusted;
                    f.check(cx);
                }))
        });
        let acts = row()
            .flex_wrap()
            .gap(space::XS)
            .children(accept)
            .children(mark)
            .children(only);
        out.push(acts.into_any_element());
        out
    }

    pub(super) fn estimated(&self, cx: &App) -> impl IntoElement + use<> {
        let words = match self.estimate(cx) {
            Some(e) => format!("About {} tokens, from earlier runs", kit::fmt::tokens(e)),
            None => "No estimate: no earlier run of this mode".into(),
        };
        div()
            .id("council.form.estimate")
            .test_support()
            .tooltip(tip(words.clone()))
            .flex_1()
            .min_w_0()
            .child(tiny(words).dim())
    }

    pub(super) fn starts(&self, cx: &mut Context<Self>) -> Button {
        let known = matches!(
            &self.preview,
            Some(Ok(p)) if !p.trust.trusted || p.accepted || p.items.is_empty()
        );
        button("council.form.start", "Start")
            .main()
            .busy(self.busy)
            .disabled(!known || self.budget_of(cx).is_err())
            .on_click(cx.listener(Self::launch))
    }

    fn launch(&mut self, _: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(mut s) = self.start(cx) else { return };
        if let Some(Ok(p)) = &self.preview {
            s.head = Some(p.subject.head_sha.clone());
        }
        let started = start(&self.scope, s, cx);
        self.busy = true;
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = started.await;
            _ = this.update_in(cx, |f, window, cx| {
                f.busy = false;
                match result {
                    Ok(()) => {
                        f.done = true;
                        if f.floats {
                            window::sink(window, cx);
                        }
                    }
                    Err(e) => f.preview = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The estimate and Start, below the rest.
    pub(super) fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        row()
            .id("council.form.bar")
            .test_support()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .p(space::SM)
            .border_t(kit::tokens::HAIR)
            .border_color(kit::colors(cx).line)
            .child(self.estimated(cx))
            .child(self.starts(cx))
    }
}
