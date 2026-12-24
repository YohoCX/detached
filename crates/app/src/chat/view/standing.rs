//! What stands over the box while it is so: an agent that is not installed or not logged in, stopped
//! or has a newer version, a limit that is out.

use detached_core::adapters::Provider;
use detached_core::chat_settings::Preset;
use detached_core::sessions::MAIN;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, App, Context, IntoElement, ParentElement, Styled, div};
use kernel::calls::{ChatAction, CouncilAction};
use kernel::council::live;
use kernel::council::owner::council_mission;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{Button, button};
use kit::patterns::{Happened, banner, happened};
use kit::tokens::width;

use super::ChatView;
use crate::council::council_paused;

impl ChatView {
    pub(super) fn standing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.session.read(cx);
        let provider = chat.provider;
        if chat.agent_missing(cx) {
            let scope = crate::chat::route(chat.scope(), cx)?;
            let install = button("chat.install", "Install").on_click(move |_, window, cx| {
                crate::settings::open_agent(scope.clone(), provider.id, window, cx)
            });
            return Some(
                banner(
                    "chat.missing",
                    format!("{} is not installed", provider.short_name),
                )
                .tone(Tone::Waits)
                .button(install)
                .into_any_element(),
            );
        }
        if self.agents.read(cx).logged_out(provider) {
            let scope = crate::chat::route(chat.scope(), cx)?;
            let log_in = button("chat.logIn", "Log in").on_click(move |_, window, cx| {
                crate::settings::log_in(scope.clone(), provider.id, window, cx)
            });
            return Some(
                banner(
                    "chat.loggedOut",
                    format!("{} is not logged in", provider.short_name),
                )
                .tone(Tone::Waits)
                .button(log_in)
                .into_any_element(),
            );
        }
        if chat.can_restart(cx) {
            return Some(line(
                happened("chat.stopped", "The agent stopped")
                    .tone(Tone::Bad)
                    .action(restart("chat.restart", cx)),
            ));
        }
        if self.was_cut(cx) {
            let go = button("chat.goOn", "Go on").on_click(cx.listener(|this, _, window, cx| {
                this.give("Go on from where you stopped.".into(), cx);
                this.focus(window, cx);
            }));
            return Some(line(
                happened("chat.cut", "The app closed before the agent was done").action(go),
            ));
        }
        if let Some(el) = self.paused_council(cx) {
            return Some(el);
        }
        let s = chat.current()?.read(cx);
        if let Some(until) = s.limited_until() {
            let until = crate::util::at(until as i64 / 1000, crate::util::now());
            let name = provider.short_name;
            let words =
                format!("{name}'s limit is out until {until}. The mission goes on by itself then.");
            return Some(
                banner("chat.limited", words)
                    .tone(Tone::Waits)
                    .when_some(self.stand_in(cx), |band, p| {
                        band.button(self.go_on_with(p, !s.tasks.is_empty(), cx))
                    })
                    .into_any_element(),
            );
        }
        let newer = s.newer()?;
        let name = provider.short_name;
        Some(line(match s.renewing() {
            true => happened(
                "chat.newer",
                format!("{name} {newer} starts when this turn ends"),
            ),
            false => happened("chat.newer", format!("{name} {newer} is ready"))
                .action(restart("chat.renew", cx)),
        }))
    }

    fn paused_council(&self, cx: &App) -> Option<AnyElement> {
        let chat = self.session.read(cx);
        let scope = chat.scope();
        let mission = chat.owner().map_or(MAIN, |(_, id)| id);
        let run = live::all_in(scope, cx).into_iter().find(|run| {
            let c = run.read(cx);
            council_paused(c) && council_mission(scope, c, cx).0 == mission
        })?;
        let c = run.read(cx);
        let reason = c
            .state
            .paused
            .clone()
            .unwrap_or_else(|| format!("{} is paused", c.title()));
        let target = c.id();
        let scope = scope.clone();
        let online = crate::chat::connected(chat, cx);
        let go = button("chat.council.goOn", "Go on")
            .disabled(!online)
            .on_click(move |_, _, cx| {
                if let Some(scope) = Workspace::get(cx).scope_in(&scope) {
                    let done = scope.council_action(cx, target.clone(), CouncilAction::Resume);
                    kernel::spawn(cx, async move |cx| {
                        if let Err(e) = done.await {
                            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                        }
                    })
                    .detach();
                }
            });
        Some(
            banner("chat.council.paused", reason)
                .tone(Tone::Waits)
                .button(go)
                .into_any_element(),
        )
    }

    /// Who can go on while the limit of the chat's own agent is out.
    fn stand_in(&self, cx: &App) -> Option<&'static Provider> {
        let chat = self.session.read(cx);
        if !chat.current()?.read(cx).can_hand_over(cx) {
            return None;
        }
        let scope = chat.scope();
        let config = kernel::chat::provider_config_in(scope, cx);
        let preset = Settings::in_scope(cx, scope)
            .map(Preset::read)
            .unwrap_or_default();
        let limits = self.quota.as_ref()?.read(cx).value.as_ref()?;
        (self.agents.read(cx)).stand_in(chat.provider, &config, &preset, limits)
    }

    fn go_on_with(&self, p: &'static Provider, cuts: bool, cx: &Context<Self>) -> Button {
        button("chat.goOnWith", format!("Go on with {}", p.short_name))
            .when(cuts, |b| {
                b.tip("Ends the commands that run in the background")
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                let go = ChatAction::GoOnWith(p.id.into());
                crate::chat::command(&this.session, go, cx);
                this.focus(window, cx);
            }))
    }
}

/// In line with the text of the talk, which is narrower than the box.
fn line(happened: Happened) -> AnyElement {
    let side = (width::input() - width::chat()) / 2.;
    div().px(side).child(happened).into_any_element()
}

fn restart(id: &'static str, cx: &Context<ChatView>) -> Button {
    button(id, "Restart").on_click(cx.listener(|this, _, window, cx| {
        crate::chat::restart(&this.session, cx);
        this.focus(window, cx);
    }))
}
