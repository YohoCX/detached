use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, px,
};
use kernel::calls::HostUpdateTarget;
use kernel::update::HostAction;

use super::remote::fingerprint_for;
use super::remote::pair::{default_device_name, sheet_header};
use super::{RemotePage, shell};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::{self, Signal, space, text, theme};

const DANGER_ID: &str = "remote.danger";
const DANGER_WIDTH: gpui_kit::Pixels = px(440.);

#[derive(Clone)]
pub(super) enum DangerAction {
    TurnOff,
    Revoke {
        endpoint: String,
        name: String,
        is_self: bool,
    },
    Host {
        target: HostUpdateTarget,
        action: HostAction,
    },
}

pub(super) fn open_danger_sheet(
    action: DangerAction,
    host_name: String,
    is_remote: bool,
    page: WeakEntity<RemotePage>,
    window: &mut Window,
    cx: &mut App,
) {
    let this_dev = default_device_name();
    let (signal, title, lead, detail, confirm_label, is_destructive): (
        Signal,
        String,
        String,
        String,
        &'static str,
        bool,
    ) = match &action {
        DangerAction::TurnOff => (
            Signal::Fail,
            format!("Turn remote off on {host_name}?"),
            if is_remote {
                format!(
                    "This stops remote connections immediately and cuts {this_dev} off right now."
                )
            } else {
                "This stops remote listeners immediately and disconnects all paired devices.".into()
            },
            "You will need the home window or host TTY (detached-cli remote on) to turn remote back on.".into(),
            "Turn remote off",
            true,
        ),
        DangerAction::Revoke {
            endpoint,
            name,
            is_self,
        } => {
            let fp = fingerprint_for(endpoint).join(" · ");
            if *is_self {
                (
                    Signal::Fail,
                    format!("Revoke {name} (this device)?"),
                    format!(
                        "Revoking this device cuts {name} off immediately and drops this workspace to the revoked state."
                    ),
                    format!(
                        "Key ({fp}) will be rejected. You will need a new invitation from another paired device or detached-cli pair on {host_name} to reconnect."
                    ),
                    "Revoke this device",
                    true,
                )
            } else {
                (
                    Signal::Wait,
                    format!("Revoke {name}?"),
                    format!(
                        "Closes active links from {name} immediately and removes its key ({fp}) from {host_name} and its relay allowlists."
                    ),
                    "Broadcasts revocation to every paired device. Recovery on the host TTY (detached-cli) always remains available.".into(),
                    "Revoke device",
                    true,
                )
            }
        }
        DangerAction::Host {
            action: HostAction::Install { version },
            ..
        } => (
            Signal::Wait,
            format!("Update {host_name} to Detached {version}?"),
            if is_remote {
                format!(
                    "Installing {version} restarts detached.service and cuts {this_dev} off until systemd brings {host_name} back."
                )
            } else {
                format!("Installing {version} closes this window and restarts detached.service.")
            },
            "Active turns and host terminal sessions end. This device will reconnect automatically once the host returns.".into(),
            "Update & restart host",
            false,
        ),
        DangerAction::Host {
            action: HostAction::Restart,
            ..
        } => (
            Signal::Wait,
            format!("Restart {host_name}?"),
            if is_remote {
                format!(
                    "Restarting detached.service cuts {this_dev} off until systemd starts {host_name} again."
                )
            } else {
                "Restarting detached.service closes this window and ends active turns and host terminal sessions.".into()
            },
            "Unfinished turns stop and open host terminal tabs close on process restart.".into(),
            "Restart host",
            false,
        ),
    };

    let header_title = title.clone();
    let footer_action = action.clone();
    let footer_page = page.clone();
    let layer = Layer::new(DANGER_ID, title, Kind::sheet(DANGER_WIDTH), move |_, cx| {
        let t = theme(cx);
        div()
            .id("remote.danger.sheet")
            .test_support()
            .p(space::XL)
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .id("remote.danger.lead")
                            .test_support()
                            .aria_label(lead.clone())
                            .text_size(text::body())
                            .text_color(t.fg)
                            .child(lead.clone()),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(detail.clone()),
                    ),
            )
            .into_any_element()
    })
    .footer(move |_, cx| {
        let action = footer_action.clone();
        let page = footer_page.clone();
        let confirm = if is_destructive {
            ui::danger_button("remote.danger.confirm", confirm_label, cx)
        } else {
            ui::primary_button("remote.danger.confirm", confirm_label, cx)
        };
        div()
            .px(space::XL)
            .py(space::LG)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                ui::quiet_button("remote.danger.cancel", "Cancel", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .child(
                confirm
                    .test_support()
                    .role(Role::Button)
                    .aria_label(confirm_label)
                    .on_hint_click(move |_, w, cx| {
                        shell::close_overlay(w, cx);
                        _ = page.update(cx, |p, cx| p.run_danger(action.clone(), cx));
                    }),
            )
            .into_any_element()
    })
    .primary(move |w, cx| {
        shell::close_overlay(w, cx);
        _ = page.update(cx, |p, cx| p.run_danger(action.clone(), cx));
    })
    .header(move |_, cx| sheet_header(Some(signal), header_title.clone(), String::new(), None, cx));
    crate::window::show_overlay(layer, window, cx);
}
