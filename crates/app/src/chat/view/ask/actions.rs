use detached_core::backend::Question;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    App, Div, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::calls::AskAnswer;
use kernel::session::Answer;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, space};

use super::super::ChatView;
use super::AskMeta;
use super::questions::QuestionState;

struct PermBtn {
    id: &'static str,
    label: &'static str,
    primary: bool,
    answer: Answer,
}

impl ChatView {
    pub(super) fn ask_more_button(
        &self,
        (i, id): (usize, &str),
        label: String,
        expanded: bool,
        cx: &App,
    ) -> Div {
        let (me, ask_id) = (self.me.clone(), id.to_string());
        div().flex().child(
            ui::quiet_button(("chat.ask.more", i), label.clone(), cx)
                .role(Role::Button)
                .aria_label(SharedString::from(label))
                .aria_expanded(expanded)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        if !this.expanded_asks.remove(&ask_id) {
                            this.expanded_asks.insert(ask_id.clone());
                        }
                        cx.notify();
                    })
                    .ok();
                }),
        )
    }

    pub(super) fn ask_buttons(
        &self,
        ask: (usize, &str),
        meta: &AskMeta,
        always: Option<&str>,
        questions: &[Question],
        qs: &QuestionState,
        cx: &App,
    ) -> Option<Div> {
        if !qs.interactive {
            return None;
        }
        Some(if meta.flags.asking {
            self.permission_buttons(ask, meta, always, cx)
        } else {
            self.question_buttons(ask, questions, qs, cx)
        })
    }

    fn permission_button(
        &self,
        (i, id): (usize, &str),
        btn: PermBtn,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        let (session, ask_id) = (self.session.clone(), id.to_string());
        let b = match btn.primary {
            true => ui::primary_button((btn.id, i), btn.label, cx),
            false => ui::button((btn.id, i), btn.label, cx),
        };
        b.role(Role::Button)
            .aria_label(btn.label)
            .test_support()
            .on_hint_click(move |_, _, cx| {
                Self::reply(&session, &ask_id, AskAnswer::Permission(btn.answer), cx);
            })
    }

    fn permission_buttons(
        &self,
        ask: (usize, &str),
        meta: &AskMeta,
        always: Option<&str>,
        cx: &App,
    ) -> Div {
        let f = &meta.flags;
        let btn = |id, label, primary, answer| {
            self.permission_button(
                ask,
                PermBtn {
                    id,
                    label,
                    primary,
                    answer,
                },
                cx,
            )
        };
        let b = div().flex().flex_wrap().justify_end().gap(space::MD);
        if f.resume_plan {
            b.child(btn("chat.loop.decline", "Decline", false, Answer::Rejected))
                .child(btn(
                    "chat.loop.resume",
                    "Continue plan loop",
                    true,
                    Answer::Once,
                ))
        } else if f.plan {
            b.child(btn("chat.loop.decline", "Decline", false, Answer::Rejected))
                .child(btn(
                    "chat.loop.start",
                    "Start plan loop",
                    true,
                    Answer::Once,
                ))
        } else if f.work {
            b.child(btn("chat.work.decline", "Decline", false, Answer::Rejected))
                .child(btn("chat.work.start", "Start worker", true, Answer::Once))
        } else if f.assembly {
            b.child(btn(
                "chat.assemble.decline",
                "Decline",
                false,
                Answer::Rejected,
            ))
            .child(btn("chat.assemble", "Add worktrees", true, Answer::Once))
        } else if f.jira {
            b.child(btn("chat.jira.decline", "Decline", false, Answer::Rejected))
                .child(btn("chat.jira.approve", "Approve", true, Answer::Once))
        } else if f.council && f.blocked {
            b.child(btn(
                "chat.council.decline",
                "Decline",
                false,
                Answer::Rejected,
            ))
        } else if f.council {
            let always_btn = btn("chat.council.always", "Always", false, Answer::Always);
            b.child(btn(
                "chat.council.decline",
                "Decline",
                false,
                Answer::Rejected,
            ))
            .child(always_btn)
            .child(btn("chat.council.start", "Start", true, Answer::Once))
        } else {
            b.child(btn("chat.deny", "Deny", false, Answer::Rejected))
                .when(always.is_some(), |b| {
                    b.child(btn("chat.always", "Always allow", false, Answer::Always))
                })
                .child(btn("chat.allow", "Allow once", true, Answer::Once))
        }
    }

    fn question_buttons(
        &self,
        (i, id): (usize, &str),
        questions: &[Question],
        qs: &QuestionState,
        cx: &App,
    ) -> Div {
        let skip = if qs.paged { "Skip all" } else { "Skip" };
        let deny = self.permission_button(
            (i, id),
            PermBtn {
                id: "chat.deny",
                label: skip,
                primary: false,
                answer: Answer::Rejected,
            },
            cx,
        );
        let b = div().flex().flex_wrap().justify_end().gap(space::MD);
        let (me, ask_id) = (self.me.clone(), id.to_string());
        if qs.paged && !qs.complete {
            let multi = questions.get(qs.page).is_some_and(|q| q.multi);
            let next = qs.next;
            let page = qs.page;
            b.child(deny).child(
                ui::primary_button(("chat.next", i), "Next", cx)
                    .min_w(size::ask_action_min())
                    .justify_center()
                    .role(Role::Button)
                    .aria_label("Next")
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(move |_, window, cx| {
                        me.update(cx, |v, cx| {
                            if let Some(next) = next {
                                v.pages.insert(ask_id.clone(), next);
                                v.ask_needs_answer = None;
                                cx.notify();
                            } else {
                                v.ask_needs_answer = Some(ask_id.clone());
                                v.edit_other(&ask_id, page, multi, window, cx);
                            }
                        })
                        .ok();
                    }),
            )
        } else {
            let complete = qs.complete;
            let submit = ui::primary_button(("chat.allow", i), "Send answer", cx)
                .min_w(size::ask_action_min())
                .justify_center()
                .role(Role::Button)
                .aria_label("Send answer")
                .when(complete, |b| {
                    b.on_hint_click(move |_, window, cx| {
                        me.update(cx, |this, cx| this.submit_questions(&ask_id, window, cx))
                            .ok();
                    })
                })
                .when(!complete, |b| b.opacity(0.5).cursor_default());
            b.child(deny)
                .child(ui::disabled(submit, !complete).test_support())
        }
    }
}
