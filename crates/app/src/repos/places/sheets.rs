//! Naming a workspace, and what asks before one or a machine goes away.

use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Subscription, Window, div,
};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{Machine, Scope, ScopeId, WorkspaceEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::code;
use kit::controls::{FieldState, button, field};
use kit::input::Enter;
use kit::patterns::sheet;

use super::super::workspace_then;
use super::{host_by_id, list, machine_name, open, remote};
use crate::dock::{confirm_leave, forget_workspace_in, open_terminals};
use crate::pages;
use crate::window::{self, confirm};

const NAME: &str = "places.name";

/// To what it was asked from: Settings, or the list.
fn back(window: &mut Window, cx: &mut App) {
    match window::covered(window, cx) {
        true => window::sink(window, cx),
        false => list::show("", None, window, cx),
    }
}

enum Target {
    Workspace {
        machine: Machine,
        of: Option<String>,
    },
    Host(String),
}

/// The name of a workspace or host that is made or renamed.
struct Name {
    target: Target,
    title: SharedString,
    placeholder: &'static str,
    was: String,
    name: Entity<FieldState>,
    saving: bool,
    _seen: Subscription,
}

pub(crate) fn new_workspace(machine: Machine, window: &mut Window, cx: &mut App) {
    let title = format!("New workspace on {}", machine_name(&machine, cx));
    ask_name(
        Target::Workspace { machine, of: None },
        title,
        "Workspace name",
        "",
        window,
        cx,
    );
}

pub(crate) fn rename_workspace(
    machine: Machine,
    id: String,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    ask_name(
        Target::Workspace {
            machine,
            of: Some(id),
        },
        format!("Rename {name}"),
        "Workspace name",
        name,
        window,
        cx,
    );
}

pub(super) fn rename_host(id: String, name: &str, window: &mut Window, cx: &mut App) {
    ask_name(
        Target::Host(id),
        format!("Rename {name}"),
        "Machine name",
        name,
        window,
        cx,
    );
}

fn ask_name(
    target: Target,
    title: String,
    placeholder: &'static str,
    was: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| {
        let name = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder(placeholder)
                .default_value(was.to_owned())
        });
        name.update(cx, |name, cx| name.select_all(window, cx));
        Name {
            _seen: cx.observe(&name, |_, _, cx| cx.notify()),
            target,
            title: title.into(),
            placeholder,
            was: was.to_owned(),
            name,
            saving: false,
        }
    });
    window::float(NAME, form, window, cx);
}

impl Name {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() || self.saving {
            return;
        }
        if name == self.was {
            return window::sink(window, cx);
        }
        let (machine, of) = match &self.target {
            Target::Host(id) => {
                remote::rename_host(id, name, cx);
                return window::sink(window, cx);
            }
            Target::Workspace { machine, of } => (machine.clone(), of.clone()),
        };
        let Some(scope) = edit_scope(&machine, cx) else {
            return;
        };
        let handle = window.window_handle();
        let new = of.is_none();
        let sheet = cx.entity_id();
        let was = (
            Workspace::get(cx).scope().id().clone(),
            pages::current(window, cx),
            window::covered(window, cx),
        );
        let label = name.clone();
        let edit = WorkspaceEdit::Save { name, from: of };
        let saved = workspace_then(&scope, edit, cx, move |id, cx| {
            _ = handle.update(cx, |_, window, cx| {
                let waits = window::sink_it(sheet, window, cx);
                let here = waits
                    && (
                        Workspace::get(cx).scope().id().clone(),
                        pages::current(window, cx),
                        window::covered(window, cx),
                    ) == was;
                if let Some(workspace) = id.filter(|_| new) {
                    let target = ScopeId { machine, workspace };
                    if !here {
                        let open = ToastAction::Place {
                            scope: target,
                            session: None,
                        };
                        let notice = Notice {
                            title: format!("{label} is ready"),
                            action: Some(("Open".into(), open)),
                            duration_ms: Some(10_000),
                            ..Notice::default()
                        };
                        kernel::activity::notify(notice, cx);
                    } else if window::covered(window, cx) {
                        super::switch_only(target, cx);
                    } else {
                        open(target, None, window, cx);
                    }
                }
            });
        });
        self.saving = true;
        kernel::spawn_entity(cx, async move |this, cx| {
            saved.await;
            _ = this.update(cx, |this, cx| {
                this.saving = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Name {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.name.read(cx).value().trim().is_empty();
        let go = match &self.target {
            Target::Workspace { of: None, .. } => "Create",
            _ => "Rename",
        };
        let face = sheet(NAME, self.title.clone(), |w, cx| window::sink(w, cx))
            .first(&self.name.focus_handle(cx))
            .child(field("places.name.field", &self.name, self.placeholder))
            .act(button("places.name.cancel", "Cancel").on_click(|_, window, cx| back(window, cx)))
            .act(
                button("places.name.go", go)
                    .main()
                    .busy(self.saving)
                    .grey(empty.then_some("Give it a name first"))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        div()
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.save(window, cx);
                cx.stop_propagation();
            }))
            .child(face)
    }
}

fn edit_scope(machine: &Machine, cx: &App) -> Option<Scope> {
    match machine {
        Machine::Local => {
            let id = Workspace::get(cx).local_id().workspace.clone();
            Some(Scope::local(id))
        }
        Machine::Host(id) => Some(host_by_id(id, cx)?.remote.read(cx).scope().clone()),
    }
}

pub(crate) fn delete_workspace(
    machine: Machine,
    id: String,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let target = ScopeId {
        machine,
        workspace: id,
    };
    let go = move |window: &mut Window, cx: &mut App| delete(target.clone(), window, cx);
    let says = "Its missions leave the list; its folders stay on the disk.";
    confirm(
        "places.delete",
        format!("Delete {name}?"),
        says,
        ("Delete", go),
    )
    .on_cancel(back)
    .show(window, cx);
}

fn delete(target: ScopeId, window: &mut Window, cx: &mut App) {
    let terminals = open_terminals(&target, cx);
    if !terminals.is_empty() {
        kernel::activity::say(
            format!("Close its terminals first: {}", terminals.join(", ")),
            true,
            cx,
        );
        return;
    }
    confirm_leave(
        vec![target.clone()],
        Some(("Delete workspace and stop live work?", "Delete")),
        move |window, cx| {
            let Some(scope) = edit_scope(&target.machine, cx) else {
                return;
            };
            let id = target.workspace.clone();
            let settings = Settings::in_scope(cx, scope.id());
            let other = settings.and_then(|s| {
                s.workspaces
                    .iter()
                    .find(|w| w.id != id)
                    .map(|w| w.id.clone())
            });
            let handle = window.window_handle();
            let shown = !target.is_local() && Workspace::get(cx).scope().id() == &target;
            workspace_then(&scope, WorkspaceEdit::Remove(id), cx, move |_, cx| {
                handle
                    .update(cx, |_, window, cx| {
                        forget_workspace_in(&target, window, cx);
                        // Its machine may have told of it already, which sent the window home.
                        let at = Workspace::get(cx).scope().id();
                        if shown && (at == &target || at.is_local()) {
                            let next = ScopeId {
                                machine: target.machine.clone(),
                                workspace: other.unwrap_or_default(),
                            };
                            open(next, None, window, cx);
                        }
                    })
                    .ok();
            })
            .detach();
        },
        window,
        cx,
    );
}

pub(super) fn remove_host(id: String, name: String, window: &mut Window, cx: &mut App) {
    let shown = id.clone();
    let says = format!(
        "Its missions leave the menu. To connect again you need a new code from {name}. Its id:"
    );
    let go = move |window: &mut Window, cx: &mut App| remote::remove_host(&id, window, cx);
    confirm(
        "places.host.remove",
        format!("Disconnect {name}?"),
        says,
        ("Disconnect", go),
    )
    .below(move |_, _| code(shown.clone()).dim().wraps().into_any_element())
    .on_cancel(back)
    .show(window, cx);
}
