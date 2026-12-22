//! What can be done with a repository, a folder of them, and all of them.

use detached_core::api;
use gpui_kit::{App, ClipboardItem, Window};
use kernel::blocking;
use kernel::calls::{Scope, WorkspaceEdit};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::controls::{Menu, item, menu};

use super::rows::Row;
use crate::repos::branches::{self, Intent};
use crate::repos::sync::{Kind, prune_in, prune_repos_in, sync_one_in, sync_repos_in};
use crate::repos::{State, repository, start_mission, workspace_then};
use crate::util::in_folder;
use crate::{dock, settings};

const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "the file manager"
};

fn edit(scope: &Scope, edit: WorkspaceEdit, cx: &mut App) {
    workspace_then(scope, edit, cx, |_, _| {}).detach();
}

pub(super) fn put_back(path: String, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let workspace = scope.id().workspace.clone();
    edit(&scope, WorkspaceEdit::IncludeRepo { workspace, path }, cx);
}

fn read_only(scope: Scope, path: String, now: bool) -> impl Fn(&mut Window, &mut App) + 'static {
    move |_, cx| {
        let (path, read_only) = (path.clone(), !now);
        edit(&scope, WorkspaceEdit::SetReadOnly { path, read_only }, cx);
    }
}

fn places(menu: Menu, path: &str, local: bool) -> Menu {
    let (open, shell, copy) = (path.to_owned(), path.to_owned(), path.to_owned());
    let menu = match local {
        true => menu
            .item(
                item("open", format!("Open in {FILE_MANAGER}"))
                    .on_click(move |_, cx| open_folder(open.clone(), cx)),
            )
            .item(item("terminal", "Open a terminal").on_click(move |w, cx| {
                dock::terminal_below_in(Some(shell.clone()), w, cx);
            })),
        false => menu,
    };
    menu.item(item("copy-path", "Copy path").on_click(move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
    }))
}

fn open_folder(path: String, cx: &mut App) {
    let done = blocking::run(cx, move || api::open_folder(&path));
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}

/// The menu of a repository, on the list and on its own page.
pub(in crate::repos) fn repository(row: &Row, cx: &mut App) -> Menu {
    let scope = Workspace::get(cx).scope().clone();
    let repo = || row.path.clone();
    let sync = |kind| {
        let (scope, repo) = (scope.clone(), repo());
        move |_: &mut Window, cx: &mut App| sync_one_in(scope.clone(), kind, repo.clone(), cx)
    };
    let branches = |intent| {
        let repo = repo();
        move |w: &mut Window, cx: &mut App| {
            branches::open_for(intent, Some(repo.clone()), w, cx);
        }
    };
    let compare = {
        let repo = repo();
        move |w: &mut Window, cx: &mut App| {
            Repo::update(cx, &repo, |r, cx| {
                r.compare.get_or_insert_default();
                cx.notify();
            });
            repository::open_tab(&repo, "changes", w, cx);
        }
    };
    let mut menu = menu();
    if !row.read_only {
        let repo = repo();
        let start = item("new-mission", "New mission here");
        menu = menu
            .item(start.on_click(move |w, cx| start_mission(repo.clone(), w, cx)))
            .line();
    }
    menu = menu
        .item(item("fetch", "Fetch").on_click(sync(Kind::Fetch)))
        .item(item("pull", "Pull").on_click(sync(Kind::Pull)));
    if !row.read_only {
        let (scope, repo) = (scope.clone(), repo());
        let prune = item("prune", "Forget branches gone from the server");
        menu = menu.item(prune.on_click(move |_, cx| prune_in(scope.clone(), repo.clone(), cx)));
    }
    menu = menu
        .line()
        .item(item("compare", "Compare with the main branch").on_click(compare));
    if !row.read_only {
        let repo = repo();
        menu = menu
            .item(item("branches", "Branches…").on_click(branches(Intent::Checkout)))
            .item(item("new-branch", "New branch…").on_click(branches(Intent::New)))
            .item(item("worktrees", "Worktrees…").on_click(move |_, cx| {
                settings::open_repo(cx, "worktrees", repo.clone());
            }));
    }
    let project = repo();
    let remove = {
        let (scope, repo, solo) = (scope.clone(), repo(), row.solo);
        move |_: &mut Window, cx: &mut App| {
            let gone = match solo {
                true => WorkspaceEdit::RemoveFolder(repo.clone()),
                false => WorkspaceEdit::ExcludeRepo(repo.clone()),
            };
            edit(&scope, gone, cx);
        }
    };
    let menu = places(menu.line(), &row.path, scope.id().is_local()).line();
    menu.item(
        item("read-only", "Read only")
            .checked(row.read_only)
            .on_click(read_only(scope.clone(), repo(), row.read_only)),
    )
    .item(item("settings", "Settings…").on_click(move |_, cx| {
        settings::open_project(cx, project.clone());
    }))
    .line()
    .item(
        item("remove", "Remove from the list")
            .danger()
            .on_click(remove),
    )
}

/// The menu of an added folder.
pub(super) fn folder(path: &str, cx: &mut App) -> Menu {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let inside = w.repos().iter().filter(|r| in_folder(&r.path, path));
    let repos: Vec<_> = inside.map(|r| r.path.clone()).collect();
    let all_read_only = !repos.is_empty() && repos.iter().all(|r| w.is_read_only(r));
    let idle = !repos.is_empty() && !State::global(cx).read(cx).sync.contains_key(scope.id());
    let sync = |kind| {
        let (scope, repos) = (scope.clone(), repos.clone());
        move |_: &mut Window, cx: &mut App| {
            sync_repos_in(scope.clone(), kind, repos.clone(), cx);
        }
    };
    let gone = (scope.clone(), path.to_owned());
    let menu = menu()
        .item(
            item("fetch-folder", "Fetch all here")
                .disabled(!idle)
                .on_click(sync(Kind::Fetch)),
        )
        .item(
            item("pull-folder", "Pull all here")
                .disabled(!idle)
                .on_click(sync(Kind::Pull)),
        )
        .line();
    let menu = places(menu, path, scope.id().is_local()).line();
    menu.item(
        item("read-only", "Read only")
            .checked(all_read_only)
            .on_click(read_only(scope, path.to_owned(), all_read_only)),
    )
    .line()
    .item(
        item("remove-folder", "Remove the folder from the list")
            .danger()
            .on_click(move |_, cx| edit(&gone.0, WorkspaceEdit::RemoveFolder(gone.1.clone()), cx)),
    )
}

/// The menu of the whole page.
pub(super) fn all(cx: &mut App) -> Menu {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let paths = |writable: bool| -> Vec<String> {
        let some = w.repos().iter().filter(|r| !writable || !r.read_only);
        some.map(|r| r.path.clone()).collect()
    };
    let (every, mine) = (paths(false), paths(true));
    let idle = !every.is_empty() && !State::global(cx).read(cx).sync.contains_key(scope.id());
    let (fetch, prune, again) = (scope.clone(), scope.clone(), scope);
    menu()
        .item(
            item("fetch-all", "Fetch all")
                .disabled(!idle)
                .on_click(move |_, cx| {
                    sync_repos_in(fetch.clone(), Kind::Fetch, every.clone(), cx);
                }),
        )
        .item(
            item("prune-all", "Forget branches gone from the servers")
                .disabled(mine.is_empty())
                .on_click(move |_, cx| prune_repos_in(prune.clone(), mine.clone(), cx)),
        )
        .line()
        .item(
            item("look-again", "Look for repositories again")
                .on_click(move |_, cx| edit(&again, WorkspaceEdit::Refresh, cx)),
        )
}
