use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::remote::devices;

use super::super::super::fingerprint_for;
use super::super::super::pair::{error_line, esc_hint, section_label, sheet_footer};
use super::super::SetupSheet;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, space, text, theme};

impl SetupSheet {
    pub(super) fn render_enable(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let enabled = devices::snapshot(cx).is_some_and(|state| state.enabled);
        let enable_label = if enabled {
            "Continue"
        } else {
            "Enable remote access"
        };
        let fp = self
            .host_id
            .as_deref()
            .map(|id| fingerprint_for(id).join(" · "))
            .unwrap_or_else(|| "generating key…".into());
        let body = div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                div()
                    .text_size(text::body())
                    .text_color(t.fg)
                    .child("Enable remote access applies immediately. Closing before that leaves the current access setting in place. Closing during a later step leaves remote access on. Devices can connect after pairing."),
            )
            .when(cfg!(target_os = "macos"), |body| {
                body.child(
                    "To run a windowless host at login, turn on Start at login in Settings › Remote.",
                )
            })
            .when(!cfg!(target_os = "macos"), |body| {
                body.child(self.enable_login_card(window, cx))
            })
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::XXS)
                            .child(section_label("This host", cx))
                            .child(
                                div()
                                    .text_size(text::small())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(self.host_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("remote.setup.fingerprint")
                            .test_support()
                            .aria_label(fp.clone())
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(fp),
                    ),
            )
            .when_some(self.error.clone(), |d, err| {
                d.child(error_line("remote.setup.error", err, cx))
            })
            .into_any_element();
        let footer = sheet_footer(
            esc_hint("cancel", cx),
            ui::disabled(
                ui::primary_button("remote.setup.next", enable_label, cx)
                    .role(Role::Button)
                    .aria_label(enable_label)
                    .when(self.busy, |b| b.opacity(0.5))
                    .on_hint_click(cx.listener(|this, _, _, cx| this.finish_enable(cx))),
                self.busy,
            )
            .test_support(),
        );
        (body, footer)
    }

    fn enable_login_card(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let toggle = ui::page::toggle(
            "remote.setup.startAtLogin",
            self.start_at_login,
            "Start at login",
            window,
            cx,
        )
        .on_hint_click(cx.listener(|this, _, _, cx| {
            this.start_at_login = !this.start_at_login;
            this.login_changed = true;
            cx.notify();
        }));
        ui::card(div(), cx)
            .p(space::LG)
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XXS)
                    .child(
                        div()
                            .text_size(text::body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child("Keep running without a window"),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("Detached runs as a background service under systemd --user so your other devices stay connected when you close this window."),
                    ),
            )
            .child(
                ui::card_inset(div(), cx)
                    .px(space::MD)
                    .py(space::MD)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(space::XXS)
                            .child(
                                div()
                                    .text_size(text::small())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Start at login"),
                            )
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child("Enables detached.service and loginctl enable-linger so the host runs after reboot without a graphical login."),
                            ),
                    )
                    .child(toggle.flex_none()),
            )
            .into_any_element()
    }
}
