//! Who answers and how it works: the model, its effort and the way to work under the text.

use std::rc::Rc;

use detached_core::adapters::ModeSpec;
use detached_core::backend::{Mode, Setting};
use detached_core::chat_settings::Preset;
use gpui_kit::{App, IntoElement, SharedString, WeakEntity, Window};
use kernel::calls::ChatAction;
use kernel::session::State;
use kernel::settings::Settings;
use kit::Tone;
use kit::controls::{Menu, icon_button, item, menu};
use kit::fmt::tokens;
use kit::patterns::{gauge, pick};

use super::super::ChatView;
use crate::chat::settings::WORKS;
use crate::who::{Others, Picked, Who};

/// Percents of the context from which it is nearly full, and full soon.
const CONTEXT_HIGH: u64 = 70;
const CONTEXT_FULL: u64 = 85;

/// Whether it is one of the two ways to work every agent has.
fn plain(mode: Mode) -> bool {
    WORKS.iter().any(|(works, ..)| works.mode() == mode)
}

fn how(mode: Mode) -> (&'static str, &'static str) {
    match mode {
        Mode::Auto => (WORKS[0].1, WORKS[0].2),
        Mode::Ask => (WORKS[1].1, WORKS[1].2),
        Mode::Full => ("Never asks", "runs everything without asking"),
        Mode::Edits => ("Edits by itself", "asks before commands"),
        Mode::Plan => (
            "Plans first",
            "shows a plan, changes nothing until you agree",
        ),
    }
}

/// `action` on the chat, then back to the text.
fn act(me: &WeakEntity<ChatView>, action: ChatAction, window: &mut Window, cx: &mut App) {
    me.update(cx, |this, cx| {
        crate::chat::command(&this.session, action, cx);
        this.focus(window, cx);
    })
    .ok();
}

impl ChatView {
    pub(super) fn who(&self, cx: &App) -> Rc<Who> {
        let chat = self.session.read(cx);
        let preset = Settings::in_scope(cx, chat.scope())
            .map(Preset::read)
            .unwrap_or_default();
        let next = chat.next();
        let current = chat.current().map(|s| s.read(cx));
        let s = current.filter(|_| next.is_none());
        let (provider, model, effort) = match next {
            Some(n) => (n.provider, &n.choices.model, &n.choices.effort),
            None => (chat.provider, &chat.model, &chat.effort),
        };
        // Before the session lists its models, the ones it listed last time.
        let models = match s.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => preset.models(provider.id),
        };
        let opened = s.filter(|s| s.version.is_some());
        let model = opened.map_or(model.as_deref(), |s| s.option("model"));
        let efforts = match opened {
            Some(s) => s
                .config
                .iter()
                .find(|c| c.id == "effort")
                .map_or(&[][..], |c| c.values.as_slice()),
            None => preset.efforts_of(provider.id, model).unwrap_or_default(),
        };
        let effort = opened.map_or(effort.as_deref(), |s| {
            s.option("effort").filter(|e| !e.is_empty())
        });
        let account = s
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(provider.id)?.account.as_ref());
        let limits = (self.quota.as_ref()).and_then(|q| q.read(cx).value.as_ref());
        let me = self.me.clone();
        let new = chat.is_new(cx);
        let others = match current {
            _ if new => Others::Now(None),
            Some(s) if chat.terminal || s.is_worker() => Others::Never,
            Some(s) if s.can_hand_over(cx) => Others::Now(Some("From your next message on")),
            _ => Others::Later,
        };
        Rc::new(Who {
            at: "chat".into(),
            scope: chat.scope().clone(),
            provider,
            model: model.map(Into::into),
            efforts: efforts.to_vec(),
            effort: effort.map(Into::into),
            models: models.to_vec(),
            account: account.cloned(),
            limits: limits.map_or_else(Vec::new, |all| all.current(provider.id).to_vec()),
            others,
            on_pick: Rc::new(move |picked, window, cx| {
                let action = match picked {
                    Picked::Agent(p) if p.id == provider.id => return,
                    Picked::Agent(p) if new => ChatAction::Provider(p.id.into()),
                    Picked::Agent(p) => ChatAction::GoOnWith(p.id.into()),
                    Picked::Model(m) => ChatAction::Setting(Setting::Model(m)),
                    Picked::Effort(e) => ChatAction::Setting(Setting::Effort(e)),
                };
                act(&me, action, window, cx);
            }),
        })
    }

    /// The session's own mode once it says one: a refused switch leaves it as it was.
    fn mode(&self, cx: &App) -> &'static ModeSpec {
        let chat = self.session.read(cx);
        if let Some(next) = chat.next() {
            let mode = next
                .choices
                .mode
                .as_deref()
                .and_then(|m| next.provider.mode(m));
            return mode.unwrap_or(&next.provider.modes[0]);
        }
        let s = chat.current().map(|s| s.read(cx));
        s.and_then(|s| s.option("mode"))
            .and_then(|m| chat.provider.mode(m))
            .or_else(|| chat.provider.mode(chat.mode()))
            .unwrap_or(&chat.provider.modes[0])
    }

    pub(super) fn attach_button(&self, cx: &gpui_kit::Context<Self>) -> impl IntoElement + use<> {
        icon_button("chat.attach", kit::basis::Icon::Plus, "Add files").on_click(cx.listener(
            |_, _, window, cx| {
                let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: true,
                    prompt: None,
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = paths.await {
                        this.update_in(cx, |this, window, cx| {
                            this.attach(paths, false, cx);
                            this.focus(window, cx);
                        })
                        .ok();
                    }
                })
                .detach();
            },
        ))
    }

    pub(super) fn how_button(&self, cx: &App) -> impl IntoElement + use<> {
        let mode = self.mode(cx);
        let (name, about) = how(mode.mode);
        let me = self.me.clone();
        pick("chat.mode", name)
            .tip(format!("{name} — {about}"))
            .menu(move |cx| {
                me.upgrade()
                    .map_or_else(Menu::default, |view| view.read(cx).how_menu(cx))
            })
    }

    fn how_menu(&self, cx: &App) -> Menu {
        let (provider, mode) = (self.session.read(cx).provider, self.mode(cx));
        let row = |m: &ModeSpec| {
            let value = m.mode.as_str();
            let (name, about) = how(m.mode);
            let me = self.me.clone();
            item(SharedString::from(format!("chat.mode.{value}")), name)
                .about(about)
                .checked(m.mode == mode.mode)
                .on_click(move |window, cx| {
                    let mode = ChatAction::Setting(Setting::Mode(value.into()));
                    act(&me, mode, window, cx);
                })
        };
        let (two, finer): (Vec<_>, Vec<_>) = provider.modes.iter().partition(|m| plain(m.mode));
        let menu = two.into_iter().map(row).fold(menu(), Menu::item);
        match finer.is_empty() {
            true => menu,
            false => finer.into_iter().map(row).fold(menu.line(), Menu::item),
        }
    }

    /// How full the context is, with what takes the room in its menu.
    pub(super) fn context_button(&self, cx: &App) -> impl IntoElement + use<> {
        let s = self.session.read(cx).current().map(|s| s.read(cx));
        let usage = s.and_then(|s| s.usage).filter(|(_, max)| *max > 0);
        let Some((used, max)) = usage else {
            return gauge("chat.context", None, Tone::Dim)
                .says("Context")
                .tip("How full the context is shows after the first answer");
        };
        let part = used * 100 / max;
        let tone = match part {
            CONTEXT_FULL.. => Tone::Bad,
            CONTEXT_HIGH.. => Tone::Waits,
            _ => Tone::Dim,
        };
        let all = format!("{} of {}", tokens(used), tokens(max));
        let parts = s.map_or_else(Vec::new, |s| s.parts.clone());
        gauge("chat.context", Some(part), tone)
            .says(format!("Context {part}%"))
            .tip(format!("{part}% of the context is full: {all} tokens"))
            .menu(move |_| {
                let whole = item("chat.context.all", "Context").place(all.clone());
                let rows = parts.iter().enumerate().map(|(i, p)| {
                    let id = SharedString::from(format!("chat.context.{i}"));
                    item(id, p.name.clone()).place(tokens(p.tokens))
                });
                rows.fold(menu().item(whole).line(), Menu::item)
            })
    }
}
