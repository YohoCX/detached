use detached_core::backend::{Part, Prompt};
use gpui_kit::base::{Button, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{ChatAction, Scope as HostScope, WriteOutcome};
use kernel::chat::Chat;
use kernel::session::PromptState;
use ui::{self, space, text, theme};

use super::ChatView;
use crate::chat::state::{Attached, Draft};
use crate::chat::{connected, route};

struct Delivery {
    receipt: String,
    outcome: Option<WriteOutcome<()>>,
    checked: Option<PromptState>,
    checking: bool,
}

pub(in crate::chat) struct Outgoing {
    pub(super) draft: Draft,
    // Restoring a refused prompt parks the next draft in its place.
    delivery: Option<Delivery>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Status {
    Sending,
    Accepted,
    Queued,
    Sent,
    Refused,
    Unconfirmed,
    Checking,
    SavedDraft,
}

impl From<PromptState> for Status {
    fn from(state: PromptState) -> Self {
        match state {
            PromptState::Queued => Self::Queued,
            PromptState::Sent => Self::Sent,
            PromptState::Returned => Self::Refused,
            PromptState::Unconfirmed => Self::Unconfirmed,
        }
    }
}

impl Status {
    pub(super) fn label(self, i: usize, cx: &App) -> impl IntoElement + use<> {
        let label = match self {
            Self::Sending => "Sending…",
            Self::Accepted => "Accepted by host",
            Self::Queued => "Queued",
            Self::Sent => "Sent",
            Self::Refused => "Refused",
            Self::Unconfirmed => "Delivery unconfirmed",
            Self::Checking => "Checking delivery…",
            Self::SavedDraft => "Saved draft",
        };
        div()
            .id(("chat.delivery", i))
            .test_support()
            .aria_label(label)
            .flex_none()
            .whitespace_nowrap()
            .text_size(text::small())
            .text_color(theme(cx).muted)
            .child(label)
    }
}

impl Outgoing {
    pub(super) fn status(&self, chat: &Chat, cx: &App) -> Status {
        let Some(delivery) = &self.delivery else {
            return Status::SavedDraft;
        };
        if let Some(state) = chat.prompt_state(&delivery.receipt, cx) {
            return state.into();
        }
        if let Some(state) = delivery.checked {
            return match state {
                PromptState::Sent | PromptState::Queued => Status::Accepted,
                PromptState::Returned => Status::Refused,
                PromptState::Unconfirmed => Status::Unconfirmed,
            };
        }
        if delivery.checking {
            return Status::Checking;
        }
        match &delivery.outcome {
            None => Status::Sending,
            Some(WriteOutcome::Confirmed(())) => Status::Accepted,
            Some(WriteOutcome::Refused(_)) => Status::Refused,
            Some(WriteOutcome::Unknown) => Status::Unconfirmed,
        }
    }

    pub(super) fn in_transcript(&self, chat: &Chat, cx: &App) -> bool {
        self.delivery.as_ref().is_some_and(|d| {
            matches!(
                chat.prompt_state(&d.receipt, cx),
                Some(PromptState::Sent | PromptState::Unconfirmed)
            )
        })
    }

    fn can_retry(&self, chat: &Chat, cx: &App) -> bool {
        self.delivery.as_ref().is_some_and(|d| {
            !d.checking
                && d.checked.is_none()
                && matches!(
                    &d.outcome,
                    Some(WriteOutcome::Refused(_) | WriteOutcome::Unknown)
                )
                && chat.prompt_state(&d.receipt, cx).is_none()
        })
    }
}

fn prompt_text(typed: &str, pasted: &[String]) -> String {
    std::iter::once(typed.trim())
        .chain(pasted.iter().map(|p| p.trim_end_matches(['\r', '\n'])))
        .filter(|p| !p.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn prepare(
    typed: &str,
    pasted: &[String],
    attached: &[Attached],
    no_images: bool,
) -> Result<Option<Prompt>, String> {
    let text = prompt_text(typed, pasted);
    if text.is_empty() && attached.is_empty() {
        return Ok(None);
    }
    if attached.iter().any(|a| a.reading) {
        return Err("Still reading the files".into());
    }
    if let Some(note) = attached.iter().find_map(|a| a.note.as_ref()) {
        return Err(note.clone());
    }
    if no_images
        && attached
            .iter()
            .any(|a| matches!(a.part, Part::Image { .. }))
    {
        return Err("This agent takes no images: remove them to send".into());
    }
    Ok(Some(Prompt {
        text,
        parts: attached.iter().map(|a| a.part.clone()).collect(),
        ..Prompt::default()
    }))
}

impl Draft {
    pub(super) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.pasted.is_empty() && self.attached.is_empty()
    }
}

impl ChatView {
    pub(super) fn take_draft(&mut self, cx: &App) -> Draft {
        Draft {
            text: self.input.read(cx).value().to_string(),
            pasted: std::mem::take(&mut self.pasted),
            attached: std::mem::take(&mut self.attached),
        }
    }

    pub(super) fn observe_outgoing(entry: &Entity<Outgoing>, cx: &mut Context<Self>) {
        cx.observe(entry, |this, _, cx| {
            this.transcript = None;
            cx.notify();
        })
        .detach();
    }

    pub(super) fn send_paused(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        !connected(chat, cx)
            || self.outgoing.iter().any(|entry| {
                matches!(
                    entry.read(cx).status(chat, cx),
                    Status::Sending | Status::Accepted | Status::Queued | Status::Checking
                )
            })
    }

    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        if chat.terminal || self.send_paused(cx) {
            return;
        }
        let prompt = match prepare(
            &self.input.read(cx).value(),
            &self.pasted,
            &self.attached,
            self.takes_no_images(cx),
        ) {
            Ok(Some(prompt)) => prompt,
            Ok(None) => return,
            Err(note) => return kernel::activity::say(note, false, cx),
        };
        if !chat.is_mirror() {
            if self.session.update(cx, |s, cx| s.send(prompt, cx)) {
                self.clear_composer(window, cx);
            }
            return;
        }
        let Some(scope) = route(chat.scope(), cx) else {
            return;
        };
        let chat = chat.id().to_owned();
        let draft = self.take_draft(cx);
        let entry = cx.new(|_| Outgoing {
            draft,
            delivery: Some(Delivery {
                receipt: detached_core::backend::random(),
                outcome: None,
                checked: None,
                checking: false,
            }),
        });
        Self::observe_outgoing(&entry, cx);
        self.outgoing.push(entry.clone());
        self.transcript = None;
        self.clear_composer(window, cx);
        Self::write_prompt(scope, chat, entry, prompt, cx);
    }

    fn write_prompt(
        scope: HostScope,
        chat: String,
        entry: Entity<Outgoing>,
        prompt: Prompt,
        cx: &mut App,
    ) {
        let receipt = entry.update(cx, |p, cx| {
            let d = p.delivery.as_mut()?;
            d.outcome = None;
            cx.notify();
            Some(d.receipt.clone())
        });
        let Some(receipt) = receipt else { return };
        let done = scope.chat_action(
            cx,
            chat,
            ChatAction::Prompt {
                receipt,
                prompt,
                waits: false,
            },
        );
        let entry = entry.downgrade();
        kernel::spawn(cx, async move |cx| {
            let outcome = done.await;
            entry
                .update(cx, |p, cx| {
                    if let Some(d) = &mut p.delivery {
                        d.outcome = Some(outcome);
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    fn retry(&mut self, entry: Entity<Outgoing>, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let p = entry.read(cx);
        if chat.terminal || self.send_paused(cx) || !p.can_retry(chat, cx) {
            return;
        }
        let Some(scope) = route(chat.scope(), cx) else {
            return;
        };
        let draft = &p.draft;
        match prepare(
            &draft.text,
            &draft.pasted,
            &draft.attached,
            self.takes_no_images(cx),
        ) {
            Ok(Some(prompt)) => {
                let Some(delivery) = &p.delivery else { return };
                let id = chat.id().to_owned();
                if !matches!(delivery.outcome, Some(WriteOutcome::Unknown)) {
                    return Self::write_prompt(scope, id, entry, prompt, cx);
                }
                let chat = self.session.clone();
                let check = scope.prompt_receipt(cx, id.clone(), delivery.receipt.clone());
                entry.update(cx, |p, cx| {
                    if let Some(delivery) = &mut p.delivery {
                        delivery.checking = true;
                        cx.notify();
                    }
                });
                kernel::spawn(cx, async move |cx| {
                    let result = check.await;
                    cx.update(|cx| {
                        entry.update(cx, |p, cx| {
                            if let Some(delivery) = &mut p.delivery {
                                delivery.checking = false;
                                if let Ok(state) = &result {
                                    delivery.checked = *state;
                                }
                                cx.notify();
                            }
                        });
                        let chat = chat.read(cx);
                        match result {
                            Ok(None)
                                if !chat.terminal
                                    && connected(chat, cx)
                                    && entry.read(cx).can_retry(chat, cx) =>
                            {
                                Self::write_prompt(scope, id, entry, prompt, cx);
                            }
                            Ok(_) => {}
                            Err(reason) => {
                                kernel::activity::say(
                                    format!("Could not check delivery: {reason}"),
                                    true,
                                    cx,
                                );
                            }
                        }
                    });
                })
                .detach();
            }
            Ok(None) => {}
            Err(note) => kernel::activity::say(note, false, cx),
        }
    }

    fn restore(&mut self, entry: &Entity<Outgoing>, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(
            entry.read(cx).status(self.session.read(cx), cx),
            Status::SavedDraft | Status::Refused
        ) {
            return;
        }
        let next = self.take_draft(cx);
        if next.is_empty() {
            self.outgoing.retain(|p| p != entry);
        }
        let draft = entry.update(cx, |p, cx| {
            p.delivery = None;
            cx.notify();
            std::mem::replace(&mut p.draft, next)
        });
        self.pasted = draft.pasted;
        self.attached = draft.attached;
        self.input
            .update(cx, |s, cx| s.set_value(draft.text, window, cx));
        self.focus(window, cx);
        self.transcript = None;
        self.composer_changed(cx);
    }

    pub(super) fn outgoing_row(
        &self,
        i: usize,
        entry: &Entity<Outgoing>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let chat = self.session.read(cx);
        let p = entry.read(cx);
        let status = p.status(chat, cx);
        let mut actions = Vec::new();
        let reason = if status == Status::Refused
            && let Some(WriteOutcome::Refused(reason)) =
                p.delivery.as_ref().and_then(|d| d.outcome.as_ref())
        {
            Some(reason.to_string())
        } else {
            None
        };
        if p.can_retry(chat, cx) {
            let entry = entry.clone();
            let enabled = !chat.terminal && !self.send_paused(cx);
            let button = delivery_button(("chat.retry", i), "Retry", cx).disabled(!enabled);
            actions.push(
                ui::key_hints::hint_button(
                    button,
                    "Retry",
                    enabled,
                    cx.listener(move |this, _, window, cx| {
                        this.retry(entry.clone(), cx);
                        this.focus(window, cx);
                    }),
                )
                .into_any_element(),
            );
        }
        if matches!(status, Status::Refused | Status::SavedDraft) {
            let entry = entry.clone();
            actions.push(
                ui::key_hints::hint_button(
                    delivery_button(("chat.restoreDraft", i), "Restore draft", cx),
                    "Restore draft",
                    true,
                    cx.listener(move |this, _, window, cx| this.restore(&entry, window, cx)),
                )
                .into_any_element(),
            );
        }
        let text = prompt_text(&p.draft.text, &p.draft.pasted);
        let files = p
            .draft
            .attached
            .iter()
            .map(|a| a.part.chip().name)
            .collect();
        self.delivery_row(i, text, files, (status, reason), actions, cx)
    }

    pub(super) fn delivery_row(
        &self,
        i: usize,
        text: String,
        files: Vec<String>,
        (status, reason): (Status, Option<String>),
        actions: Vec<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let files = files.join(", ");
        let content = [text.as_str(), files.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let bubble = self
            .user_bubble(i, format!("You: {content}"), cx)
            .flex()
            .flex_col()
            .gap(space::XS)
            .when(!text.is_empty(), |d| {
                d.child(div().w_full().min_w_0().child(text))
            })
            .when(!files.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(text::small())
                        .child(files),
                )
            })
            .when_some(reason, |d, reason| {
                d.child(
                    div()
                        .id(("chat.delivery.reason", i))
                        .test_support()
                        .w_full()
                        .min_w_0()
                        .text_size(text::small())
                        .text_color(theme(cx).error)
                        .child(reason),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .when(!actions.is_empty(), |d| {
                        d.min_h(ui::theme::control::height())
                    })
                    .gap(space::SM)
                    .child(status.label(i, cx))
                    .children(actions),
            );
        div()
            .flex()
            .justify_end()
            .pt(space::MD)
            .child(bubble)
            .into_any_element()
    }
}

fn delivery_button(id: (&'static str, usize), label: &'static str, cx: &App) -> Button {
    let t = theme(cx);
    Button::new(id)
        .role(Role::Button)
        .accessibility_label(label)
        .flex_none()
        .whitespace_nowrap()
        .h(ui::theme::control::height())
        .px(space::SM)
        .text_size(text::small())
        .text_color(t.fg)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.bg(t.active_bg))
        .child(label)
}
