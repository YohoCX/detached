use detached_core::backend::{Part, Prompt};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder,
};
use kernel::agents::Edit;
use kernel::calls::{ChatAction, Scope as HostScope, WriteOutcome};
use kernel::chat::Chat;
use kernel::session::{self, PromptState};
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{button, fill};
use kit::patterns::bubble;
use kit::tokens::space;

use super::ChatView;
use super::kept::{Sent, keep_copy};
use crate::chat::state::{Attached, Draft};
use crate::chat::{connected, route};

struct Delivery {
    receipt: String,
    /// It does not wait for the end of the turn.
    now: bool,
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
    /// The agent stopped before it, or somebody took it out of the queue.
    Returned,
    Unconfirmed,
    Checking,
    SavedDraft,
}

impl From<PromptState> for Status {
    fn from(state: PromptState) -> Self {
        match state {
            PromptState::Queued => Self::Queued,
            PromptState::Sent => Self::Sent,
            PromptState::Returned => Self::Returned,
            PromptState::Unconfirmed => Self::Unconfirmed,
        }
    }
}

impl Status {
    /// None for a message that arrived: it stands in the queue or the chat.
    pub(super) fn label(self, i: usize) -> Option<impl IntoElement + use<>> {
        let label = match self {
            Self::Sending | Self::Accepted => "Sending…",
            Self::Queued | Self::Sent => return None,
            Self::Refused => "Refused",
            Self::Returned => "Not sent",
            Self::Unconfirmed => "It may not have arrived",
            Self::Checking => "Checking…",
            Self::SavedDraft => "Saved draft",
        };
        let label = div()
            .id(("chat.delivery", i))
            .test_support()
            .aria_label(label)
            .flex_none()
            .child(tiny(label).faint());
        Some(label)
    }
}

impl Outgoing {
    /// One left by the last run: whether it arrived is not known.
    pub(super) fn again(sent: Sent, attached: Vec<Attached>) -> Self {
        Self {
            draft: Draft {
                text: sent.text.into(),
                pasted: sent.pasted,
                attached,
            },
            delivery: sent.receipt.map(|receipt| Delivery {
                receipt,
                now: sent.now,
                outcome: Some(WriteOutcome::Unknown),
                checked: None,
                checking: false,
            }),
        }
    }

    /// What of it outlives the app, until its agent has it.
    pub(super) fn keep(&mut self, chat: &Entity<Chat>, cx: &mut App) -> Option<Sent> {
        let there = |d: &Delivery| chat.read(cx).prompt_state(&d.receipt, cx).is_some();
        if self.delivery.as_ref().is_some_and(there) {
            self.can_be_lost();
        }
        let checked = self.delivery.as_ref().and_then(|d| d.checked);
        let arrived =
            checked == Some(PromptState::Sent) || self.status(chat.read(cx), cx) == Status::Sent;
        if arrived {
            self.forget_copies();
            return None;
        }
        let files = self.draft.attached.iter_mut();
        Some(Sent {
            files: files.filter_map(|a| keep_copy(a, cx)).collect(),
            receipt: self.delivery.as_ref().map(|d| d.receipt.clone()),
            now: self.delivery.as_ref().is_some_and(|d| d.now),
            text: self.draft.text.text().to_string(),
            pasted: self.draft.pasted.clone(),
        })
    }

    /// From now on its machine has it only while that says so: a crash there may lose it.
    pub(super) fn can_be_lost(&mut self) {
        if let Some(delivery) = &mut self.delivery {
            if matches!(delivery.outcome, Some(WriteOutcome::Confirmed(()))) {
                delivery.outcome = Some(WriteOutcome::Unknown);
            }
            (delivery.checked).take_if(|state| *state == PromptState::Queued);
        }
    }

    pub(super) fn rewrite(&mut self, text: String, cx: &mut Context<Self>) {
        self.draft.text = text.into();
        self.draft.pasted.clear();
        cx.notify();
    }

    pub(super) fn forget_copies(&mut self) {
        for file in &mut self.draft.attached {
            file.saved = None;
        }
    }

    pub(super) fn status(&self, chat: &Chat, cx: &App) -> Status {
        let Some(delivery) = &self.delivery else {
            return Status::SavedDraft;
        };
        if let Some(state) = chat.prompt_state(&delivery.receipt, cx) {
            return state.into();
        }
        if let Some(state) = delivery.checked {
            return match state {
                PromptState::Queued => Status::Accepted,
                PromptState::Sent => Status::Sent,
                PromptState::Returned => Status::Returned,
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
        self.text.text().is_empty() && self.pasted.is_empty() && self.attached.is_empty()
    }
}

/// A message that is not in the chat yet, and the names of its files.
pub(super) fn on_its_way(
    id: impl Into<ElementId>,
    text: String,
    files: String,
) -> impl IntoElement {
    let said = [text.as_str(), files.as_str()];
    let said: Vec<_> = said.into_iter().filter(|s| !s.is_empty()).collect();
    bubble(id, format!("You: {}", said.join("\n")))
        .when(!text.is_empty(), |b| {
            b.child(div().w_full().whitespace_normal().child(text))
        })
        .when(!files.is_empty(), |b| b.child(small(files).dim().wraps()))
}

impl ChatView {
    /// The messages that do not stand in the queue or the chat.
    pub(super) fn on_way(&self, cx: &App) -> Vec<Entity<Outgoing>> {
        let chat = self.session.read(cx);
        let on_way = self.outgoing.iter().filter(|entry| {
            let entry = entry.read(cx);
            !entry.in_transcript(chat, cx)
                && !matches!(entry.status(chat, cx), Status::Queued | Status::Sent)
        });
        on_way.cloned().collect()
    }

    pub(super) fn take_draft(&mut self, cx: &App) -> Draft {
        Draft {
            text: self.input.read(cx).content(),
            pasted: std::mem::take(&mut self.pasted),
            attached: std::mem::take(&mut self.attached),
        }
    }

    /// Puts a message that did not go back into the box, over what is written there.
    pub(super) fn put_back(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let Prompt { text, parts, .. } = prompt;
        let parts = parts.into_iter().map(Attached::restored);
        self.attached.extend(parts);
        if text.is_empty() {
            return self.composer_changed(window, cx);
        }
        self.input.update(cx, |s, cx| {
            let input = s.value();
            if input.is_empty() {
                return fill(s, &text, window, cx);
            }
            let offset = text.len() + 1;
            let range = s.selected_range();
            let reversed = s.is_selection_reversed();
            s.set_value(format!("{text}\n{input}"), window, cx);
            let range = range.start + offset..range.end + offset;
            s.set_selected_range_with_direction(range, reversed, cx);
        });
        self.composer_changed(window, cx);
    }

    pub(super) fn observe_outgoing(entry: &Entity<Outgoing>, cx: &mut Context<Self>) {
        cx.observe(entry, |this, _, cx| {
            this.transcript = None;
            this.keep(cx);
            cx.notify();
        })
        .detach();
    }

    pub(super) fn send_paused(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        !connected(chat, cx)
            || self.is_gone(cx)
            || self.outgoing.iter().any(|entry| {
                matches!(
                    entry.read(cx).status(chat, cx),
                    Status::Sending | Status::Accepted | Status::Checking
                )
            })
    }

    pub(super) fn send_blocked(&self, cx: &App) -> Option<&'static str> {
        let chat = self.session.read(cx);
        if chat.terminal {
            Some("Opened in a terminal")
        } else if !connected(chat, cx) {
            Some("The machine is not connected")
        } else if self.send_paused(cx) {
            Some("Waiting for the previous message")
        } else {
            None
        }
    }

    /// Sends what is written; while the agent works it waits for its next turn, or goes `now`.
    pub(super) fn send(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        if chat.terminal {
            if !self.composer_empty(cx) {
                kernel::activity::say("Opened in a terminal", false, cx);
            }
            return;
        }
        if self.send_paused(cx) {
            // It goes once its machine has the one before it, or has the chat again.
            self.unsent = connected(chat, cx).then_some(now);
            if self.unsent.is_none() && !self.composer_empty(cx) {
                let name = crate::remote::machine_name(&chat.scope().machine, cx);
                let why = format!("{name} cannot be reached now: the message stays in the box");
                kernel::activity::say(why, false, cx);
            }
            return;
        }
        if self.attached.iter().any(|a| a.reading) {
            self.unsent = Some(now);
            return;
        }
        let chat = self.session.read(cx);
        if chat.agent_missing(cx) {
            self.unsent = Some(now);
            // It may have come since it was last looked for.
            if let Some(scope) = route(chat.scope(), cx) {
                crate::util::notice_failure(scope.edit_agents(cx, Edit::Scan), cx);
            }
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
        if chat.is_mirror() && route(chat.scope(), cx).is_none() {
            return;
        }
        if !chat.is_mirror() {
            let sent = self.session.update(cx, |s, cx| match now {
                true => s.send(prompt, cx),
                false => s.queue(prompt, cx),
            });
            if sent {
                self.clear_composer(window, cx);
            }
            return;
        }
        let draft = self.take_draft(cx);
        self.hand_over(draft, prompt, now, cx);
        self.clear_composer(window, cx);
    }

    pub(super) fn send_unsent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let Some(now) = self.unsent.filter(|_| !chat.agent_missing(cx)) else {
            return;
        };
        let waits = !connected(chat, cx) && self.outgoing.is_empty();
        if waits || self.is_gone(cx) || self.attached.iter().any(|a| a.reading) {
            return;
        }
        let before = self.outgoing.last().map(|sent| sent.read(cx));
        match before.map(|before| before.status(chat, cx)) {
            None | Some(Status::Queued | Status::Sent) => {
                self.unsent = None;
                self.send(now, window, cx);
            }
            Some(Status::Sending | Status::Accepted | Status::Checking) if connected(chat, cx) => {}
            // It stays in the box: alone it would be read without what was said before it.
            Some(_) => self.unsent = None,
        }
    }

    /// Gives a message to the agent at once, past what is written in the box. One that the chat
    /// does not take goes there.
    pub(super) fn give(&mut self, text: String, attached: Vec<Attached>, cx: &mut Context<Self>) {
        if let Some(why) = self.send_blocked(cx) {
            return kernel::activity::say(why, false, cx);
        }
        let prompt = Prompt {
            text: text.clone(),
            parts: attached.iter().map(|a| a.part.clone()).collect(),
            ..Prompt::default()
        };
        let chat = self.session.read(cx);
        let taken = if !chat.is_mirror() {
            (self.session).update(cx, |chat, cx| chat.send(prompt.clone(), cx))
        } else {
            let draft = Draft {
                text: text.into(),
                attached,
                ..Draft::default()
            };
            self.hand_over(draft, prompt.clone(), true, cx);
            true
        };
        if !taken {
            (self.session).update(cx, |chat, cx| chat.give_to_box(prompt, cx));
        }
    }

    /// Sends `prompt`, made of `draft`, to the machine of the chat.
    fn hand_over(&mut self, draft: Draft, prompt: Prompt, now: bool, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let Some(scope) = route(chat.scope(), cx) else {
            return;
        };
        let chat = chat.id().to_owned();
        let entry = cx.new(|_| Outgoing {
            draft,
            delivery: Some(Delivery {
                receipt: detached_core::backend::random(),
                now,
                outcome: None,
                checked: None,
                checking: false,
            }),
        });
        Self::observe_outgoing(&entry, cx);
        self.outgoing.push(entry.clone());
        self.transcript = None;
        Self::write_prompt(scope, chat, entry, prompt, cx);
    }

    fn write_prompt(
        scope: HostScope,
        chat: String,
        entry: Entity<Outgoing>,
        prompt: Prompt,
        cx: &mut App,
    ) {
        let sent = entry.update(cx, |p, cx| {
            let d = p.delivery.as_mut()?;
            d.outcome = None;
            cx.notify();
            Some((d.receipt.clone(), !d.now))
        });
        let Some((receipt, waits)) = sent else {
            return;
        };
        let done = scope.chat_action(
            cx,
            chat,
            ChatAction::Prompt {
                receipt,
                prompt,
                waits,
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

    fn check_receipt(
        scope: &HostScope,
        chat_id: String,
        entry: &Entity<Outgoing>,
        cx: &mut App,
    ) -> Option<Task<Option<Option<PromptState>>>> {
        let receipt = entry.read(cx).delivery.as_ref()?.receipt.clone();
        let check = scope.prompt_receipt(cx, chat_id, receipt);
        entry.update(cx, |p, cx| {
            if let Some(delivery) = &mut p.delivery {
                delivery.checking = true;
                cx.notify();
            }
        });
        let entry = entry.clone();
        Some(kernel::spawn_or(
            cx,
            || None,
            async move |cx| {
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
                    match result {
                        Ok(state) => Some(state),
                        Err(reason) => {
                            kernel::activity::say(
                                format!("Could not check delivery: {reason}"),
                                true,
                                cx,
                            );
                            None
                        }
                    }
                })
            },
        ))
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
            draft.text.text(),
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
                let Some(checked) = Self::check_receipt(&scope, id.clone(), &entry, cx) else {
                    return;
                };
                kernel::spawn(cx, async move |cx| {
                    let Some(None) = checked.await else { return };
                    cx.update(|cx| {
                        let chat = chat.read(cx);
                        if !chat.terminal
                            && connected(chat, cx)
                            && entry.read(cx).can_retry(chat, cx)
                        {
                            Self::write_prompt(scope, id, entry, prompt, cx);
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
        let chat = self.session.read(cx);
        match entry.read(cx).status(chat, cx) {
            Status::SavedDraft | Status::Refused | Status::Returned => {
                self.take_back(entry, window, cx);
            }
            Status::Unconfirmed => {
                if self.send_paused(cx) {
                    return;
                }
                let Some(scope) = route(chat.scope(), cx) else {
                    return;
                };
                let id = chat.id().to_owned();
                let Some(checked) = Self::check_receipt(&scope, id, entry, cx) else {
                    return;
                };
                let entry = entry.clone();
                crate::spawn_entity_in(window, cx, async move |this, cx| {
                    let Some(state) = checked.await else { return };
                    if matches!(state, None | Some(PromptState::Returned)) {
                        _ = this.update_in(cx, |this, window, cx| {
                            if this.outgoing.contains(&entry)
                                && matches!(
                                    entry.read(cx).status(this.session.read(cx), cx),
                                    Status::Unconfirmed | Status::Returned
                                )
                            {
                                this.take_back(&entry, window, cx);
                            }
                        });
                    }
                })
                .detach();
            }
            _ => {}
        }
    }

    fn take_back(&mut self, entry: &Entity<Outgoing>, window: &mut Window, cx: &mut Context<Self>) {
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
            .update(cx, |s, cx| fill(s, draft.text, window, cx));
        self.focus(window, cx);
        self.transcript = None;
        self.composer_changed(window, cx);
    }

    /// The one sent from here that waits on its machine as `queued`.
    pub(super) fn waiting_there(&self, queued: &session::Queued, cx: &App) -> Option<usize> {
        let chat = self.session.read(cx);
        self.outgoing.iter().position(|entry| {
            let entry = entry.read(cx);
            let draft = &entry.draft;
            match (&queued.receipt, &entry.delivery) {
                (Some(receipt), Some(delivery)) => *receipt == delivery.receipt,
                (Some(_), None) => false,
                (None, _) => {
                    entry.status(chat, cx) == Status::Queued
                        && prompt_text(draft.text.text(), &draft.pasted) == queued.text
                }
            }
        })
    }

    /// A message on its way: the bubble, and under it how far it is and what can be done.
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
        let refused = p.delivery.as_ref().and_then(|d| d.outcome.as_ref());
        let reason = match refused {
            Some(WriteOutcome::Refused(reason)) if status == Status::Refused => {
                Some(reason.to_string())
            }
            _ => None,
        };
        if p.can_retry(chat, cx) {
            let entry = entry.clone();
            let enabled = !chat.terminal && !self.send_paused(cx);
            actions.push(
                button(("chat.retry", i), "Try again")
                    .grey((!enabled).then_some("The agent takes no messages now"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.retry(entry.clone(), cx);
                        this.focus(window, cx);
                    })),
            );
        }
        if matches!(
            status,
            Status::Refused | Status::Returned | Status::SavedDraft | Status::Unconfirmed
        ) {
            let entry = entry.clone();
            let blocked = status == Status::Unconfirmed && self.send_paused(cx);
            actions.push(
                button(("chat.restoreDraft", i), "Put back in the box")
                    .grey(blocked.then_some("The machine cannot be checked now"))
                    .on_click(cx.listener(move |this, _, w, cx| this.restore(&entry, w, cx))),
            );
        }
        let text = prompt_text(p.draft.text.text(), &p.draft.pasted);
        let files: Vec<_> = (p.draft.attached.iter())
            .map(|a| a.part.chip().name)
            .collect();
        let files = files.join(", ");
        let bubble = on_its_way(("chat.item", i), text, files);
        let reason = reason.map(|reason| {
            div()
                .id(("chat.delivery.reason", i))
                .test_support()
                .child(tiny(reason).tone(Tone::Bad).wraps())
        });
        column()
            .items_end()
            .gap(space::XS)
            .child(bubble)
            .children(reason)
            .child(row().children(status.label(i)).children(actions))
            .into_any_element()
    }
}
