use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::update::{self, HostAction};

use super::super::RemotePage;
use super::super::danger::DangerAction;
use super::super::remote::pair::this_device_label;
use ui::page::{button, card, item};
use ui::{self, Signal, space};

impl RemotePage {
    pub(super) fn actions_card(
        &self,
        is_remote: bool,
        enabled: bool,
        can_write: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let host_service = is_remote || update::serving_host(cx);
        let mut action_rows: Vec<AnyElement> = Vec::new();
        if host_service {
            action_rows.push(self.update_host_row(can_write, cx));
            action_rows.push(self.restart_host_row(is_remote, can_write, cx));
        }
        if enabled {
            action_rows.push(self.turn_off_row(is_remote, can_write, cx));
        }
        (!action_rows.is_empty()).then(|| {
            div()
                .id("settings.remote.actions")
                .test_support()
                .child(card(Some("Host actions"), None, action_rows, cx))
                .into_any_element()
        })
    }

    fn update_host_row(&self, can_write: bool, cx: &Context<Self>) -> AnyElement {
        let status = self.update_status.as_ref().map(|(_, s)| s);
        let offer = status
            .and_then(|s| s.offer.as_ref().ok()?.as_ref())
            .cloned();
        let update_detail = match (status, self.update_busy) {
            (_, true) => "Checking signed release feed…".into(),
            (Some(s), false) => match &s.offer {
                Ok(Some(v)) => format!(
                    "Installs Detached {v} on {} and restarts detached.service under systemd.",
                    self.host_name
                ),
                Ok(None) => format!("{} is up to date (v{}).", self.host_name, s.version),
                Err(e) => e.clone(),
            },
            (None, false) => format!(
                "Installs updates on {} and restarts detached.service under systemd.",
                self.host_name
            ),
        };
        let update_target = self.update_status.as_ref().map(|(t, _)| t.clone());
        let mut update_row = item(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Update host"))
                .when_some(offer.clone(), |d, v| {
                    d.child(ui::signal_pill(
                        "settings.remote.update.pill",
                        Signal::Ready,
                        format!("{v} available"),
                        cx,
                    ))
                }),
            Some(update_detail.clone().into()),
            cx,
        )
        .id("settings.remote.updateStatus")
        .test_support()
        .aria_description(update_detail);
        if let (Some(target), Some(version)) = (update_target, offer) {
            update_row = update_row.child(button(
                "settings.remote.update",
                "Update host…",
                can_write && !self.update_busy,
                cx,
                move |this, w, cx| {
                    this.open_danger(
                        DangerAction::Host {
                            target: target.clone(),
                            action: HostAction::Install {
                                version: version.clone(),
                            },
                        },
                        w,
                        cx,
                    );
                },
            ));
        }
        update_row
            .child(button(
                "settings.remote.checkUpdate",
                "Check",
                can_write && !self.update_busy,
                cx,
                |this, _, cx| this.check_update(cx),
            ))
            .into_any_element()
    }

    fn restart_host_row(&self, is_remote: bool, can_write: bool, cx: &Context<Self>) -> AnyElement {
        let update_target = self.update_status.as_ref().map(|(t, _)| t.clone());
        let restart_detail = if is_remote {
            format!(
                "Restarts `detached.service` on {}. Cuts {} off until systemd brings it back.",
                self.host_name,
                this_device_label()
            )
        } else {
            "Restarts `detached.service` and closes active turns and host terminal tabs.".into()
        };
        item(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Restart host"),
            Some(restart_detail.into()),
            cx,
        )
        .child(button(
            "settings.remote.restart",
            "Restart host…",
            can_write && update_target.is_some(),
            cx,
            move |this, w, cx| {
                if let Some(target) = &update_target {
                    this.open_danger(
                        DangerAction::Host {
                            target: target.clone(),
                            action: HostAction::Restart,
                        },
                        w,
                        cx,
                    );
                }
            },
        ))
        .into_any_element()
    }

    fn turn_off_row(&self, is_remote: bool, can_write: bool, cx: &Context<Self>) -> AnyElement {
        let off_detail = if is_remote {
            format!(
                "Stops remote listeners on {}. Cuts {} off until re-enabled at home.",
                self.host_name,
                this_device_label()
            )
        } else {
            "Stops remote listeners on this host and disconnects paired devices.".into()
        };
        item(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Turn remote off"),
            Some(off_detail.into()),
            cx,
        )
        .child(ui::page::danger_when(
            "settings.remote.off",
            "Turn remote off…",
            can_write,
            cx,
            |this, w, cx| {
                if this.can_write(cx) {
                    this.open_danger(DangerAction::TurnOff, w, cx);
                }
            },
        ))
        .into_any_element()
    }
}
