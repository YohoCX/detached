use std::collections::BTreeMap;

use detached_core::adapters::RepoTrust;
use detached_core::backend::Question;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::calls::{AskAnswer, ChatAction};
use kernel::chat::Chat;
use kernel::repo::Repo;
use kernel::session::{Answer, Item};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;
use kit::basis::{code, small};
use kit::controls::button;
use kit::patterns::{Ask, ask};
use kit::tokens::height;

use super::super::ChatView;

/// The lines of files to trust that show; the rest scrolls in its place.
const FILES: f32 = 8.;

#[derive(Default)]
pub(in crate::chat::view) struct Choice {
    pub(super) options: Vec<usize>,
    pub(super) other: Option<(Entity<InputState>, Subscription)>,
}

impl ChatView {
    pub(super) fn ask_place(&self, cx: &App) -> (String, String) {
        let chat = self.session.read(cx);
        let workspace = chat
            .owner
            .as_ref()
            .and_then(|(id, _)| {
                Settings::in_scope(cx, chat.scope())?
                    .workspaces
                    .iter()
                    .find(|w| w.id == *id)
            })
            .map(|w| w.name.as_str())
            .or_else(|| Workspace::get(cx).name(cx));
        let checkout = crate::chat::chat_place(chat, cx);
        let branch = Repo::get_in(cx, chat.scope(), &chat.repo)
            .and_then(Repo::status)
            .and_then(|s| {
                s.branch.clone().or_else(|| {
                    s.head
                        .as_deref()
                        .map(|h| ui::fmt::short_sha(h, 7).to_string())
                })
            });
        let checkout = match branch {
            Some(branch) => format!("{checkout} ({branch})"),
            None => checkout,
        };
        let label = match workspace {
            Some(ws) if !ws.is_empty() => format!("{ws} · {checkout}"),
            _ => checkout,
        };
        (label, chat.repo.clone())
    }

    pub(super) fn choice(&mut self, key: &str, q: usize) -> &mut Choice {
        let choices = self.picked.entry(key.to_string()).or_default();
        if choices.len() <= q {
            choices.resize_with(q + 1, Choice::default);
        }
        &mut choices[q]
    }

    pub(super) fn answers(
        &self,
        key: &str,
        questions: &[Question],
        cx: &App,
    ) -> Option<BTreeMap<String, String>> {
        let choices = self.picked.get(key)?;
        questions
            .iter()
            .enumerate()
            .map(|(q, question)| {
                let choice = choices.get(q)?;
                let typed = choice
                    .other
                    .as_ref()
                    .map(|(input, _)| input.read(cx).value());
                let labels: Vec<_> = choice
                    .options
                    .iter()
                    .map(|&o| question.options[o].label.as_str())
                    .chain(
                        typed
                            .as_deref()
                            .map(str::trim)
                            .filter(|text| !text.is_empty()),
                    )
                    .collect();
                (!labels.is_empty()).then(|| (question.question.clone(), labels.join(", ")))
            })
            .collect()
    }

    /// The questions of the ask `id` while it waits.
    pub(super) fn asked_questions<'a>(&self, id: &str, cx: &'a App) -> Option<&'a [Question]> {
        self.session.read(cx).sessions.iter().rev().find_map(|s| {
            s.read(cx).items.iter().rev().find_map(|it| match it {
                Item::Ask {
                    id: ask,
                    questions,
                    answer: Answer::Waiting,
                    ..
                } if ask == id => Some(questions.as_slice()),
                _ => None,
            })
        })
    }

    pub(super) fn submit_questions(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let questions = self.asked_questions(id, cx);
        let answers = questions.and_then(|questions| self.answers(id, questions, cx));
        if let Some(answers) = answers {
            Self::reply(&self.session, id, AskAnswer::Questions(answers), cx);
            self.focus(window, cx);
        }
    }

    pub(super) fn reply(chat: &Entity<Chat>, id: &str, answer: AskAnswer, cx: &mut App) {
        let scope = chat.read(cx).scope();
        let run = Waiting::get(cx)
            .ask_in(scope, id)
            .and_then(|e| match &e.kind {
                WaitingKind::Ask { session, .. } => session.upgrade(),
                _ => None,
            });
        if let Some(run) = run.filter(|s| chat.read(cx).sessions.contains(s)) {
            crate::chat::answer(&run, id.into(), answer, cx);
        } else {
            kernel::activity::say("The ask is no longer waiting.", true, cx);
        }
    }

    /// The repository's own settings of the agent, until the user trusts them or puts it off.
    pub(in crate::chat::view) fn review(&self, most: Pixels, cx: &App) -> Option<AnyElement> {
        let chat = self.session.read(cx);
        let p = chat.review.as_ref()?;
        let why = match chat.provider.repo_trust {
            RepoTrust::IsolateUntrusted => "They are skipped until then.".to_owned(),
            RepoTrust::RequireTrust => format!("{} waits until then.", chat.provider.name),
        };
        let files = div()
            .id("chat.trust.items")
            .test_support()
            .aria_label(SharedString::from(p.items.join("; ")))
            .max_h(height::words() * FILES)
            .overflow_y_scroll()
            .children(p.items.iter().map(|i| code(i.clone()).dim().wraps()));
        let answer = |id, label, accept| {
            let (chat, fingerprint) = (self.session.clone(), p.fingerprint.clone());
            button(id, label).on_click(move |_, _, cx| {
                let action = ChatAction::Trust {
                    fingerprint: fingerprint.clone(),
                    accept,
                };
                crate::chat::command(&chat, action, cx);
            })
        };
        let me = self.me.clone();
        let more = button("chat.trust.policy", "What it means")
            .quiet()
            .picked(self.trust_details_open)
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    this.trust_details_open = !this.trust_details_open;
                    cx.notify();
                })
                .ok();
            });
        let policy = self.trust_details_open.then(|| {
            let policy = format!(
                "{} Trusting covers these files as they are; a change asks again. It also trusts future versions of the scripts they run.",
                chat.provider.untrusted_policy()
            );
            div()
                .id("chat.trust.details")
                .test_support()
                .aria_label(SharedString::from(policy.clone()))
                .child(small(policy).dim().wraps())
                .into_any_element()
        });
        let card = ask("chat.trust", "Trust the agent settings of this repository?")
            .most(most)
            .why(why)
            .part(files);
        let card = policy.into_iter().fold(card, Ask::part);
        let card = match crate::chat::connected(chat, cx) {
            true => card
                .answer(answer("chat.trust.accept", "Trust", true).main())
                .answer(answer("chat.trust.later", "Not now", false)),
            false => card,
        };
        Some(card.answer(more).into_any_element())
    }
}
