//! Deleting a mission from its menu: once asked, with what goes and what stays.

use detached_core::sessions::{MAIN, Plan, Workset};
use gpui_kit::{
    AnyView, App, AppContext, Context, Global, IntoElement, ParentElement, Render, Task,
    WeakEntity, Window, div,
};
use kernel::calls::{EditSession, Scope};
use kernel::workset;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::small;
use kit::controls::button;
use kit::patterns::{banner, sheet};

use super::archive::{deletion, said};

#[derive(Default)]
struct Delete(Option<Ask>);

struct Ask {
    scope: Scope,
    set: Workset,
    /// None while the machine is asked.
    plan: Option<Plan>,
    error: Option<String>,
    busy: bool,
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
            error: at_work(&scope, &set, cx),
            scope,
            set,
            plan: None,
            busy: false,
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

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.0 else { return };
        ask.error = at_work(&ask.scope, &ask.set, cx);
        cx.notify();
        if ask.error.is_some() {
            return;
        }
        ask.busy = true;
        let id = ask.set.id.clone();
        let done = ask
            .scope
            .edit_session(cx, EditSession::Delete(vec![id.clone()]));
        ask._task = cx.spawn(async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                match (done, &mut this.0) {
                    (Err(e), Some(ask)) => {
                        ask.busy = false;
                        ask.error = Some(e.to_string());
                    }
                    _ => {
                        this.0 = None;
                        Workspace::global(cx).update(cx, |w, cx| {
                            if w.session_id() == id {
                                w.switch_session(MAIN, cx);
                            }
                        });
                    }
                }
                cx.notify();
            });
        });
    }
}

/// Why it cannot go yet; a host answers for its own.
fn at_work(scope: &Scope, set: &Workset, cx: &App) -> Option<String> {
    let why = workset::blocker(scope.id(), set, None, cx);
    let why = why.filter(|_| scope.id().is_local())?;
    Some(format!("Still at work: {why}"))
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
            .children(looking.then(|| small("Looking at the worktrees…").dim()))
            .children(words.into_iter().flatten())
            .children(
                ask.error
                    .clone()
                    .map(|why| banner("sessions.delete.error", why).tone(Tone::Bad)),
            )
            .act(
                button("sessions.delete.cancel", "Cancel")
                    .disabled(ask.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .act(
                button("sessions.delete.confirm", "Delete")
                    .main()
                    .disabled(ask.busy || ask.plan.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            )
        });
        div().children(shown)
    }
}
