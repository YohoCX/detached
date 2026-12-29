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
        let ops = match scope.id().is_local() {
            true => a.ops.as_slice(),
            false => a.host_ops(scope.id()).map_or(&[][..], |(_, ops)| ops),
        };
        let Some(op) = ops.first() else {
            return div().into_any_element();
        };
        let line = |op: &Op| match op.line.is_empty() {
            true => format!("{} {}", op.label, w.name_of(&op.repo)),
            false => format!("{} {}: {}", op.label, w.name_of(&op.repo), op.line),
        };
        let id = op.id;
        let title = format!("{} {}", op.label, w.name_of(&op.repo));
        let row = list_row(("op", id as usize), title)
            .on(On::Ground)
            .leading(spinner(Tone::Runs.color(cx)))
            .tip(ops.iter().map(line).collect::<Vec<_>>().join("\n"))
            .facts(
                icon_button(("op.cancel", id as usize), Icon::Close, "Stop")
                    .on_click(move |_, _, cx| Activity::cancel_in(&scope, id, cx)),
            );
        match ops.len() {
            1 => row.into_any_element(),
            n => row.aside(format!("+{} more", n - 1)).into_any_element(),
        }
    }
}
