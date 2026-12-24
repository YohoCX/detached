//! Deleting a mission from its menu: once asked, with what goes and what stays.

use detached_core::sessions::{Plan, Workset};
use gpui_kit::{
    AnyView, App, AppContext, Context, FocusHandle, Global, IntoElement, ParentElement, Render,
    Task, WeakEntity, Window, div,
};
use kernel::calls::{EditSession, Scope};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::small;
use kit::controls::button;
use kit::patterns::{banner, sheet};

use super::archive::{deletion, goes, said};
use super::away::{at_work, close_shells, in_sight, leave};
use super::provision;

#[derive(Default)]
struct Delete(Option<Ask>);

struct Ask {
    scope: Scope,
    set: Workset,
    /// None while the machine is asked.
    plan: Option<Plan>,
    error: Option<String>,
    busy: bool,
    cancel: FocusHandle,
    _task: Task<()>,
}

struct Shown(WeakEntity<Delete>);

impl Global for Shown {}

pub(super) fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Delete::default());
    cx.set_global(Shown(view.downgrade()));
    view.into()
}

pub(super) fn ask(set: &Workset, cx: &mut App) {
    if let Some(view) = cx.try_global::<Shown>().and_then(|s| s.0.upgrade()) {
        view.update(cx, |view, cx| view.ask(set.clone(), cx));
    }
}

impl Delete {
    fn ask(&mut self, set: Workset, cx: &mut Context<Self>) {
        if self.0.as_ref().is_some_and(|ask| ask.busy) {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let plans = scope.preview_delete(cx, vec![set.id.clone()]);
        let task = cx.spawn(async move |this, cx| {
            let plans = plans.await;
            _ = this.update(cx, |this, cx| {
                let Some(ask) = &mut this.0 else { return };
                match plans {
                    Ok(mut plans) => ask.plan = plans.pop(),
                    Err(e) => ask.error = Some(e.to_string()),
                }
                cx.notify();
            });
        });
        self.0 = Some(Ask {
            error: at_work(&scope, &set, None, cx),
            scope,
            set,
            plan: None,
            busy: false,
            cancel: cx.focus_handle(),
            _task: task,
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.0.as_ref().is_some_and(|ask| !ask.busy) {
            self.0 = None;
            cx.notify();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.0 else { return };
        ask.error = at_work(&ask.scope, &ask.set, None, cx);
        cx.notify();
        if ask.error.is_some() {
            return;
        }
        ask.busy = true;
        let (scope, id) = (ask.scope.clone(), ask.set.id.clone());
        close_shells(&scope, &ask.set.members, window, cx);
        let seen = in_sight(&id, window, cx);
        let done = scope.edit_session(cx, EditSession::Delete(vec![id.clone()]));
        ask._task = crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| {
                match (done, &mut this.0) {
                    (Err(e), Some(ask)) => {
                        ask.busy = false;
                        ask.error = Some(e.to_string());
                    }
                    _ => {
                        this.0 = None;
                        leave(&scope, &id, seen, window, cx);
                    }
                }
                cx.notify();
            });
        });
    }
}

impl Render for Delete {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.0.as_ref().map(|ask| {
            let this = cx.weak_entity();
            let title = format!("Delete {}?", ask.set.name);
            let words = ask
                .plan
                .as_ref()
                .map(|plan| said(deletion([plan].into_iter())));
            let looking = words.is_none() && ask.error.is_none();
            sheet("sessions.delete", title, move |_, cx| {
                _ = this.update(cx, |this, cx| this.close(cx));
            })
            .first(&ask.cancel)
            .children(looking.then(|| small("Looking at the worktrees…").dim()))
            .children(words.into_iter().flatten())
            .children(
                ask.error
                    .clone()
                    .map(|why| banner("sessions.delete.error", why).tone(Tone::Bad)),
            )
            .act(
                button("sessions.delete.cancel", "Cancel")
                    .track(&ask.cancel)
                    .disabled(ask.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .act(match &ask.plan {
                Some(plan) if !goes(plan) => {
                    let (scope, set) = (ask.scope.clone(), ask.set.clone());
                    button("sessions.delete.trees", "Remove worktrees…").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.close(cx);
                            provision::cleanup(scope.clone(), set.clone(), cx);
                        },
                    ))
                }
                plan => button("sessions.delete.confirm", "Delete")
                    .bad()
                    .disabled(ask.busy || plan.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
            })
        });
        div().children(shown)
    }
}
