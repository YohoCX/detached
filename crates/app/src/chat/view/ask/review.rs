use std::collections::BTreeMap;

use detached_core::adapters::RepoTrust;
use detached_core::backend::Question;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::{AskAnswer, ChatAction};
use kernel::chat::Chat;
use kernel::repo::Repo;
use kernel::session::{Answer, Item};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

use super::super::ChatView;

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

    fn choice(&mut self, key: &str, q: usize) -> &mut Choice {
        let choices = self.picked.entry(key.to_string()).or_default();
        if choices.len() <= q {
            choices.resize_with(q + 1, Choice::default);
        }
        &mut choices[q]
    }

    pub(super) fn pick(
        &mut self,
        key: &str,
        q: usize,
        o: usize,
        multi: bool,
        cx: &mut Context<Self>,
    ) {
        let choice = self.choice(key, q);
        match choice.options.iter().position(|x| *x == o) {
            Some(at) if multi => _ = choice.options.remove(at),
            _ if multi => choice.options.push(o),
            _ => {
                choice.options = vec![o];
                choice.other = None;
            }
        }
        cx.notify();
    }

    pub(super) fn edit_other(
        &mut self,
        key: &str,
        q: usize,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = self.choice(key, q);
        if !multi {
            choice.options.clear();
        }
        let (input, _) = choice.other.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Type your answer…"));
            let changed = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            (input, changed)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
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

    pub(super) fn submit_questions(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answers = {
            let app: &App = cx;
            self.session.read(app).sessions.iter().rev().find_map(|s| {
                s.read(app).items.iter().rev().find_map(|i| match i {
                    Item::Ask {
                        id: ask_id,
                        questions,
                        answer: Answer::Waiting,
                        ..
                    } if ask_id == id => self.answers(id, questions, app),
                    _ => None,
                })
            })
        };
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

    /// The repo's own settings, until the user trusts them or puts it off.
    pub(in crate::chat::view) fn review(
        &self,
        max_h: Pixels,
        shrink: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let p = chat.review.as_ref()?;
        let until = match chat.provider.repo_trust {
            RepoTrust::IsolateUntrusted => "Until you trust them, sessions here load only your own settings, so the repo's CLAUDE.md and .claude are skipped too.".to_string(),
            RepoTrust::RequireTrust => format!("{} loads them itself, so it runs here only once you trust them.", chat.provider.name),
        };
        let scope_note = "Trusting covers these files as they are; a change asks again. It also trusts future versions of the scripts they run.";
        let full_policy = format!("{until} {scope_note}");
        let brief_policy = match chat.provider.repo_trust {
            RepoTrust::IsolateUntrusted => "Skipped until trusted · changes ask again".to_string(),
            RepoTrust::RequireTrust => format!(
                "{} waits until trusted · changes ask again",
                chat.provider.name
            ),
        };
        let review = |accept| {
            let (chat, fingerprint) = (self.session.clone(), p.fingerprint.clone());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                crate::chat::command(
                    &chat,
                    ChatAction::Trust {
                        fingerprint: fingerprint.clone(),
                        accept,
                    },
                    cx,
                );
            }
        };
        let actions = crate::chat::connected(chat, cx).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .child(
                    ui::button("chat.trust.later", "Not now", cx)
                        .test_support()
                        .on_hint_click(review(false)),
                )
                .child(
                    ui::primary_button("chat.trust.accept", "Trust", cx)
                        .test_support()
                        .on_hint_click(review(true)),
                )
        });
        let header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .min_w_0()
            .px(space::MD)
            .pt(space::SM)
            .pb(space::XS)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(space::SM)
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::signal_dot(ui::Signal::Wait, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Repo agent settings"),
                    ),
            )
            .children(actions);
        let items_max =
            size::TRUST_ITEMS_MAX.min((max_h - size::control() * 3.).max(size::control()));
        let items = (!p.items.is_empty()).then(|| {
            let wrap = p.items.len() <= 3;
            div()
                .id("chat.trust.items")
                .test_support()
                .flex()
                .map(|d| match wrap {
                    true => d.flex_wrap().gap_x(space::SM).gap_y(space::XXS),
                    false => d
                        .flex_col()
                        .gap(space::XXS)
                        .max_h(items_max)
                        .overflow_y_scroll(),
                })
                .children(p.items.iter().map(|i| {
                    div()
                        .min_w_0()
                        .text_size(text::small())
                        .font_family(theme::mono(cx))
                        .when(wrap, |d| {
                            d.px(space::SM)
                                .py(space::XXS)
                                .rounded(radius::BADGE)
                                .bg(t.card_inset)
                                .whitespace_normal()
                        })
                        .child(i.clone())
                }))
        });
        let details_open = self.trust_details_open;
        let me = self.me.clone();
        let tip = full_policy.clone();
        let policy = ui::pressable("chat.trust.policy")
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(brief_policy.clone()))
            .aria_description(SharedString::from(full_policy.clone()))
            .aria_expanded(details_open)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .min_w_0()
            .text_size(text::small())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    this.trust_details_open = !this.trust_details_open;
                    cx.notify();
                })
                .ok();
            })
            .child(div().flex_1().min_w_0().truncate().child(brief_policy))
            .child(ui::icon_slot(
                if details_open {
                    Icon::Down
                } else {
                    Icon::Chevron
                }
                .size(control::SMALL_ICON),
            ));
        let body = div()
            .id("chat.trust.body")
            .flex()
            .flex_initial()
            .flex_col()
            .gap(space::XS)
            .min_h_0()
            .overflow_y_scroll()
            .px(space::MD)
            .pb(space::SM)
            .children(items)
            .child(policy)
            .when(details_open, |d| {
                d.child(
                    div()
                        .id("chat.trust.details")
                        .test_support()
                        .aria_label(SharedString::from(full_policy.clone()))
                        .text_size(text::small())
                        .text_color(t.muted)
                        .whitespace_normal()
                        .child(full_policy),
                )
            });
        let card = div()
            .id("chat.trust")
            .test_support()
            .aria_label(SharedString::from(format!(
                "Review: {}",
                p.items.join("; ")
            )))
            .flex()
            .map(|d| if shrink { d.flex_1() } else { d.flex_none() })
            .flex_col()
            .min_h_0()
            .max_h(max_h)
            .overflow_hidden()
            .rounded(radius::FIELD)
            .bg(t.card)
            .child(header)
            .child(body);
        Some(card.into_any_element())
    }
}
