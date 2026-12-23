//! The menu of Settings: a way back, the search, the groups with their pages in sight.

use detached_core::adapters::PROVIDERS;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Styled, div,
};
use kit::Tone;
use kit::basis::{Icon, On, column, row, small};
use kit::controls::{dot, search};
use kit::frame::{Rail, rail};
use kit::patterns::{ListRow, list_row};
use kit::tokens::space;

use super::screen::{NavTarget, Screen};
use super::{Group, waits};

gpui_kit::actions!(settings_nav, [NextPage, PrevPage, FocusFilter]);

const GROUPS: [Group; 4] = [
    Group::General,
    Group::Agents,
    Group::Connections,
    Group::Plugins,
];

/// The pages as they stand in their groups, each with the settings that are found by it.
const PAGES: &[(&str, &[&str])] = &[
    (
        "appearance",
        &["Theme", "Light and dark mode", "Text size", "Background"],
    ),
    ("alerts", &["Notifications", "Tell me when I am needed"]),
    (
        "keymap",
        &["Shortcuts", "Leader key", "Double Shift", "Terminal keys"],
    ),
    ("files", &["Hidden files"]),
    ("updates", &["Version", "Command line", "Tour", "Log"]),
    ("agents", &["Log in", "Council", "Versions", "Keep awake"]),
    (
        "chat",
        &["Model", "Effort", "Permission mode", "Default provider"],
    ),
    (
        "asks",
        &["Push into main", "Deploy", "Always allowed", "Approvals"],
    ),
    ("usage", &["Tokens", "Costs", "Pricing", "Limits"]),
    ("accounts", &["GitLab", "GitHub", "Jira", "Tokens"]),
    ("workspace", &["Repositories", "Knowledge base"]),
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
    (
        "remote",
        &["Devices", "Pairing", "Relay server", "Network check"],
    ),
    ("env", &["Variables", "Secrets"]),
    ("plugins", &["Catalog", "MCP tools", "Hooks"]),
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
        if group == Group::Connections && !query.is_empty() {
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
        for group in GROUPS {
            let rows: Vec<_> = (self.matches(group, cx).into_iter())
                .filter_map(|found| self.nav_row(found, cx))
                .collect();
            if rows.is_empty() {
                continue;
            }
            empty = false;
            let title = row()
                .px(space::SM)
                .pb(space::XS)
                .child(small(group.title()).faint());
            groups = groups.child(column().gap_0().child(title).children(rows));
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
    }
}
