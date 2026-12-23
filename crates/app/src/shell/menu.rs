//! The menu on the left: the workspace, the pages, the missions, what needs a look at its foot.

use detached_core::adapters::QUOTA_PROVIDERS;
use detached_core::plugins::State as PluginState;
use detached_core::update::Install;
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::update::{State as UpdateState, Update};
use kernel::workspace::Workspace;
use kit::basis::{Icon, On, column, row, target, tiny};
use kit::controls::{button, context_menu, icon_button, item, menu, popover};
use kit::frame::{Rail, rail};
use kit::patterns::{ListRow, agent, list_row};
use kit::tokens::{height, space};

use super::missions;
use super::{Shell, ground};
use crate::pages::{self, Badge, PageSpec, Place};
use crate::repos::LOCAL_NAME;
use crate::{actions, settings, util};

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
        let kept = self.plugin_rows(true, cx);
        let tabs = self.plugin_rows(false, cx);
        let any = !more.is_empty() || !tabs.is_empty();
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
        let fold = fold.on_click(move |_, _, cx| {
            kernel::ui_state::set(MORE, !unfolded, cx);
            cx.refresh_windows();
        });
        column()
            .gap_0()
            .children(shown)
            .children(kept)
            .children(rest.into_iter().flatten())
            .children(unfolded.then_some(tabs).into_iter().flatten())
            .when(any, |d| {
                d.child(div().relative().child(fold).child(ui::anchor("menu.more")))
            })
    }

    /// The tabs plugins add: those kept in the menu, or those behind More.
    fn plugin_rows(&self, kept: bool, cx: &App) -> Vec<AnyElement> {
        let plugins = self.plugins.1.read(cx).value.as_deref().unwrap_or_default();
        (plugins.iter())
            .filter(|p| p.state == PluginState::On && !p.shadowed)
            .flat_map(|p| p.manifest.tabs.iter().map(move |tab| (&p.manifest.id, tab)))
            .map(|(plugin, tab)| (format!("plugin.{plugin}.{}", tab.id), tab))
            .filter(|(id, _)| pages::is_kept(id, cx) == kept)
            .map(|(id, tab)| {
                let row = list_row(SharedString::from(format!("page.{id}")), tab.title.clone())
                    .on(On::Ground)
                    .leading(Icon::Plugin);
                let run = id.clone();
                let row = row.on_click(move |_, w, cx| actions::dispatch(w, cx, &run));
                movable(id.into(), row, cx)
            })
            .collect()
    }

    fn foot(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host = crate::remote::active_host(cx);
        let name = host.as_ref().map_or(LOCAL_NAME, |host| &host.name);
        let machine = action_row("menu.machine", name.to_owned(), Icon::Machine, |w, cx| {
            actions::dispatch(w, cx, "workspace.switch")
        });
        let machine = match &host {
            Some(host) => machine
                .aside(host.chip_meta())
                .tip(host.link_line(util::now())),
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
                        .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.usage"))
                        .child(target(None, Some("Limits".into()))),
                )
            })
            .collect()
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
        .child(ui::anchor("workspaces"));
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
        .child(ui::anchor(anchor))
}

/// The row of a page that stands behind More until the person keeps it in the menu.
fn movable(id: SharedString, row: ListRow, cx: &App) -> AnyElement {
    let kept = pages::is_kept(&id, cx);
    let menu_id = SharedString::from(format!("page.menu.{id}"));
    let word = if kept {
        "Move to More"
    } else {
        "Keep in the menu"
    };
    context_menu(menu_id, row, move |_| {
        let id = id.clone();
        menu().item(item("keep", word).on_click(move |_, cx| pages::keep(&id, !kept, cx)))
    })
    .into_any_element()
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
        Some(Badge::State(tone, words)) => row.trailing(kit::controls::dot(tone, words)),
        None => row,
    };
    let id = page.id.clone();
    let row = row.on_click(move |_, w, cx| pages::open(&id, w, cx));
    div()
        .relative()
        .child(match page.place {
            Place::More(_) => movable(page.id.clone(), row, cx),
            _ => row.into_any_element(),
        })
        .child(ui::anchor(format!("page.{}", page.id)))
        .into_any_element()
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
