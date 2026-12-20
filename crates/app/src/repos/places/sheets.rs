//! Sessions drill-down screen and workspace/host management sheets for Places.

use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Focusable, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{Machine, Scope, ScopeId, WorkspaceEdit};
use kernel::places::{self as kplaces, SessionPlace};
use kernel::remote::LinkState;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen::{Row, Screen};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

use super::super::{State, workspace_then};
use super::{
    Hosts, Landing, SCREEN_ID, display_path, host_by_id, machine_name, open, open_new_session,
    open_target, remote, shell, workspace_folders, workspace_name,
};
use crate::util::{count_label, in_folder};
use crate::{dock, terminal};

fn base_screen(title: impl Into<SharedString>, cx: &mut App) -> Screen {
    Screen::new(SCREEN_ID, title)
        .picker()
        .list_first()
        .action("workspace.switch")
        .watch(&Hosts::global(cx))
        .watch(&remote::ports::Forwards::global(cx))
        .watch(&Settings::global(cx))
        .watch(&Workspace::global(cx))
        .watch(&Waiting::global(cx))
}

pub(super) fn sessions_screen(
    machine: Machine,
    workspace: String,
    initial_query: String,
    cx: &mut App,
) -> Screen {
    let target = ScopeId {
        machine: machine.clone(),
        workspace: workspace.clone(),
    };
    let loaded = Workspace::get(cx).loaded_in(&target);
    let title = format!(
        "{} ▸ {}",
        machine_name(&machine, cx),
        workspace_name(&machine, &workspace, cx)
    );
    let mut screen = base_screen(title, cx)
        .empty("Nothing here yet.")
        .open_label("Open");
    if !initial_query.is_empty() {
        screen = screen.query(initial_query);
    }
    if !loaded {
        let res = kplaces::sessions(cx, machine.clone(), workspace.clone());
        let holder = cx.new(|cx| Interest::view(res.clone(), cx));
        screen = screen.watch(&res).watch(&holder);
    }
    let sessions_target = target.clone();
    let folders_target = target.clone();
    let repos_target = target.clone();
    let new_target = target;
    screen = screen
        .section("Sessions", move |cx| session_rows(&sessions_target, cx))
        .section("Folders", move |cx| {
            workspace_folder_rows(&folders_target, cx)
        });
    if loaded || new_target.is_local() {
        screen = screen.section("Repositories", move |cx| {
            workspace_repo_rows(&repos_target, cx)
        });
    }
    screen.screen_key("n", "New session", move |w, cx| {
        open_new_session(new_target.clone(), w, cx);
    })
}

fn workspace_folder_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let Some(folders) = workspace_folders(target, cx) else {
        return vec![];
    };
    let ws = Workspace::get(cx);
    let loaded = ws.loaded_in(target);
    let repos = ws.repos_in(target);
    folders
        .into_iter()
        .enumerate()
        .map(|(i, folder)| {
            let label = display_path(&folder, target.is_local());
            let open_target = target.clone();
            let mut row = Row::new(label)
                .id(format!("ws.folder:{i}"))
                .open(move |win, cx| open(open_target.clone(), None, win, cx));
            if loaded {
                let norm = folder.trim_end_matches(['/', '\\']);
                let mains: HashSet<&str> = repos
                    .iter()
                    .filter(|r| r.worktree_of.is_none() && in_folder(&r.path, norm))
                    .map(|r| r.path.as_str())
                    .collect();
                let wts = repos
                    .iter()
                    .filter(|r| r.worktree_of.as_deref().is_some_and(|m| mains.contains(m)))
                    .count();
                let mut detail = count_label(mains.len(), "repo", "repos");
                if wts > 0 {
                    detail.push_str(&format!(" · {}", count_label(wts, "worktree", "worktrees")));
                }
                row = row.detail(detail);
            }
            row
        })
        .collect()
}

fn workspace_repo_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let repos = Workspace::get(cx).repos_in(target);
    repos
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .enumerate()
        .map(|(i, r)| {
            let wts = repos
                .iter()
                .filter(|wt| wt.worktree_of.as_deref() == Some(r.path.as_str()))
                .count();
            let mut detail = display_path(&r.path, target.is_local());
            if wts > 0 {
                detail.push_str(&format!(" · {}", count_label(wts, "worktree", "worktrees")));
            }
            let open_target = target.clone();
            let repo_path = r.path.clone();
            Row::new(r.name.clone())
                .id(format!("ws.repo:{i}"))
                .detail(detail)
                .open(move |win, cx| open_repo(open_target.clone(), repo_path.clone(), win, cx))
        })
        .collect()
}

fn open_repo(target: ScopeId, repo: String, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    open_target(target, Landing::Repo(repo), Some(window), cx);
}

fn session_rows(target: &ScopeId, cx: &App) -> Vec<Row> {
    let Some(list) = kplaces::loaded_sessions(cx, target) else {
        return vec![];
    };
    let w = Workspace::get(cx);
    let active_here = w.scope().id() == target;
    let active_session = w.session_id();
    let mut rows: Vec<Row> = list
        .into_iter()
        .map(|s| session_row(target, s, active_here, active_session))
        .collect();
    let new_target = target.clone();
    rows.push(
        Row::new("+ New session…")
            .id("places.newSession")
            .chord("n")
            .open(move |win, cx| {
                open_new_session(new_target.clone(), win, cx);
            }),
    );
    rows
}

fn session_row(target: &ScopeId, s: SessionPlace, active_here: bool, active_session: &str) -> Row {
    let detail = session_detail(&s);
    let open_target = target.clone();
    let sid = s.id.clone();
    let mut row = Row::new(s.name)
        .id(format!("session:{}", s.id))
        .open(move |win, cx| open(open_target.clone(), Some(sid.clone()), win, cx));
    if !detail.is_empty() {
        row = row.detail(detail);
    }
    if s.asks > 0 {
        row = row.signal(Signal::Wait);
    } else if s.working > 0 {
        row = row.signal(Signal::Pulse);
    } else if active_here && active_session == s.id {
        row = row.signal(Signal::Ready);
    }
    row
}

pub(super) fn session_detail(s: &SessionPlace) -> String {
    let mut parts = Vec::new();
    if s.mission {
        parts.push("Mission".into());
    }
    if s.asks > 0 {
        parts.push(format!("Needs you ({})", s.asks));
    } else if s.working > 0 {
        parts.push(format!("Working {}", s.working));
    }
    parts.join(" · ")
}

pub(super) fn open_machine_terminal(machine: &Machine, window: &mut Window, cx: &mut App) {
    match machine {
        Machine::Local => {
            overlay::close(window, cx);
            if !Workspace::get(cx).scope().id().is_local() {
                remote::switch_to_local(cx);
            }
            shell::enter_session(window, cx);
            terminal::open_local(window, cx);
        }
        Machine::Host(host_id) => {
            let Some(host) = host_by_id(host_id, cx).filter(|h| h.state == LinkState::Online)
            else {
                return;
            };
            overlay::close(window, cx);
            remote::switch_to_host(host.remote, cx);
            shell::enter_session(window, cx);
            terminal::open_current(None, window, cx);
        }
    }
}

fn edit_scope(machine: &Machine, cx: &App) -> Option<Scope> {
    match machine {
        Machine::Local => Some(Scope::local(
            Workspace::get(cx).local_id().workspace.clone(),
        )),
        Machine::Host(id) => host_by_id(id, cx).map(|h| h.remote.read(cx).scope().clone()),
    }
}

pub(super) fn open_new_workspace(machine: Machine, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Workspace name"));
    let focus = input.read(cx).focus_handle(cx);
    let submit_input = input.clone();
    let submit_machine = machine.clone();
    let submit = move |window: &mut Window, cx: &mut App| {
        let name = submit_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let Some(scope) = edit_scope(&submit_machine, cx) else {
            return;
        };
        let win = window.window_handle();
        let target_machine = submit_machine.clone();
        workspace_then(
            &scope,
            WorkspaceEdit::Save { name, from: None },
            cx,
            move |id, cx| {
                if let Some(id) = id {
                    let target = ScopeId {
                        machine: target_machine,
                        workspace: id,
                    };
                    let _ = win.update(cx, |_, window, cx| open(target, None, window, cx));
                }
            },
        )
        .detach();
    };
    let enter_submit = submit.clone();
    let enter_win = window.window_handle();
    let sub = cx.subscribe(&input, move |_, e: &InputEvent, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            let _ = enter_win.update(cx, |_, window, cx| enter_submit(window, cx));
        }
    });
    let holder = cx.new(|_| sub);
    let body_input = input.clone();
    let primary_submit = submit.clone();
    let btn_submit = submit;
    let layer = Layer::new(
        "places.new",
        format!("New workspace · {}", machine_name(&machine, cx)),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let _keep = &holder;
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::input(&body_input, cx)
                        .id("places.new.input")
                        .aria_label("Workspace name"),
                )
                .into_any_element()
        },
    )
    .focus(focus)
    .primary(primary_submit)
    .footer(move |_, cx| {
        let s = btn_submit.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.new.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::primary_button("places.new.submit", "Create", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| s(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

pub(super) fn open_rename_workspace(
    machine: Machine,
    ws_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let current_name = workspace_name(&machine, &ws_id, cx);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current_name.clone()));
    input.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    let focus = input.read(cx).focus_handle(cx);
    let submit_input = input.clone();
    let submit_machine = machine.clone();
    let submit_id = ws_id.clone();
    let submit = move |window: &mut Window, cx: &mut App| {
        let to = submit_input.read(cx).value().trim().to_owned();
        if to.is_empty() || to == current_name {
            overlay::back(window, cx);
            return;
        }
        let Some(scope) = edit_scope(&submit_machine, cx) else {
            return;
        };
        let edit = WorkspaceEdit::Save {
            name: to,
            from: Some(submit_id.clone()),
        };
        let win = window.window_handle();
        workspace_then(&scope, edit, cx, move |_, cx| {
            let _ = win.update(cx, |_, w, cx| overlay::back(w, cx));
        })
        .detach();
    };
    let enter_submit = submit.clone();
    let enter_win = window.window_handle();
    let sub = cx.subscribe(&input, move |_, e: &InputEvent, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            let _ = enter_win.update(cx, |_, window, cx| enter_submit(window, cx));
        }
    });
    let holder = cx.new(|_| sub);
    let body_input = input.clone();
    let primary_submit = submit.clone();
    let btn_submit = submit;
    let layer = Layer::new(
        "places.rename",
        "Rename workspace",
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let _keep = &holder;
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::input(&body_input, cx)
                        .id("places.rename.input")
                        .aria_label("Workspace name"),
                )
                .into_any_element()
        },
    )
    .focus(focus)
    .primary(primary_submit)
    .footer(move |_, cx| {
        let s = btn_submit.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.rename.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::primary_button("places.rename.submit", "Rename", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| s(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

pub(super) fn open_delete_workspace(
    machine: Machine,
    ws_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let name = workspace_name(&machine, &ws_id, cx);
    let confirm_machine = machine.clone();
    let confirm_id = ws_id.clone();
    let confirm = move |window: &mut Window, cx: &mut App| {
        delete_workspace(confirm_machine.clone(), confirm_id.clone(), window, cx);
    };
    let primary_confirm = confirm.clone();
    let title = format!("Delete {name}?");
    let layer = Layer::new(
        "places.delete",
        title,
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            div()
                .text_size(text::body())
                .text_color(theme(cx).muted)
                .child("Its folders stay on disk.")
                .into_any_element()
        },
    )
    .primary(primary_confirm)
    .footer(move |_, cx| {
        let c = confirm.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.delete.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::danger_button("places.delete.confirm", "Delete", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| c(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

fn delete_workspace(machine: Machine, id: String, window: &mut Window, cx: &mut App) {
    let Some(scope) = edit_scope(&machine, cx) else {
        return;
    };
    let removed = ScopeId {
        machine: machine.clone(),
        workspace: id.clone(),
    };
    let tabs = dock::tabs_in(&removed, cx);
    let terminals: Vec<_> = tabs
        .iter()
        .filter(|t| {
            matches!(t.read(cx).doc, kernel::doc::Doc::Terminal { id, .. }
            if removed.is_local() && !t.read(cx).archived() && terminal::docked(id, cx))
        })
        .map(|t| t.read(cx).title(cx).to_string())
        .collect();
    if !terminals.is_empty() {
        kernel::activity::say(
            format!("Close its terminal tabs first: {}", terminals.join(", ")),
            true,
            cx,
        );
        overlay::back(window, cx);
        return;
    }
    let fallback = Settings::in_scope(cx, scope.id())
        .and_then(|s| {
            s.workspaces
                .iter()
                .find(|w| w.id != id)
                .map(|w| w.id.clone())
        })
        .unwrap_or_default();
    let win = window.window_handle();
    workspace_then(&scope, WorkspaceEdit::Remove(id), cx, move |_, cx| {
        let _ = win.update(cx, |_, window, cx| {
            dock::forget_workspace_in(&removed, window, cx);
            if !removed.is_local() && Workspace::get(cx).scope().id() == &removed {
                open(
                    ScopeId {
                        machine: removed.machine.clone(),
                        workspace: fallback,
                    },
                    None,
                    window,
                    cx,
                );
            } else {
                overlay::back(window, cx);
            }
        });
        State::global(cx).update(cx, |state, _| state.hosts.remove(&removed));
    })
    .detach();
}

pub(super) fn open_remove_host(id: String, name: String, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let split = id.char_indices().nth(32).map_or(id.len(), |(i, _)| i);
    let (first, rest) = (id[..split].to_owned(), id[split..].to_owned());
    let confirm_id = id.clone();
    let confirm = move |window: &mut Window, cx: &mut App| {
        remote::remove_host(&confirm_id, window, cx);
        overlay::back(window, cx);
    };
    let primary_confirm = confirm.clone();
    let layer = Layer::new(
        "places.host.remove",
        format!("Remove {name}?"),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(theme(cx).muted)
                .child("Host ID")
                .child(div().font_family(mono(cx)).child(first.clone()))
                .when(!rest.is_empty(), |d| {
                    d.child(div().font_family(mono(cx)).child(rest.clone()))
                })
                .into_any_element()
        },
    )
    .primary(primary_confirm)
    .footer(move |_, cx| {
        let c = confirm.clone();
        div()
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("places.host.remove.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::danger_button("places.host.remove.confirm", "Remove host", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| c(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}
