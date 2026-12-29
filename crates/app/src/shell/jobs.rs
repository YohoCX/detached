//! What runs over the network, in the menu's foot while it runs.

use gpui_kit::{App, AppContext, Context, Entity, IntoElement, Render, Subscription, Window, div};
use kernel::activity::{Activity, Op};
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
        let scope = w.scope().clone();
        let a = Activity::global(cx).read(cx);
        let ops: Vec<_> = a.ops_in(scope.id()).collect();
        let Some(&op) = ops.first() else {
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
        let (id, stop_op) = (op.id, op.clone());
        let stop = icon_button(("op.cancel", id as usize), Icon::Close, "Stop");
        let stop = stop.on_click(move |_, _, cx| {
            if !crate::repos::stop_sync(&scope, &stop_op, cx) {
                Activity::cancel_in(&scope, id, cx);
            }
        });
        let row = list_row(("op", id as usize), title(op))
            .on(On::Ground)
            .leading(spinner(Tone::Runs.color(cx)))
            .tip(ops.iter().map(line).collect::<Vec<_>>().join("\n"))
            .facts(stop);
        match ops.len() {
            1 => row.into_any_element(),
            n => row.aside(format!("+{} more", n - 1)).into_any_element(),
        }
    }
}
