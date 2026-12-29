//! The menu on the left: the pages, the missions, what needs a look at its foot.

pub(super) mod customize;
mod order;
mod places;

use detached_core::update::Install;
use gpui_kit::{App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div};
use kernel::update::{State as UpdateState, Update};
use kit::basis::{Icon, On, column, row};
use kit::controls::{button, dot, icon_button, popover};
use kit::frame::{Rail, rail};
use kit::patterns::{ListRow, list_row};
use kit::tokens::space;

use super::missions;
use super::{Shell, ground};
use crate::util::LOCAL_NAME;
use crate::{actions, settings};

impl Shell {
    pub(super) fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rail {
        let missions = missions::list(self, window, cx);
        rail()
            .top(self.places(window, cx))
            .child(missions)
            .foot(self.foot(cx))
    }

    fn foot(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host = crate::remote::active_host(cx);
        let name = host.as_ref().map_or(LOCAL_NAME, |host| &host.name);
        let machine = action_row("menu.machine", name.to_owned(), Icon::Machine, |w, cx| {
            actions::dispatch(w, cx, "workspace.switch")
        });
        let machine = match &host {
            Some(host) => {
                let link = host.link_line();
                machine.trailing(dot(host.tone(), link.clone())).tip(link)
            }
            None => machine,
        };
        let ground = icon_button("menu.ground", Icon::Picture, "Background");
        let ground = popover(ground, |_, cx| ground::picker(cx)).bare();
        let ground = marked(ground, "menu.ground");
        let settings = icon_button("rail.settings", Icon::Gear, "Settings")
            .on_click(|_, w, cx| actions::dispatch(w, cx, "app.settings"));
        column()
            .gap(space::XS)
            .pt(space::SM)
            .child(self.jobs.clone())
            .children(update(cx))
            .children(self.limits(cx))
            .child(
                row()
                    .gap(space::XS)
                    .child(div().flex_1().min_w_0().child(machine))
                    .children(self.beside_machine.iter().cloned())
                    .child(ground)
                    .child(marked(settings, "rail.settings")),
            )
    }
}

/// A row on the ground which `act` answers.
pub(super) fn action_row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    icon: Icon,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> ListRow {
    let row = list_row(id.into(), name).leading(icon).on(On::Ground);
    row.on_click(move |_, w, cx| act(w, cx))
}

/// `control` with a place for the tour to point at.
pub(super) fn marked(control: impl IntoElement, anchor: &'static str) -> impl IntoElement {
    div()
        .relative()
        .flex_none()
        .child(control)
        .child(kit::basis::anchor(anchor))
}

/// An offered release, with the download's percent; a click opens the Updates page.
fn update(cx: &App) -> Option<impl IntoElement + use<>> {
    if !kernel::workspace::in_front(cx) || kernel::update::serving_host(cx) {
        return None;
    }
    let update = Update::global(cx).read(cx);
    let packaged = update.install.as_ref().is_some_and(Install::packaged);
    let (label, ready) = match &update.installed {
        Some(version) if packaged => (format!("Version {version} is installed"), true),
        _ => {
            let version = update.release.as_ref()?.version.to_string();
            let manual = !update.can_update_in_place();
            let ready = !manual && update.state == UpdateState::Ready;
            (update_label(manual, &update.state, &version), ready)
        }
    };
    let line = action_row("update", label, Icon::Refresh, |_, cx| {
        settings::open(cx, "updates");
    });
    let restart =
        button("update.restart", "Restart").on_click(|_, w, cx| settings::restart_asking(w, cx));
    Some(match ready {
        true => line.action(restart),
        false => line,
    })
}

fn update_label(packaged: bool, state: &UpdateState, version: &str) -> String {
    if packaged {
        return format!("Version {version} is out");
    }
    match state {
        UpdateState::Ready => format!("Version {version} is ready"),
        UpdateState::Downloading { .. } => match state.percent() {
            Some(percent) => format!("Updating {percent}%"),
            None => format!("Updating {version}…"),
        },
        UpdateState::Verifying => format!("Verifying {version}…"),
        UpdateState::Installing => format!("Installing {version}…"),
        UpdateState::Failed(_) => format!("Update to {version} failed"),
        UpdateState::Idle
        | UpdateState::Checking
        | UpdateState::UpToDate
        | UpdateState::Offered => format!("Update to {version}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_label_covers_every_state() {
        let loading = |received, total| UpdateState::Downloading { received, total };
        for (deb, state, want) in [
            (true, UpdateState::Offered, "Version 9.9.9 is out"),
            (
                true,
                UpdateState::Failed("x".into()),
                "Version 9.9.9 is out",
            ),
            (false, UpdateState::Idle, "Update to 9.9.9"),
            (false, UpdateState::Checking, "Update to 9.9.9"),
            (false, UpdateState::UpToDate, "Update to 9.9.9"),
            (false, UpdateState::Offered, "Update to 9.9.9"),
            (false, loading(50, Some(200)), "Updating 25%"),
            (false, loading(50, None), "Updating 9.9.9…"),
            (false, UpdateState::Verifying, "Verifying 9.9.9…"),
            (false, UpdateState::Ready, "Version 9.9.9 is ready"),
            (false, UpdateState::Installing, "Installing 9.9.9…"),
            (
                false,
                UpdateState::Failed("bad zip".into()),
                "Update to 9.9.9 failed",
            ),
        ] {
            assert_eq!(update_label(deb, &state, "9.9.9"), want);
        }
    }
}
