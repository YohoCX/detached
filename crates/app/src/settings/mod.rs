//! Settings: they take the whole window, short pages in five groups.

mod accounts;
mod agents;
mod alerts;
mod api;
mod appearance;
mod asks;
mod check;
mod cli;
mod env;
mod ground;
mod host;
mod log;
mod nav;
mod project;
mod screen;
mod sharing;
mod skills;
mod updates;
mod workspace;
mod worktrees;

const REPOSITORIES_PAGE: &str = "repositories";
const REPOSITORY_TARGET: &str = "repository";

use std::collections::HashSet;

use gpui_kit::{App, AppContext, Entity, EntityId, EventEmitter, Global, WindowId};
use kernel::calls::Scope;
use kernel::own::owned;
use kernel::workspace::Workspace;

pub(crate) use accounts::mark_refused as mark_token_refused;
pub use alerts::{Tell, answers_over_apps, tell};
pub use api::*;
pub use nav::found_by;
pub(crate) use nav::holds;
pub(crate) use project::{ABOUT as AGENTS_WORK, agents_may_work, let_agents_work};
pub use sharing::tab as sharing_tab;
pub(crate) use updates::restart_asking;
pub(crate) use worktrees::{
    Owner, register_close_shells, remove_member, remove_worktrees, remove_worktrees_of,
    tab as worktrees_tab, take_out, worktree_owner,
};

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
    /// The skills of a repository, among what it has of its own.
    Skills(String),
    Agent {
        scope: Scope,
        provider: &'static str,
        log_in: bool,
    },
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

fn current_repo_target(cx: &App) -> Option<RepoTarget> {
    let pinned = owned::<Entity<PinnedRepo>>(cx)?;
    Some(pinned.read(cx).target.clone())
}

fn set_repo_target(target: RepoTarget, cx: &mut App) {
    if let Some(p) = owned::<Entity<PinnedRepo>>(cx).cloned() {
        p.update(cx, |p, cx| {
            if p.target != target {
                p.target = target;
                cx.notify();
            }
        });
    }
}

fn set_active_pages(pages: HashSet<EntityId>, cx: &mut App) {
    if let Some(p) = owned::<Entity<PinnedRepo>>(cx).cloned() {
        p.update(cx, |p, _| p.active_pages = pages);
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    nav::bind_keys(cx);
    let opener = cx.new(|_| Opener);
    cx.set_global(GlobalOpener(opener));
    cx.set_global(crate::notices::LeaveSettings(close_in));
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
    register_page(cx, "env", "Environments", Group::Connections, env::page);
    crate::seen::on::<env::Page>(env::Page::set_seen, cx);
    register_page(
        cx,
        REPOSITORIES_PAGE,
        "Repositories",
        Group::Repositories,
        project::page,
    );
    crate::seen::on::<project::Page>(project::Page::set_seen, cx);
    register_page(
        cx,
        "workspace",
        "Workspaces",
        Group::Repositories,
        workspace::page,
    );
    let mut regs = crate::appearance::register(cx);
    regs.push(crate::actions::register_when(
        cx,
        "settings.project",
        |cx| {
            crate::dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty()
        },
        |w, cx| {
            window::sink(w, cx);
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
