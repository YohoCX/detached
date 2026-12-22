//! The navigation of Settings: groups that fold, their pages and projects, and the filter over them.

use detached_core::adapters::PROVIDERS;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::ui_state;

use super::{Dialog, Group, NavTarget};
use ui::key_hints::HintClick;
use ui::{self, Edge, Icon, space, text, theme, tree};

gpui_kit::actions!(
    settings_nav,
    [NextPage, PrevPage, FoldGroup, OpenGroup, FocusFilter]
);

const FOLDED: &str = "settings.nav.folded";
const GROUPS: [Group; 5] = [
    Group::General,
    Group::Agents,
    Group::Git,
    Group::Tools,
    Group::Workspace,
];

/// What a page sets, so that the filter finds a page by its settings.
fn settings_of(page: &str) -> impl Iterator<Item = &'static str> + use<> {
    let words: &'static [&'static str] = match page {
        "appearance" => &["Theme", "Light and dark mode", "Text size", "Alerts"],
        "keymap" => &["Shortcuts", "Leader key", "Double Shift"],
        "files" => &["File nesting rules", "Hidden files"],
        "updates" => &["Version", "Host updates"],
        "help" => &["Guided tours"],
        "agents" => &["Council", "Adapters", "Keep awake", "Log in"],
        "chat" => &["Model", "Effort", "Permission mode", "Default provider"],
        "usage" => &["Tokens", "Costs", "Pricing", "Limits"],
        "accounts" => &["GitLab", "GitHub", "Jira", "Tokens"],
        "git" => &["Git binary", "Auto-fetch interval"],
        "remote" => &["Devices", "Pairing", "Relay server", "Network check"],
        "cli" => &["Install to PATH"],
        "env" => &["Variables", "Secrets"],
        "plugins" => &["Catalog", "MCP tools", "Hooks"],
        "workspace" => &["Repositories", "Knowledge base", "Council trust"],
        _ => &[],
    };
    let agents = page == "agents";
    let providers = PROVIDERS.into_iter().filter(move |_| agents);
    words.iter().copied().chain(providers.map(|p| p.name))
}

/// The setting of `page` that `query` names.
fn named(page: &str, query: &str) -> Option<&'static str> {
    let query = query.to_lowercase();
    settings_of(page).find(|setting| setting.to_lowercase().contains(&query))
}

fn folded(cx: &App) -> Vec<String> {
    ui_state::get(FOLDED, cx).unwrap_or_default()
}

fn fold(group: Group, on: bool, cx: &mut App) {
    let mut list = folded(cx);
    if list.iter().any(|g| g == group.title()) == on {
        return;
    }
    match on {
        true => list.push(group.title().into()),
        false => list.retain(|g| g != group.title()),
    }
    ui_state::set(FOLDED, list, cx);
}

pub(super) fn bind_keys(cx: &mut App) {
    const NAV: &str = "Settings && !Input && !DrawnMenu && !SettingsBody";
    cx.bind_keys([
        KeyBinding::new("j", NextPage, Some(NAV)),
        KeyBinding::new("k", PrevPage, Some(NAV)),
        KeyBinding::new("down", NextPage, Some(NAV)),
        KeyBinding::new("up", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some(NAV)),
        KeyBinding::new("ctrl-p", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some("SettingsFilter > Input")),
        KeyBinding::new("ctrl-p", PrevPage, Some("SettingsFilter > Input")),
        KeyBinding::new("left", FoldGroup, Some(NAV)),
        KeyBinding::new("right", OpenGroup, Some(NAV)),
        KeyBinding::new("/", FocusFilter, Some(NAV)),
    ]);
}

pub(super) fn actions<E: InteractiveElement>(dialog: E, cx: &mut Context<Dialog>) -> E {
    dialog
        .on_action(cx.listener(|this, _: &NextPage, _, cx| {
            this.step_page(1, cx);
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|this, _: &PrevPage, _, cx| {
            this.step_page(-1, cx);
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|this, _: &FoldGroup, _, cx| this.fold_selected(true, cx)))
        .on_action(cx.listener(|this, _: &OpenGroup, _, cx| this.fold_selected(false, cx)))
        .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
            this.filter.update(cx, |f, cx| f.focus(window, cx));
            cx.stop_propagation();
        }))
}

impl Dialog {
    /// The rows of `group` that pass the filter, each with the setting that matched.
    fn matches(&self, group: Group, cx: &App) -> Vec<(NavTarget, Option<&'static str>)> {
        let query = self.filter.read(cx).value();
        let query = query.trim();
        let pages = self.pages.iter().filter(|(p, _)| p.group == group);
        let mut rows: Vec<_> = pages
            .filter_map(|(p, _)| {
                let titled = !ui::fuzzy::filter(&[p.title], query, |t| t).is_empty();
                let setting = named(p.id, query).filter(|_| !titled);
                (query.is_empty() || titled || setting.is_some())
                    .then_some((NavTarget::Page(p.id), setting))
            })
            .collect();
        if group == Group::Workspace {
            let projects = self.projects(cx);
            let hits: Vec<_> = ui::fuzzy::filter(&projects, query, |r| r.name.as_str())
                .into_iter()
                .map(|hit| hit.item.path.clone())
                .collect();
            rows.extend(
                projects
                    .into_iter()
                    .filter(|r| query.is_empty() || hits.contains(&r.path))
                    .map(|r| (NavTarget::Project(r.path), None)),
            );
        }
        rows
    }

    /// Whether `group` lists its rows: the filter opens every group.
    fn is_open(&self, group: Group, cx: &App) -> bool {
        !self.filter.read(cx).value().trim().is_empty()
            || !folded(cx).iter().any(|g| g == group.title())
    }

    pub(super) fn visible_nav(&self, cx: &App) -> Vec<NavTarget> {
        GROUPS
            .into_iter()
            .filter(|group| self.is_open(*group, cx))
            .flat_map(|group| self.matches(group, cx))
            .map(|(target, _)| target)
            .collect()
    }

    fn selected_group(&self) -> Group {
        self.pages
            .iter()
            .find(|(p, _)| p.id == self.page)
            .map_or(Group::Workspace, |(p, _)| p.group)
    }

    pub(super) fn fold_selected(&mut self, on: bool, cx: &mut Context<Self>) {
        fold(self.selected_group(), on, cx);
        cx.notify();
    }

    fn group_row(&self, group: Group, open: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let title = group.title();
        ui::row(("settings.group", group as usize), false, cx)
            .test_support()
            .flex_none()
            .h(ui::theme::control::height())
            .px(space::SM)
            .gap(space::XS)
            .tab_index(0)
            .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
            .role(Role::Button)
            .aria_label(title)
            .aria_expanded(open)
            .font_weight(FontWeight::SEMIBOLD)
            .on_hint_click(cx.listener(move |_, _, _, cx| {
                fold(group, open, cx);
                cx.notify();
            }))
            .child(tree::slot().child(tree::chevron(open)))
            .child(div().min_w_0().truncate().child(title))
    }

    fn page_row(
        &self,
        id: &'static str,
        setting: Option<&'static str>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on = self.page == id;
        let title = self
            .pages
            .iter()
            .find(|(p, _)| p.id == id)
            .map_or("", |(p, _)| p.title);
        nav_row(ui::row(format!("settings.nav.{id}"), on, cx), on, cx)
            .aria_label(title)
            .when(id == "workspace", |r| {
                r.relative().child(ui::anchor("settings.nav.workspace"))
            })
            .on_hint_click(cx.listener(move |this, _, _, cx| this.show(id, cx)))
            .child(div().flex_none().child(title))
            .children(setting.map(|setting| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(theme(cx).muted)
                    .child(setting)
            }))
            .into_any_element()
    }

    fn project_row(&self, i: usize, path: String, cx: &Context<Self>) -> Option<AnyElement> {
        let repo = self.projects(cx).into_iter().find(|r| r.path == path)?;
        let on = self.selected_nav(cx) == Some(NavTarget::Project(path.clone()));
        let name = SharedString::from(repo.name);
        Some(
            nav_row(ui::row(("settings.nav.project", i), on, cx), on, cx)
                .aria_label(name.clone())
                .aria_description(repo.path)
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    this.select_project(path.clone(), None, cx);
                }))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme(cx).muted)
                        .child(match repo.read_only {
                            true => Icon::Book.size(ui::theme::control::SMALL_ICON),
                            false => Icon::Repo.size(ui::theme::control::SMALL_ICON),
                        }),
                )
                .child(div().min_w_0().truncate().child(name))
                .into_any_element(),
        )
    }

    pub(super) fn nav(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(space::MD)
            .pt(space::XL)
            .px(space::MD)
            .pb(space::SM)
            .child(
                div()
                    .px(space::SM)
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(
                div()
                    .relative()
                    .key_context("SettingsFilter")
                    .child(ui::input(&self.filter, cx).id("settings.nav.filter"))
                    .child(ui::anchor("settings.nav.filter")),
            );
        let mut nav = div()
            .id("settings.nav")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .pb(space::XL)
            .px(space::MD);
        let paths: Vec<_> = self.projects(cx).into_iter().map(|r| r.path).collect();
        let mut empty = true;
        for group in GROUPS {
            let rows = self.matches(group, cx);
            if rows.is_empty() {
                continue;
            }
            empty = false;
            let open = self.is_open(group, cx);
            nav = nav.child(self.group_row(group, open, cx));
            if open {
                nav = nav.children(
                    rows.into_iter()
                        .filter_map(|(target, setting)| match target {
                            NavTarget::Page(id) => Some(self.page_row(id, setting, cx)),
                            NavTarget::Project(path) => {
                                let i = paths.iter().position(|p| *p == path)?;
                                self.project_row(i, path, cx)
                            }
                        }),
                );
            }
        }
        if empty {
            nav = nav.child(
                div()
                    .px(space::MD)
                    .py(space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child("No matching settings or projects"),
            );
        }
        ui::pane("settings.nav", Edge::Right, 220., 160., 320.)
            .named("Settings navigation divider")
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(header)
                    .child(nav),
            )
    }
}

fn nav_row(
    row: gpui_kit::Stateful<gpui_kit::Div>,
    on: bool,
    cx: &App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<gpui_kit::Div>> {
    tree::nest(row, 1)
        .test_support()
        .flex_none()
        .h(ui::theme::control::height())
        .tab_index(0)
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .role(Role::Tab)
        .aria_selected(on)
        .when(on, |r| r.font_weight(FontWeight::SEMIBOLD))
}

#[cfg(test)]
mod tests {
    use super::{named, settings_of};

    #[test]
    fn a_page_is_found_by_a_setting_it_holds() {
        assert_eq!(named("appearance", "text s"), Some("Text size"));
        assert_eq!(named("git", "THEME"), None);
        assert!(settings_of("stub").next().is_none());
    }
}
