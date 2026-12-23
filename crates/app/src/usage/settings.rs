//! Limits and prices: how many agents work at once, when the computer stays awake, what a model
//! costs.

use std::collections::BTreeSet;
use std::rc::Rc;

use detached_core::os::KeepAwake;
use detached_core::settings::WorkLimit;
use detached_core::usage::{self, BLOCK, BUILTIN_PRICES_AS_OF, ModelPrice, Pricing};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, ElementId, Entity, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription, Task,
    WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::agents::Edit;
use kernel::blocking;
use kernel::calls::{Scope, SettingsEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::tiny;
use kit::controls::{FieldEvent, FieldState, button, field, segmented};
use kit::patterns::{
    Setting, col, list_row, said, setting, settings, settings_page, stepper, table,
};
use kit::tokens::{height, space};

use crate::settings::notice_failure;

const AWAKE: [(KeepAwake, &str); 3] = [
    (KeepAwake::Auto, "Auto"),
    (KeepAwake::On, "On"),
    (KeepAwake::Off, "Off"),
];
/// What `Up to` starts with.
const FEW: usize = 4;
/// The four rate columns, by cell id and column name.
const RATES: [(&str, &str); 4] = [
    ("usage.price.input", "Input"),
    ("usage.price.output", "Output"),
    ("usage.price.cacheRead", "Cache read"),
    ("usage.price.cacheWrite", "Cache write"),
];

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        cx.observe(&Settings::global(cx), |page: &mut Page, _, cx| {
            if page.pending.as_ref() == Some(&saved_pricing(cx)) {
                page.pending = None;
            }
            cx.notify();
        })
        .detach();
        if let Some(settings) = Settings::entity_in(cx, scope.id())
            && !scope.id().is_local()
        {
            cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        }
        let core = kernel::core(cx).clone();
        let seen = blocking::run(cx, move || usage::seen_models(&core));
        kernel::spawn_entity(cx, async move |this, cx| {
            let seen = seen.await;
            this.update(cx, |page: &mut Page, cx| {
                match seen {
                    Ok(models) => page.seen = models,
                    Err(e) => page.fault = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Page {
            scope,
            seen: vec![],
            pending: None,
            editing: None,
            fault: None,
        }
    })
    .into()
}

struct Editing {
    model: String,
    column: usize,
    state: Entity<FieldState>,
    _sub: Subscription,
}

struct Page {
    /// The machine the limits are of.
    scope: Scope,
    seen: Vec<String>,
    /// The prices with changes that are not saved yet.
    pending: Option<Pricing>,
    editing: Option<Editing>,
    fault: Option<String>,
}

struct PriceRow {
    model: String,
    price: Option<ModelPrice>,
    own: bool,
    builtin_id: Option<&'static str>,
    inherited_own: bool,
    editing: Option<(usize, Entity<FieldState>)>,
}

fn shown(rate: f64) -> String {
    let mut s = format!("{rate:.4}");
    let least = s.find('.').map_or(s.len(), |i| i + 3);
    while s.len() > least && s.ends_with('0') {
        s.pop();
    }
    s
}

fn rate_of(p: &mut ModelPrice, column: usize) -> &mut f64 {
    match column {
        0 => &mut p.input,
        1 => &mut p.output,
        2 => &mut p.cache_read,
        _ => &mut p.cache_write,
    }
}

fn parse_rate(raw: &str, name: &str) -> Result<f64, String> {
    let rate = raw.trim().parse::<f64>().ok();
    rate.filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| format!("{name} must be a number, 0 or more."))
}

fn saved_pricing(cx: &App) -> Pricing {
    Settings::get(cx).block(BLOCK).unwrap_or_default()
}

fn source_note(row: &PriceRow) -> Option<String> {
    if row.own {
        return Some("yours".into());
    }
    match row.builtin_id {
        Some(id) if id != row.model && row.inherited_own => Some(format!("as {id} · yours")),
        Some(id) if id != row.model => Some(format!("as {id}")),
        Some(_) => None,
        None => Some("No price".into()),
    }
}

fn cells(n: usize, data: &PriceRow, this: &WeakEntity<Page>) -> Vec<AnyElement> {
    let note = source_note(data);
    let desc = note.clone().unwrap_or_else(|| "built-in".into());
    let tip_text = format!("{} · {desc}", data.model);
    let name = list_row(ElementId::from(("usage.price.row", n)), data.model.clone())
        .tip(tip_text)
        .when_some(note, |row, note| {
            if data.own {
                row.trailing(tiny(note).tone(Tone::Runs))
            } else {
                row.aside(note)
            }
        });
    let mut out = Vec::with_capacity(6);
    // Cancel the row's own horizontal inset so names align with the `Model` header.
    out.push(
        div()
            .flex_1()
            .min_w_0()
            .mx(-space::SM)
            .child(name)
            .into_any_element(),
    );
    for (col_ix, (cell_id, col_name)) in RATES.iter().enumerate() {
        if let Some((active, state)) = &data.editing
            && *active == col_ix
        {
            let this = this.clone();
            let editor = div()
                .w_full()
                .on_key_down(move |e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        window.focus_next(cx);
                        _ = this.update(cx, |page, cx| page.cancel(cx));
                    }
                })
                .child(field("usage.price.edit", state, *col_name));
            out.push(editor.into_any_element());
            continue;
        }
        let text = match data.price {
            Some(mut p) => format!("${}", shown(*rate_of(&mut p, col_ix))),
            None => "—".into(),
        };
        let model = data.model.clone();
        let this = this.clone();
        let cell = button(ElementId::from((*cell_id, n)), text)
            .map(|b| if data.own { b.plain() } else { b.quiet() })
            .on_click(move |_, window, cx| {
                _ = this.update(cx, |page, cx| {
                    page.begin_edit(model.clone(), col_ix, window, cx)
                });
            });
        // The words stand under the column's name, the button's edge beside them.
        out.push(div().mr(-space::WORDS).child(cell).into_any_element());
    }
    let back = data.own.then(|| {
        let model = data.model.clone();
        let this = this.clone();
        let label = if data.builtin_id.is_some() {
            "Reset"
        } else {
            "Remove"
        };
        button(ElementId::from(("usage.price.reset", n)), label)
            .quiet()
            .on_click(move |_, _, cx| {
                let model = model.clone();
                let back = move |p: &mut Pricing| _ = p.models.remove(&model);
                _ = this.update(cx, |page, cx| page.edit(back, cx));
            })
            .into_any_element()
    });
    out.push(back.unwrap_or_else(|| div().into_any_element()));
    out
}

impl Page {
    fn pricing(&self, cx: &App) -> Pricing {
        self.pending.clone().unwrap_or_else(|| saved_pricing(cx))
    }

    fn limit(&self, limit: WorkLimit, cx: &mut App) {
        let done = self.scope.edit_settings(cx, SettingsEdit::Workers(limit));
        notice_failure(done, cx);
    }

    fn limits(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let saved = Settings::in_scope(cx, self.scope.id());
        let now = saved.map_or(WorkLimit::NoLimit, WorkLimit::read);
        let at = match now {
            WorkLimit::NoLimit => 0,
            WorkLimit::Most(_) => 1,
            WorkLimit::None => 2,
        };
        let choice = segmented("limits.workers", "Workers", ["No limit", "Up to", "None"])
            .picked(at)
            .on_pick(cx.processor(|page, n: usize, _, cx| {
                let limits = [WorkLimit::NoLimit, WorkLimit::Most(FEW), WorkLimit::None];
                page.limit(limits[n], cx);
            }));
        let step = |id: &'static str, label: &'static str, to: Option<usize>| {
            button(id, label)
                .disabled(to.is_none())
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(to) = to {
                        page.limit(WorkLimit::Most(to), cx);
                    }
                }))
        };
        let count = match now {
            WorkLimit::Most(n) => Some(stepper(
                "limits.most",
                n.to_string(),
                step("limits.less", "−", (n > 1).then(|| n - 1)),
                step("limits.more", "+", Some(n + 1)),
            )),
            _ => None,
        };
        let about = match now {
            WorkLimit::None => "Agents work alone: no workers and no Councils",
            _ => "How many a mission may have at work at once",
        };
        let awake = saved.map_or(KeepAwake::Auto, KeepAwake::read);
        let keep = segmented("agents.keepAwake", "Keep awake", AWAKE.map(|a| a.1))
            .picked(AWAKE.iter().position(|a| a.0 == awake).unwrap_or(0))
            .on_pick(cx.processor(|page, n: usize, _, cx| {
                let done = page.scope.edit_agents(cx, Edit::KeepAwake(AWAKE[n].0));
                notice_failure(done, cx);
            }));
        settings()
            .child(
                setting("limits.workers.row", "Workers and Councils")
                    .about(about)
                    .when_some(count, Setting::control)
                    .control(choice),
            )
            .child(
                setting("limits.awake.row", "Keep awake")
                    .about("Auto: while agents work or wait for their limit to renew")
                    .control(keep),
            )
    }

    fn begin_edit(
        &mut self,
        model: String,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .editing
            .as_ref()
            .is_some_and(|e| e.model == model && e.column == column)
        {
            return;
        }
        self.commit(false, cx);
        let initial = self
            .pricing(cx)
            .price_for(&model, None)
            .map(|mut p| shown(*rate_of(&mut p, column)))
            .unwrap_or_default();
        let state = cx.new(|cx| FieldState::new(window, cx));
        state.update(cx, |f, cx| {
            f.set_value(initial, window, cx);
            f.focus(window, cx);
            f.select_all(window, cx);
        });
        let _sub = cx.subscribe_in(&state, window, |page, _, e: &FieldEvent, window, cx| {
            match e {
                FieldEvent::PressEnter { .. } => {
                    page.commit(true, cx);
                    if page.editing.is_none() {
                        // The field goes, so the keyboard moves on to the next price.
                        window.focus_next(cx);
                    }
                }
                FieldEvent::Blur => page.commit(false, cx),
                _ => return,
            }
            cx.notify();
        });
        self.editing = Some(Editing {
            model,
            column,
            state,
            _sub,
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        (self.editing, self.fault) = (None, None);
        cx.notify();
    }

    /// Saves the typed price. A wrong one keeps the old and says why; `stay` leaves it to correct.
    fn commit(&mut self, stay: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.take() else {
            return;
        };
        self.fault = None;
        let column = edit.column;
        let raw = edit.state.read(cx).value().to_string();
        let was = self.pricing(cx).price_for(&edit.model, None);
        if raw.trim().is_empty() {
            return;
        }
        let rate = match parse_rate(&raw, RATES[column].1) {
            Ok(rate) => rate,
            Err(e) => {
                self.fault = Some(e);
                self.editing = stay.then_some(edit);
                return;
            }
        };
        if was.is_some_and(|mut p| shown(*rate_of(&mut p, column)) == shown(rate)) {
            return;
        }
        let model = edit.model;
        let set = move |p: &mut Pricing| {
            let own = p
                .models
                .entry(model.clone())
                .or_insert(was.unwrap_or_default());
            *rate_of(own, column) = rate;
        };
        self.edit(set, cx);
    }

    /// Shows the change at once and saves it.
    fn edit(&mut self, change: impl Fn(&mut Pricing) + Send + 'static, cx: &mut Context<Self>) {
        let mut next = self.pricing(cx);
        change(&mut next);
        self.pending = Some(next);
        let core = kernel::core(cx).clone();
        let saved = blocking::run(cx, move || core.edit_usage_pricing(change));
        kernel::spawn_entity(cx, async move |this, cx| {
            let saved = saved.await;
            if saved.is_err() {
                this.update(cx, |page: &mut Page, cx| {
                    page.pending = None;
                    cx.notify();
                })
                .ok();
            }
            cx.update(|cx| notice_failure(Task::ready(saved), cx));
        })
        .detach();
        cx.notify();
    }

    fn prices_table(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pricing = self.pricing(cx);
        let models: BTreeSet<_> = self.seen.iter().chain(pricing.models.keys()).collect();
        let rows: Vec<_> = models
            .into_iter()
            .cloned()
            .map(|model| {
                let own = pricing.models.contains_key(&model);
                let builtin = usage::lookup_builtin(&model);
                let inherited_own =
                    !own && builtin.is_some_and(|b| pricing.models.contains_key(b.id));
                let editing = self
                    .editing
                    .as_ref()
                    .filter(|e| e.model == model)
                    .map(|e| (e.column, e.state.clone()));
                PriceRow {
                    price: pricing.price_for(&model, None),
                    model,
                    own,
                    builtin_id: builtin.map(|b| b.id),
                    inherited_own,
                    editing,
                }
            })
            .collect();
        let count = rows.len();
        if count == 0 {
            let line = "A model is listed here after its first turn";
            return said("usage.price.empty", line, Tone::Dim).into_any_element();
        }
        let rows = Rc::new(rows);
        let this = cx.weak_entity();
        let columns = [
            col("Model"),
            col("Input").letters(11).right(),
            col("Output").letters(11).right(),
            col("Cache read").letters(11).right(),
            col("Cache write").letters(11).right(),
            col("").letters(9).right(),
        ];
        let grid = table(
            "usage.price.table",
            "Model prices",
            columns,
            count,
            move |n, _, _| {
                rows.get(n)
                    .map(|data| cells(n, data, &this))
                    .unwrap_or_default()
            },
        );
        div()
            .h(height::row() * (count + 1) as f32 + space::SM)
            .child(grid)
            .into_any_element()
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about: SharedString = format!(
            "US dollars for a million tokens. Built-in prices are of {BUILTIN_PRICES_AS_OF}. \
             Click any price to change it."
        )
        .into();
        let fault = self.fault.clone();
        settings_page("settings.usage", "Limits and prices", [])
            .child(self.limits(cx))
            .child(
                settings()
                    .title("Prices")
                    .about(about)
                    .child(self.prices_table(cx))
                    .children(fault.map(|e| said("usage.price.error", e, Tone::Bad))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn a_rate_shows_up_to_four_decimals() {
        for (rate, want) in [
            (0.0, "0.00"),
            (3.0, "3.00"),
            (3.75, "3.75"),
            (0.075, "0.075"),
            (0.004, "0.004"),
            (0.0005, "0.0005"),
        ] {
            assert_eq!(shown(rate), want);
        }
    }
}
