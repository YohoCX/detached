//! The top bar's workspace and host switcher popup.

use detached_core::settings;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};

use super::{State, caret, select_local, select_workspace, widget, workspace_then};
use crate::remote::{self, HostView, Hosts};
use crate::{actions, keymap};
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::remote::LinkState;
use kernel::remote::devices::Access;
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Icon, Signal, radius, space, text, theme};

const LOCAL_HEADER: &str = if cfg!(target_os = "macos") {
    "Local · This Mac"
} else {
    "Local · This machine"
};

pub fn workspaces(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let state = State::global(cx);
        let seen_toggle = state.read(cx).workspaces_toggle;
        let hosts = Hosts::global(cx);
        Workspaces {
            open: None,
            seen_toggle,
            _subs: [
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&hosts, |_, _, cx| cx.notify()),
                cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
                Workspace::observe(cx, |this: &mut Workspaces, cx| {
                    if this
                        .open
                        .as_ref()
                        .is_some_and(|open| open.scope.id() != Workspace::get(cx).scope().id())
                    {
                        this.open = None;
                    }
                    cx.notify();
                }),
                cx.observe_in(
                    &state,
                    window,
                    |this: &mut Workspaces, state, window, cx| {
                        let next = state.read(cx).workspaces_toggle;
                        if next != this.seen_toggle {
                            this.seen_toggle = next;
                            this.toggle(window, cx);
                        }
                    },
                ),
            ],
        }
    })
    .into()
}

struct Workspaces {
    open: Option<Open>,
    seen_toggle: u64,
    _subs: [Subscription; 5],
}

struct Open {
    scope: Scope,
    /// Takes Escape wherever focus sits inside the popup.
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    new: Entity<InputState>,
    rename: Option<Rename>,
    deleting: Option<(Scope, String)>,
    removing_host: Option<HostRemoval>,
    _new: Subscription,
}

struct HostRemoval {
    id: String,
    name: String,
    focus: FocusHandle,
    trigger: FocusHandle,
}

struct Rename {
    scope: Scope,
    from: String,
    input: Entity<InputState>,
    _input: Subscription,
}

impl Workspaces {
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.dismiss(window, cx);
        } else {
            let return_focus = window.focused(cx);
            let scope = Workspace::get(cx).scope().clone();
            let target = scope.clone();
            let new = cx.new(|cx| InputState::new(window, cx).placeholder("New workspace"));
            let sub = cx.subscribe_in(&new, window, move |_, new, e: &InputEvent, window, cx| {
                let InputEvent::PressEnter { .. } = e else {
                    return;
                };
                let name = new.read(cx).value().to_string();
                if name.trim().is_empty() {
                    return;
                }
                new.update(cx, |s, cx| s.set_value("", window, cx));
                let this = cx.weak_entity();
                let route = target.clone();
                workspace_then(
                    &target,
                    WorkspaceEdit::Save { name, from: None },
                    cx,
                    move |id, cx| {
                        if let Some(id) = id {
                            _ = this.update(cx, |this, cx| this.switch(&route, id, cx));
                        }
                    },
                )
                .detach();
            });
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            self.open = Some(Open {
                scope,
                focus,
                return_focus,
                new,
                rename: None,
                deleting: None,
                removing_host: None,
                _new: sub,
            });
        }
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        if let Some(removal) = open.removing_host.take() {
            window.focus(&removal.trigger, cx);
            return cx.notify();
        }
        match (open.rename.take(), open.deleting.take()) {
            (Some(_), _) => window.focus(&open.focus, cx),
            (_, Some(_)) => {}
            _ => self.dismiss(window, cx),
        }
        cx.notify();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.open.take().and_then(|open| open.return_focus) {
            window.focus(&focus, cx);
        }
    }

    fn switch(&mut self, scope: &Scope, id: String, cx: &mut Context<Self>) {
        self.open = None;
        if scope.id().is_local() {
            select_local(id, cx);
        } else if Workspace::get(cx).scope().id() == scope.id() {
            select_workspace(scope, id, cx);
        }
        cx.notify();
    }

    fn delete(&mut self, scope: Scope, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        open.deleting = None;
        let removed = ScopeId {
            workspace: id.clone(),
            ..scope.id().clone()
        };
        cx.notify();
        let tabs = crate::dock::tabs_in(&removed, cx);
        let terminals: Vec<_> = tabs
            .iter()
            .filter(|t| {
                matches!(t.read(cx).doc, kernel::doc::Doc::Terminal { id, .. }
                if removed.is_local() && !t.read(cx).archived() && crate::terminal::docked(id, cx))
            })
            .map(|t| t.read(cx).title(cx).to_string())
            .collect();
        if !terminals.is_empty() {
            let said = format!("Close its terminal tabs first: {}", terminals.join(", "));
            return super::say(said, true, cx);
        }
        let fallback = Settings::in_scope(cx, scope.id())
            .and_then(|s| {
                s.workspaces
                    .iter()
                    .find(|w| w.id != id)
                    .map(|w| w.id.clone())
            })
            .unwrap_or_default();
        let window = window.window_handle();
        let this = cx.weak_entity();
        let route = scope.clone();
        workspace_then(&scope, WorkspaceEdit::Remove(id), cx, move |_, cx| {
            _ = window.update(cx, |_, window, cx| {
                crate::dock::forget_workspace_in(&removed, window, cx)
            });
            if !removed.is_local() && Workspace::get(cx).scope().id() == &removed {
                _ = this.update(cx, |this, cx| this.switch(&route, fallback, cx));
            }
            State::global(cx).update(cx, |state, _| state.hosts.remove(&removed));
        })
        .detach();
    }

    fn rename(&mut self, scope: Scope, from: String, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(window, cx);
        let Some(open) = &mut self.open else { return };
        let name = Settings::in_scope(cx, scope.id()).and_then(|s| {
            s.workspaces
                .iter()
                .find(|w| w.id == from)
                .map(|w| w.name.clone())
        });
        let input =
            cx.new(|cx| InputState::new(window, cx).default_value(name.unwrap_or_default()));
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit(window, cx)
            }
        });
        open.rename = Some(Rename {
            scope,
            from,
            input,
            _input: sub,
        });
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(Rename {
            scope, from, input, ..
        }) = open.rename.take()
        else {
            return;
        };
        if input.focus_handle(cx).is_focused(window) {
            window.focus(&open.focus, cx);
        }
        let to = input.read(cx).value().trim().to_string();
        let was = Settings::in_scope(cx, scope.id())
            .and_then(|s| s.workspaces.iter().find(|w| w.id == from));
        if !to.is_empty() && was.is_some_and(|w| w.name != to) {
            let edit = WorkspaceEdit::Save {
                name: to,
                from: Some(from),
            };
            workspace_then(&scope, edit, cx, |_, _| {}).detach();
        }
        cx.notify();
    }

    fn workspace_row(
        &self,
        id_prefix: &'static str,
        i: usize,
        scope: Scope,
        w: &settings::Workspace,
        indented: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let open = self.open.as_ref();
        if let Some(r) = open
            .and_then(|o| o.rename.as_ref())
            .filter(|r| r.scope.id().machine == scope.id().machine && r.from == w.id)
        {
            let input = ui::input(&r.input, cx)
                .id("workspaces.rename")
                .aria_label("Workspace name");
            return field(input).into_any_element();
        }
        if open
            .and_then(|o| o.deleting.as_ref())
            .is_some_and(|(s, id)| s.id().machine == scope.id().machine && id == &w.id)
        {
            return self.confirm(i, scope, w, cx);
        }
        let active = Workspace::get(cx);
        let current =
            active.scope().id().machine == scope.id().machine && active.id() == Some(w.id.as_str());
        let tip = SharedString::from(w.folders.join("\n"));
        let n = w.folders.len();
        let (id, rename_id, remove_id) = (w.id.clone(), w.id.clone(), w.id.clone());
        let (rename_scope, remove_scope) = (scope.clone(), scope.clone());
        div()
            .id((id_prefix, i))
            .test_support()
            .group(ui::HOVER)
            .flex()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(space::MD)
            .h(theme::scale(px(32.)))
            .mx(space::MD)
            .when(indented, |d| d.ml(space::XL))
            .px(space::SM)
            .rounded(radius::ITEM)
            .hover(|s| s.bg(t.hover))
            .tab_index(0)
            .role(Role::RadioButton)
            .aria_toggled(current.into())
            .aria_label(w.name.clone())
            .aria_description(tip.clone())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(cx.listener(move |this, _, _, cx| this.switch(&scope, id.clone(), cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(14.))
                    .text_color(t.accent)
                    .when(current, |d| d.child(Icon::Check.size(px(14.)))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(w.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(format!("{n} folder{}", if n == 1 { "" } else { "s" })),
            )
            .child(
                hover_button("rename", Icon::Edit, format!("Rename {}", w.name), cx).on_hint_click(
                    cx.listener(move |this, _, window, cx| {
                        this.rename(rename_scope.clone(), rename_id.clone(), window, cx)
                    }),
                ),
            )
            .child(
                hover_button("remove", Icon::Close, format!("Delete {}", w.name), cx)
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(o) = &mut this.open {
                            o.deleting = Some((remove_scope.clone(), remove_id.clone()));
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn confirm(
        &self,
        i: usize,
        scope: Scope,
        w: &settings::Workspace,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let small = |id: &'static str, label: &'static str| {
            ui::pressable(id)
                .test_support()
                .h(theme::scale(px(20.)))
                .px(space::MD)
                .rounded(radius::ICON_BUTTON)
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.bg(t.hover))
                .child(label)
        };
        let id = w.id.clone();
        let name = w.name.clone();
        div()
            .id(("workspaces.confirm", i))
            .test_support()
            .aria_label(format!("Delete workspace {name}? Its folders stay."))
            .flex()
            .items_start()
            .flex_wrap()
            .gap(space::MD)
            .min_h(theme::scale(px(32.)))
            .mx(space::MD)
            .p(space::SM)
            .rounded(radius::ITEM)
            .bg(t.hover)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Delete {name}?")),
                    )
                    .child(div().text_color(t.muted).child("Its folders stay.")),
            )
            .child(
                small("workspaces.delete.confirm", "Delete")
                    .aria_label(format!("Delete {name}"))
                    .tab_index(0)
                    .text_color(t.error)
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        this.delete(scope.clone(), id.clone(), window, cx)
                    })),
            )
            .child(
                small("workspaces.delete.cancel", "Cancel")
                    .tab_index(0)
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(o) = &mut this.open {
                            o.deleting = None;
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn host_row(
        &self,
        i: usize,
        host: &HostView,
        now: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let active = Workspace::get(cx).scope().id().machine == host.scope.machine;
        let ws_name = Settings::in_scope(cx, &host.scope).and_then(|s| {
            s.workspaces
                .iter()
                .find(|w| w.id == host.scope.workspace)
                .map(|w| w.name.as_str())
        });
        let sub = host.switcher_subtitle(ws_name, now);
        let asks = Waiting::get(cx)
            .entries()
            .filter(|e| {
                matches!(e.kind, WaitKind::Ask { .. })
                    && e.scope
                        .as_ref()
                        .is_some_and(|s| s.machine == host.scope.machine)
            })
            .count();
        let trailing: Option<AnyElement> = match &host.state {
            LinkState::Online if asks > 0 => Some(
                ui::signal_pill(
                    ("workspaces.host.signal", i),
                    Signal::Wait,
                    format!("{asks} ask{}", if asks == 1 { "" } else { "s" }),
                    cx,
                )
                .into_any_element(),
            ),
            LinkState::Online => host.path.as_ref().and_then(|p| p.latency_ms).map(|ms| {
                ui::metric(format!("{ms} ms"), theme::repos::latency_min(), cx)
                    .text_right()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .into_any_element()
            }),
            LinkState::Connecting => None,
            LinkState::Reconnecting => Some(
                ui::signal_pill(("workspaces.host.signal", i), Signal::Wait, "retry", cx)
                    .into_any_element(),
            ),
            LinkState::Down => Some(
                ui::signal_pill(("workspaces.host.signal", i), Signal::Fail, "down", cx)
                    .into_any_element(),
            ),
            LinkState::Refused(Access::Revoked) => Some(
                ui::signal_pill(("workspaces.host.signal", i), Signal::Fail, "revoked", cx)
                    .into_any_element(),
            ),
            LinkState::Refused(_) | LinkState::Incompatible { .. } => Some(
                ui::signal_pill(("workspaces.host.signal", i), Signal::Fail, "offline", cx)
                    .into_any_element(),
            ),
        };
        let remote = host.remote.clone();
        let host_id = host.id.clone();
        let host_name = host.name.clone();
        let remove_focus = window
            .use_keyed_state(
                SharedString::from(format!("workspaces.host.remove.{host_id}")),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        div()
            .id(("workspaces.host", i))
            .test_support()
            .flex()
            .items_center()
            .gap(space::MD)
            .min_h(px(40.))
            .mx(space::MD)
            .px(space::SM)
            .py(space::XS)
            .rounded(radius::ITEM)
            .when(active, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
            .when(!active, |d| d.hover(|s| s.bg(t.hover)))
            .tab_index(0)
            .role(Role::RadioButton)
            .aria_toggled(active.into())
            .aria_label(host.name.clone())
            .aria_description(sub.clone())
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                this.open = None;
                remote::switch_to_host(remote.clone(), cx);
                cx.notify();
            }))
            .child(ui::signal_dot(host.signal(), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.fg)
                            .child(host.name.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(sub),
                    ),
            )
            .children(trailing)
            .child(
                ui::quiet_button(("workspaces.host.remove", i), "Remove", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Remove {}", host.name))
                    .track_focus(&remove_focus)
                    .tab_index(0)
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(open) = &mut this.open {
                            let focus = cx.focus_handle();
                            window.focus(&focus, cx);
                            open.removing_host = Some(HostRemoval {
                                id: host_id.clone(),
                                name: host_name.clone(),
                                focus,
                                trigger: remove_focus.clone(),
                            });
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    fn confirm_host(&self, removal: &HostRemoval, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let title = format!("Remove {}?", removal.name);
        let split = removal
            .id
            .char_indices()
            .nth(32)
            .map_or(removal.id.len(), |(i, _)| i);
        let (first, rest) = removal.id.split_at(split);
        div()
            .id("workspaces.host.remove.confirmation")
            .test_support()
            .track_focus(&removal.focus)
            .role(Role::Dialog)
            .aria_label(format!("{title} Host ID {}", removal.id))
            .flex()
            .flex_col()
            .gap(space::SM)
            .mx(space::MD)
            .p(space::SM)
            .rounded(radius::ITEM)
            .bg(t.hover)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("Host ID")
                    .child(div().font_family(mono(cx)).child(first.to_owned()))
                    .when(!rest.is_empty(), |d| {
                        d.child(div().font_family(mono(cx)).child(rest.to_owned()))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(space::SM)
                    .justify_end()
                    .child(
                        ui::quiet_button("workspaces.host.remove.cancel", "Cancel", cx)
                            .test_support()
                            .tab_index(0)
                            .on_hint_click(
                                cx.listener(|this, _, window, cx| this.escape(window, cx)),
                            ),
                    )
                    .child(
                        ui::danger_button("workspaces.host.remove.confirm", "Remove host", cx)
                            .test_support()
                            .tab_index(0)
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                if let Some(open) = &mut this.open
                                    && let Some(removal) = open.removing_host.take()
                                {
                                    window.focus(&open.focus, cx);
                                    remote::remove_host(&removal.id, window, cx);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn new_field(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(space::SM)
            .mt(space::XS)
            .px(space::MD)
            .text_color(theme(cx).muted)
            .child(Icon::Plus.size(px(14.)))
            .child(
                ui::input(&open.new, cx)
                    .id("workspaces.new")
                    .flex_1()
                    .bg(theme(cx).popover_bg),
            )
            .into_any_element()
    }

    fn popup(&self, open: &Open, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let now = crate::util::now();
        let local_workspaces = Settings::get(cx).workspaces.clone();
        let local_scope = Scope::local(Workspace::get(cx).local_id().workspace.clone());
        let hosts = remote::hosts(cx);
        let active_scope = Workspace::get(cx).scope().id().clone();
        let active_remote_online = !open.scope.id().is_local() && open.scope.is_connected();

        let mut remote_rows: Vec<AnyElement> = Vec::new();
        for (i, host) in hosts.iter().enumerate() {
            remote_rows.push(self.host_row(i, host, now, window, cx));
            if let Some(removal) = open.removing_host.as_ref().filter(|r| r.id == host.id) {
                remote_rows.push(self.confirm_host(removal, cx));
            }
            if active_scope.machine == host.scope.machine && host.state == LinkState::Online {
                let host_ws = Settings::in_scope(cx, &host.scope)
                    .map(|s| s.workspaces.clone())
                    .unwrap_or_default();
                if host_ws.len() > 1 {
                    for (j, w) in host_ws.iter().enumerate() {
                        remote_rows.push(self.workspace_row(
                            "workspaces.hostRow",
                            j,
                            open.scope.clone(),
                            w,
                            true,
                            cx,
                        ));
                    }
                }
                if active_remote_online {
                    remote_rows.push(self.new_field(open, cx));
                }
            }
        }

        let connect_chord = keymap::chord_for("remote.connect", cx);
        let connect = ui::pressable("workspaces.connect")
            .test_support()
            .role(Role::Button)
            .aria_label("Connect to a host…")
            .h(theme::scale(px(32.)))
            .mx(space::MD)
            .px(space::SM)
            .gap(space::MD)
            .rounded(radius::ITEM)
            .text_color(t.fg)
            .hover(|s| s.bg(t.hover))
            .on_hint_click(cx.listener(|this, _, window, cx| {
                this.open = None;
                cx.notify();
                actions::dispatch(window, cx, "remote.connect");
            }))
            .child(div().text_color(t.muted).child(Icon::Plus.size(px(14.))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Connect to a host…"),
            )
            .when(!connect_chord.is_empty(), |d| {
                d.child(ui::kbd(connect_chord, cx))
            });

        let body = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(section_header(
                "workspaces.localHeader",
                LOCAL_HEADER,
                None,
                cx,
            ))
            .children(local_workspaces.iter().enumerate().map(|(i, w)| {
                self.workspace_row("workspaces.row", i, local_scope.clone(), w, false, cx)
            }))
            .when(open.scope.id().is_local(), |d| {
                d.child(self.new_field(open, cx))
            })
            .child(divider(cx))
            .child(section_header(
                "workspaces.remoteHeader",
                "Remote hosts",
                Some("iroh"),
                cx,
            ))
            .children(remote_rows);

        div()
            .id("workspaces.popup")
            .test_support()
            .track_focus(&open.focus)
            .role(Role::Dialog)
            .aria_label("Workspace and host switcher")
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .gap(space::XXS)
            .w(px(340.))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    this.escape(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .id("workspaces.scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(divider(cx))
            .child(div().flex_none().child(connect))
            .into_any_element()
    }
}

fn section_header(
    id: &'static str,
    left: &'static str,
    right: Option<&'static str>,
    cx: &App,
) -> impl IntoElement {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(left)
        .flex()
        .items_center()
        .justify_between()
        .px(space::LG)
        .pt(space::XS)
        .pb(space::XXS)
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.muted)
        .child(left)
        .when_some(right, |d, r| {
            d.child(
                div()
                    .font_family(mono(cx))
                    .font_weight(FontWeight::NORMAL)
                    .child(r),
            )
        })
}

fn divider(cx: &App) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(space::XS)
        .mx(space::MD)
        .bg(theme(cx).line)
}

fn field(input: impl IntoElement) -> Div {
    div().px(space::MD).pt(space::XS).child(input)
}

fn hover_button(
    id: &'static str,
    icon: Icon,
    title: String,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    ui::hover_button(id, icon.size(px(12.)), title, cx)
        .test_support()
        .h(px(20.))
        .min_w(px(20.))
}

impl Render for Workspaces {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let label = w
            .name(cx)
            .map(str::to_owned)
            .or_else(|| remote::active_host(cx).map(|h| h.name))
            .unwrap_or_else(|| "Workspaces".into());
        let trigger = widget(
            "workspaces",
            "Switch workspace or host",
            label.clone(),
            self.open.is_some(),
            cx,
        )
        .max_w(theme::control::workspace_max())
        .on_hint_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
        .child(Icon::Folder.size(px(14.)))
        .child(div().min_w_0().truncate().child(label))
        .child(caret(cx));
        let content = self.open.as_ref().map(|o| self.popup(o, window, cx));
        let this = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                // A click outside does not blur the rename field.
                this.commit(window, cx);
                this.open = None;
                cx.notify();
            })
            .ok();
        };
        ui::popup("workspaces", trigger, content, close, window, cx).into_any_element()
    }
}
