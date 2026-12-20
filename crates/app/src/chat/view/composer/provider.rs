use detached_core::adapters::{LoginStatus, Provider};
use detached_core::chat_settings::Preset;
use gpui_kit::base::{Button, TestSupportExt, TestTextExt};
use gpui_kit::{
    Anchor, AnyElement, App, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::agents::Agents;
use kernel::calls::ChatAction;
use kernel::session::State;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, DrawnMenu, Icon, radius, theme};

use super::super::ChatView;
use super::tooltip;

impl ChatView {
    pub(super) fn provider(
        &self,
        preset: &Preset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        if !chat.is_new(cx) {
            return None;
        }
        let p = chat.provider;
        let account = chat
            .current()
            .map(|s| s.read(cx))
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(p.id)?.account.as_ref());
        let name = div()
            .id("chat.name")
            .test_support()
            .aria_label(p.name)
            .child(p.name);
        let label = div()
            .id("chat.provider")
            .test_support()
            .flex()
            .flex_none()
            .when_some(account, |d, a| {
                let tip = SharedString::from(match &a.email {
                    Some(e) => format!("{} · {e}", a.plan),
                    None => a.plan.clone(),
                });
                d.aria_label(SharedString::from(a.plan.clone()))
                    .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
            })
            .child(name);
        if chat.is_mirror() {
            let config = kernel::chat::provider_config_in(chat.scope(), cx);
            let menu = detached_core::adapters::PROVIDERS
                .into_iter()
                .filter(|p| config.shows(p))
                .fold(DrawnMenu::default(), |menu, provider| {
                    let chat = self.session.clone();
                    menu.item(provider.name, move |_, cx| {
                        crate::chat::command(&chat, ChatAction::Provider(provider.id.into()), cx);
                    })
                    .checked(p.id == provider.id)
                });
            return Some(
                menu.button(
                    "chat.host.provider",
                    ui::icon_button("chat.provider.pick", label, cx),
                    window,
                    cx,
                )
                .anchor(Anchor::BottomLeft)
                .flex_none()
                .into_any_element(),
            );
        }
        let rows = provider_rows(cx);
        let manage = rows.len();
        let current = rows.iter().position(|(o, ..)| o.id == p.id);
        let initial = current.filter(|&i| rows[i].2).unwrap_or(manage);
        let selected = self.menu;
        let trigger = ui::icon_button("chat.provider.pick", label, cx)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Agent {}", p.name)))
            .aria_expanded(selected.is_some())
            .test_support()
            .text_color(t.fg)
            .track_focus(&self.provider_focus.clone().tab_stop(true))
            .child(Icon::Down.size(size::CHEVRON))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if let Some(i) = selected {
                    this.choose_provider(i, window, cx);
                } else {
                    this.provider_focus.focus(window, cx);
                    this.menu = Some(initial);
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let Some(i) = this.menu else {
                    return;
                };
                let down = match e.keystroke.key.as_str() {
                    "up" => false,
                    "down" => true,
                    _ => return,
                };
                let rows = provider_rows(cx);
                let n = rows.len() + 1;
                if let Some(next) = (1..=n)
                    .map(|step| {
                        if down {
                            (i + step) % n
                        } else {
                            (i + n - step) % n
                        }
                    })
                    .find(|&i| rows.get(i).is_none_or(|r| r.2))
                {
                    this.menu = Some(next);
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let row = |i, label: &'static str, status: &'static str, enabled: bool, checked: bool| {
            let button = Button::new(("chat.agent", i))
                .role(Role::MenuItem)
                .accessibility_label(label)
                .aria_description(status)
                .aria_selected(checked)
                .focusable(false)
                .disabled(!enabled)
                .flex_none()
                .h(size::option())
                .px(theme::GAP)
                .gap(size::GAP)
                .justify_start()
                .whitespace_nowrap()
                .overflow_hidden()
                .rounded(radius::ITEM)
                .when(selected == Some(i) && enabled, |d| d.bg(t.popover_selected))
                .when(enabled, |d| d.hover(|s| s.bg(t.hover)))
                .when(!enabled, |d| d.text_color(t.muted))
                .child(
                    div()
                        .flex_none()
                        .w(size::CHECK)
                        .children(checked.then(|| Icon::Check.size(size::CHECK))),
                )
                .child(div().min_w_0().truncate().child(label))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_color(t.muted)
                        .child(status.test_text(status)),
                );
            ui::key_hints::hint_button(
                button,
                label,
                enabled,
                cx.listener(move |this, _, window, cx| this.choose_provider(i, window, cx)),
            )
        };
        Some(
            ui::popup(
                "chat.provider.menu",
                trigger,
                selected.map(|_| {
                    div()
                        .id("chat.provider.options")
                        .test_support()
                        .role(Role::Menu)
                        .flex()
                        .flex_1()
                        .flex_col()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(size::GAP)
                        .min_w(size::menu())
                        .children(
                            rows.into_iter()
                                .enumerate()
                                .map(|(i, (o, status, enabled))| {
                                    row(i, o.name, status, enabled, Some(i) == current)
                                }),
                        )
                        .child(div().h(size::LINE).my(size::GAP).bg(t.line))
                        .child(row(manage, "Manage agents…", "", true, false))
                        .into_any_element()
                }),
                self.close_menu(),
                window,
                cx,
            )
            .anchor(Anchor::BottomLeft)
            .flex_none()
            .into_any_element(),
        )
    }

    fn close_menu(&self) -> impl Fn(&mut Window, &mut App) + use<> {
        let me = self.me.clone();
        move |_, cx| {
            me.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
            .ok();
        }
    }

    fn choose_provider(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = provider_rows(cx);
        match rows.get(i) {
            Some((p, _, true)) => {
                self.session.update(cx, |s, cx| s.set_provider(p, cx));
                self.focus(window, cx);
            }
            None => crate::settings::open(cx, "agents"),
            _ => return,
        }
        self.menu = None;
        cx.notify();
    }
}

fn provider_rows(cx: &App) -> Vec<(&'static Provider, &'static str, bool)> {
    let agents = Agents::global(cx);
    let a = agents.read(cx);
    let config = crate::chat::provider_config(cx);
    a.rows
        .iter()
        .map(|r| {
            let p = r.provider;
            let login = r.cli.as_ref().map(|c| c.login);
            let (status, enabled) = match login {
                _ if !config.shows(p) => ("Off", false),
                _ if !a.loaded() => ("Checking…", false),
                None => ("CLI not found", false),
                _ if config.adapter(p).is_some() && r.installed.current.is_none() => {
                    ("No adapter", false)
                }
                Some(LoginStatus::LoggedOut) => ("Not logged in", false),
                Some(LoginStatus::LoggedIn) => ("Logged in", true),
                Some(LoginStatus::Unknown) => ("Login status unknown", true),
            };
            (p, status, enabled)
        })
        .collect()
}
