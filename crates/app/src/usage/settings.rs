//! Limits and prices: how many agents work at once, when the computer stays awake, what a model
//! costs.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use detached_core::os::KeepAwake;
use detached_core::settings::WorkLimit;
use detached_core::usage::{self, BLOCK, BUILTIN_PRICES_AS_OF, ModelPrice, Pricing};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, ElementId, Entity, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Styled, Subscription, Task, WeakEntity,
    Window, div, prelude::FluentBuilder,
};
use kernel::agents::Edit;
use kernel::calls::{Scope, SettingsEdit};
use kernel::resource::{self, Interest};
use kernel::session::history_policy;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{FieldEvent, FieldState, button, field, segmented};
use kit::patterns::{
    ListRow, Setting, col, list_row, said, setting, settings, settings_page, stepper, table,
};
use kit::tokens::{height, space};

use crate::settings::{locked, on_host, why_older};
use crate::util::notice_failure;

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
        if let Some(settings) = Settings::entity_in(cx, scope.id()) {
            cx.observe(&settings, |page: &mut Page, _, cx| {
                let saved = page.saved_pricing(cx);
                page.pending
                    .retain(|model, p| !p.done && saved.models.get(model) != p.price.as_ref());
                cx.notify();
            })
            .detach();
        }
        let seen = resource::named_for_view(
            cx,
            scope.clone(),
            "seen models".into(),
            history_policy(),
            vec![],
            |scope, cx| scope.seen_models(cx),
        );
        Page {
            scope,
            seen: Interest::view(seen, cx),
            pending: BTreeMap::new(),
            next_edit: 0,
            editing: None,
            fault: None,
        }
    })
    .into()
}

struct Pending {
    seq: u64,
    price: Option<ModelPrice>,
    done: bool,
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
    seen: Interest<Vec<String>>,
    /// Per-model optimistic overrides while their save is in flight.
    pending: BTreeMap<String, Pending>,
    next_edit: u64,
    editing: Option<Editing>,
    fault: Option<String>,
}

struct PriceRow {
    model: String,
    price: Option<ModelPrice>,
    own: bool,
    builtin_id: Option<&'static str>,
    inherited_own: bool,
    locked: bool,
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
        .when_some(note, ListRow::aside)
        .when(data.own, |row| row.aside_tone(Tone::Runs));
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
            .disabled(data.locked)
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
            .disabled(data.locked)
            .on_click(move |_, _, cx| {
                _ = this.update(cx, |page, cx| page.edit(model.clone(), None, cx));
            })
            .into_any_element()
    });
    out.push(back.unwrap_or_else(|| div().into_any_element()));
    out
}

impl Page {
    fn saved_pricing(&self, cx: &App) -> Pricing {
        let saved = Settings::in_scope(cx, self.scope.id());
        saved.and_then(|s| s.block(BLOCK)).unwrap_or_default()
    }

    fn pricing(&self, cx: &App) -> Pricing {
        let mut pricing = self.saved_pricing(cx);
        for (model, entry) in &self.pending {
            match entry.price {
                Some(price) => _ = pricing.models.insert(model.clone(), price),
                None => _ = pricing.models.remove(model),
            }
        }
        pricing
    }

    fn limit(&self, limit: WorkLimit, cx: &mut App) {
        crate::settings::save(&self.scope, SettingsEdit::Workers(limit), cx);
    }

    fn limits(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let saved = Settings::in_scope(cx, self.scope.id());
        let now = saved.map_or(WorkLimit::NoLimit, WorkLimit::read);
        let away = !self.scope.is_connected();
        let at = match now {
            WorkLimit::NoLimit => 0,
            WorkLimit::Most(_) => 1,
            WorkLimit::None => 2,
        };
        let choice = segmented("limits.workers", "Workers", ["No limit", "Up to", "None"])
            .picked(at)
            .disabled(away)
            .on_pick(cx.processor(|page, n: usize, _, cx| {
                let limits = [WorkLimit::NoLimit, WorkLimit::Most(FEW), WorkLimit::None];
                page.limit(limits[n], cx);
            }));
        let step = |id: &'static str, label: &'static str, to: Option<usize>| {
            button(id, label)
                .disabled(away)
                .grey(to.is_none().then_some("It cannot be less"))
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
            _ => "How many work at once in all missions; chats do not count",
        };
        let awake = saved.map_or(KeepAwake::Auto, KeepAwake::read);
        let keep = segmented("agents.keepAwake", "Keep awake", AWAKE.map(|a| a.1))
            .picked(AWAKE.iter().position(|a| a.0 == awake).unwrap_or(0))
            .disabled(away)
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
            .price_for(&model)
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
        let was = self.pricing(cx).price_for(&edit.model);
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
        let mut price = was.unwrap_or_default();
        *rate_of(&mut price, column) = rate;
        self.edit(edit.model, Some(price), cx);
    }

    /// Shows the price of `model` at once and saves it; None takes the one given back.
    fn edit(&mut self, model: String, price: Option<ModelPrice>, cx: &mut Context<Self>) {
        self.next_edit += 1;
        let seq = self.next_edit;
        let rev = Settings::entity_in(cx, self.scope.id()).and_then(|s| s.read(cx).revision());
        self.pending.insert(
            model.clone(),
            Pending {
                seq,
                price,
                done: false,
            },
        );
        let edit = SettingsEdit::Price {
            model: model.clone(),
            price,
        };
        let saved = self.scope.edit_settings(cx, edit);
        kernel::spawn_entity(cx, async move |this, cx| {
            let saved = saved.await;
            this.update(cx, |page: &mut Page, cx| {
                let now =
                    Settings::entity_in(cx, page.scope.id()).and_then(|s| s.read(cx).revision());
                let matched = page.saved_pricing(cx).models.get(&model) == price.as_ref();
                if let Some(entry) = page.pending.get_mut(&model).filter(|e| e.seq == seq) {
                    if saved.is_err() || matched || now != rev {
                        page.pending.remove(&model);
                    } else {
                        entry.done = true;
                    }
                }
                cx.notify();
            })
            .ok();
            cx.update(|cx| notice_failure(Task::ready(saved), cx));
        })
        .detach();
        cx.notify();
    }

    fn prices_table(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pricing = self.pricing(cx);
        let locked = locked(&self.scope).is_some();
        let seen = self.seen.read(cx).value.iter().flatten();
        let models: BTreeSet<_> = seen.chain(pricing.models.keys()).collect();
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
                    price: pricing.price_for(&model),
                    model,
                    own,
                    builtin_id: builtin.map(|b| b.id),
                    inherited_own,
                    locked,
                    editing,
                }
            })
            .collect();
        let count = rows.len();
        if count == 0 {
            let line = match self.seen.read(cx).value {
                Some(_) => "A model is listed here after its first turn",
                None => "The list of models is not read yet",
            };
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
        let hint = match locked(&self.scope) {
            None => " Click any price to change it.",
            Some(_) => "",
        };
        let about = format!(
            "US dollars for a million tokens. Built-in prices are of {BUILTIN_PRICES_AS_OF}.{hint}"
        );
        let unread = self.seen.read(cx).error.as_ref();
        let unread = unread.filter(|_| self.scope.is_connected());
        let fault = (self.fault.clone()).or_else(|| unread.map(ToString::to_string));
        settings_page("settings.usage", "Limits and prices", [])
            .children(on_host("settings.usage.host", self.scope.id(), cx))
            .child(self.limits(cx))
            .child(
                settings()
                    .title("Prices")
                    .about(about)
                    .children(why_older(&self.scope))
                    .child(self.prices_table(cx))
                    .children(fault.map(|e| said("usage.price.error", e, Tone::Bad))),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use detached_core::usage::{BLOCK, ModelPrice, Pricing};
    use gpui_kit::{App, TestAppContext, WindowOptions};
    use kernel::settings::Settings;
    use kernel::ui_state;

    use super::{Page, shown};

    fn wait_until(cx: &mut TestAppContext, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !cx.read(&done) {
            assert!(
                start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
                "timed out waiting for settings"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
            cx.run_until_parked();
        }
    }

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

    #[gpui_kit::test]
    fn concurrent_price_edit_does_not_freeze_the_pricing_table(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        let state = Arc::new(state);
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(state.clone(), cx);
            kit::init(cx);
            crate::appearance::init(cx);
        });
        wait_until(cx, Settings::ready);
        let (_window, page) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    super::page(window, cx).downcast::<Page>().unwrap()
                })
            })
            .unwrap();
        let price = |input| ModelPrice {
            input,
            ..ModelPrice::default()
        };
        let (price_a, price_b, price_a2) = (price(10.0), price(20.0), price(30.0));
        // Another window or device writes model-b before this view has seen it.
        state
            .change_block(BLOCK, |p: &mut Pricing| {
                p.models.insert("model-b".into(), price_b);
            })
            .unwrap();
        page.update(cx, |p, cx| p.edit("model-a".into(), Some(price_a), cx));
        wait_until(cx, |cx| {
            let saved: Pricing = Settings::get(cx).block(BLOCK).unwrap_or_default();
            saved.models.get("model-a") == Some(&price_a)
                && saved.models.get("model-b") == Some(&price_b)
        });
        cx.run_until_parked();
        let shown = cx.read(|cx| page.read(cx).pricing(cx));
        assert_eq!(shown.models.get("model-a"), Some(&price_a));
        assert_eq!(shown.models.get("model-b"), Some(&price_b));

        // Subsequent remote updates to model-a also show through.
        let remote_edit = cx.update(|cx| {
            kernel::workspace::Workspace::get(cx).scope().edit_settings(
                cx,
                kernel::calls::SettingsEdit::Price {
                    model: "model-a".into(),
                    price: Some(price_a2),
                },
            )
        });
        cx.foreground_executor().block_test(remote_edit).unwrap();
        wait_until(cx, |cx| {
            let saved: Pricing = Settings::get(cx).block(BLOCK).unwrap_or_default();
            saved.models.get("model-a") == Some(&price_a2)
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| page.read(cx).pricing(cx).models.get("model-a").copied()),
            Some(price_a2)
        );
        drop(dir);
    }
}
