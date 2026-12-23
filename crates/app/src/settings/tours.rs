//! The guides of Settings.

use gpui_kit::App;
use kernel::workspace::Workspace;

use crate::{tour, window};

pub(super) fn register(cx: &mut App) {
    tour::register_guide(
        cx,
        tour::Guide {
            id: "settings",
            since: "0.9.0",
            welcome: true,
            order: 110,
            title: "Settings",
            steps: vec![tour::Step {
                target: "rail.settings",
                title: "Settings & Help",
                body: "Configure themes, keymaps, agents, remote hosts, and restart tours anytime from Help.",
                chord: Some(tour::Chord::Action("app.settings")),
                prepare: Some(tour::prepare_overview),
            }],
        },
    );
    super::agents::tours::register_tours(
        cx,
        |w, cx| {
            tour::prepare_overview(w, cx);
            window::show_menu(w, cx);
        },
        |w, cx| {
            window::close_overlay(w, cx);
            if let Some(p) = tour::active_target(cx).and_then(|target| {
                detached_core::adapters::PROVIDERS
                    .into_iter()
                    .find(|p| p.name_anchor == Some(target))
            }) {
                super::open_agent(Workspace::get(cx).scope().clone(), p.id, w, cx);
            }
        },
    );
    tour::register_guide(
        cx,
        tour::Guide {
            id: "project-settings",
            since: "0.9.4",
            welcome: false,
            order: 30,
            title: "Project and workspace settings",
            steps: vec![
                tour::Step {
                    target: "settings.nav.workspace",
                    title: "One page for the workspace",
                    body: "Workspaces gathers the repositories, the knowledge base and what Councils may trust.",
                    chord: Some(tour::Chord::Action("app.settings")),
                    prepare: Some(|w, cx| tour::prepare_settings("workspace", w, cx)),
                },
                tour::Step {
                    target: "settings.nav.filter",
                    title: "Projects in Settings",
                    body: "Each repository has a page under Repositories. Search here by page, setting or repository name, or run \"Project Settings…\" from Find Action.",
                    chord: None,
                    prepare: Some(|w, cx| tour::prepare_settings("project", w, cx)),
                },
                tour::Step {
                    target: "project.overview",
                    title: "Everything for one project",
                    body: "Accounts, worktrees, env profiles, processes, hidden files, skills, and sharing live together on the project page, with a Changed badge on sections that differ from defaults.",
                    chord: None,
                    prepare: Some(|w, cx| tour::prepare_settings("project", w, cx)),
                },
            ],
        },
    );
}
