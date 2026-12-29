//! The groups of Settings in the top line; at the left a way back, the search and the pages of one group.

use detached_core::adapters::PROVIDERS;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Div, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, SharedString, Styled, Window, div,
};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, On, column, row, small};
use kit::controls::{Button, dot, search};
use kit::frame::{Bar, Rail, bar, rail};
use kit::patterns::{ListRow, list_row, tab, tabs};
use kit::tokens::space;

use super::screen::{NavTarget, Screen};
use super::{Group, target_repo, waits};

gpui_kit::actions!(settings_nav, [NextPage, PrevPage, FocusFilter]);

const GROUPS: [Group; 5] = [
    Group::General,
    Group::Agents,
    Group::Connections,
    Group::Repositories,
    Group::Plugins,
];

/// The pages as they stand in their groups, each with what stands on it.
const PAGES: &[(&str, &[&str])] = &[
    (
        "appearance",
        &["Theme", "Mode", "Text size", "Pinch", "Background"],
    ),
    ("alerts", &["Tell me"]),
    ("keymap", &["Keys file"]),
    (
        "updates",
        &[
            "Git",
            "Command line",
            "First start",
            "Tour",
            "What is new",
            "Log",
        ],
    ),
    ("agents", &["Check for updates"]),
    (
        "chat",
        &["Agent", "Model", "Effort", "Works", "Second opinion"],
    ),
    ("asks", &[]),
    ("usage", &["Workers and Councils", "Keep awake", "Prices"]),
    ("accounts", &["Add account"]),
    (
        "remote",
        &["Let other computers in", "Relays", "Check the network"],
    ),
    ("env", &["Applies to"]),
    (
        "repositories",
        &[
            "Fetch in the background",
            "Finished work",
            "Check",
            "Agents may work here",
            "Include forks",
            "Trusted remote",
            "Skills",
            "Environments",
            "Exceptions",
        ],
    ),
    (
        "workspace",
        &["Add a folder", "Adopt worktrees", "Read-only repositories"],
    ),
    ("files", &[]),
    ("plugins", &[]),
    ("catalog", &["From Git", "From a folder"]),
];

/// What else a page is called.
const CALLED: &[(&str, &[&str])] = &[
    ("appearance", &["Dark and light mode"]),
    ("alerts", &["Notifications"]),
    ("keymap", &["Shortcuts"]),
    ("updates", &["Version"]),
    ("asks", &["Approvals", "Permissions", "Always allowed"]),
    ("usage", &["Usage", "Costs"]),
    ("accounts", &["GitLab", "GitHub", "Jira", "Tokens"]),
    ("remote", &["Who may connect", "Devices", "Pairing"]),
    ("env", &["Variables", "Secrets"]),
    ("files", &["File tree"]),
    ("plugins", &["Plugins", "MCP tools", "Hooks"]),
    ("catalog", &["Plugins"]),
];

/// What a repository has on its own page.
const TABS: [(&str, &str); 2] = [("worktrees", "Worktrees"), ("sharing", "Sharing")];

/// Where page `id` stands among the others; one that is not known comes last.
pub(super) fn place(id: &str) -> usize {
    PAGES.iter().position(|p| p.0 == id).unwrap_or(PAGES.len())
}

/// The names page `id` is found by: of the settings on it, then its own others.
pub fn found_by(id: &str) -> [Vec<&'static str>; 2] {
    [PAGES, CALLED].map(|all| {
        let names = all.iter().find(|p| p.0 == id);
        names.map_or(vec![], |p| p.1.to_vec())
    })
}

/// The setting of page `id` that `query` names.
fn named(id: &str, query: &str) -> Option<&'static str> {
    let [settings, called] = found_by(id);
    let agents = PROVIDERS.iter().map(|p| p.name).filter(|_| id == "agents");
    let names: Vec<_> = settings.into_iter().chain(agents).chain(called).collect();
    let found = kit::fuzzy::filter(&names, query, |name| name);
    found.first().map(|hit| *hit.item)
}

/// Whether `query` names a setting of page `id`, or the page by another name.
pub(crate) fn holds(id: &str, query: &str) -> bool {
    named(id, query.trim()).is_some()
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

fn group_title(name: impl Into<SharedString>) -> Div {
    let name = small(name).faint();
    row().px(space::SM).pb(space::XS).child(name)
}

impl Screen {
    /// The rows of `group` that pass the search, each with the setting that matched.
    fn matches(&self, group: Group, cx: &App) -> Vec<(NavTarget, Option<&'static str>)> {
        let query = self.filter.read(cx).value();
        let query = query.trim();
        let mut found: Vec<_> = (self.pages.iter())
            .filter(|(p, _)| p.group == group)
            .filter_map(|(p, _)| {
                let titled = kit::fuzzy::find(query, p.title).is_some();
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
        let mut nav: Vec<_> = GROUPS
            .into_iter()
            .flat_map(|group| self.matches(group, cx))
            .map(|(target, _)| target)
            .collect();
        if let Some((repo, tabs)) = self.found_tabs(cx) {
            nav.extend(tabs.into_iter().map(|id| NavTarget::Tab(repo.clone(), id)));
        }
        nav
    }

    /// The tabs of the repository in sight that the search names.
    fn found_tabs(&self, cx: &App) -> Option<(String, Vec<&'static str>)> {
        let query = self.filter.read(cx).value();
        let query = query.trim();
        let repo = target_repo(cx).filter(|_| !query.is_empty())?;
        let found = kit::fuzzy::filter(&TABS, query, |t| t.1);
        let found: Vec<_> = found.into_iter().map(|hit| hit.item.0).collect();
        (!found.is_empty()).then_some((repo, found))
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
            NavTarget::Tab(_, id) => {
                let title = TABS.iter().find(|t| t.0 == *id)?.1;
                list_row(format!("settings.nav.{id}"), title)
            }
        };
        let row = match setting {
            Some(setting) => row.under(setting),
            None => row,
        };
        let picked = self.selected_nav(cx) == target;
        let row =
            row.on(On::Ground)
                .picked(picked)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = false;
                    if let NavTarget::Tab(repo, id) = &target {
                        super::open_repository_tab(repo, id, window, cx);
                    } else {
                        this.select_nav(target.clone(), cx);
                        cx.notify();
                    }
                }));
        Some(row.into_any_element())
    }

    /// The group the page in sight is of.
    fn group(&self) -> Group {
        let page = self.pages.iter().find(|(p, _)| p.id == self.page);
        page.map_or(Group::General, |(p, _)| p.group)
    }

    /// The line over the window: the groups, `menu` before them in a narrow window.
    pub(super) fn head(&self, menu: Option<Button>, cx: &mut Context<Self>) -> Bar {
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
        let line = bar().middle(div().min_w_0().child(groups));
        match menu {
            Some(menu) => line.lead(menu),
            None => line.lead(small("Settings").strong()),
        }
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
            let title = one.is_none().then(|| group_title(group.title()));
            groups = groups.child(column().gap_0().children(title).children(rows));
        }
        if let Some((repo, tabs)) = self.found_tabs(cx) {
            empty = false;
            let rows = tabs
                .into_iter()
                .filter_map(|id| self.nav_row((NavTarget::Tab(repo.clone(), id), None), cx));
            let title = group_title(Workspace::get(cx).name_of(&repo).to_owned());
            groups = groups.child(column().gap_0().child(title).children(rows));
        }
        if empty {
            groups = groups.child(div().px(space::SM).child(small("Nothing found").dim()));
        }
        rail().top(column().child(back).child(filter)).child(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::{named, place};

    #[test]
    fn a_page_is_found_by_a_setting_it_holds() {
        assert_eq!(named("appearance", "text s"), Some("Text size"));
        assert_eq!(named("appearance", "sz txt"), Some("Text size"));
        assert_eq!(named("keymap", "shortc"), Some("Shortcuts"));
        assert_eq!(named("env", "THEME"), None);
        assert_eq!(named("stub", "theme"), None);
        assert!(place("appearance") < place("updates") && place("plugins") < place("stub"));
        assert!(place("repositories") < place("workspace"));
    }
}
