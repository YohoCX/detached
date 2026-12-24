//! The groups of Settings in the top line; at the left a way back, the search and the pages of one group.

use detached_core::adapters::PROVIDERS;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{Icon, On, column, row, small};
use kit::controls::{dot, search};
use kit::frame::{Rail, grab, lights, narrow, rail, window_buttons};
use kit::patterns::{ListRow, list_row, tab, tabs};
use kit::tokens::{height, space};

use super::screen::{NavTarget, Screen};
use super::{Group, waits};

gpui_kit::actions!(settings_nav, [NextPage, PrevPage, FocusFilter]);

const GROUPS: [Group; 5] = [
    Group::General,
    Group::Agents,
    Group::Connections,
    Group::Repositories,
    Group::Plugins,
];

/// The pages as they stand in their groups, each with the settings that are found by it.
const PAGES: &[(&str, &[&str])] = &[
    (
        "appearance",
        &[
            "Theme",
            "Light and dark mode",
            "Text size",
            "Pinch",
            "Background",
        ],
    ),
    ("alerts", &["Notifications", "Tell me when I am needed"]),
    (
        "keymap",
        &["Shortcuts", "Leader key", "Double Shift", "Terminal keys"],
    ),
    (
        "updates",
        &["Version", "Command line", "First start", "Tour", "Log"],
    ),
    ("agents", &["Log in", "Versions", "Path to the program"]),
    (
        "chat",
        &[
            "Model",
            "Effort",
            "Permission mode",
            "Second opinion",
            "Default agent",
        ],
    ),
    (
        "asks",
        &["Push into main", "Deploy", "Always allowed", "Approvals"],
    ),
    ("usage", &["Workers", "Councils", "Keep awake", "Costs"]),
    ("accounts", &["GitLab", "GitHub", "Jira", "Tokens"]),
    (
        "remote",
        &["Devices", "Pairing", "Relay server", "Network check"],
    ),
    ("env", &["Variables", "Secrets"]),
    (
        "repositories",
        &[
            "Fetch in the background",
            "Finished work",
            "Check",
            "Council trust",
            "Include forks",
            "Trusted remote",
            "Skills",
            "Environments",
            "Exceptions",
        ],
    ),
    ("workspace", &["Folders", "Read-only repositories"]),
    ("files", &["File tree"]),
    ("plugins", &["MCP tools", "Hooks", "Secrets"]),
    ("catalog", &["Add a plugin", "From Git", "From a folder"]),
];

/// Where page `id` stands among the others; one that is not known comes last.
pub(super) fn place(id: &str) -> usize {
    PAGES.iter().position(|p| p.0 == id).unwrap_or(PAGES.len())
}

/// The setting of page `id` that `query` names.
fn named(id: &str, query: &str) -> Option<&'static str> {
    let query = query.to_lowercase();
    let settings = PAGES.iter().find(|p| p.0 == id).map_or(&[][..], |p| p.1);
    let agents = PROVIDERS.iter().map(|p| p.name).filter(|_| id == "agents");
    (settings.iter().copied().chain(agents)).find(|s| s.to_lowercase().contains(&query))
}

pub(super) fn bind_keys(cx: &mut App) {
    const NAV: &str = "Settings && !Input && !DrawnMenu && !SettingsBody";
    const FILTER: &str = "SettingsFilter > Input";
    cx.bind_keys([
        KeyBinding::new("j", NextPage, Some(NAV)),
        KeyBinding::new("k", PrevPage, Some(NAV)),
        KeyBinding::new("down", NextPage, Some(NAV)),
        KeyBinding::new("up", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some(NAV)),
        KeyBinding::new("ctrl-p", PrevPage, Some(NAV)),
        KeyBinding::new("ctrl-n", NextPage, Some(FILTER)),
        KeyBinding::new("ctrl-p", PrevPage, Some(FILTER)),
        KeyBinding::new("/", FocusFilter, Some(NAV)),
    ]);
}

pub(super) fn actions<E: InteractiveElement>(place: E, cx: &mut Context<Screen>) -> E {
    place
        .on_action(cx.listener(|this, _: &NextPage, _, cx| {
            this.step_page(1, cx);
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|this, _: &PrevPage, _, cx| {
            this.step_page(-1, cx);
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
            this.filter.update(cx, |f, cx| f.focus(window, cx));
            cx.stop_propagation();
        }))
}

impl Screen {
    /// The rows of `group` that pass the search, each with the setting that matched.
    fn matches(&self, group: Group, cx: &App) -> Vec<(NavTarget, Option<&'static str>)> {
        let query = self.filter.read(cx).value();
        let query = query.trim();
        let mut found: Vec<_> = (self.pages.iter())
            .filter(|(p, _)| p.group == group)
            .filter_map(|(p, _)| {
                let titled = !kit::fuzzy::filter(&[p.title], query, |t| t).is_empty();
                let setting = named(p.id, query).filter(|_| !titled);
                (titled || setting.is_some()).then_some((NavTarget::Page(p.id), setting))
            })
            .collect();
        if group == Group::Repositories && !query.is_empty() {
            let exceptions = self.exception_repos(cx);
            for hit in kit::fuzzy::filter(&exceptions, query, |r| r.name.as_str()) {
                found.push((
                    NavTarget::Exception(hit.item.path.clone()),
                    Some("Repositories"),
                ));
            }
        }
        found
    }

    pub(super) fn visible_nav(&self, cx: &App) -> Vec<NavTarget> {
        GROUPS
            .into_iter()
            .flat_map(|group| self.matches(group, cx))
            .map(|(target, _)| target)
            .collect()
    }

    fn nav_row(
        &self,
        (target, setting): (NavTarget, Option<&'static str>),
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let row: ListRow = match &target {
            NavTarget::Page(id) => {
                let title = self.pages.iter().find(|(p, _)| p.id == *id)?.0.title;
                let row = list_row(format!("settings.nav.{id}"), title);
                match waits(cx, id) {
                    Some(why) => row.trailing(dot(Tone::Waits, why)),
                    None => row,
                }
            }
            NavTarget::Exception(path) => {
                let exceptions = self.exception_repos(cx);
                let i = exceptions.iter().position(|r| r.path == *path)?;
                let folders = crate::util::repo_folders(&exceptions);
                let short = crate::util::folder_name(&exceptions[i].path).to_owned();
                let row = list_row(("settings.nav.exception", i), short);
                match folders.get(&exceptions[i].path) {
                    Some(folder) => row.folder(format!("{folder}/")),
                    None => row,
                }
            }
        };
        let row = match setting {
            Some(setting) => row.under(setting),
            None => row,
        };
        let picked = self.selected_nav(cx).as_ref() == Some(&target);
        let row = row
            .on(On::Ground)
            .picked(picked)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = false;
                this.select_nav(target.clone(), cx);
                cx.notify();
            }));
        Some(row.into_any_element())
    }

    /// The group the page in sight is of.
    fn group(&self) -> Group {
        let page = self.pages.iter().find(|(p, _)| p.id == self.page);
        page.map_or(Group::General, |(p, _)| p.group)
    }

    /// The top line: the groups over the page, `menu` before them in a narrow window.
    pub(super) fn head(
        &self,
        menu: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = |group| (self.pages.iter()).filter(move |(p, _)| p.group == group);
        let groups = tabs(
            "settings.groups",
            GROUPS.map(|group| {
                let id = format!("settings.group.{}", group.title().to_lowercase());
                tab(id, group.title()).waits(of(group).find_map(|(p, _)| waits(cx, p.id)))
            }),
        )
        .picked(GROUPS.iter().position(|g| *g == self.group()).unwrap_or(0))
        .on_pick({
            let this = cx.weak_entity();
            move |n, window, cx| {
                this.update(cx, |this, cx| this.pick_group(GROUPS[n], window, cx))
                    .ok();
            }
        });
        let small = narrow(window);
        let lead = (small.then(|| lights("settings.head.lights", window, cx))).flatten();
        let space_at = |id: &'static str, window: &mut Window, cx: &mut App| {
            grab(id, window, cx).test_support().flex_1().h_full()
        };
        row()
            .id("settings.head")
            .test_support()
            .flex_none()
            .w_full()
            .h(height::head())
            .px(space::MD)
            .children(lead)
            .children(menu)
            .when(!small, |d| {
                d.child(space_at("settings.head.before", window, cx))
            })
            .child(div().min_w_0().child(groups))
            .child(space_at("settings.head.grab", window, cx))
            .children(window_buttons(window, cx))
    }

    fn pick_group(&mut self, group: Group, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.pages.iter().find(|(p, _)| p.group == group);
        if let Some(id) = first.map(|(p, _)| p.id) {
            self.select_nav(NavTarget::Page(id), cx);
        }
        self.filter.update(cx, |f, cx| f.set_value("", window, cx));
    }

    pub(super) fn nav(&self, cx: &mut Context<Self>) -> Rail {
        let back = list_row("settings.close", "Back")
            .leading(Icon::Back)
            .on(On::Ground)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let filter = div()
            .px(space::XS)
            .key_context("SettingsFilter")
            .child(search(
                "settings.nav.filter",
                &self.filter,
                "Search settings",
                cx,
            ));
        let mut groups = column().id("settings.nav").test_support().gap(space::LG);
        let mut empty = true;
        let one = (self.filter.read(cx).value().trim().is_empty()).then(|| self.group());
        for group in GROUPS {
            if one.is_some_and(|one| one != group) {
                continue;
            }
            let rows: Vec<_> = (self.matches(group, cx).into_iter())
                .filter_map(|found| self.nav_row(found, cx))
                .collect();
            if rows.is_empty() {
                continue;
            }
            empty = false;
            let title = one.is_none().then(|| {
                row()
                    .px(space::SM)
                    .pb(space::XS)
                    .child(small(group.title()).faint())
            });
            groups = groups.child(column().gap_0().children(title).children(rows));
        }
        if empty {
            groups = groups.child(div().px(space::SM).child(small("Nothing found").dim()));
        }
        rail().top(back).top(filter).child(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::{named, place};

    #[test]
    fn a_page_is_found_by_a_setting_it_holds() {
        assert_eq!(named("appearance", "text s"), Some("Text size"));
        assert_eq!(named("env", "THEME"), None);
        assert_eq!(named("stub", "theme"), None);
        assert!(place("appearance") < place("updates") && place("plugins") < place("stub"));
        assert!(place("repositories") < place("workspace"));
    }
}
