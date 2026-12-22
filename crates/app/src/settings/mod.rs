//! Settings: they take the whole window, five groups of short pages.

mod accounts;
mod agents;
mod alerts;
mod api;
mod appearance;
mod asks;
mod cli;
mod console;
mod env;
mod first;
pub(crate) mod ground;
mod host;
mod host_update;
mod machines;
mod nav;
mod network;
mod project;
mod screen;
mod sharing;
mod skills;
mod updates;
mod workspace;
mod worktrees;

const PROJECT_PAGE: &str = "project";

use std::collections::HashSet;

use gpui_kit::{App, AppContext, Entity, EntityId, EventEmitter, Global, WindowId};
use kernel::calls::Scope;
use kernel::workspace::Workspace;

pub use alerts::{Tell, tell};
pub use api::*;
pub use first::welcome;

use crate::actions::Registration;
use crate::{keymap, window};

#[derive(Clone)]
struct Page {
    id: &'static str,
    title: &'static str,
    group: Group,
    view: View,
}

/// The pages in the order they were registered.
#[derive(Default)]
struct Pages(Vec<Page>);

impl Global for Pages {}

/// Asks for the layer at a page, opening it if needed.
struct Open(&'static str, Option<WindowId>, Option<OpenTarget>);

enum OpenTarget {
    Repo(String),
    KeepRepo,
    Agent {
        scope: Scope,
        provider: &'static str,
    },
    SharingCheck(sharing::CheckLink),
    SharedSkill(sharing::ItemFocus),
}

struct Close(Option<WindowId>);

struct Opener;

impl EventEmitter<Open> for Opener {}

impl EventEmitter<Close> for Opener {}

struct GlobalOpener(Entity<Opener>);

impl Global for GlobalOpener {}

#[derive(Clone, PartialEq, Eq)]
enum RepoTarget {
    Closed,
    Unpinned,
    Pinned(String),
}

struct PinnedRepo {
    target: RepoTarget,
    active_pages: HashSet<EntityId>,
}

struct GlobalPinnedRepo(Entity<PinnedRepo>);

impl Global for GlobalPinnedRepo {}

fn current_repo_target(cx: &App) -> Option<RepoTarget> {
    Some(
        cx.try_global::<GlobalPinnedRepo>()?
            .0
            .read(cx)
            .target
            .clone(),
    )
}

fn set_repo_target(target: RepoTarget, cx: &mut App) {
    if let Some(p) = cx.try_global::<GlobalPinnedRepo>().map(|p| p.0.clone()) {
        p.update(cx, |p, cx| {
            if p.target != target {
                p.target = target;
                cx.notify();
            }
        });
    }
}

fn set_active_pages(pages: HashSet<EntityId>, cx: &mut App) {
    if let Some(p) = cx.try_global::<GlobalPinnedRepo>().map(|p| p.0.clone()) {
        p.update(cx, |p, _| p.active_pages = pages);
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    nav::bind_keys(cx);
    let opener = cx.new(|_| Opener);
    cx.set_global(GlobalOpener(opener));
    let pinned = cx.new(|_| PinnedRepo {
        target: RepoTarget::Closed,
        active_pages: HashSet::new(),
    });
    cx.set_global(GlobalPinnedRepo(pinned));
    window::overlay(cx, host::layer);
    register_page(
        cx,
        "appearance",
        "Appearance",
        Group::General,
        appearance::page,
    );
    register_page(cx, "alerts", "Alerts", Group::General, alerts::page);
    register_page(cx, "keymap", "Keys", Group::General, keymap::page);
    register_page(cx, "updates", "Updates", Group::General, updates::page);
    register_page(
        cx,
        "agents",
        "Installed agents",
        Group::Agents,
        agents::page,
    );
    register_page(cx, "asks", "Asks you first", Group::Agents, asks::page);
    accounts::register(cx);
    machines::register(cx);
    first::register(cx);
    register_page(cx, "remote", "Network", Group::Connections, network::page);
    register_page(cx, "env", "Environments", Group::Connections, env::page);
    register_page(
        cx,
        "workspace",
        "Workspaces",
        Group::Connections,
        workspace::page,
    );
    register_page(cx, "sharing", "Sharing", Group::Section, sharing::page);
    register_page(cx, "skills", "Skills", Group::Section, skills::page);
    register_page(
        cx,
        "worktrees",
        "Worktrees",
        Group::Section,
        worktrees::page,
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "settings",
            since: "0.9.0",
            welcome: true,
            order: 110,
            title: "Settings",
            steps: vec![crate::tour::Step {
                target: "rail.settings",
                title: "Settings & Help",
                body: "Configure themes, keymaps, agents, remote hosts, and restart tours anytime from Help.",
                chord: Some(crate::tour::Chord::Action("app.settings")),
                prepare: Some(crate::tour::prepare_overview),
            }],
        },
    );
    agents::tours::register_tours(
        cx,
        |w, cx| {
            crate::tour::prepare_overview(w, cx);
            window::show_menu(w, cx);
        },
        |w, cx| {
            window::close_overlay(w, cx);
            if let Some(p) = crate::tour::active_target(cx).and_then(|target| {
                detached_core::adapters::PROVIDERS
                    .into_iter()
                    .find(|p| p.name_anchor == Some(target))
            }) {
                open_agent(Workspace::get(cx).scope().clone(), p.id, w, cx);
            }
        },
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "project-settings",
            since: "0.9.4",
            welcome: false,
            order: 30,
            title: "Project and workspace settings",
            steps: vec![
                crate::tour::Step {
                    target: "settings.nav.workspace",
                    title: "One page for the workspace",
                    body: "Workspaces gathers the repositories, the knowledge base and what Councils may trust.",
                    chord: Some(crate::tour::Chord::Action("app.settings")),
                    prepare: Some(|w, cx| crate::tour::prepare_settings("workspace", w, cx)),
                },
                crate::tour::Step {
                    target: "settings.nav.filter",
                    title: "Projects in Settings",
                    body: "Each repository has a page under Repositories. Search here by page, setting or repository name, or run \"Project Settings…\" from Find Action.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("project", w, cx)),
                },
                crate::tour::Step {
                    target: "project.overview",
                    title: "Everything for one project",
                    body: "Accounts, worktrees, env profiles, processes, hidden files, skills, and sharing live together on the project page, with a Changed badge on sections that differ from defaults.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("project", w, cx)),
                },
            ],
        },
    );
    let mut regs = crate::appearance::register(cx);
    regs.push(crate::actions::register_when(
        cx,
        "settings.project",
        "Repository Settings…",
        crate::actions::Group::View,
        |cx| {
            crate::dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty()
        },
        |w, cx| {
            ui::overlay::close(w, cx);
            crate::dock::with_active_repo(
                "Choose project for settings",
                |repo, _, cx| open_project(cx, repo),
                w,
                cx,
            );
        },
    ));
    regs
}
