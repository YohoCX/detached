//! What the tours say: the first look at the window, and what is new in it.

use super::{Step, in_mission, over_the_page};

/// What came with a version.
pub struct News {
    pub since: &'static str,
    pub steps: &'static [Step],
}

const SEARCH: Step = Step {
    target: "menu.search",
    title: "One search",
    body: "Missions, actions, files, branches and merge requests in one list. Type a few letters of any of them.",
    key: Some("search.everywhere"),
    prepare: over_the_page,
};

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
        title: "Today",
        body: "What waits for you stands first: a question, finished work to look at, a failed pipeline.",
        key: Some("panel.overview"),
        prepare: over_the_page,
    },
    SEARCH,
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

/// The newest last.
pub(super) const NEWS: &[News] = &[News {
    since: "0.11.0",
    steps: &[
        Step {
            target: "missions",
            title: "One mission, one chat",
            body: "Each task has one chat and stands here by what it needs: an answer, time, or nothing.",
            key: Some("mission.new"),
            prepare: over_the_page,
        },
        Step {
            target: "page.today",
            title: "Today",
            body: "The new first page: what waits for you, what runs, what is done.",
            key: Some("panel.overview"),
            prepare: over_the_page,
        },
        Step {
            target: "mission.panel.hide",
            title: "The panel beside the chat",
            body: "Changes, files, checks and the terminal of a mission stand beside its chat.",
            key: Some("panel.rightRail"),
            prepare: in_mission,
        },
        SEARCH,
        Step {
            target: "menu.ground",
            title: "Backgrounds",
            body: "Put a picture or a quiet colour behind the window.",
            key: None,
            prepare: over_the_page,
        },
    ],
}];
