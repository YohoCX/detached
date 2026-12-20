use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::remote::devices::Knock;

use super::super::super::fingerprint_for;
use super::super::super::pair::{
    QrMatrix, error_line, fingerprint_pills, invite_qr_card, section_label, short_id,
    truncate_middle,
};
use super::super::SetupSheet;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl SetupSheet {
    pub(super) fn invite_ready(
        &self,
        encoded: &str,
        qr: Option<&QrMatrix>,
        host_id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let fp = fingerprint_for(host_id).join(" · ");
        div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                div()
                    .flex()
                    .gap(space::LG)
                    .items_stretch()
                    .child(self.invite_code_card(encoded, cx))
                    .child(invite_qr_card("remote.setup.qr", qr, cx)),
            )
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .text_size(text::body())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                    .child("Waiting for a device"),
                            )
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(fp),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Paste the code on your laptop or scan the QR on your phone. Confirm its name and four-word key when it knocks."),
                    ),
            )
            .into_any_element()
    }

    fn invite_code_card(&self, encoded: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let encoded_copy = encoded.to_owned();
        let copy_label = if self.invite_copied {
            "Copied"
        } else {
            "Copy code"
        };
        ui::card(div(), cx)
            .flex_1()
            .min_w_0()
            .p(space::LG)
            .flex()
            .flex_col()
            .justify_between()
            .gap(space::MD)
            .child(section_label("Text code (for Mac / Linux)", cx))
            .child(
                ui::card_inset(div(), cx)
                    .id("remote.setup.inviteCode")
                    .test_support()
                    .aria_label(encoded.to_owned())
                    .p(space::MD)
                    .overflow_hidden()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.fg)
                    .child(truncate_middle(encoded, 56)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::primary_button("remote.setup.copyCode", copy_label, cx)
                            .justify_center()
                            .min_w(ui::theme::remote::copy_code_min())
                            .test_support()
                            .role(Role::Button)
                            .aria_label(copy_label)
                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text(encoded_copy.clone(), false, cx);
                            })),
                    )
                    .child(
                        ui::quiet_button("remote.setup.regenerate", "Regenerate", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Regenerate")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.issue_invite(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn invite_knocking(
        &self,
        knock: &Knock,
        working: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let fp = fingerprint_for(&knock.endpoint);
        let fp_label = fp.join(" · ");
        div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .id("remote.setup.knockName")
                            .test_support()
                            .aria_label(knock.name.clone())
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(knock.name.clone()),
                    )
                    .child(section_label("Device key fingerprint", cx))
                    .child(fingerprint_pills(
                        "remote.setup.knockFingerprint",
                        &fp,
                        &fp_label,
                        cx,
                    ))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "iroh endpoint ed25519 · {}",
                                short_id(&knock.endpoint)
                            )),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(format!(
                        "Full equal access: approving grants chats, git, files, Settings, pairing and revoking, and {} terminal tabs.",
                        self.host_name
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(space::SM)
                    .child(
                        ui::disabled(
                            ui::quiet_button("remote.setup.deny", "Deny", cx)
                                .role(Role::Button)
                                .aria_label("Deny")
                                .when(working, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.decide_knock(false, cx);
                                })),
                            working,
                        )
                        .test_support(),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.approve", "Approve device", cx)
                                .role(Role::Button)
                                .aria_label("Approve device")
                                .when(working, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.decide_knock(true, cx);
                                })),
                            working,
                        )
                        .test_support(),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn invite_expired(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        ui::card(div(), cx)
            .p(space::LG)
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .text_size(text::body())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child("Invitation expired"),
            )
            .child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("Generate a fresh one-time invitation or skip for now."),
            )
            .child(
                div().flex().child(
                    ui::primary_button("remote.setup.regenerate", "Generate new invitation", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Generate new invitation")
                        .on_hint_click(cx.listener(|this, _, _, cx| this.issue_invite(cx))),
                ),
            )
            .into_any_element()
    }

    pub(super) fn invite_error(&self, err: &str, cx: &mut Context<Self>) -> AnyElement {
        ui::card(div(), cx)
            .p(space::LG)
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(error_line("remote.setup.error", err.to_owned(), cx))
            .child(
                div().flex().child(
                    ui::button("remote.setup.regenerate", "Try again", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Try again")
                        .on_hint_click(cx.listener(|this, _, _, cx| this.issue_invite(cx))),
                ),
            )
            .into_any_element()
    }
}
