//! What can be done with a repository, a folder of them, and all of them.

use detached_core::api;
use gpui_kit::{App, ClipboardItem, Window};
use kernel::blocking;
use kernel::calls::{Scope, WorkspaceEdit};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::controls::{Item, Menu, item, menu};

use super::rows::{Row, can_fast_forward};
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

/// Where a folder can be opened, and its path.
fn places(path: &str, local: bool) -> Item {
    let (open, shell, copy) = (path.to_owned(), path.to_owned(), path.to_owned());
    let finder = item("open", FILE_MANAGER).on_click(move |_, cx| open_folder(open.clone(), cx));
    let terminal = item("terminal", "Terminal").on_click(move |w, cx| {
        dock::terminal_below_in(Some(shell.clone()), w, cx);
    });
    let copy = item("copy-path", "Copy path").on_click(move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
    });
    match local {
        true => item("open-in", "Open in").inside(menu().item(finder).item(terminal).item(copy)),
        false => copy,
    }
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
        .item(item("pull", "Pull").on_click(sync(Kind::Pull)))
        .item(match row.read_only {
            true => compare(repo()),
            false => item("branch", "Branches").inside(branches(&scope, &row.path)),
        })
        .item(places(&row.path, scope.id().is_local()))
        .line();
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

fn compare(repo: String) -> Item {
    item("compare", "Compare with the main branch").on_click(move |w, cx| {
        Repo::update(cx, &repo, |r, cx| {
            r.compare.get_or_insert_default();
            cx.notify();
        });
        repository::open_tab(&repo, "changes", w, cx);
    })
}

fn branches(scope: &Scope, repo: &str) -> Menu {
    let open = |intent| {
        let repo = repo.to_owned();
        move |w: &mut Window, cx: &mut App| {
            branches::open_for(intent, Some(repo.clone()), w, cx);
        }
    };
    let (scope, trees, gone) = (scope.clone(), repo.to_owned(), repo.to_owned());
    menu()
        .item(item("branches", "Switch…").on_click(open(Intent::Checkout)))
        .item(item("new-branch", "New branch…").on_click(open(Intent::New)))
        .item(item("worktrees", "Worktrees…").on_click(move |_, cx| {
            settings::open_repo(cx, "worktrees", trees.clone());
        }))
        .line()
        .item(compare(repo.to_owned()))
        .item(
            item("prune", "Forget branches gone from the server")
                .on_click(move |_, cx| prune_in(scope.clone(), gone.clone(), cx)),
        )
}

/// The menu of a folder group.
pub(super) fn folder(path: &str, added: bool, cx: &mut App) -> Menu {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let repos: Vec<_> = w
        .repos()
        .iter()
        .filter(|r| in_folder(&r.path, path))
        .map(|r| r.path.clone())
        .collect();
    let pullable: Vec<_> = repos
        .iter()
        .filter(|p| {
            Repo::get(cx, p)
                .and_then(Repo::status)
                .is_some_and(can_fast_forward)
        })
        .cloned()
        .collect();
    let all_read_only = !repos.is_empty() && repos.iter().all(|r| w.is_read_only(r));
    let busy = State::global(cx).read(cx).sync.contains_key(scope.id());
    let (fetch_scope, fetch_repos) = (scope.clone(), repos.clone());
    let pull_scope = scope.clone();
    let pull_label = match pullable.len() {
        0 => "Pull all here".into(),
        n => format!("Pull all here ({n})"),
    };
    let can_pull = !busy && !pullable.is_empty();
    let gone = (scope.clone(), path.to_owned());
    let mut menu = menu()
        .item(
            item("fetch-folder", "Fetch all here")
                .disabled(busy || repos.is_empty())
                .on_click(move |_, cx| {
                    sync_repos_in(fetch_scope.clone(), Kind::Fetch, fetch_repos.clone(), cx);
                }),
        )
        .item(
            item("pull-folder", pull_label)
                .disabled(!can_pull)
                .on_click(move |_, cx| {
                    sync_repos_in(pull_scope.clone(), Kind::Pull, pullable.clone(), cx);
                }),
        )
        .item(places(path, scope.id().is_local()));
    if added {
        menu = menu
            .item(
                item("read-only", "Read only")
                    .checked(all_read_only)
                    .on_click(read_only(scope, path.to_owned(), all_read_only)),
            )
            .line()
            .item(
                item("remove-folder", "Remove the folder from the list")
                    .danger()
                    .on_click(move |_, cx| {
                        edit(&gone.0, WorkspaceEdit::RemoveFolder(gone.1.clone()), cx)
                    }),
            );
    }
    menu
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
