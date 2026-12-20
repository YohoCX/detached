use detached_core::backend::{Model, Setting, effort_label};
use detached_core::chat_settings::Preset;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px, relative,
};
use kernel::calls::ChatAction;
use kernel::chat::cached_efforts;
use kernel::inbox::{MessageAction, Messages};
use kernel::session::{SendMode, State};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, DrawnMenu, Icon, space, text, theme};

use super::super::ChatView;
use super::super::format::{model_label, tokens};
use super::tooltip;

impl ChatView {
    /// One row under the text: provider (before turn 1), Model, Effort, Permissions, More, compact context,
    /// low quota warnings, Workers (when a named session has workers), and Send/Stop.
    pub(in crate::chat::view) fn bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let terminal = chat.terminal;
        let s = chat.current().map(|s| s.read(cx));
        let p = chat.provider;
        let is_new = chat.is_new(cx);
        let pick = |setting: Setting| {
            let (session, me) = (self.session.clone(), self.me.clone());
            move |window: &mut Window, cx: &mut App| {
                crate::chat::command(&session, ChatAction::Setting(setting.clone()), cx);
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            }
        };
        // The session's own mode once it says one: a refused switch leaves it as it was.
        let mode_id = s
            .and_then(|s| s.option("mode"))
            .unwrap_or_else(|| chat.mode());
        let mode = p
            .mode(mode_id)
            .or_else(|| p.mode(chat.mode()))
            .unwrap_or(&p.modes[0]);
        let modes = (p.modes.iter()).fold(DrawnMenu::default(), |menu, m| {
            let id = m.mode.as_str();
            (menu.item(m.mode.label(), pick(Setting::Mode(id.into()))))
                .checked(m.mode == mode.mode)
                .detail(m.about)
        });
        // Before the session lists its models, the ones it listed last time.
        let preset = Settings::in_scope(cx, chat.scope())
            .map(Preset::read)
            .unwrap_or_default();
        let account = s
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(p.id)?.account.as_ref());
        let locked_provider = (!is_new).then(|| match account {
            Some(a) => match &a.email {
                Some(e) => format!("{} · {} · {e}", p.name, a.plan),
                None => format!("{} · {}", p.name, a.plan),
            },
            None => p.name.to_string(),
        });
        let models = match s.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => preset.models(p.id),
        };
        // Only annotate `(no auto)` when the provider reports per-model auto support.
        let tracks_auto = models.iter().any(|m| m.auto);
        let opened = s.filter(|s| s.version.is_some());
        let current = opened.map_or(chat.model.as_deref(), |s| s.option("model"));
        let model = current
            .filter(|m| *m != "default")
            .map_or("Default".into(), |m| model_label(m, models));
        let chosen = Model::find(models, current.unwrap_or("default"));
        let add_models = |menu: DrawnMenu| {
            models.iter().fold(menu, |menu, m| {
                let label = match m.auto || !tracks_auto {
                    true => m.label.clone(),
                    false => format!("{} (no auto)", m.label),
                };
                let setting = Setting::Model(m.value.clone());
                menu.item(label, pick(setting)).checked(chosen == Some(m))
            })
        };
        let efforts = if let Some(s) = opened {
            s.config
                .iter()
                .find(|c| c.id == "effort")
                .map_or(&[][..], |c| c.values.as_slice())
        } else {
            cached_efforts(&preset, p.id, current).unwrap_or_default()
        };
        let effort = opened.map_or(chat.effort.as_deref(), |s| {
            s.option("effort").filter(|e| !e.is_empty())
        });
        let add_efforts = |menu: DrawnMenu| {
            efforts.iter().fold(menu, |menu, e| {
                let setting = Setting::Effort(e.clone());
                menu.item(effort_label(e), pick(setting))
                    .checked(effort == Some(e.as_str()))
            })
        };
        let mcp_plugins: Vec<_> = if s.is_some_and(kernel::session::Session::is_worker) {
            vec![]
        } else {
            self.plugins
                .as_ref()
                .and_then(|r| r.read(cx).value.as_ref())
                .map(|all| {
                    all.iter()
                        .filter(|p| {
                            !p.shadowed
                                && p.state == detached_core::plugins::State::On
                                && p.manifest.mcp.is_some()
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let add_plugins = |menu: DrawnMenu| {
            mcp_plugins.iter().fold(menu, |menu, plugin| {
                let id = plugin.manifest.id.clone();
                let label = if plugin.manifest.name.is_empty() {
                    id.clone()
                } else {
                    plugin.manifest.name.clone()
                };
                let checked = chat.plugin_enabled(&id);
                let (session, me) = (self.session.clone(), self.me.clone());
                menu.item(label, move |window, cx| {
                    crate::chat::command(&session, ChatAction::TogglePlugin(id.clone()), cx);
                    me.update(cx, |this, cx| this.focus(window, cx)).ok();
                })
                .checked(checked)
            })
        };
        let online = crate::chat::connected(chat, cx);
        let usage_vals = s.and_then(|s| s.usage.filter(|(_, max)| *max > 0));
        let limits = self
            .quota
            .as_ref()
            .and_then(|quota| quota.read(cx).value.as_ref())
            .map_or(&[][..], |snapshot| match opened {
                Some(s) if s.supports_limits() => snapshot.windows(p.id, s.account.as_ref()),
                Some(_) => &[],
                None if kernel::session::limits::supported(p, chat.scope(), cx) => {
                    snapshot.current(p.id)
                }
                None => &[],
            });
        let low_limit = |l: &&detached_core::backend::Limit| l.used.clamp(0., 100.) >= 90.;
        let has_week = limits.iter().any(|l| l.name == "Week" && low_limit(&l));
        let has_5h = limits.iter().any(|l| l.name == "5h" && low_limit(&l));
        let fallback_limit = (!has_week && !has_5h)
            .then(|| {
                limits
                    .iter()
                    .filter(low_limit)
                    .find(|l| l.name.eq_ignore_ascii_case(&model))
                    .or_else(|| limits.iter().find(low_limit))
                    .map(|l| l.name.as_str())
            })
            .flatten();
        let ws = Workspace::get(cx);
        let target = chat.owner().map_or_else(|| ws.session_id(), |(_, id)| id);
        let tab_only = ws
            .sessions_in(chat.scope())
            .iter()
            .any(|s| s.id == target && s.tab_only());
        let named_session = target != detached_core::sessions::MAIN && !tab_only;
        let worker_count = if named_session {
            crate::chat::board::cards(chat.scope(), target, cx).len()
        } else {
            0
        };
        let end_extra = size::end_item()
            * (usize::from(chat.can_stop(cx) && online)
                + usize::from(online && chat.can_restart(cx))
                + usize::from(terminal)) as f32;
        let w = (self.bar_width - end_extra).max(px(0.));
        let provider_w = if is_new { size::provider_min() } else { px(0.) };
        let show_inline = w >= size::inline() + provider_w;
        let mut used = size::bar_base()
            + provider_w
            + if efforts.is_empty() {
                px(0.)
            } else {
                size::effort_min()
            };
        let high_ctx = usage_vals.is_some_and(|(used, max)| used * 100 >= max * 85);
        let ctx_w = size::ctx_min() + size::GAP;
        let mut take = |ok: bool, need: Pixels| {
            if ok && used + need <= w {
                used += need;
                true
            } else {
                false
            }
        };
        let mut show_ctx = take(show_inline && high_ctx, ctx_w);
        let show_workers = take(
            show_inline && worker_count > 0,
            size::end_item() + size::GAP,
        );
        let show_plugins = take(show_inline && !mcp_plugins.is_empty(), size::effort_min());
        let show_week = take(
            show_inline && has_week && w >= size::week(),
            size::limit_week() + size::GAP,
        );
        let show_5h = take(
            show_inline && has_5h && (!has_week || show_week) && w >= size::five_hour(),
            size::limit_5h() + size::GAP,
        );
        let show_fallback = take(
            show_inline && fallback_limit.is_some() && w >= size::week(),
            size::limit_model() + size::GAP,
        );
        if !show_ctx {
            show_ctx = take(show_inline && usage_vals.is_some(), ctx_w);
        }
        let mut more = DrawnMenu::default();
        let mut inline = vec![];
        if !show_inline {
            more = add_models(more.section("Model"));
            if !efforts.is_empty() {
                more = add_efforts(more.section("Effort"));
            }
        } else {
            let menu = (!models.is_empty()).then(|| add_models(DrawnMenu::default()));
            inline.push(("chat.model", "Model", model, locked_provider.clone(), menu));
            if !efforts.is_empty() {
                let label = effort.map_or_else(|| "Default".into(), effort_label);
                let menu = Some(add_efforts(DrawnMenu::default()));
                inline.push(("chat.effort", "Effort", label, None, menu));
            }
        }
        if show_plugins {
            let enabled = mcp_plugins
                .iter()
                .filter(|p| chat.plugin_enabled(&p.manifest.id))
                .count();
            let label = if enabled == mcp_plugins.len() {
                enabled.to_string()
            } else {
                format!("{enabled}/{}", mcp_plugins.len())
            };
            let menu = Some(add_plugins(DrawnMenu::default()));
            inline.push(("chat.plugins", "Plugins", label, None, menu));
        } else if !mcp_plugins.is_empty() {
            more = add_plugins(more.section("Plugins"));
        }
        let modes = (
            "chat.mode",
            "Permissions",
            mode.mode.label().into(),
            Some(mode.about.to_owned()),
            Some(modes),
        );
        let ctx = usage_vals.filter(|_| show_ctx).map(|(used, max)| {
            let pct = (used * 100 / max) as f32;
            let short = format!("{pct:.0}%");
            let full =
                SharedString::from(format!("{} / {} ({pct:.0}%)", tokens(used), tokens(max)));
            let tip = SharedString::from(format!("Context: {full}"));
            div()
                .id("chat.ctx")
                .test_support()
                .aria_label(full)
                .aria_description(tip.clone())
                .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .min_w(size::ctx_min())
                .h(size::control())
                .font_family(theme::mono(cx))
                .whitespace_nowrap()
                .text_color(if high_ctx { t.warning } else { t.muted })
                .child(short.clone().test_text(short))
        });
        let usage = s.and_then(|s| {
            let (used, max) = s.usage.filter(|(_, max)| *max > 0)?;
            let pct = (used * 100 / max) as f32;
            let label = format!("Context {pct:.0}%");
            let parts_desc: Vec<_> = (s.parts.iter())
                .map(|p| format!("{} {}", p.name, tokens(p.tokens)))
                .collect();
            let row = div()
                .id("chat.usage")
                .test_support()
                .aria_label(label)
                .aria_description(SharedString::from(parts_desc.join(", ")))
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .min_w_0()
                .child(div().flex_none().whitespace_nowrap().child("Context"))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::SM)
                        .child(
                            number(format!("{pct:.0}%"), pct >= 85., cx)
                                .flex_none()
                                .font_family(theme::mono(cx))
                                .whitespace_nowrap(),
                        )
                        .child(meter(pct, pct >= 85., cx)),
                );
            let counts = div()
                .min_w_0()
                .w_full()
                .truncate()
                .text_size(text::label())
                .font_family(theme::mono(cx))
                .child(format!("{} of {}", tokens(used), tokens(max)));
            let parts = s.parts.iter().enumerate().map(|(i, p)| {
                let count = tokens(p.tokens);
                let tip = SharedString::from(format!("{} {count}", p.name));
                div()
                    .id(("chat.usage.part", i))
                    .test_support()
                    .aria_label(tip.clone())
                    .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .min_w_0()
                    .w_full()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(p.name.clone().test_text(p.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme::mono(cx))
                            .whitespace_nowrap()
                            .child(count.clone().test_text(count)),
                    )
            });
            Some(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .w_full()
                    .gap(space::XXS)
                    .child(row)
                    .child(counts)
                    .children(parts),
            )
        });
        let in_bar = |l: &&detached_core::backend::Limit| {
            low_limit(l)
                && match l.name.as_str() {
                    "Week" => show_week,
                    "5h" => show_5h,
                    name if show_fallback && fallback_limit == Some(name) => true,
                    _ => false,
                }
        };
        let windows = limits
            .iter()
            .filter(in_bar)
            .map(|l| crate::util::quota_meter(l, ui::QuotaLayout::Inline, cx))
            .collect::<Vec<_>>();
        let hidden_limit_warn = limits.iter().any(|l| !in_bar(&l) && low_limit(&l));
        let more_warn = (high_ctx && !show_ctx) || hidden_limit_warn;
        let limits = limits.iter().filter_map(|l| {
            let shown_inline = in_bar(&l);
            (!shown_inline || l.resets.is_some())
                .then(|| crate::util::quota_meter(l, ui::QuotaLayout::Menu { shown_inline }, cx))
        });
        let provider_info = locked_provider.map(|info| {
            let aria = account.map_or_else(|| p.name.to_owned(), |a| a.plan.clone());
            let tip = SharedString::from(info.clone());
            div()
                .id("chat.more.provider")
                .test_support()
                .aria_label(SharedString::from(aria))
                .aria_description(tip.clone())
                .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
                .min_w_0()
                .w_full()
                .truncate()
                .text_size(text::label())
                .text_color(t.muted)
                .child(info.clone().test_text(info))
        });
        let meters = div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(size::GAP)
            .text_size(text::small())
            .text_color(t.muted)
            .children(provider_info)
            .children(usage)
            .children(limits);
        let more = self.messages(more, cx);
        let session = self.session.clone();
        let me = self.me.clone();
        let mut more = more
            .child(meters)
            .separator()
            .item("Save as default", move |window, cx| {
                crate::chat::command(&session, ChatAction::SaveDefaults, cx);
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            });
        if named_session && !show_workers {
            let chat = self.session.clone();
            let label = if worker_count > 0 {
                format!("Workers ({worker_count})")
            } else {
                "Workers".into()
            };
            more = more.item(label, move |window, cx| {
                crate::sessions::open_workers_for_chat(&chat, window, cx);
            });
        }
        if chat.can_continue_in_terminal(cx) {
            let chat = self.session.clone();
            more = more.item("Continue in terminal", move |window, cx| {
                crate::chat::session::continue_in_terminal(&chat, window, cx);
            });
        }
        let workers = show_workers.then(|| {
            let label = format!("Workers {worker_count}");
            ui::titled_action(
                ui::quiet_button("chat.workers.open", label.clone(), cx)
                    .h(size::control())
                    .px(size::CONTROL_PAD)
                    .text_size(text::small()),
                label,
                "chat.workers",
            )
            .test_support()
            .flex_none()
            .on_hint_click(cx.listener(|this, _, window, cx| {
                let chat = this.session.clone();
                crate::sessions::open_workers_for_chat(&chat, window, cx);
            }))
        });
        let empty = self.composer_empty(cx);
        let stop = (chat.can_stop(cx) && online).then(|| {
            ui::titled_action(ui::button("chat.stop", "Stop", cx), "Stop", "chat.stop")
                .test_support()
                .flex_none()
                .flex_row_reverse()
                .gap(space::SM)
                .child(Icon::Stop.size(theme::control::SMALL_ICON))
                .on_hint_click(cx.listener(|this, _, window, cx| {
                    crate::chat::stop(&this.session, window, cx);
                    this.focus(window, cx);
                }))
                .into_any_element()
        });
        let restart = (online && chat.can_restart(cx)).then(|| {
            let entry = chat
                .current()
                .map(|s| s.read(cx).entry_id().to_owned())
                .unwrap_or_default();
            ui::button("chat.restart", "Restart", cx)
                .role(Role::Button)
                .aria_label("Restart")
                .test_support()
                .flex_none()
                .on_hint_click(cx.listener(move |this, _, window, cx| {
                    crate::chat::command(
                        &this.session,
                        ChatAction::Restart {
                            entry: entry.clone(),
                        },
                        cx,
                    );
                    this.focus(window, cx);
                }))
        });
        let send_label = match s.map(kernel::session::Session::send_mode) {
            Some(SendMode::Steer) => "Steer",
            Some(SendMode::Queue) => "Queue",
            _ => "Send",
        };
        let send = {
            let send = ui::primary_button("chat.send", send_label, cx)
                .when(empty, |b| b.opacity(0.5))
                .flex_none()
                .min_w(size::send_min())
                .justify_center()
                .role(Role::Button)
                .aria_label(send_label)
                .flex_row_reverse()
                .gap(space::XS)
                .child(Icon::Up.size(theme::control::SMALL_ICON))
                .on_hint_click(cx.listener(|this, _, window, cx| {
                    this.send(window, cx);
                    this.focus(window, cx);
                }));
            let reading = self.attached.iter().any(|a| a.reading);
            ui::disabled(send, empty || terminal || reading || self.send_paused(cx))
                .test_support()
                .into_any_element()
        };
        let more_button = ui::titled(
            ui::icon_button("chat.more", Icon::More.size(theme::control::ICON), cx)
                .relative()
                .when(more_warn, |b| {
                    b.child(
                        div()
                            .id("chat.more.alert")
                            .test_support()
                            .aria_label("Context or quota warning")
                            .absolute()
                            .top(space::XS)
                            .right(space::XS)
                            .child(ui::signal_dot(ui::Signal::Wait, cx)),
                    )
                }),
            "More",
        )
        .test_support();
        let provider = self.provider(&preset, window, cx);
        let pickers: Vec<_> = (inline.into_iter().chain([modes]))
            .map(|(id, title, value, tip, menu)| picker(id, title, value, tip, menu, window, cx))
            .collect();
        let more = (more.button("chat.more.menu", more_button, window, cx))
            .anchor(Anchor::BottomLeft)
            .flex_none();
        let pickers = div()
            .flex()
            .flex_initial()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(size::GAP)
            .children(provider)
            .children(pickers);
        let left = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(size::GAP)
            .child(pickers)
            .child(more);
        let end = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(size::GAP)
            .children(ctx)
            .children(windows)
            .children(workers)
            .children(stop)
            .children(restart)
            .when(terminal, |bar| {
                bar.child(div().flex_none().whitespace_nowrap().child("In terminal"))
            })
            .child(send);
        div()
            .flex()
            .items_center()
            .gap(size::GAP)
            .text_size(text::small())
            .when(online, |d| d.child(left))
            .when(!online, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child("Waiting for host"),
                )
            })
            .child(end)
    }

    /// The groups this chat's agent can message, and whether new messages wake it, in `menu`.
    fn messages(&self, menu: DrawnMenu, cx: &App) -> DrawnMenu {
        let chat = self.session.read(cx);
        let menu = menu.section("Messages between agents");
        let Some(m) = Messages::in_scope(chat.scope(), cx) else {
            return menu;
        };
        let run = chat.current().map(|s| s.read(cx));
        let id = run.and_then(|s| s.id.as_deref());
        let mine = id.and_then(|id| m.group(id));
        let wake = id.is_some_and(|id| m.saved.wake.contains(id));
        let on = id.is_some() && crate::chat::connected(chat, cx);
        let entry = run.map(|s| s.entry_id().to_owned()).unwrap_or_default();
        let edit = |action: MessageAction| {
            let (entry, chat, me) = (entry.clone(), self.session.clone(), self.me.clone());
            move |window: &mut Window, cx: &mut App| {
                crate::chat::command(
                    &chat,
                    ChatAction::Messages {
                        entry: entry.clone(),
                        action: action.clone(),
                    },
                    cx,
                );
                me.update(cx, |this, cx| this.focus(window, cx)).ok();
            }
        };
        let mut menu = menu;
        for g in m.saved.groups.iter().filter(|g| Some(*g) != mine) {
            let label = format!("Join {} ({})", g.name, g.members.len());
            menu = menu.item_if(on, label, edit(MessageAction::Join(Some(g.name.clone()))));
        }
        let fresh = m.fresh_name();
        menu = menu.item_if(
            on,
            format!("New group: {fresh}"),
            edit(MessageAction::NewGroup),
        );
        if let Some(g) = mine {
            menu = menu.item_if(
                on,
                format!("Leave {}", g.name),
                edit(MessageAction::Join(None)),
            );
        }
        menu.item_if(
            on && chat.live(cx).is_some(),
            "Wake on messages",
            edit(MessageAction::Wake(!wake)),
        )
        .checked(wake)
    }
}

/// A picker in the bar: its value only, with its title and details in `aria_label` and hover tooltip.
fn picker(
    id: &'static str,
    title: &'static str,
    value: String,
    tip: Option<String>,
    menu: Option<DrawnMenu>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    // Only a model's name is long enough to need cutting.
    let shrink = id == "chat.model";
    let hover: SharedString = match tip {
        Some(detail) => format!("{title}: {value} · {detail}").into(),
        None => format!("{title}: {value}").into(),
    };
    let value_el = div()
        .min_w_0()
        .truncate()
        .text_color(t.fg)
        .child(value.clone().test_text(value.clone()));
    let trigger = ui::icon_button(id, value_el, cx)
        .role(Role::Button)
        .aria_label(title)
        .aria_description(SharedString::from(value))
        .tooltip(move |window, cx| tooltip(hover.clone(), window, cx))
        .h(size::control())
        .px(size::CONTROL_PAD)
        .whitespace_nowrap()
        .when(shrink, |b| {
            b.flex_shrink(1.)
                .min_w_0()
                .overflow_hidden()
                .max_w(size::model_max())
        })
        .children(menu.is_some().then(|| Icon::Down.size(size::CHEVRON)));
    match menu {
        Some(menu) => (menu.button(
            SharedString::from(format!("{id}.menu")),
            trigger.test_support(),
            window,
            cx,
        ))
        .anchor(Anchor::BottomLeft)
        .map(|m| match shrink {
            true => m.flex_shrink(1.).min_w_0(),
            false => m.flex_none(),
        })
        .into_any_element(),
        None => ui::disabled(trigger, true)
            .test_support()
            .into_any_element(),
    }
}

/// A meter's number: `fg`, or `warning` when it runs low.
fn number(n: String, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .text_color(if low { t.warning } else { t.fg })
        .child(n)
}

/// A 48px bar `fill` percent full, in `warning` when it runs low: low is a caution, not a failure.
fn meter(fill: f32, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex_none()
        .w(theme::quota::WIDTH)
        .h(theme::quota::HEIGHT)
        .rounded_full()
        .bg(t.line)
        .overflow_hidden()
        .child(
            div()
                .id("chat.meter.fill")
                .h_full()
                .w(relative(fill.clamp(0., 100.) / 100.))
                .rounded_full()
                .bg(if low { t.warning } else { t.accent }),
        )
}
