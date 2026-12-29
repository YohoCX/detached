//! What can be done with a repository, a folder of them, and all of them.

use gpui_kit::{App, ClipboardItem, SharedString, Window};
use kernel::calls::{Scope, WorkspaceEdit};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{Item, Menu, button, item, menu};
use kit::patterns::{ListRow, list_row};

use super::can_pull;
use super::rows::Row;
use crate::keymap::act_item;
use crate::repos::branches::{self, Intent};
use crate::repos::sync::{Kind, families, prune_in, prune_repos_in, sync_one_in, sync_repos_in};
use crate::repos::{State, repository, start_mission, take_off, workspace_then};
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

fn put_back(path: String, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let workspace = scope.id().workspace.clone();
    edit(&scope, WorkspaceEdit::IncludeRepo { workspace, path }, cx);
}

pub(super) fn removed_row(row: &Row, local: bool, missing: bool) -> ListRow {
    let (path, shown) = (row.path.clone(), crate::util::shown_path(&row.path, local));
    let label = if missing { "Forget" } else { "Put back" };
    let act = button("put-back", label)
        .quiet()
        .on_click(move |_, _, cx| put_back(path.clone(), cx));
    let item = list_row(
        SharedString::from(format!("repository:{}", row.path)),
        row.name.clone(),
    )
    .tone(Tone::Dim)
    .tip(row.path.clone())
    .aside(shown)
    .action(act);
    match missing {
        true => item.under("Not on disk"),
        false => item,
    }
}

fn read_only(scope: Scope, path: String, now: bool) -> impl Fn(&mut Window, &mut App) + 'static {
    move |_, cx| {
        let (path, read_only) = (path.clone(), !now);
        edit(&scope, WorkspaceEdit::SetReadOnly { path, read_only }, cx);
    }
}

/// Adds where a folder can be opened, and its path.
fn places(all: Menu, path: &str, local: bool) -> Menu {
    let (open, shell, copy) = (path.to_owned(), path.to_owned(), path.to_owned());
    let finder = item("open", FILE_MANAGER)
        .on_click(move |_, cx| crate::util::open_folder(open.clone().into(), cx));
    let terminal = item("terminal", "Terminal").on_click(move |w, cx| {
        dock::terminal_below_in(Some(shell.clone()), w, cx);
    });
    let copy = item("copy-path", "Copy path").on_click(move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
    });
    let inside = match local {
        true => menu().item(finder).item(terminal),
        false => menu().item(terminal),
    };
    all.item(item("open-in", "Open in").inside(inside))
        .item(copy)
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
        });
    menu = places(menu, &row.path, scope.id().is_local()).line();
    let project = repo();
    let remove = {
        let (scope, repo) = (scope.clone(), repo());
        move |_: &mut Window, cx: &mut App| {
            take_off(&scope, repo.clone(), cx);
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
            r.compare = Some(String::new());
            cx.notify();
        });
        repository::open_tab_anew(&repo, "changes", w, cx);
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
        .item(item("worktrees", "Worktrees").on_click(move |w, cx| {
            repository::open_tab(&trees, "worktrees", w, cx);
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
    let state = State::global(cx);
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let repos: Vec<_> = w
        .repos()
        .iter()
        .filter(|r| in_folder(&r.path, path))
        .collect();
    let pullable: Vec<_> = repos
        .iter()
        .filter(|r| can_pull(&r.path, cx))
        .map(|r| r.path.clone())
        .collect();
    let all_read_only = !repos.is_empty() && repos.iter().all(|r| w.is_read_only(&r.path));
    let busy = state.read(cx).sync.contains_key(scope.id());
    let fetch_repos = families(w, repos.iter().copied());
    let (fetch_scope, pull_scope) = (scope.clone(), scope.clone());
    let pull_label = match pullable.len() {
        0 => "Pull all here".into(),
        n => format!("Pull all here ({n})"),
    };
    let off = |none: bool| match (busy, none) {
        (true, _) => Some("busy"),
        (_, true) => Some("nothing to do"),
        _ => None,
    };
    let gone = (scope.clone(), path.to_owned());
    let mut menu = menu()
        .item(
            item("fetch-folder", "Fetch all here")
                .grey(off(fetch_repos.is_empty()))
                .on_click(move |_, cx| {
                    sync_repos_in(fetch_scope.clone(), Kind::Fetch, fetch_repos.clone(), cx);
                }),
        )
        .item(
            item("pull-folder", pull_label)
                .grey(off(pullable.is_empty()))
                .on_click(move |_, cx| {
                    sync_repos_in(pull_scope.clone(), Kind::Pull, pullable.clone(), cx);
                }),
        );
    menu = places(menu, path, scope.id().is_local());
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
                    .on_click(move |_, cx| take_off(&gone.0, gone.1.clone(), cx)),
            );
    }
    menu
}

/// The menu of the whole page.
pub(super) fn all(cx: &mut App) -> Menu {
    let state = State::global(cx);
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let off = (!scope.is_connected()).then_some("Its machine is not connected");
    let busy = state.read(cx).sync.contains_key(scope.id());
    let mine = families(w, w.repos().iter().filter(|r| !r.read_only));
    let no_prune = off
        .or_else(|| busy.then_some("busy"))
        .or_else(|| w.repos().is_empty().then_some("no repositories"))
        .or_else(|| mine.is_empty().then_some("all are read only"));
    let (prune, again) = (scope.clone(), scope);
    menu()
        .item(
            item("prune-all", "Forget branches gone from the servers")
                .grey(no_prune)
                .on_click(move |_, cx| prune_repos_in(prune.clone(), mine.clone(), cx)),
        )
        .item(
            item("look-again", "Look for repositories again")
                .grey(off)
                .on_click(move |_, cx| edit(&again, WorkspaceEdit::Refresh, cx)),
        )
        .line()
        .item(act_item("session.adopt", "Adopt worktrees…", cx).grey(off))
}
