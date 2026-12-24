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
use kernel::workspace::Workspace;

pub use alerts::{Tell, tell};
pub use api::*;
pub(crate) use updates::restart_asking;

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
        log_in: bool,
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
    register_page(cx, "env", "Environments", Group::Connections, env::page);
    register_page(
        cx,
        REPOSITORIES_PAGE,
        "Repositories",
        Group::Repositories,
        project::page,
    );
    register_page(
        cx,
        "workspace",
        "Workspaces",
        Group::Repositories,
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
    let mut regs = crate::appearance::register(cx);
    regs.push(crate::actions::register_when(
        cx,
        "settings.project",
        "Repository settings…",
        crate::actions::Group::View,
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
