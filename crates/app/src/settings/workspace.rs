//! Workspaces: each with its repositories, and for the one in use its knowledge base and what
//! Councils may trust.

use detached_core::settings::Workspace as Saved;
use detached_core::settings::repo_defaults::{self, DefaultEdit, TrustSetting};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, ScopeId, SettingsEdit, WorkspaceEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{FieldEvent, FieldState, button, field, toggle};
use kit::patterns::{said, setting, settings, settings_page};
use kit::tokens::width;

use super::{notice_failure, on_host};
use crate::repos::{self, workspace_then};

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

fn trust(scope: &Scope, workspace: String, trust: TrustSetting, cx: &mut App) {
    let edit = SettingsEdit::RepoDefault {
        workspace,
        edit: DefaultEdit::Trust(trust),
    };
    notice_failure(scope.edit_settings(cx, edit), cx);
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
    fn councils(
        &self,
        scope: &Scope,
        id: &str,
        name: &str,
        saved: Option<&detached_core::settings::Settings>,
    ) -> impl IntoElement + use<> {
        let current_trust = saved
            .map(|s| repo_defaults::defaults_of(s, id).trust)
            .unwrap_or_default();
        let forks = current_trust.trusted.then(|| {
            let (of, scope, cur) = (id.to_owned(), scope.clone(), current_trust.clone());
            let forks = toggle("settings.workspace.forks", "Include forks")
                .on(cur.forks)
                .on_change(move |on, _, cx| {
                    trust(
                        &scope,
                        of.clone(),
                        TrustSetting {
                            forks: on,
                            ..cur.clone()
                        },
                        cx,
                    );
                });
            setting("settings.workspace.forks.row", "Include forks")
                .about("Merge requests from forks too")
                .control(forks)
        });
        let (of, scope, cur) = (id.to_owned(), scope.clone(), current_trust);
        let trusted = toggle("settings.workspace.trust", "Council trust")
            .on(cur.trusted)
            .on_change(move |on, _, cx| {
                trust(
                    &scope,
                    of.clone(),
                    TrustSetting {
                        trusted: on,
                        ..cur.clone()
                    },
                    cx,
                );
            });
        settings()
            .title("Councils")
            .child(
                setting("settings.workspace.trust.row", format!("Trust {name}"))
                    .about("Councils over its repositories work without a sandbox")
                    .control(trusted),
            )
            .children(forks)
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let id = scope.id().workspace.clone();
        let name = w.name(cx).unwrap_or("Workspace").to_owned();
        let saved = Settings::in_scope(cx, scope.id());
        let all = saved.map_or_else(Vec::new, |s| s.workspaces.clone());
        let host = on_host("settings.workspace.host", scope.id(), cx);

        let mains = w.repos().iter().filter(|r| r.worktree_of.is_none());
        let repos: Vec<_> = (mains.enumerate())
            .map(|(n, r)| {
                let (path, read) = (r.path.clone(), r.path.clone());
                let read_only = r.read_only;
                let of = scope.clone();
                let base = toggle("knowledge", "Knowledge base")
                    .on(read_only)
                    .tip("Knowledge base: agents read it, nothing writes to it")
                    .on_change(move |read_only, _, cx| {
                        let path = read.clone();
                        edit(&of, WorkspaceEdit::SetReadOnly { path, read_only }, cx);
                    });
                setting(("settings.workspace.repo", n), r.name.clone())
                    .about(match read_only {
                        true => format!("{} · Knowledge base, only read", r.path),
                        false => r.path.clone(),
                    })
                    .control(
                        button("open", "Settings")
                            .quiet()
                            .on_click(move |_, _, cx| super::open_project(cx, path.clone())),
                    )
                    .control(base)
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
            .about("The switch makes one a knowledge base: agents read it, nothing writes to it")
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
                setting(("settings.excluded", n), path.clone())
                    .when(all.len() > 1, |row| row.about(ws.name.clone()))
                    .control(back)
            })
            .collect();

        let councils = self.councils(&scope, &id, &name, saved);

        let new = button("settings.workspace.new", "New workspace")
            .disabled(self.naming.is_some())
            .on_click(cx.listener(|page, _, window, cx| page.name(None, window, cx)));
        settings_page("settings.workspace", "Workspaces", [new])
            .children(host)
            .child(self.all(&all, &scope, cx))
            .child(repositories)
            .when(!removed.is_empty(), |page| {
                page.child(settings().title("Taken off the list").children(removed))
            })
            .child(councils)
    }
}
