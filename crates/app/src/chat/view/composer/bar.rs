mod meters;

use detached_core::adapters::{ModeSpec, Provider};
use detached_core::backend::{Limit, Model, Setting, effort_label};
use detached_core::chat_settings::Preset;
use detached_core::plugins::Plugin;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, IntoElement, ParentElement, Pixels, Role, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::ChatAction;
use kernel::chat::cached_efforts;
use kernel::inbox::{MessageAction, Messages};
use kernel::session::{SendMode, Session, State};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, DrawnMenu, Icon, space, text, theme};

use super::super::ChatView;
use super::super::format::model_label;
use meters::{
    PickerSpec, bar_meters, ctx_badge, is_low_limit, more_button, picker, provider_info_row,
    usage_meter,
};

struct BarFit {
    show_inline: bool,
    high_ctx: bool,
    show_ctx: bool,
    show_workers: bool,
    show_plugins: bool,
    show_week: bool,
    show_5h: bool,
    show_fallback: bool,
}

struct BarInputs {
    bar_width: Pixels,
    end_extra: Pixels,
    is_new: bool,
    has_efforts: bool,
    usage_vals: Option<(u64, u64)>,
    worker_count: usize,
    has_plugins: bool,
    has_week: bool,
    has_5h: bool,
    has_fallback: bool,
}

struct MenuData<'a> {
    p: &'static Provider,
    mode: &'static ModeSpec,
    models: &'a [Model],
    model: String,
    current: Option<&'a str>,
    efforts: &'a [String],
    effort: Option<&'a str>,
    mcp_plugins: &'a [&'a Plugin],
    locked_provider: Option<&'a str>,
}

struct BarEnd {
    online: bool,
    terminal: bool,
    ctx: Option<ObservedElement<Stateful<Div>>>,
    windows: Vec<AnyElement>,
    workers: Option<usize>,
}

struct BarState {
    pickers: Vec<PickerSpec>,
    more: DrawnMenu,
    more_warn: bool,
    end: BarEnd,
}

impl ChatView {
    /// One row under the text: provider (before turn 1), Model, Effort, Permissions, More, compact context,
    /// low quota warnings, Workers (when a named session has workers), and Send/Stop.
    pub(in crate::chat::view) fn bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let preset = Settings::in_scope(cx, self.session.read(cx).scope())
            .map(Preset::read)
            .unwrap_or_default();
        let BarState {
            pickers,
            more,
            more_warn,
            end,
        } = self.bar_state(&preset, cx);
        let provider = self.provider(&preset, window, cx);
        let pickers: Vec<_> = pickers
            .into_iter()
            .map(|spec| picker(spec, window, cx))
            .collect();
        let more_btn = more_button(more_warn, cx);
        let more = more
            .button("chat.more.menu", more_btn, window, cx)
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
        let online = end.online;
        let end = self.bar_end(end, cx);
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

    fn bar_state(&self, preset: &Preset, cx: &App) -> BarState {
        let chat = self.session.read(cx);
        let terminal = chat.terminal;
        let s = chat.current().map(|s| s.read(cx));
        let p = chat.provider;
        let is_new = chat.is_new(cx);
        // The session's own mode once it says one: a refused switch leaves it as it was.
        let mode_id = s
            .and_then(|s| s.option("mode"))
            .unwrap_or_else(|| chat.mode());
        let mode = p
            .mode(mode_id)
            .or_else(|| p.mode(chat.mode()))
            .unwrap_or(&p.modes[0]);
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
        // Before the session lists its models, the ones it listed last time.
        let models = match s.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => preset.models(p.id),
        };
        let opened = s.filter(|s| s.version.is_some());
        let current = opened.map_or(chat.model.as_deref(), |s| s.option("model"));
        let model = current
            .filter(|m| *m != "default")
            .map_or("Default".into(), |m| model_label(m, models));
        let efforts = if let Some(s) = opened {
            s.config
                .iter()
                .find(|c| c.id == "effort")
                .map_or(&[][..], |c| c.values.as_slice())
        } else {
            cached_efforts(preset, p.id, current).unwrap_or_default()
        };
        let effort = opened.map_or(chat.effort.as_deref(), |s| {
            s.option("effort").filter(|e| !e.is_empty())
        });
        let mcp_plugins = self.active_mcp_plugins(s, cx);
        let online = crate::chat::connected(chat, cx);
        let usage_vals = s.and_then(|s| s.usage.filter(|(_, max)| *max > 0));
        let limits = self.session_limits(p, opened, chat.scope(), cx);
        let (has_week, has_5h, fallback_limit) = low_limit_flags(limits, &model);
        let (named_session, worker_count) = session_workers(chat, cx);
        let end_extra = size::end_item()
            * (usize::from(chat.can_stop(cx) && online)
                + usize::from(online && chat.can_restart(cx))
                + usize::from(terminal)) as f32;
        let fit = fit_bar(&BarInputs {
            bar_width: self.bar_width,
            end_extra,
            is_new,
            has_efforts: !efforts.is_empty(),
            usage_vals,
            worker_count,
            has_plugins: !mcp_plugins.is_empty(),
            has_week,
            has_5h,
            has_fallback: fallback_limit.is_some(),
        });
        let menu_data = MenuData {
            p,
            mode,
            models,
            model,
            current,
            efforts,
            effort,
            mcp_plugins: &mcp_plugins,
            locked_provider: locked_provider.as_deref(),
        };
        let (pickers, more) = self.bar_menus(&menu_data, &fit, cx);
        let ctx = usage_vals
            .filter(|_| fit.show_ctx)
            .map(|(used, max)| ctx_badge(used, max, fit.high_ctx, cx));
        let usage = s.and_then(|s| usage_meter(s, cx));
        let provider_info = locked_provider.map(|info| {
            let aria = account.map_or_else(|| p.name.to_owned(), |a| a.plan.clone());
            provider_info_row(info, aria, cx)
        });
        let (windows, more_warn, meters) =
            bar_meters(limits, fallback_limit, &fit, provider_info, usage, cx);
        let more = self.bar_more_menu(
            more,
            meters,
            named_session,
            fit.show_workers,
            worker_count,
            cx,
        );
        BarState {
            pickers,
            more,
            more_warn,
            end: BarEnd {
                online,
                terminal,
                ctx,
                windows,
                workers: fit.show_workers.then_some(worker_count),
            },
        }
    }

    fn active_mcp_plugins<'a>(&self, s: Option<&Session>, cx: &'a App) -> Vec<&'a Plugin> {
        if s.is_some_and(Session::is_worker) {
            return vec![];
        }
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
    }

    fn session_limits<'a>(
        &self,
        p: &'static Provider,
        opened: Option<&Session>,
        scope: &kernel::calls::ScopeId,
        cx: &'a App,
    ) -> &'a [Limit] {
        self.quota
            .as_ref()
            .and_then(|quota| quota.read(cx).value.as_ref())
            .map_or(&[][..], |snapshot| match opened {
                Some(s) if s.supports_limits() => snapshot.windows(p.id, s.account.as_ref()),
                Some(_) => &[],
                None if kernel::session::limits::supported(p, scope, cx) => snapshot.current(p.id),
                None => &[],
            })
    }

    fn pick_setting(&self, setting: Setting) -> impl Fn(&mut Window, &mut App) + 'static {
        let (session, me) = (self.session.clone(), self.me.clone());
        move |window: &mut Window, cx: &mut App| {
            crate::chat::command(&session, ChatAction::Setting(setting.clone()), cx);
            me.update(cx, |this, cx| this.focus(window, cx)).ok();
        }
    }

    fn bar_menus(
        &self,
        data: &MenuData<'_>,
        fit: &BarFit,
        cx: &App,
    ) -> (Vec<PickerSpec>, DrawnMenu) {
        let chat = self.session.read(cx);
        let modes = (data.p.modes.iter()).fold(DrawnMenu::default(), |menu, m| {
            let id = m.mode.as_str();
            (menu.item(m.mode.label(), self.pick_setting(Setting::Mode(id.into()))))
                .checked(m.mode == data.mode.mode)
                .detail(m.about)
        });
        // Only annotate `(no auto)` when the provider reports per-model auto support.
        let tracks_auto = data.models.iter().any(|m| m.auto);
        let chosen = Model::find(data.models, data.current.unwrap_or("default"));
        let add_models = |menu: DrawnMenu| {
            data.models.iter().fold(menu, |menu, m| {
                let label = match m.auto || !tracks_auto {
                    true => m.label.clone(),
                    false => format!("{} (no auto)", m.label),
                };
                let setting = Setting::Model(m.value.clone());
                menu.item(label, self.pick_setting(setting))
                    .checked(chosen == Some(m))
            })
        };
        let add_efforts = |menu: DrawnMenu| {
            data.efforts.iter().fold(menu, |menu, e| {
                let setting = Setting::Effort(e.clone());
                menu.item(effort_label(e), self.pick_setting(setting))
                    .checked(data.effort == Some(e.as_str()))
            })
        };
        let add_plugins = |menu: DrawnMenu| {
            data.mcp_plugins.iter().fold(menu, |menu, plugin| {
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
        let mut more = DrawnMenu::default();
        let mut pickers = vec![];
        if !fit.show_inline {
            more = add_models(more.section("Model"));
            if !data.efforts.is_empty() {
                more = add_efforts(more.section("Effort"));
            }
        } else {
            let menu = (!data.models.is_empty()).then(|| add_models(DrawnMenu::default()));
            pickers.push(PickerSpec {
                id: "chat.model",
                title: "Model",
                value: data.model.clone(),
                tip: data.locked_provider.map(str::to_owned),
                menu,
            });
            if !data.efforts.is_empty() {
                let label = data.effort.map_or_else(|| "Default".into(), effort_label);
                let menu = Some(add_efforts(DrawnMenu::default()));
                pickers.push(PickerSpec {
                    id: "chat.effort",
                    title: "Effort",
                    value: label,
                    tip: None,
                    menu,
                });
            }
        }
        if fit.show_plugins {
            let enabled = data
                .mcp_plugins
                .iter()
                .filter(|p| chat.plugin_enabled(&p.manifest.id))
                .count();
            let label = if enabled == data.mcp_plugins.len() {
                enabled.to_string()
            } else {
                format!("{enabled}/{}", data.mcp_plugins.len())
            };
            let menu = Some(add_plugins(DrawnMenu::default()));
            pickers.push(PickerSpec {
                id: "chat.plugins",
                title: "Plugins",
                value: label,
                tip: None,
                menu,
            });
        } else if !data.mcp_plugins.is_empty() {
            more = add_plugins(more.section("Plugins"));
        }
        pickers.push(PickerSpec {
            id: "chat.mode",
            title: "Permissions",
            value: data.mode.mode.label().into(),
            tip: Some(data.mode.about.to_owned()),
            menu: Some(modes),
        });
        (pickers, more)
    }

    fn bar_more_menu(
        &self,
        more: DrawnMenu,
        meters: Div,
        named_session: bool,
        show_workers: bool,
        worker_count: usize,
        cx: &App,
    ) -> DrawnMenu {
        let chat = self.session.read(cx);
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
        more
    }

    fn bar_end(&self, end: BarEnd, cx: &mut Context<Self>) -> Div {
        let chat = self.session.read(cx);
        let can_stop = chat.can_stop(cx) && end.online;
        let can_restart = end.online && chat.can_restart(cx);
        let workers = end.workers.map(|n| self.bar_workers_button(n, cx));
        let stop = can_stop.then(|| self.bar_stop_button(cx));
        let restart = can_restart.then(|| self.bar_restart_button(cx));
        let send = self.bar_send_button(end.terminal, cx);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(size::GAP)
            .children(end.ctx)
            .children(end.windows)
            .children(workers)
            .children(stop)
            .children(restart)
            .when(end.terminal, |bar| {
                bar.child(div().flex_none().whitespace_nowrap().child("In terminal"))
            })
            .child(send)
    }

    fn bar_workers_button(
        &self,
        worker_count: usize,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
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
    }

    fn bar_stop_button(&self, cx: &mut Context<Self>) -> AnyElement {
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
    }

    fn bar_restart_button(&self, cx: &mut Context<Self>) -> ObservedElement<Stateful<Div>> {
        let entry = self
            .session
            .read(cx)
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
    }

    fn bar_send_button(&self, terminal: bool, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.composer_empty(cx);
        let send_label = match self
            .session
            .read(cx)
            .current()
            .map(|s| s.read(cx).send_mode())
        {
            Some(SendMode::Steer) => "Steer",
            Some(SendMode::Queue) => "Queue",
            _ => "Send",
        };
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

fn low_limit_flags<'a>(limits: &'a [Limit], model: &str) -> (bool, bool, Option<&'a str>) {
    let has_week = limits.iter().any(|l| l.name == "Week" && is_low_limit(l));
    let has_5h = limits.iter().any(|l| l.name == "5h" && is_low_limit(l));
    let fallback = (!has_week && !has_5h)
        .then(|| {
            limits
                .iter()
                .filter(|l| is_low_limit(l))
                .find(|l| l.name.eq_ignore_ascii_case(model))
                .or_else(|| limits.iter().find(|l| is_low_limit(l)))
                .map(|l| l.name.as_str())
        })
        .flatten();
    (has_week, has_5h, fallback)
}

fn session_workers(chat: &kernel::chat::Chat, cx: &App) -> (bool, usize) {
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
    (named_session, worker_count)
}

fn fit_bar(b: &BarInputs) -> BarFit {
    let w = (b.bar_width - b.end_extra).max(px(0.));
    let provider_w = if b.is_new {
        size::provider_min()
    } else {
        px(0.)
    };
    let show_inline = w >= size::inline() + provider_w;
    let mut used = size::bar_base()
        + provider_w
        + if b.has_efforts {
            size::effort_min()
        } else {
            px(0.)
        };
    let high_ctx = b
        .usage_vals
        .is_some_and(|(used, max)| used * 100 >= max * 85);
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
        show_inline && b.worker_count > 0,
        size::end_item() + size::GAP,
    );
    let show_plugins = take(show_inline && b.has_plugins, size::effort_min());
    let show_week = take(
        show_inline && b.has_week && w >= size::week(),
        size::limit_week() + size::GAP,
    );
    let show_5h = take(
        show_inline && b.has_5h && (!b.has_week || show_week) && w >= size::five_hour(),
        size::limit_5h() + size::GAP,
    );
    let show_fallback = take(
        show_inline && b.has_fallback && w >= size::week(),
        size::limit_model() + size::GAP,
    );
    if !show_ctx {
        show_ctx = take(show_inline && b.usage_vals.is_some(), ctx_w);
    }
    BarFit {
        show_inline,
        high_ctx,
        show_ctx,
        show_workers,
        show_plugins,
        show_week,
        show_5h,
        show_fallback,
    }
}
