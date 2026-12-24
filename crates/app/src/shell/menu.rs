//! The menu on the left: the workspace, the pages, the missions, what needs a look at its foot.

pub(super) mod customize;
mod order;
mod places;

use detached_core::update::Install;
use gpui_kit::{App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div};
use kernel::remote::LinkState;
use kernel::update::{State as UpdateState, Update};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, On, column, row, tiny};
use kit::controls::{button, dot, icon_button, popover};
use kit::frame::{Rail, rail};
use kit::patterns::{ListRow, agent, list_row};
use kit::tokens::{height, space};

use super::missions;
use super::{Shell, ground};
use crate::repos::LOCAL_NAME;
use crate::{actions, settings, util};

impl Shell {
    pub(super) fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rail {
        let missions = missions::list(self, window, cx);
        rail()
            .corner(hide_button())
            .top(top(cx))
            .top(self.places(window, cx))
            .child(missions)
            .foot(self.foot(window, cx))
    }

    fn foot(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host = crate::remote::active_host(cx);
        let name = host.as_ref().map_or(LOCAL_NAME, |host| &host.name);
        let machine = action_row("menu.machine", name.to_owned(), Icon::Machine, |w, cx| {
            actions::dispatch(w, cx, "workspace.switch")
        });
        let machine = match &host {
            Some(host) => {
                let link = host.link_line(util::now());
                machine
                    .trailing(dot(tone(&host.state), link.clone()))
                    .tip(link)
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
            .children(self.limits(window, cx))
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

pub(super) fn menu_button() -> impl IntoElement {
    icon_button("menu.show", Icon::PanelLeft, "Show the menu")
        .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.sessions"))
}

fn hide_button() -> impl IntoElement {
    icon_button("menu.hide", Icon::PanelLeft, "Hide the menu")
        .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.sessions"))
}

fn top(cx: &App) -> impl IntoElement + use<> {
    let name = Workspace::get(cx).name(cx).unwrap_or("Workspaces");
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let c = kit::colors(cx);
    let logo = row()
        .flex_none()
        .justify_center()
        .size(space::LG + space::XS)
        .rounded(space::ICON)
        .bg(c.pri)
        .text_color(c.onpri)
        .child(tiny(letter).strong());
    let places = |w: &mut Window, cx: &mut App| actions::dispatch(w, cx, "workspace.switch");
    let workspace = div()
        .relative()
        .min_w_0()
        .child(agent("workspaces", name, "").on_click(move |_, w, cx| places(w, cx)))
        .child(kit::basis::anchor("workspaces"));
    let search = icon_button("menu.search", Icon::Search, "Search")
        .on_click(|_, w, cx| actions::dispatch(w, cx, "search.everywhere"));
    let new = icon_button("menu.new", Icon::Edit, "New mission")
        .plain()
        .on_click(|_, w, cx| actions::dispatch(w, cx, "mission.new"));
    row()
        .flex_none()
        .h(height::code_head())
        .mb(space::ICON)
        .pl(space::SM)
        .gap(space::XS)
        .child(logo)
        .child(workspace)
        .child(div().flex_1())
        .child(marked(search, "menu.search"))
        .child(marked(new, "menu.new"))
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
    let update = Update::global(cx).read(cx);
    let version = &update.release.as_ref()?.version;
    let deb = update.install == Some(Install::Deb);
    let ready = !deb && update.state == UpdateState::Ready;
    let label = match update.state.percent() {
        _ if deb => format!("Version {version} is out"),
        _ if ready => format!("Version {version} is ready"),
        Some(percent) => format!("Updating {percent}%"),
        None => format!("Update to {version}"),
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

fn tone(link: &LinkState) -> Tone {
    match link {
        LinkState::Online => Tone::Good,
        LinkState::Connecting => Tone::Runs,
        LinkState::Reconnecting => Tone::Waits,
        _ => Tone::Bad,
    }
}
