//! The menu on the left: the workspace, the pages, the missions, what needs a look at its foot.

use detached_core::adapters::QUOTA_PROVIDERS;
use detached_core::plugins::State as PluginState;
use detached_core::update::Install;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::update::{State as UpdateState, Update};
use kernel::workspace::Workspace;
use kit::basis::{Icon, On, column, row, tiny};
use kit::controls::{button, icon_button, popover};
use kit::frame::{Rail, rail};
use kit::patterns::{ListRow, agent, list_row};
use kit::tokens::{height, space};

use super::missions;
use super::{Shell, ground};
use crate::pages::{self, Badge, PageSpec};
use crate::repos::LOCAL_NAME;
use crate::{actions, settings, util};
use ui::key_hints::{HintClick, over};

const MORE: &str = "menu.more";
/// The part of a limit past which the menu shows it, in percent.
const LIMIT_SHOWN: f64 = 70.;

impl Shell {
    pub(super) fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rail {
        let missions = missions::groups(self, window, cx);
        rail()
            .corner(hide_button())
            .top(top(cx))
            .top(self.places(window, cx))
            .child(missions)
            .foot(self.foot(window, cx))
    }

    fn places(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let open = pages::current(window, cx);
        let more = pages::more(cx);
        let unfolded = kernel::ui_state::get(MORE, cx).unwrap_or(false)
            || more.iter().any(|page| page.id == open.id);
        let place = |page: PageSpec| place(page, &open, cx);
        let shown = pages::menu(cx).into_iter().map(place);
        let rest = unfolded.then(|| more.iter().cloned().map(place));
        let tabs = unfolded.then(|| self.plugin_rows(cx));
        let word = if unfolded { "Less" } else { "More" };
        let hidden_news = !unfolded
            && more
                .iter()
                .any(|page| page.badge.is_some_and(|badge| badge(cx).is_some()));
        let fold = list_row("menu.more", word)
            .leading(Icon::More)
            .on(On::Ground);
        let fold = match hidden_news {
            true => fold.trailing(kit::controls::dot(
                kit::Tone::Bad,
                "There is news behind it",
            )),
            false => fold,
        };
        let fold = pressed(word, fold, move |_, cx| {
            kernel::ui_state::set(MORE, !unfolded, cx);
            cx.refresh_windows();
        });
        column()
            .gap_0()
            .children(shown)
            .children(rest.into_iter().flatten())
            .children(tabs.into_iter().flatten())
            .when(!more.is_empty(), |d| d.child(fold))
    }

    /// The tabs plugins add, after the pages behind More.
    fn plugin_rows(&self, cx: &App) -> Vec<AnyElement> {
        let plugins = self.plugins.1.read(cx).value.as_deref().unwrap_or_default();
        (plugins.iter())
            .filter(|p| p.state == PluginState::On && !p.shadowed)
            .flat_map(|p| p.manifest.tabs.iter().map(move |tab| (&p.manifest.id, tab)))
            .map(|(plugin, tab)| {
                let id = format!("plugin.{plugin}.{}", tab.id);
                let row = list_row(SharedString::from(format!("page.{id}")), tab.title.clone())
                    .on(On::Ground)
                    .leading(Icon::Plugin);
                pressed(&tab.title, row, move |w, cx| actions::dispatch(w, cx, &id))
                    .into_any_element()
            })
            .collect()
    }

    fn foot(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host = crate::remote::active_host(cx);
        let machine = host.map_or(LOCAL_NAME.to_string(), |host| host.name);
        let machine = action_row("menu.machine", machine, Icon::Machine, |w, cx| {
            actions::dispatch(w, cx, "workspace.switch")
        });
        let ground = icon_button("menu.ground", Icon::Picture, "Background");
        let ground = popover(ground, |_, cx| ground::picker(cx)).bare();
        let settings = hinted(
            "Settings",
            icon_button("rail.settings", Icon::Gear, "Settings"),
            |w, cx| actions::dispatch(w, cx, "app.settings"),
        );
        column()
            .gap(space::XS)
            .pt(space::SM)
            .child(self.status.clone())
            .children(update(cx))
            .children(self.limits(cx))
            .child(
                row()
                    .gap(space::XS)
                    .child(div().flex_1().min_w_0().child(machine))
                    .child(ground)
                    .child(settings.child(ui::anchor("rail.settings"))),
            )
    }

    fn limits(&self, cx: &App) -> Vec<impl IntoElement + use<>> {
        let Some(limits) = self.quota.read(cx).value.as_ref() else {
            return vec![];
        };
        let scope = Workspace::get(cx).scope().id().clone();
        QUOTA_PROVIDERS
            .into_iter()
            .filter(|p| kernel::session::limits::supported(p, &scope, cx))
            .filter_map(|provider| {
                let windows = limits.current(provider.id);
                let near = windows.iter().any(|limit| {
                    limit.used >= LIMIT_SHOWN
                        && limit.resets.is_none_or(|at| at as i64 / 1000 > util::now())
                });
                let row = near.then(|| util::quota_summary(provider, windows, cx))??;
                Some(
                    row.role(Role::Button)
                        .cursor_pointer()
                        .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.usage")),
                )
            })
            .collect()
    }
}

/// `control` with a key label of its own over it.
pub(super) fn hinted(
    name: &str,
    control: kit::controls::Button,
    act: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> gpui_kit::Div {
    let click = act.clone();
    div()
        .relative()
        .flex_none()
        .child(control.on_click(move |_, w, cx| click(w, cx)))
        .child(over(name, move |_, w, cx| act(w, cx)))
}

/// A row on the ground which `act` answers, by a click or its key label.
pub(super) fn action_row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    icon: Icon,
    act: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> gpui_kit::Div {
    let (id, name) = (id.into(), name.into());
    let row = list_row(id, name.clone()).leading(icon).on(On::Ground);
    pressed(name, row, act)
}

pub(super) fn pressed(
    name: impl Into<String>,
    row: ListRow,
    act: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> gpui_kit::Div {
    let click = act.clone();
    div()
        .relative()
        .w_full()
        .child(row.on_click(move |_, w, cx| click(w, cx)))
        .child(over(name, move |_, w, cx| act(w, cx)))
}

pub(super) fn menu_button() -> impl IntoElement {
    hinted(
        "Show the menu",
        icon_button("menu.show", Icon::PanelLeft, "Show the menu"),
        |w, cx| actions::dispatch(w, cx, "panel.sessions"),
    )
}

fn hide_button() -> impl IntoElement {
    hinted(
        "Hide the menu",
        icon_button("menu.hide", Icon::PanelLeft, "Hide the menu"),
        |w, cx| actions::dispatch(w, cx, "panel.sessions"),
    )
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
        .child(over("Workspaces", move |_, w, cx| places(w, cx)))
        .child(ui::anchor("workspaces"));
    let new = icon_button("menu.new", Icon::Edit, "New mission").plain();
    row()
        .flex_none()
        .h(height::code_head())
        .mb(space::ICON)
        .pl(space::SM)
        .gap(space::XS)
        .child(logo)
        .child(workspace)
        .child(div().flex_1())
        .child(hinted(
            "Search",
            icon_button("menu.search", Icon::Search, "Search"),
            |w, cx| actions::dispatch(w, cx, "search.everywhere"),
        ))
        .child(
            hinted("New mission", new, |w, cx| {
                actions::dispatch(w, cx, "mission.new")
            })
            .child(ui::anchor("title.newMission")),
        )
}

fn place(page: PageSpec, open: &pages::Page, cx: &App) -> AnyElement {
    let badge = page.badge.and_then(|badge| badge(cx));
    let row = list_row(
        SharedString::from(format!("page.{}", page.id)),
        page.title.clone(),
    )
    .on(On::Ground)
    .leading(page.icon)
    .picked(page.id == open.id);
    let row = match badge {
        Some(Badge::Count(n)) => row.aside(n.to_string()),
        Some(Badge::Dot) => row.trailing(kit::controls::dot(kit::Tone::Bad, "Something is wrong")),
        None => row,
    };
    let id = page.id.clone();
    pressed(page.title.to_string(), row, move |w, cx| {
        pages::open(&id, w, cx)
    })
    .into_any_element()
}

/// An offered release, with the download's percent; a click opens the Updates page.
fn update(cx: &App) -> Option<impl IntoElement + use<>> {
    let update = Update::global(cx).read(cx);
    let version = &update.release.as_ref()?.version;
    let percent = match (&update.install, &update.state) {
        (Some(Install::Deb), _) | (_, UpdateState::Ready) => None,
        (_, state) => state.percent(),
    };
    let label = match (&update.install, &update.state) {
        (Some(Install::Deb), _) => format!("Version {version} is out"),
        (_, UpdateState::Ready) => format!("Version {version} is ready"),
        _ => percent.map_or_else(
            || format!("Update to {version}"),
            |p| format!("Updating {p}%"),
        ),
    };
    let busy = matches!(
        update.state,
        UpdateState::Downloading { .. } | UpdateState::Verifying | UpdateState::Installing
    );
    let name = label.clone();
    Some(
        div()
            .id("update.line")
            .test_support()
            .relative()
            .child(
                button("update", label)
                    .busy(busy)
                    .on_click(|_, _, cx| settings::open(cx, "updates")),
            )
            .child(over(name, |_, _, cx| settings::open(cx, "updates"))),
    )
}
