//! Every variable of a form in the pane at its side, those without a value first.

use detached_core::plugins::files::{Variable, VariableState};
use gpui_kit::ParentElement;
use gpui_kit::Styled;
use gpui_kit::{App, Bounds, Entity, IntoElement, SharedString, Size};
use kit::Tone;
use kit::basis::{column, scroll};
use kit::patterns::{list_row, section};
use kit::tokens::space;

use super::variables::{no_value, tip, value};
use super::{Form, FormEvent};

pub(in crate::files) fn variables(form: &Entity<Form>, cx: &App) -> impl IntoElement + use<> {
    let shown = form.read(cx);
    let environment = shown.environment.as_deref();
    let groups = [
        (VariableState::Missing, no_value(environment)),
        (VariableState::Value, "Values".into()),
        (VariableState::Secret, "Secrets".into()),
        (VariableState::Made, "Made by a run".into()),
    ];
    let groups = groups.into_iter().filter_map(|(state, title)| {
        let of = shown.read.variables.iter().filter(|v| v.state == state);
        let rows: Vec<_> = of.map(|v| line(form, shown, v)).collect();
        let id = SharedString::from(format!("plugin.variables.{state:?}"));
        (!rows.is_empty()).then(|| section(id, title).rows(rows))
    });
    let groups = column().gap(space::LG).py(space::SM).children(groups);
    scroll("plugin.variables", groups)
}

fn line(form: &Entity<Form>, shown: &Form, of: &Variable) -> kit::patterns::ListRow {
    let environment = shown.environment.as_deref();
    let id = SharedString::from(format!("plugin.variable.{}", of.name));
    let row = list_row(id, of.name.clone()).tip(tip(&shown.read, &of.name, environment));
    let row = match of.state {
        VariableState::Missing => row.tone(Tone::Waits).aside("Fill in"),
        VariableState::Secret => row.aside("Secret"),
        _ => row.under(value(&shown.read, of, environment)),
    };
    let (form, name) = (form.clone(), of.name.clone());
    row.on_click(move |e, _, cx| {
        let by = Bounds::new(e.position(), Size::default());
        form.update(cx, |_, cx| cx.emit(FormEvent::Ask(name.clone(), by)));
    })
}
