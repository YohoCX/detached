//! The four steps and bottom bar of Council's start form.

use detached_core::council::marks::Branch;
use detached_core::council::mode;
use detached_core::council::run::Preview;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use ui::key_hints::HintClick;
use ui::theme::{GAP, text};
use ui::{self, theme};

use super::super::{current_route, start};
use super::{Form, SUBJECTS};

impl Form {
    /// Step 1: the subject, and what it is of.
    pub(super) fn subject(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kinds: Vec<(usize, &str)> = SUBJECTS.iter().map(|s| s.0).enumerate().collect();
        let me = cx.entity().downgrade();
        let form = cx.entity();
        let repo_picker = crate::repos::repo_picker(
            "council.form.repo",
            &crate::repos::RepoScope::Pinned(self.repo.clone()),
            false,
            move |next, window, cx| {
                if let crate::repos::RepoScope::Pinned(repo) = next {
                    form.update(cx, |f, cx| f.switch_repo(repo, window, cx));
                }
            },
            window,
            cx,
        );
        let field =
            |input: &Entity<InputState>| div().flex_1().min_w_0().child(ui::input(input, cx));
        ui::step("council.form.step.1", 1, "What to review", cx)
            .children(repo_picker)
            .child(
                ui::segmented(
                    "council.form.subject",
                    &kinds,
                    self.kind,
                    move |kind, _, cx| {
                        me.update(cx, |f, cx| {
                            (f.kind, f.mode) = (kind, SUBJECTS[kind].1[0].0);
                            f.check(cx);
                        })
                        .ok();
                    },
                    cx,
                )
                .flex_wrap(),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(GAP)
                    .when(self.kind != 1, |d| d.child(field(&self.branch)))
                    .when(self.kind == 0, |d| {
                        d.child(div().flex_none().text_color(theme(cx).muted).child("→"))
                            .child(field(&self.base))
                    })
                    .when(self.kind != 0, |d| {
                        d.child(
                            div()
                                .id("council.form.item")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .child(ui::input(&self.item, cx)),
                        )
                    }),
            )
    }

    /// Step 2: the modes of the subject, each with what it does.
    pub(super) fn modes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = SUBJECTS[self.kind]
            .1
            .iter()
            .enumerate()
            .map(|(i, &(mode, title, about))| {
                let on = mode == self.mode;
                ui::pressable(i)
                    .aria_toggled(on.into())
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(GAP)
                    .on_hint_click(cx.listener(move |f, _, _, cx| {
                        f.mode = mode;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if on { t.accent } else { t.muted })
                            .child(if on { "●" } else { "○" }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.test_text(title)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(about),
                            ),
                    )
            });
        ui::step("council.form.step.2", 2, "How", cx).child(
            div()
                .id("council.form.mode")
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(GAP)
                .children(rows),
        )
    }

    /// Step 3: who finds and who verifies, and under "change" the verifier and the budget.
    pub(super) fn who(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let who = SharedString::from(mode::who_for(
            &providers,
            self.mode,
            self.codex,
            self.verifies(),
        ));
        let me = cx.entity().downgrade();
        ui::step("council.form.step.3", 3, "Who", cx)
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(GAP)
                    .child(
                        div()
                            .id("council.form.who")
                            .test_support()
                            .aria_label(who.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tooltip(ui::tooltip::for_text(who.clone()))
                            .child(who),
                    )
                    .child(
                        ui::button("council.form.change", "change", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|f, _, _, cx| {
                                f.change = !f.change;
                                cx.notify();
                            })),
                    ),
            )
            .when(
                self.change && mode::can_switch_verifier(&providers) && self.verifies(),
                |s| {
                    s.child(ui::segmented(
                        "council.form.verifier",
                        &mode::VERIFIER_OPTIONS,
                        self.codex,
                        move |codex, _, cx| {
                            me.update(cx, |f, cx| {
                                f.codex = codex;
                                cx.notify();
                            })
                            .ok();
                        },
                        cx,
                    ))
                },
            )
            .when(self.change, |s| {
                s.child(
                    div()
                        .id("council.form.budget")
                        .test_support()
                        .child(ui::input(&self.budget, cx)),
                )
                .when_some(self.budget_of(cx).err(), |s, e| {
                    s.child(
                        div()
                            .id("council.form.budget.error")
                            .test_support()
                            .aria_label(e.clone())
                            .text_color(theme(cx).error)
                            .child(e),
                    )
                })
            })
    }

    /// Step 4: the trust of the subject, and what to do about it.
    pub(super) fn access(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut s = ui::step("council.form.step.4", 4, "Access", cx);
        match &self.preview {
            None => s = s.child(div().text_color(t.muted).child("Checking…")),
            Some(Err(e)) => {
                s = s.child(
                    div()
                        .id("council.form.error")
                        .test_support()
                        .aria_label(e.clone())
                        .text_color(t.error)
                        .child(e.clone()),
                )
            }
            Some(Ok(p)) => {
                let color = if p.trust.trusted {
                    t.success
                } else {
                    t.warning
                };
                let how = match p.trust.trusted {
                    true => format!(
                        "Trusted ({}): participants work unsandboxed in worktrees of their own",
                        p.trust.why
                    ),
                    false => format!("Untrusted ({}): a sandboxed, read-only review", p.trust.why),
                };
                let theirs = p.authors.iter().filter(|a| !a.2).count();
                s = s
                    .child(
                        div()
                            .id("council.form.trust")
                            .test_support()
                            .aria_label(how.clone())
                            .text_color(color)
                            .child(how),
                    )
                    .child(div().text_color(t.muted).child(format!(
                        "{} commits, {theirs} not by your identities. Authorship can be forged.",
                        p.authors.len()
                    )))
                    .children(
                        p.authors
                            .iter()
                            .filter(|a| !a.2)
                            .take(5)
                            .map(|(sha, who, _)| {
                                div()
                                    .min_w_0()
                                    .text_size(text::small())
                                    .truncate()
                                    .child(format!("{sha} {who}"))
                            }),
                    )
                    .children(self.trust_actions(p, cx));
            }
        }
        s
    }

    fn trust_actions(&self, p: &Preview, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
        let mut out = Vec::new();
        if !p.items.is_empty() && !p.accepted {
            out.push(
                div()
                    .text_color(t.warning)
                    .child("Its agent settings are not accepted:")
                    .into_any_element(),
            );
            out.extend(p.items.iter().map(|i| {
                div()
                    .text_size(text::small())
                    .child(i.clone())
                    .into_any_element()
            }));
            if p.trust.trusted {
                let shown = p.clone();
                out.push(
                    ui::button("council.form.accept", "Accept these settings", cx)
                        .test_support()
                        .on_hint_click(cx.listener(move |f, _, _, cx| {
                            let t = current_route(&f.scope, cx).accept_council(cx, shown.clone());
                            f.after(t, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        if !p.trust.trusted && !p.subject.remote && !self.untrusted {
            let (repo, branch, head) = (
                p.subject.repo.clone(),
                p.subject.branch.clone(),
                p.subject.head_sha.clone(),
            );
            out.push(
                ui::button("council.form.mark", "Mark this branch trusted", cx)
                    .test_support()
                    .on_hint_click(cx.listener(move |f, _, _, cx| {
                        let b = Branch {
                            repo: repo.clone(),
                            branch: branch.clone(),
                            head: head.clone(),
                            ..Default::default()
                        };
                        let t = current_route(&f.scope, cx).mark_council_branch(cx, b);
                        f.after(t, cx);
                    }))
                    .into_any_element(),
            );
        }
        if p.trust.trusted || self.untrusted {
            let label = if self.untrusted {
                "Read-only for this run"
            } else {
                "Run it read-only"
            };
            out.push(
                ui::button("council.form.untrusted", label, cx)
                    .test_support()
                    .on_hint_click(cx.listener(|f, _, _, cx| {
                        f.untrusted = !f.untrusted;
                        f.check(cx);
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    /// The estimate and Start, below the steps.
    pub(super) fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let estimate = self
            .estimate(cx)
            .map_or("No estimate: no earlier run of this mode".into(), |e| {
                format!("About {} tokens, from earlier runs", ui::fmt::tokens(e))
            });
        let ready = !self.busy
            && self.budget_of(cx).is_ok()
            && matches!(&self.preview, Some(Ok(p)) if !p.trust.trusted || p.accepted || p.items.is_empty());
        div()
            .id("council.form.bar")
            .test_support()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(GAP)
            .pt(GAP)
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .id("council.form.estimate")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.muted)
                    .tooltip(ui::tooltip::for_text(estimate.clone()))
                    .child(estimate),
            )
            .child(
                ui::disabled(
                    ui::primary_button("council.form.start", "Start", cx)
                        .when(!ready, |b| b.opacity(0.5))
                        .when(ready, |b| {
                            b.on_hint_click(cx.listener(|f, _, window, cx| {
                                let Ok(mut s) = f.start(cx) else { return };
                                if let Some(Ok(p)) = &f.preview {
                                    s.head = Some(p.subject.head_sha.clone());
                                }
                                let started = start(&f.scope, s, cx);
                                f.busy = true;
                                f._tasks.push(cx.spawn_in(window, async move |this, cx| {
                                    let result = started.await;
                                    this.update_in(cx, |f, window, cx| {
                                        f.busy = false;
                                        match result {
                                            Ok(()) => {
                                                f.done = true;
                                                if let Some(done) = f.on_done.take() {
                                                    done(window, cx);
                                                }
                                            }
                                            Err(e) => f.preview = Some(Err(e.to_string())),
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                }));
                                cx.notify();
                            }))
                        }),
                    !ready,
                )
                .test_support(),
            )
    }
}
