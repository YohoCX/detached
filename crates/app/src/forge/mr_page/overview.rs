//! The Overview tab: what the request says, how it merges, its review and its threads.

use detached_core::types::{MergeRequest, MrAction, MrState};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::Textarea;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kernel::ui_state;
use ui::page::button;
use ui::{self, radius, text, theme};

use super::super::labelled;
use super::super::mr::is_gitlab;
use super::review::PendingReview;
use super::{MrPage, muted};

impl MrPage {
    /// Labels, Reviewers and Approved by, each when there are some.
    fn facts(&self, m: &MergeRequest, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
        let pill = |(i, l): (usize, &String)| {
            let tip = l.clone();
            div()
                .id(("mr.label", i))
                .max_w(theme::control::tag_max())
                .min_w_0()
                .truncate()
                .px(ui::space::SM)
                .rounded(radius::PILL)
                .bg(t.hover)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(ui::tooltip::for_text(tip))
                .child(l.clone())
        };
        let facts = [
            ("mr.labels", "Labels", &m.labels, true),
            ("mr.reviewers", "Reviewers", &m.reviewers, false),
            ("mr.approved", "Approved by", &m.approved_by, false),
        ];
        let facts = facts.into_iter().filter(|f| !f.2.is_empty());
        let fact = |(id, dt, all, pills): (&'static str, &'static str, &Vec<String>, bool)| {
            let dd = match pills {
                true => div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap(ui::space::XS)
                    .children(all.iter().enumerate().map(pill)),
                false => div().flex_1().min_w_0().child(all.join(", ")),
            };
            labelled(id, format!("{dt} {}", all.join(", ")))
                .flex()
                .min_w_0()
                .gap(ui::space::LG)
                .text_size(text::small())
                .child(
                    div()
                        .flex_none()
                        .w(theme::forge::fact_label())
                        .text_color(t.muted)
                        .child(dt),
                )
                .child(dd)
                .into_any_element()
        };
        facts.map(fact).collect()
    }

    pub(super) fn overview(
        &self,
        m: &MergeRequest,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let (busy, gitlab) = (self.busy, is_gitlab(m));
        let act = |a: MrAction| {
            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.act(a.clone(), cx).detach()
            }
        };
        let row = || div().flex().flex_wrap().justify_start().gap(ui::space::MD);
        let open = m.state == MrState::Open;
        let blank = self.review.read(cx).value().trim().is_empty();
        let has_review = !gitlab && !self.read_only && (open || self.pending_review.is_some());
        let review_body = has_review.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(ui::space::MD)
                .child(
                    div()
                        .id("mr.review")
                        .test_support()
                        .child(Textarea::new(&self.review).disabled(!open)),
                )
                .when_some(self.pending_review.as_ref(), |d, pending| {
                    let stale = !pending.matches(m);
                    let count = pending.comments.len();
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(ui::space::SM)
                            .child(format!("Inline comments in this review ({count})"))
                            .children(pending.comments.iter().map(|c| {
                                muted(format!("{}:{} · {}", c.path, c.line, c.body), cx)
                            }))
                            .when(pending.attempted && !busy, |d| {
                                d.child("Check the pull request for the submitted review before starting a new one.")
                            })
                            .when(stale, |d| {
                                d.child("These comments are on an earlier revision.")
                            }),
                    )
                })
        });
        let action_row = row()
            .when(open, |d| d.children(self.merge.submit(m, busy, cx)))
            .when(open && gitlab, |d| {
                let (label, a) = match m.approved {
                    true => ("Unapprove", MrAction::Unapprove),
                    false => (
                        "Approve",
                        MrAction::Approve {
                            head_sha: m.head_sha.clone(),
                        },
                    ),
                };
                d.child(button("mr.approve", label, !busy, cx, act(a)))
                    .child(button(
                        "mr.request_changes",
                        "Request changes",
                        !busy,
                        cx,
                        act(MrAction::RequestChanges {
                            body: String::new(),
                        }),
                    ))
            })
            .when(has_review && open, |d| {
                d.when(!m.approved, |d| {
                    d.child(button(
                        "mr.approve",
                        "Approve",
                        !busy,
                        cx,
                        act(MrAction::Approve {
                            head_sha: m.head_sha.clone(),
                        }),
                    ))
                })
                .child(button(
                    "mr.request_changes",
                    "Request changes",
                    !busy && !blank,
                    cx,
                    |this, window, cx| this.request_changes(window, cx),
                ))
            })
            .when(has_review, |d| {
                d.when_some(self.pending_review.as_ref(), |d, pending| {
                    let stale = !pending.matches(m);
                    d.child(button(
                        "mr.review.discard",
                        "Discard review",
                        !busy,
                        cx,
                        |this, window, cx| {
                            if ui_state::get::<PendingReview>(&this.review_key, cx)
                                == this.pending_review
                            {
                                ui_state::set(&this.review_key, None::<PendingReview>, cx);
                                this.review.update(cx, |s, cx| s.set_value("", window, cx));
                            }
                            this.pending_review = ui_state::get(&this.review_key, cx);
                            cx.notify();
                        },
                    ))
                    .child(button(
                        "mr.review.submit",
                        "Submit review",
                        open && !busy && !blank && !stale && !pending.attempted,
                        cx,
                        |this, window, cx| this.submit_review(window, cx),
                    ))
                })
            })
            .when(open, |d| {
                d.child(button(
                    "mr.set_draft",
                    if m.draft {
                        "Mark as ready"
                    } else {
                        "Mark as draft"
                    },
                    !busy,
                    cx,
                    act(MrAction::SetDraft { draft: !m.draft }),
                ))
                .map(|d| match self.closing {
                    false => d.child(button("mr.close", "Close", !busy, cx, |this, _, cx| {
                        this.closing = true;
                        cx.notify();
                    })),
                    true => d
                        .child(button(
                            "mr.close.cancel",
                            "Cancel",
                            true,
                            cx,
                            |this, _, cx| {
                                this.closing = false;
                                cx.notify();
                            },
                        ))
                        .child(ui::page::danger(
                            "mr.close.confirm",
                            "Close MR",
                            cx,
                            |this, _, cx| {
                                this.closing = false;
                                this.act(MrAction::Close, cx).detach()
                            },
                        )),
                })
            })
            .when(m.state == MrState::Closed, |d| {
                d.child(button(
                    "mr.reopen",
                    "Reopen",
                    !busy,
                    cx,
                    act(MrAction::Reopen),
                ))
            });
        let threads = self.threads.iter().enumerate();
        let threads: Vec<_> = threads
            .map(|(i, v)| div().id(("thread", i)).child(v.clone()).into_any_element())
            .collect();
        let body = div()
            .flex()
            .flex_col()
            .gap(ui::space::LG)
            .max_w(px(960.))
            .px(ui::space::XL)
            .pt(ui::space::XL)
            .pb(ui::space::XXL)
            .children(self.facts(m, cx))
            .when_some(self.description.clone(), |d, md| {
                d.child(
                    labelled("mr.description", m.description.clone())
                        .px(ui::space::LG)
                        .py(ui::space::LG)
                        .border_1()
                        .border_color(t.line)
                        .rounded(radius::FIELD)
                        .child(md),
                )
            })
            .when(open && !self.read_only, |d| {
                d.child(self.merge.render(m, busy, cx))
            })
            .children(review_body)
            .when(!threads.is_empty(), |d| {
                d.child(
                    div()
                        .id("mr.activity")
                        .test_support()
                        .mt(ui::space::SM)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("ACTIVITY"),
                )
                .children(threads)
            })
            .when(!self.read_only, |d| {
                d.child(div().id("mr.comment").child(self.comment.clone()))
            });
        let has_footer = !self.read_only && (open || m.state == MrState::Closed || has_review);
        let footer = has_footer.then(|| {
            div()
                .id("mr.bar")
                .test_support()
                .flex()
                .flex_col()
                .gap(ui::space::SM)
                .max_w(px(960.))
                .px(ui::space::XL)
                .py(ui::space::MD)
                .child(action_row)
                .into_any_element()
        });
        div()
            .id("mr.overview")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(ui::pinned(body, footer, cx))
    }
}
