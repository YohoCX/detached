//! Limits and prices: how many agents work at once, when the computer stays awake, what a model
//! costs.

use std::collections::BTreeSet;

use detached_core::os::KeepAwake;
use detached_core::settings::WorkLimit;
use detached_core::usage::{self, BLOCK, BUILTIN_PRICES_AS_OF, ModelPrice, Pricing};
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, prelude::FluentBuilder,
};
use kernel::agents::Edit;
use kernel::blocking;
use kernel::calls::{Scope, SettingsEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, tiny};
use kit::controls::{FieldState, button, field, segmented};
use kit::patterns::{Setting, said, setting, settings, settings_page, stepper};
use kit::tokens::space;

use crate::settings::notice_failure;

const AWAKE: [(KeepAwake, &str); 3] = [
    (KeepAwake::Auto, "Auto"),
    (KeepAwake::On, "On"),
    (KeepAwake::Off, "Off"),
];
/// What `Up to` starts with.
const FEW: usize = 4;
/// The fields of a price, by id and name.
const RATES: [(&str, &str); 4] = [
    ("usage.price.inline.input", "Input"),
    ("usage.price.inline.output", "Output"),
    ("usage.price.inline.cacheRead", "Cache read"),
    ("usage.price.inline.cacheWrite", "Cache write"),
];

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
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
            editing: None,
            fault: None,
        }
    })
    .into()
}

struct Page {
    /// The machine the limits are of.
    scope: Scope,
    seen: Vec<String>,
    /// The model whose price is typed, and its rates.
    editing: Option<(String, [Entity<FieldState>; 4])>,
    fault: Option<String>,
}

fn shown(rate: f64) -> String {
    let mut s = format!("{rate:.4}");
    let least = s.find('.').map_or(s.len(), |i| i + 3);
    while s.len() > least && s.ends_with('0') {
        s.pop();
    }
    s
}

fn price_line(p: ModelPrice) -> String {
    format!(
        "in ${} · out ${} · cache read ${} · cache write ${}",
        shown(p.input),
        shown(p.output),
        shown(p.cache_read),
        shown(p.cache_write),
    )
}

/// What `model` costs, whose word that is.
fn costs(model: &str, pricing: &Pricing) -> String {
    let own = |p: &ModelPrice, of: &str| format!("{} · yours{of}", price_line(*p));
    if let Some(p) = pricing.models.get(model) {
        return own(p, "");
    }
    let Some(b) = usage::lookup_builtin(model) else {
        return "No price: its cost is not counted".into();
    };
    let of = match b.id == model {
        true => String::new(),
        false => format!(" ({})", b.id),
    };
    match pricing.models.get(b.id) {
        Some(p) => own(p, &of),
        None => format!("{} · built-in{of}", price_line(b.base)),
    }
}

fn rate(raw: &str, name: &str) -> Result<f64, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(0.0);
    }
    let rate = raw.parse::<f64>().ok();
    (rate.filter(|v| v.is_finite() && *v >= 0.0))
        .ok_or_else(|| format!("{name} must be a number, 0 or more."))
}

fn price(fields: &[Entity<FieldState>; 4], cx: &App) -> Result<ModelPrice, String> {
    let read = |n: usize| rate(&fields[n].read(cx).value(), RATES[n].1);
    Ok(ModelPrice {
        input: read(0)?,
        output: read(1)?,
        cache_read: read(2)?,
        cache_write: read(3)?,
    })
}

fn pricing(cx: &App) -> Pricing {
    Settings::get(cx).block(BLOCK).unwrap_or_default()
}

impl Page {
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

    fn edit(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        let now = pricing(cx).price_for(&model, None);
        let now = now.map(|p| [p.input, p.output, p.cache_read, p.cache_write]);
        let fields = std::array::from_fn(|n| {
            let rate = now.map_or_else(String::new, |rates| shown(rates[n]));
            cx.new(|cx| {
                FieldState::new(window, cx)
                    .placeholder("0")
                    .default_value(rate)
            })
        });
        fields[0].update(cx, |f, cx| f.focus(window, cx));
        self.editing = Some((model, fields));
        self.fault = None;
        cx.notify();
    }

    /// Keeps `price` as the owner's for `model`; none gives the built-in one back.
    fn keep(&mut self, model: String, price: Option<ModelPrice>, cx: &mut Context<Self>) {
        let mut next = pricing(cx);
        match price {
            Some(price) => next.models.insert(model, price),
            None => next.models.remove(&model),
        };
        (self.editing, self.fault) = (None, None);
        crate::settings::save(cx, move |core| core.set_usage_pricing(next));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((model, fields)) = &self.editing else {
            return;
        };
        match price(fields, cx) {
            Ok(price) => self.keep(model.clone(), Some(price), cx),
            Err(e) => self.fault = Some(e),
        }
        cx.notify();
    }

    fn form(&self, fields: &[Entity<FieldState>; 4], cx: &Context<Self>) -> impl IntoElement {
        let rates = RATES.iter().zip(fields).map(|((id, name), state)| {
            let named = column().flex_1().min_w_0().gap(space::XS);
            named
                .child(tiny(*name).dim())
                .child(field(*id, state, *name))
        });
        let cancel = button("usage.price.inline.cancel", "Cancel")
            .quiet()
            .on_click(cx.listener(|page, _, _, cx| {
                (page.editing, page.fault) = (None, None);
                cx.notify();
            }));
        let save = button("usage.price.inline.save", "Save")
            .main()
            .on_click(cx.listener(|page, _, _, cx| page.save(cx)));
        row()
            .items_end()
            .py(space::SM)
            .children(rates)
            .child(cancel)
            .child(save)
    }

    fn price(
        &self,
        (n, model): (usize, String),
        pricing: &Pricing,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = |what| ElementId::from((what, n));
        let (own, built_in) = (
            pricing.models.contains_key(&model),
            usage::lookup_builtin(&model).is_some(),
        );
        let form = self.editing.as_ref().filter(|e| e.0 == model);
        let form = form.map(|(_, fields)| self.form(fields, cx).into_any_element());
        let row = setting(of("usage.price.row"), model.clone())
            .says(of("usage.price.about"), costs(&model, pricing));
        let row = match form {
            Some(form) => return row.under(form),
            None => row,
        };
        let back = own.then(|| {
            let model = model.clone();
            let label = if built_in { "Reset" } else { "Remove" };
            button(of("usage.price.reset"), label)
                .quiet()
                .on_click(cx.listener(move |page, _, _, cx| page.keep(model.clone(), None, cx)))
        });
        row.when_some(back, Setting::control).control(
            button(of("usage.price.override"), "Change").on_click(
                cx.listener(move |page, _, window, cx| page.edit(model.clone(), window, cx)),
            ),
        )
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pricing = pricing(cx);
        let models: BTreeSet<_> = self.seen.iter().chain(pricing.models.keys()).collect();
        let rows: Vec<_> = (models.into_iter().cloned().enumerate())
            .map(|model| self.price(model, &pricing, cx))
            .collect();
        let none = rows.is_empty().then(|| {
            let line = "A model is listed here after its first turn";
            said("usage.price.empty", line, Tone::Dim)
        });
        let about: SharedString = format!(
            "US dollars for a million tokens. Built-in prices are of {BUILTIN_PRICES_AS_OF}"
        )
        .into();
        let fault = self.fault.clone();
        settings_page("settings.usage", "Limits and prices", [])
            .relative()
            .child(ui::anchor("settings.usage"))
            .child(self.limits(cx))
            .child(
                settings()
                    .title("Prices")
                    .about(about)
                    .children(rows)
                    .children(none)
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
