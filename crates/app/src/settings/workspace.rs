//! Workspaces: each with its repositories and those that are only read.

use detached_core::settings::Workspace as Saved;
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Subscription, Window,
    prelude::FluentBuilder,
};
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{Menu, button, item, menu, menu_button};
use kit::fmt::count;
use kit::patterns::{said, setting, settings, settings_page};

use super::{away, on_host};
use crate::actions;
use crate::repos::{self, workspace_then};
use crate::util::shown_path;

struct Page {
    _windows: Subscription,
}

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        Workspace::observe(cx, |_, cx| cx.notify()).detach();
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
            .detach();
        let me = cx.weak_entity();
        let _windows = kernel::workspace::observe_all(cx, move |cx| {
            me.update(cx, |_, cx| cx.notify()).ok();
        });
        Page { _windows }
    })
    .into()
}

fn edit(scope: &Scope, edit: WorkspaceEdit, cx: &App) {
    workspace_then(scope, edit, cx, |_, _| {}).detach();
}

fn folders(n: usize) -> String {
    match n {
        0 => "No folders".into(),
        n => count(n, "folder", "folders"),
    }
}

/// The workspaces of the machine of `scope`, marking the one here and any open in another window.
fn list(all: &[Saved], scope: &Scope, cx: &App) -> impl IntoElement + use<> {
    let off = away(scope);
    let rows = all.iter().enumerate().map(|(n, w)| {
        let target = ScopeId {
            machine: scope.id().machine.clone(),
            workspace: w.id.clone(),
        };
        let current = w.id == scope.id().workspace;
        let elsewhere = !current && crate::window::elsewhere(&target, cx).is_some();
        let count = folders(w.folders.len());
        let about = match (current, elsewhere) {
            (true, _) => format!("{count} · In use"),
            (false, true) => format!("{count} · In another window"),
            (false, false) => count,
        };
        let of = || (scope.id().machine.clone(), w.id.clone(), w.name.clone());
        let (renamed, deleted) = (of(), of());
        let use_label = if elsewhere { "Go to window" } else { "Use" };
        setting(("settings.workspace.row", n), w.name.clone())
            .about(about)
            .control(
                button("rename", "Rename")
                    .quiet()
                    .grey(off)
                    .on_click(move |_, window, cx| {
                        let (machine, id, name) = renamed.clone();
                        repos::rename_workspace(machine, id, &name, window, cx);
                    }),
            )
            .when(!current, |row| {
                row.control(
                    button("use", use_label)
                        .grey((!elsewhere).then_some(off).flatten())
                        .on_click(move |_, _, cx| {
                            repos::switch_only(target.clone(), cx);
                        }),
                )
                .control(button("delete", "Delete").quiet().grey(off).on_click(
                    move |_, window, cx| {
                        let (machine, id, name) = deleted.clone();
                        repos::delete_workspace(machine, id, &name, window, cx);
                    },
                ))
            })
    });
    settings().children(rows.collect::<Vec<_>>())
}

/// The repositories that are only read, and a menu that adds one of the others.
fn bases(mains: &[&RepoInfo], scope: &Scope) -> impl IntoElement + use<> {
    let off = away(scope);
    let set = |scope: &Scope, path: &str, read_only: bool, cx: &App| {
        let path = path.to_owned();
        edit(scope, WorkspaceEdit::SetReadOnly { path, read_only }, cx);
    };
    let (read, others): (Vec<&RepoInfo>, Vec<&RepoInfo>) = mains.iter().partition(|r| r.read_only);
    let rows = read.into_iter().enumerate().map(|(n, r)| {
        let (scope, path) = (scope.clone(), r.path.clone());
        let remove = button("remove", "Remove").quiet().grey(off);
        setting(("settings.workspace.base", n), r.name.clone())
            .about(shown_path(&r.path, scope.id().is_local()))
            .control(remove.on_click(move |_, _, cx| set(&scope, &path, false, cx)))
    });
    let others: Vec<_> = others.into_iter().cloned().collect();
    let scope = scope.clone();
    let add = button("settings.workspace.base.add", "Add")
        .opens()
        .grey(off.or_else(|| others.is_empty().then_some("All are there already")));
    let add = menu_button(add, move |_| {
        let items = others.iter().enumerate().map(|(n, r)| {
            let (scope, path) = (scope.clone(), r.path.clone());
            item(("settings.workspace.base.pick", n), r.name.clone())
                .on_click(move |_, cx| set(&scope, &path, true, cx))
        });
        items.fold(menu().search_over(8), Menu::item)
    });
    let head = setting("settings.workspace.bases", "Read-only repositories")
        .about("Agents read them, nothing writes to them")
        .control(add);
    settings().child(head).children(rows.collect::<Vec<_>>())
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let name = w.name(cx).unwrap_or("Workspace").to_owned();
        let saved = Settings::in_scope(cx, scope.id());
        let all = saved.map_or_else(Vec::new, |s| s.workspaces.clone());
        let host = on_host("settings.workspace.host", scope.id(), cx);

        let local = scope.id().is_local();
        let mains: Vec<_> = (w.repos().iter())
            .filter(|r| r.worktree_of.is_none())
            .collect();
        let repos: Vec<_> = (mains.iter().enumerate())
            .map(|(n, r)| {
                let path = r.path.clone();
                let open = button("open", "Settings")
                    .quiet()
                    .on_click(move |_, _, cx| super::open_project(cx, path.clone()));
                setting(("settings.workspace.repo", n), r.name.clone())
                    .about(shown_path(&r.path, local))
                    .control(open)
            })
            .collect();
        let none = (repos.is_empty())
            .then(|| said("settings.workspace.empty", "No repositories yet", Tone::Dim));
        let off = away(&scope);
        let add = button("settings.workspace.add", "Add a folder")
            .grey(off)
            .on_click(|_, window, cx| {
                super::close_in(window, cx);
                repos::open_add(window, cx);
            });
        let adopt = button("settings.workspace.adopt.go", "Adopt worktrees…")
            .grey(off)
            .on_click(|_, window, cx| {
                super::close_in(window, cx);
                actions::dispatch(window, cx, "session.adopt");
            });
        let adopt = setting("settings.workspace.adopt", "Worktrees you already have")
            .about("Makes a mission of them, each on its branch")
            .control(adopt);
        let repositories = settings()
            .title(format!("Repositories of {name}"))
            .action(add)
            .children(none)
            .children(repos)
            .child(adopt);

        let removed: Vec<_> = (all.iter())
            .flat_map(|ws| ws.excluded_repos.iter().map(move |path| (ws, path)))
            .filter(|(ws, path)| {
                ws.folders
                    .iter()
                    .any(|f| detached_core::any_path::inside(path, f).is_some())
            })
            .enumerate()
            .map(|(n, (ws, path))| {
                let (of, scope) = (ws.id.clone(), scope.clone());
                let to = path.clone();
                let target = ScopeId {
                    machine: scope.id().machine.clone(),
                    workspace: ws.id.clone(),
                };
                let missing = w.excluded_missing_in(&target, path);
                let label = if missing { "Forget" } else { "Put back" };
                let back = button("restore", label)
                    .when(missing, |b| b.quiet())
                    .grey(off)
                    .on_click(move |_, _, cx| {
                        let (workspace, path) = (of.clone(), to.clone());
                        edit(&scope, WorkspaceEdit::IncludeRepo { workspace, path }, cx);
                    });
                let about = match (all.len() > 1, missing) {
                    (true, true) => Some(format!("{} · Not on disk", ws.name)),
                    (true, false) => Some(ws.name.clone()),
                    (false, true) => Some("Not on disk".into()),
                    (false, false) => None,
                };
                setting(("settings.excluded", n), shown_path(path, local))
                    .when_some(about, |row, about| row.about(about))
                    .control(back)
            })
            .collect();

        let machine = scope.id().machine.clone();
        let new = button("settings.workspace.new", "New workspace")
            .grey(off)
            .on_click(move |_, window, cx| repos::new_workspace(machine.clone(), window, cx));
        settings_page("settings.workspace", "Workspaces", [new])
            .children(host)
            .child(list(&all, &scope, cx))
            .child(repositories)
            .children((!mains.is_empty()).then(|| bases(&mains, &scope)))
            .when(!removed.is_empty(), |page| {
                page.child(settings().title("Taken off the list").children(removed))
            })
    }
}
