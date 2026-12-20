mod actions;
mod devices;
mod host;
mod relays;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::remote::LinkState;
use kernel::remote::devices::Access;

use super::RemotePage;
use super::danger::DangerAction;
use super::remote::pair::{default_device_name, section_label};
use super::remote::{self, HostView};
use ui::key_hints::HintClick;
use ui::page::{card, item, labeled, layout, primary};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl Render for RemotePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let active = self.active_host(cx);
        let is_remote = active.is_some();
        let devices = self.devices(cx);
        let enabled = devices.as_ref().map(|d| d.enabled).unwrap_or_else(|| {
            active
                .as_ref()
                .is_some_and(|h| h.state == LinkState::Online)
        });
        let can_write = self.can_write(cx);
        let paired_count = devices.as_ref().map_or(0, |d| d.paired.len());
        let about = if is_remote {
            format!(
                "Editing {} from {}. Every paired client has full equal access.",
                self.host_name,
                default_device_name()
            )
        } else {
            "Reach this computer from your other devices while agents and secrets stay here.".into()
        };
        let feedback_el = self.feedback.as_ref().map(|(msg, is_err)| {
            labeled("settings.remote.feedback", msg.clone())
                .text_size(text::small())
                .text_color(if *is_err { t.error } else { t.muted })
        });

        layout(
            "settings.remote",
            "Remote",
            about,
            header_action(active.as_ref(), enabled, cx),
            cx,
        )
        .child(self.access_card(active.as_ref(), enabled, can_write, window, cx))
        .child(self.host_grid(active.as_ref(), enabled, cx))
        .child(self.relays_section(active.as_ref(), paired_count, can_write, window, cx))
        .child(self.devices_section(active.as_ref(), devices.as_ref(), enabled, can_write, cx))
        .child(self.tty_card(cx))
        .children(self.actions_card(is_remote, enabled, can_write, cx))
        .children(feedback_el)
    }
}

impl RemotePage {
    fn access_card(
        &self,
        active: Option<&HostView>,
        enabled: bool,
        can_write: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (access_signal, access_label) = match active.map(|h| &h.state) {
            Some(LinkState::Online) => (Signal::Ready, "On"),
            Some(LinkState::Connecting) => (Signal::Pulse, "Connecting…"),
            Some(LinkState::Reconnecting) => (Signal::Wait, "Reconnecting…"),
            Some(LinkState::Down) => (Signal::Fail, "Down"),
            Some(LinkState::Refused(Access::Revoked)) => (Signal::Fail, "Revoked"),
            Some(LinkState::Refused(Access::Off)) => (Signal::Neutral, "Off"),
            Some(LinkState::Refused(Access::Unknown)) => (Signal::Fail, "Not paired"),
            Some(LinkState::Incompatible { .. }) => (Signal::Fail, "Version mismatch"),
            None if enabled => (Signal::Ready, "On"),
            None => (Signal::Neutral, "Off"),
        };
        let remote_switch = ui::page::toggle_when(
            "settings.remote.toggle",
            enabled,
            can_write,
            "Remote access",
            window,
            cx,
            move |this, window, cx| {
                if !this.can_write(cx) {
                    return;
                }
                if enabled {
                    this.open_danger(DangerAction::TurnOff, window, cx);
                } else if this.scope.id().is_local() {
                    this.set_enabled_local(true, cx);
                }
            },
        );
        let mut rows: Vec<AnyElement> = vec![
            item(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Remote access on {}", self.host_name)),
                    )
                    .child(
                        ui::signal_pill("settings.remote.status", access_signal, access_label, cx)
                            .test_support()
                            .aria_label(access_label),
                    ),
                Some(
                    if cfg!(target_os = "linux") {
                        "Windowless host process under `systemd --user`."
                    } else {
                        "Paired devices connect while Detached runs here."
                    }
                    .into(),
                ),
                cx,
            )
            .child(remote_switch)
            .into_any_element(),
        ];
        if self.scope.id().is_local()
            && let Some(login_enabled) = self.start_at_login
        {
            let login_switch = ui::page::toggle_when(
                "settings.remote.startAtLogin",
                login_enabled,
                !self.busy,
                "Start at login",
                window,
                cx,
                |this, _, cx| this.toggle_start_at_login(cx),
            );
            rows.push(
                item(
                    "Start at login",
                    Some(
                        if cfg!(target_os = "macos") {
                            "Launch a windowless host at your next Mac login. To start it now, quit Detached and run detached-cli host start."
                        } else {
                            "Also enables linger (`loginctl enable-linger`) so Detached runs after reboot without a graphical login."
                        }
                        .into(),
                    ),
                    cx,
                )
                .child(login_switch)
                .into_any_element(),
            );
        }
        card(None, None, rows, cx).into_any_element()
    }

    fn tty_card(&self, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let tty_head = ui::pressable("settings.remote.tty")
            .test_support()
            .role(Role::Button)
            .aria_expanded(self.tty_open)
            .aria_label("Recovery on host TTY")
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .min_h(ui::theme::settings::ROW_MIN_H)
            .px(space::LG)
            .py(space::SM)
            .on_hint_click(cx.listener(|this, _, _, cx| {
                this.tty_open = !this.tty_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::tree::chevron(self.tty_open))
                    .child(section_label("Recovery on host TTY", cx)),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("Works without any paired device"),
            );
        ui::card(div(), cx)
            .flex()
            .flex_col()
            .child(tty_head)
            .when(self.tty_open, |d| {
                d.child(
                    div().px(space::LG).pb(space::MD).child(
                        ui::card_inset(div(), cx)
                            .id("settings.remote.tty.commands")
                            .test_support()
                            .aria_label("detached-cli devices · detached-cli pair · detached-cli revoke <device> · detached-cli remote on")
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .flex_wrap()
                            .gap(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child("detached-cli devices")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli pair")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli revoke <device>")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli remote on"),
                    ),
                )
            })
            .into_any_element()
    }
}

fn header_action(
    active: Option<&HostView>,
    enabled: bool,
    cx: &Context<RemotePage>,
) -> Option<AnyElement> {
    if let Some(host) = active {
        let meta = host.chip_meta();
        let chip_text = format!("{} · {meta}", host.name);
        Some(
            ui::signal_pill(
                "settings.remote.scopeChip",
                host.signal(),
                chip_text.clone(),
                cx,
            )
            .test_support()
            .aria_label(chip_text)
            .into_any_element(),
        )
    } else {
        Some(
            primary(
                "settings.remote.setup",
                if enabled {
                    "Review remote setup…"
                } else {
                    "Set up remote…"
                },
                true,
                cx,
                |_, w, cx| {
                    remote::open_setup(w, cx);
                },
            )
            .into_any_element(),
        )
    }
}
