//! Workspaces: each with its repositories and those that are only read.

use detached_core::settings::Workspace as Saved;
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{FieldEvent, FieldState, Menu, button, field, item, menu, menu_button};
use kit::patterns::{said, setting, settings, settings_page};
use kit::tokens::width;

use super::on_host;
use crate::repos::{self, workspace_then};
use crate::util::{repo_folders, shorten_home};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        Workspace::observe(cx, |_, cx| cx.notify()).detach();
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
            .detach();
        Page {
            naming: None,
            deleting: None,
        }
    })
    .into()
}

struct Page {
    /// The name being written, of the workspace with this id or of a new one.
    naming: Option<(Option<String>, Entity<FieldState>)>,
    /// The workspace that waits for a yes.
    deleting: Option<String>,
}

fn edit(scope: &Scope, edit: WorkspaceEdit, cx: &App) {
    workspace_then(scope, edit, cx, |_, _| {}).detach();
}

fn count(n: usize) -> String {
    match n {
        0 => "No folders".into(),
        1 => "1 folder".into(),
        n => format!("{n} folders"),
    }
}

impl Page {
    fn name(&mut self, of: Option<&Saved>, window: &mut Window, cx: &mut Context<Self>) {
        let name = of.map(|w| w.name.clone()).unwrap_or_default();
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Name")
                .default_value(name)
        });
        cx.subscribe(&field, |page, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                page.save_name(cx);
            }
        })
        .detach();
        field.update(cx, |f, cx| f.focus(window, cx));
        self.naming = Some((of.map(|w| w.id.clone()), field));
        cx.notify();
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some((from, field)) = self.naming.take() else {
            return;
        };
        let name = field.read(cx).value().trim().to_string();
        if !name.is_empty() {
            let scope = Workspace::get(cx).scope().clone();
            edit(&scope, WorkspaceEdit::Save { name, from }, cx);
        }
        cx.notify();
    }

    fn name_row(&self, field_: &Entity<FieldState>, cx: &Context<Self>) -> impl IntoElement {
        let new = self.naming.as_ref().is_some_and(|n| n.0.is_none());
        let name = if new { "New workspace" } else { "New name" };
        setting("settings.workspace.naming", name)
            .control(div().w(width::letters(30)).child(field(
                "settings.workspace.name",
                field_,
                "Name",
            )))
            .control(
                button("cancel", "Cancel")
                    .quiet()
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.naming = None;
                        cx.notify();
                    })),
            )
            .control(
                button("save", if new { "Create" } else { "Rename" })
                    .main()
                    .on_click(cx.listener(|page, _, _, cx| page.save_name(cx))),
            )
    }

    fn all(&self, all: &[Saved], scope: &Scope, cx: &Context<Self>) -> impl IntoElement + use<> {
        let now = scope.id().workspace.clone();
        let rows = all.iter().enumerate().map(|(n, w)| {
            let (open, gone, named) = (w.id.clone(), w.id.clone(), w.clone());
            let current = w.id == now;
            let about = match current {
                true => format!("{} · In use", count(w.folders.len())),
                false => count(w.folders.len()),
            };
            let row = setting(("settings.workspace.row", n), w.name.clone()).about(about);
            if self.deleting.as_ref() == Some(&w.id) {
                let scope = scope.clone();
                return row
                    .about("Its folders stay on the disk")
                    .control(
                        button("keep", "Keep it").on_click(cx.listener(|page, _, _, cx| {
                            page.deleting = None;
                            cx.notify();
                        })),
                    )
                    .control(button("confirm", "Delete").bad().on_click(cx.listener(
                        move |page, _, _, cx| {
                            page.deleting = None;
                            edit(&scope, WorkspaceEdit::Remove(gone.clone()), cx);
                            cx.notify();
                        },
                    )));
            }
            let rename = button("rename", "Rename").quiet().on_click(cx.listener(
                move |page, _, window, cx| {
                    page.name(Some(&named), window, cx);
                },
            ));
            let machine = scope.id().machine.clone();
            row.control(rename).when(!current, |row| {
                row.control(button("use", "Use").on_click(move |_, _, cx| {
                    let (machine, workspace) = (machine.clone(), open.clone());
                    repos::switch_only(ScopeId { machine, workspace }, cx)
                }))
                .control(button("delete", "Delete").quiet().on_click(cx.listener(
                    move |page, _, _, cx| {
                        page.deleting = Some(gone.clone());
                        cx.notify();
                    },
                )))
            })
        });
        settings()
            .children((self.naming.as_ref()).map(|(_, field)| self.name_row(field, cx)))
            .children(rows.collect::<Vec<_>>())
    }
}

/// The repositories that are only read, and a menu that adds one of the others.
fn bases(mains: &[&RepoInfo], scope: &Scope) -> impl IntoElement + use<> {
    let set = |scope: &Scope, path: &str, read_only: bool, cx: &App| {
        let path = path.to_owned();
        edit(scope, WorkspaceEdit::SetReadOnly { path, read_only }, cx);
    };
    let (read, others): (Vec<&RepoInfo>, Vec<&RepoInfo>) = mains.iter().partition(|r| r.read_only);
    let rows = read.into_iter().enumerate().map(|(n, r)| {
        let (scope, path) = (scope.clone(), r.path.clone());
        let remove = button("remove", "Remove").quiet();
        setting(("settings.workspace.base", n), r.name.clone())
            .about(shorten_home(&r.path))
            .control(remove.on_click(move |_, _, cx| set(&scope, &path, false, cx)))
    });
    let others: Vec<_> = others.into_iter().cloned().collect();
    let scope = scope.clone();
    let add = button("settings.workspace.base.add", "Add")
        .opens()
        .disabled(others.is_empty());
    let add = menu_button(add, move |_| {
        let folders = repo_folders(&others);
        let items = others.iter().enumerate().map(|(n, r)| {
            let (scope, path) = (scope.clone(), r.path.clone());
            let row = item(("settings.workspace.base.pick", n), r.name.clone())
                .on_click(move |_, cx| set(&scope, &path, true, cx));
            match folders.get(&r.path) {
                Some(folder) => row.place(folder.clone()),
                None => row,
            }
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
                    .about(shorten_home(&r.path))
                    .control(open)
            })
            .collect();
        let none = (repos.is_empty())
            .then(|| said("settings.workspace.empty", "No repositories yet", Tone::Dim));
        let add = button("settings.workspace.add", "Add a folder").on_click(|_, window, cx| {
            super::close(cx);
            repos::open_add(window, cx);
        });
        let repositories = settings()
            .title(format!("Repositories of {name}"))
            .action(add)
            .children(none)
            .children(repos);

        let removed: Vec<_> = (all.iter())
            .flat_map(|ws| ws.excluded_repos.iter().map(move |path| (ws, path)))
            .enumerate()
            .map(|(n, (ws, path))| {
                let (of, scope) = (ws.id.clone(), scope.clone());
                let to = path.clone();
                let back = button("restore", "Bring back").on_click(move |_, _, cx| {
                    let (workspace, path) = (of.clone(), to.clone());
                    edit(&scope, WorkspaceEdit::IncludeRepo { workspace, path }, cx);
                });
                setting(("settings.excluded", n), shorten_home(path))
                    .when(all.len() > 1, |row| row.about(ws.name.clone()))
                    .control(back)
            })
            .collect();

        let new = button("settings.workspace.new", "New workspace")
            .disabled(self.naming.is_some())
            .on_click(cx.listener(|page, _, window, cx| page.name(None, window, cx)));
        settings_page("settings.workspace", "Workspaces", [new])
            .children(host)
            .child(self.all(&all, &scope, cx))
            .child(repositories)
            .children((!mains.is_empty()).then(|| bases(&mains, &scope)))
            .when(!removed.is_empty(), |page| {
                page.child(settings().title("Taken off the list").children(removed))
            })
    }
}
