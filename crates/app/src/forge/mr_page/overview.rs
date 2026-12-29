//! The Overview tab: what the request says, how it merges, its review and its threads.

use detached_core::types::{MergeRequest, MrAction, MrState, ReviewVerdict};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::ui_state;
use kit::basis::{Icon, column, row, scroll, small};
use kit::controls::{Button, button, field, icon_button, item, menu, menu_button, tag};
use kit::tokens::{space, width};

use super::super::mr::is_gitlab;
use super::review::{PendingReview, SUMMARY};
use super::{MrPage, Tab};
use crate::window::confirm;

type Press = Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui_kit::App)>;

impl MrPage {
    /// Labels, Reviewers and Approved by, each when there are some.
    fn facts(m: &MergeRequest) -> impl Iterator<Item = AnyElement> + use<> {
        let labels = m.labels.iter().map(|label| tag(label.clone()));
        let labels = row().flex_wrap().gap(space::XS).children(labels);
        let names = |all: &[String]| small(all.join(", ")).wraps().into_any_element();
        let facts = [
            (
                "mr.labels",
                "Labels",
                m.labels.join(", "),
                labels.into_any_element(),
            ),
            (
                "mr.reviewers",
                "Reviewers",
                m.reviewers.join(", "),
                names(&m.reviewers),
            ),
            (
                "mr.approved",
                "Approved by",
                m.approved_by.join(", "),
                names(&m.approved_by),
            ),
        ];
        let facts = facts.into_iter().filter(|(_, _, all, _)| !all.is_empty());
        facts.map(|(id, name, all, shown)| {
            row()
                .id(id)
                .test_support()
                .aria_label(format!("{name} {all}"))
                .min_w_0()
                .items_start()
                .child(
                    div()
                        .flex_none()
                        .w(width::letters(12))
                        .child(small(name).dim()),
                )
                .child(div().flex_1().min_w_0().child(shown))
                .into_any_element()
        })
    }

    fn has_status(&self, m: &MergeRequest) -> bool {
        m.state == MrState::Open && !self.read_only
    }

    fn has_review(&self, m: &MergeRequest) -> bool {
        let open = m.state == MrState::Open;
        !is_gitlab(m) && !self.read_only && (open || self.pending_review.is_some())
    }

    /// The words of a review and the line comments that go with it.
    fn review(&self, m: &MergeRequest) -> impl IntoElement + use<> {
        let open = m.state == MrState::Open;
        let pending = self.pending_review.as_ref().map(|pending| {
            let count = pending.comments.len();
            let comments = pending.comments.iter();
            let warn = |words: &'static str| small(words).wraps().tone(kit::Tone::Waits);
            column()
                .gap(space::XS)
                .child(small(format!("Inline comments in this review ({count})")))
                .children(
                    comments.map(|c| small(format!("{}:{} · {}", c.path, c.line, c.body)).dim()),
                )
                .when(pending.attempted && !self.busy, |d| {
                    d.child(warn(
                        "It may have arrived. Look at the pull request before you send it again.",
                    ))
                })
                .when(!pending.matches(m), |d| {
                    let words = match pending.can_send(m) {
                        true => "The pull request moved since these comments were written.",
                        false => "These comments are on an earlier revision.",
                    };
                    d.child(warn(words))
                })
        });
        column()
            .gap(space::SM)
            .child(small("Your review").strong())
            .child(field("mr.review", &self.review, "Review summary").disabled(!open || self.busy))
            .children(pending)
    }

    pub(super) fn overview(
        &self,
        m: &MergeRequest,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let threads = self.threads.iter().enumerate();
        let threads: Vec<_> = threads
            .map(|(i, v)| div().id(("thread", i)).child(v.clone()))
            .collect();
        let description = self.description.clone().map(|words| {
            div()
                .id("mr.description")
                .test_support()
                .aria_label(m.description.clone())
                .child(words)
        });
        let activity = (!threads.is_empty()).then(|| {
            column()
                .gap(space::LG)
                .child(
                    div()
                        .id("mr.activity")
                        .test_support()
                        .child(small("Activity").strong()),
                )
                .children(threads)
        });
        let short = self.is_short();
        let body = column()
            .max_w(width::page())
            .gap(space::LG)
            .px(space::SM)
            .pt(space::SM)
            .pb(space::XL)
            .when(short, |d| d.child(self.meta(m, cx)))
            .when(short && self.has_status(m), |d| {
                d.child(self.merge.status(m))
            })
            .children(Self::facts(m))
            .children(description)
            .when(self.has_review(m), |d| d.child(self.review(m)))
            .children(activity)
            .when(!self.read_only, |d| {
                d.child(div().id("mr.comment").child(self.comment.clone()))
            });
        column()
            .id("mr.overview")
            .size_full()
            .min_h_0()
            .gap_0()
            .child(
                column()
                    .id("mr.body")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(scroll("mr.scroll", body)),
            )
            .children(self.bar(m, cx))
    }

    fn run(&self, action: MrAction, cx: &Context<Self>) -> Press {
        Box::new(cx.listener(move |this, _, _, cx| this.act(action.clone(), cx).detach()))
    }

    /// What can be done with the request, always in sight under it.
    fn bar(&self, m: &MergeRequest, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (open, has_review) = (m.state == MrState::Open, self.has_review(m));
        if self.read_only || !(open || m.state == MrState::Closed || has_review) {
            return None;
        }
        let merge = open.then(|| self.merge.button(m, self.busy, cx)).flatten();
        let verdict = open.then(|| self.verdict(m, cx));
        let review = has_review.then(|| self.review_acts(m, cx));
        let reopen = (m.state == MrState::Closed).then(|| {
            button("mr.reopen", "Reopen")
                .disabled(self.busy)
                .on_click(self.run(MrAction::Reopen, cx))
        });
        let acts = merge.into_iter().chain(verdict.into_iter().flatten());
        let acts = acts.chain(review.into_iter().flatten()).chain(reopen);
        Some(
            column()
                .id("mr.bar")
                .test_support()
                .flex_none()
                .gap(space::SM)
                .p(space::SM)
                .when(self.has_status(m) && !self.is_short(), |d| {
                    d.child(self.merge.status(m))
                })
                .child(row().flex_wrap().gap(space::XS).children(acts)),
        )
    }

    fn verdict(&self, m: &MergeRequest, cx: &Context<Self>) -> Vec<Button> {
        let stale = self
            .pending_review
            .as_ref()
            .is_some_and(|p| !p.can_send(m))
            .then_some("These comments are on an earlier revision");
        let approve = match (m.approved, is_gitlab(m)) {
            (true, true) => Some(
                button("mr.approve", "Unapprove")
                    .disabled(self.busy)
                    .on_click(self.run(MrAction::Unapprove, cx)),
            ),
            (true, false) => None,
            (false, true) => Some(
                button("mr.approve", "Approve")
                    .disabled(self.busy)
                    .on_click(self.run(
                        MrAction::Approve {
                            head_sha: m.head_sha.clone(),
                        },
                        cx,
                    )),
            ),
            (false, false) => Some(
                button("mr.approve", "Approve")
                    .disabled(self.busy)
                    .grey(stale)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_review(ReviewVerdict::Approve, window, cx);
                    })),
            ),
        };
        let changes = button("mr.request_changes", "Request changes").quiet();
        let changes = match is_gitlab(m) {
            true => {
                let action = MrAction::RequestChanges {
                    body: String::new(),
                };
                changes.disabled(self.busy).on_click(self.run(action, cx))
            }
            false => {
                let blank = self.review.read(cx).value().trim().is_empty();
                let why = stale.or_else(|| blank.then_some("Write the review first"));
                (changes.disabled(self.busy))
                    .grey(why)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_review(ReviewVerdict::RequestChanges, window, cx);
                    }))
            }
        };
        approve.into_iter().chain([changes]).collect()
    }

    /// Submit and Discard of the comments that wait to go as one review.
    fn review_acts(&self, m: &MergeRequest, cx: &Context<Self>) -> Vec<Button> {
        let Some(pending) = &self.pending_review else {
            return vec![];
        };
        let retry = pending.attempted && !self.busy;
        let verdict = if retry {
            pending.verdict
        } else {
            ReviewVerdict::Comment
        };
        let blank = self.review.read(cx).value().trim().is_empty();
        let why = if m.state != MrState::Open {
            Some("The pull request is not open")
        } else if !pending.can_send(m) {
            Some("These comments are on an earlier revision")
        } else if blank && verdict != ReviewVerdict::Approve {
            Some("Write the review first")
        } else {
            None
        };
        let words = match retry {
            true => "Send again",
            false => "Submit review",
        };
        let submit = button("mr.review.submit", words)
            .busy(self.busy)
            .grey(why)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.send_review(verdict, window, cx);
            }));
        let discard = button("mr.review.discard", "Discard review")
            .quiet()
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, window, cx| {
                let page = cx.weak_entity();
                let count = this.pending_review.as_ref().map_or(0, |r| r.comments.len());
                let lost = kit::fmt::count(count, "inline comment", "inline comments");
                confirm(
                    "mr.review.sure",
                    "Discard your review?",
                    format!("{lost} not sent yet will be deleted."),
                    ("Discard review", move |window, cx| {
                        page.update(cx, |page, cx| page.discard_review(window, cx))
                            .ok();
                    }),
                )
                .show(window, cx);
            }));
        vec![submit, discard]
    }

    fn discard_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if ui_state::get::<PendingReview>(&self.review_key, cx) == self.pending_review {
            ui_state::set(&self.review_key, None::<PendingReview>, cx);
            self.review.update(cx, |s, cx| s.set_value("", window, cx));
            self.drafts.put(SUMMARY, "", cx);
        }
        self.pending_review = ui_state::get(&self.review_key, cx);
        cx.notify();
    }

    /// Its other acts, while it is open.
    pub(super) fn more(
        &self,
        m: &MergeRequest,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.read_only || m.state != MrState::Open {
            return None;
        }
        let (page, draft, busy) = (cx.entity(), m.draft, self.busy);
        Some(menu_button(
            icon_button("mr.more", Icon::More, "More"),
            move |_| {
                let words = if draft {
                    "Mark as ready"
                } else {
                    "Mark as draft"
                };
                let (set, close) = (page.clone(), page.clone());
                menu()
                    .item(
                        item("mr.set_draft", words)
                            .grey(busy.then_some("busy"))
                            .on_click(move |_, cx| {
                                let action = MrAction::SetDraft { draft: !draft };
                                set.update(cx, |p, cx| p.act(action, cx).detach());
                            }),
                    )
                    .line()
                    .item(
                        item("mr.close", "Close")
                            .grey(busy.then_some("busy"))
                            .on_click(move |window, cx| {
                                close.update(cx, |p, cx| {
                                    p.set_tab(Tab::Overview, window, cx);
                                    p.act(MrAction::Close, cx).detach();
                                });
                            }),
                    )
            },
        ))
    }
}
