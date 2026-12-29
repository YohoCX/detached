//! What runs over the network, in the menu's foot while it runs.

use gpui_kit::{App, AppContext, Context, Entity, IntoElement, Render, Subscription, Window, div};
use kernel::activity::{Activity, Op};
use kernel::calls::{Scope, WriteOutcome};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, On, spinner};
use kit::controls::icon_button;
use kit::patterns::list_row;

pub(super) struct Jobs {
    _watch: [Subscription; 2],
}

pub(super) fn jobs(cx: &mut App) -> Entity<Jobs> {
    cx.new(|cx| Jobs {
        _watch: [
            Workspace::observe(cx, |_, cx| cx.notify()),
            cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
        ],
    })
}

impl Render for Jobs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope();
        let a = Activity::global(cx).read(cx);
        let boot = (a.host_ops(scope.id())).map(|(boot, _)| (scope.clone(), boot.to_owned()));
        let ops: Vec<_> = a.ops_in(scope.id()).collect();
        let Some(op) = ops.first() else {
            return div().into_any_element();
        };
        let title = |op: &Op| match op.repo.as_str() {
            "" => op.label.clone(),
            repo => format!("{} {}", op.label, w.name_of(repo)),
        };
        let line = |op: &&Op| match op.line.is_empty() {
            true => title(op),
            false => format!("{}: {}", title(op), op.line),
        };
        let id = op.id;
        let row = list_row(("op", id as usize), title(op))
            .on(On::Ground)
            .leading(spinner(Tone::Runs.color(cx)))
            .tip(ops.iter().map(line).collect::<Vec<_>>().join("\n"))
            .facts(
                icon_button(("op.cancel", id as usize), Icon::Close, "Stop")
                    .on_click(move |_, _, cx| stop(id, boot.clone(), cx)),
            );
        match ops.len() {
            1 => row.into_any_element(),
            n => row.aside(format!("+{} more", n - 1)).into_any_element(),
        }
    }
}

/// `on` is the machine it runs on, when that is another one.
fn stop(id: u64, on: Option<(Scope, String)>, cx: &mut App) {
    let Some((scope, boot)) = on else {
        return Activity::cancel_op(id, cx);
    };
    let done = Activity::cancel_host_op(&scope, &boot, id, cx);
    kernel::spawn(cx, async move |cx| {
        let error = match done.await {
            WriteOutcome::Confirmed(()) => return,
            WriteOutcome::Refused(error) => error.to_string(),
            WriteOutcome::Unknown => "The machine did not confirm the stop".into(),
        };
        cx.update(|cx| kernel::activity::say(error, true, cx));
    })
    .detach();
}
