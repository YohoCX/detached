//! What the tour says at the first look at the window.

use super::{Step, over_the_page};

pub(super) const WELCOME: &[Step] = &[
    Step {
        target: "menu.new",
        title: "Start a mission",
        body: "Say what you want done and pick the repositories. The agent works on branches of its own.",
        key: Some("mission.new"),
        prepare: over_the_page,
    },
    Step {
        target: "page.today",
        title: "Home",
        body: "What waits for you stands first: a question, finished work to look at, a failed pipeline. The keys take you to the next of them.",
        key: Some("waiting.show"),
        prepare: over_the_page,
    },
    Step {
        target: "menu.search",
        title: "One search",
        body: "Missions, repositories, pages, settings, actions, files and branches in one list. Type a few letters of any of them.",
        key: Some("search.everywhere"),
        prepare: over_the_page,
    },
    Step {
        target: "workspaces",
        title: "Workspaces",
        body: "A workspace is a set of repositories. The same list holds your other machines.",
        key: Some("workspace.switch"),
        prepare: over_the_page,
    },
    Step {
        target: "rail.settings",
        title: "Settings",
        body: "Agents, accounts, keys and the look of the window. Updates shows this tour again.",
        key: Some("app.settings"),
        prepare: over_the_page,
    },
];
