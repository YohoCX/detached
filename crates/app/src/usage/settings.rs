//! Settings › Usage: built-in model rates and per-model overrides for estimated cost.

use std::collections::BTreeSet;

use detached_core::usage::{self, BLOCK, BUILTIN_PRICES_AS_OF, ModelPrice, Pricing};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::InputState;
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::settings::Settings;
use ui::page::{
    Opt, Pick, button, card, error, item, item_actions, labeled, layout, primary, select,
};
use ui::{self, space, text, theme, theme::usage as tok};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let pricing: Pricing = Settings::get(cx).block(BLOCK).unwrap_or_default();
        let model_pick = cx.new(|cx| SelectState::new(vec![], None, window, cx));
        let input = rate_input(None, window, cx);
        let output = rate_input(None, window, cx);
        let cache_read = rate_input(None, window, cx);
        let cache_write = rate_input(None, window, cx);

        let on_pick = cx.subscribe_in(
            &model_pick,
            window,
            |this: &mut Page, _, e: &SelectEvent<Vec<Opt<String>>>, window, cx| {
                if let SelectEvent::Confirm(Some(model)) = e {
                    let price = this.pricing.price_for(model, None);
                    this.set_form_rates(price, window, cx);
                    this.error = None;
                    cx.notify();
                }
            },
        );
        let on_settings = cx.observe(&Settings::global(cx), |this: &mut Page, s, cx| {
            this.pricing = s.read(cx).block(BLOCK).unwrap_or_default();
            cx.notify();
        });

        let mut page = Page {
            pricing,
            seen_models: Vec::new(),
            editing: None,
            model_pick,
            input,
            output,
            cache_read,
            cache_write,
            error: None,
            busy: false,
            _subs: vec![on_pick, on_settings],
        };
        page.load_seen(window, cx);
        page
    })
    .into()
}

struct InlineEdit {
    model: String,
    input: Entity<InputState>,
    output: Entity<InputState>,
    cache_read: Entity<InputState>,
    cache_write: Entity<InputState>,
}

struct Page {
    pricing: Pricing,
    seen_models: Vec<String>,
    editing: Option<InlineEdit>,
    model_pick: Pick<String>,
    input: Entity<InputState>,
    output: Entity<InputState>,
    cache_read: Entity<InputState>,
    cache_write: Entity<InputState>,
    error: Option<String>,
    busy: bool,
    _subs: Vec<Subscription>,
}

fn rate_input(value: Option<f64>, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        let state = InputState::new(window, cx).placeholder("0");
        match value {
            Some(v) => state.default_value(fmt_rate(v)),
            None => state,
        }
    })
}

fn fmt_rate(v: f64) -> String {
    let mut s = format!("{v:.4}");
    let min_len = s.find('.').map_or(s.len(), |i| i + 3);
    while s.len() > min_len && s.ends_with('0') {
        s.pop();
    }
    s
}

fn fmt_price_line(p: ModelPrice) -> String {
    format!(
        "in ${} · out ${} · cache read ${} · cache write ${} / 1M",
        fmt_rate(p.input),
        fmt_rate(p.output),
        fmt_rate(p.cache_read),
        fmt_rate(p.cache_write),
    )
}

fn parse_rate(raw: &str, name: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0.0);
    }
    let v: f64 = trimmed
        .parse()
        .map_err(|_| format!("{name} must be a non-negative number."))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("{name} must be a non-negative number."));
    }
    Ok(v)
}

fn read_rates(fields: [&Entity<InputState>; 4], cx: &App) -> Result<ModelPrice, String> {
    Ok(ModelPrice {
        input: parse_rate(&fields[0].read(cx).value(), "Input")?,
        output: parse_rate(&fields[1].read(cx).value(), "Output")?,
        cache_read: parse_rate(&fields[2].read(cx).value(), "Cache read")?,
        cache_write: parse_rate(&fields[3].read(cx).value(), "Cache write")?,
    })
}

impl Page {
    fn load_seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = kernel::core(cx).clone();
        let task = blocking::run(cx, move || usage::seen_models(&core));
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(models) => {
                        this.seen_models = models;
                        let prev = this.selected_model(cx);
                        let opts: Vec<Opt<String>> = this
                            .seen_models
                            .iter()
                            .map(|m| Opt(m.clone(), m.clone().into()))
                            .collect();
                        let next_ix = prev
                            .as_deref()
                            .and_then(|p| opts.iter().position(|o| o.0 == p))
                            .or_else(|| (!opts.is_empty()).then_some(0))
                            .map(IndexPath::new);
                        this.model_pick.update(cx, |s, cx| {
                            s.set_items(opts, window, cx);
                            s.set_selected_index(next_ix, window, cx);
                        });
                        if let Some(model) = this.selected_model(cx) {
                            let price = this.pricing.price_for(&model, None);
                            this.set_form_rates(price, window, cx);
                        }
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn selected_model(&self, cx: &App) -> Option<String> {
        self.model_pick.read(cx).selected_value().cloned()
    }

    fn set_form_rates(&self, price: Option<ModelPrice>, window: &mut Window, cx: &mut App) {
        let vals = match price {
            Some(p) => [
                fmt_rate(p.input),
                fmt_rate(p.output),
                fmt_rate(p.cache_read),
                fmt_rate(p.cache_write),
            ],
            None => [String::new(), String::new(), String::new(), String::new()],
        };
        for (field, val) in [
            (&self.input, vals[0].as_str()),
            (&self.output, vals[1].as_str()),
            (&self.cache_read, vals[2].as_str()),
            (&self.cache_write, vals[3].as_str()),
        ] {
            field.update(cx, |i, cx| i.set_value(val, window, cx));
        }
    }

    fn start_edit(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.pricing.price_for(&model, None);
        self.editing = Some(InlineEdit {
            model,
            input: rate_input(p.map(|p| p.input), window, cx),
            output: rate_input(p.map(|p| p.output), window, cx),
            cache_read: rate_input(p.map(|p| p.cache_read), window, cx),
            cache_write: rate_input(p.map(|p| p.cache_write), window, cx),
        });
        self.error = None;
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.error = None;
        cx.notify();
    }

    fn save_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(edit) = &self.editing else { return };
        let parsed = read_rates(
            [
                &edit.input,
                &edit.output,
                &edit.cache_read,
                &edit.cache_write,
            ],
            cx,
        );
        let price = match parsed {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let model = edit.model.clone();
        let mut next = self.pricing.clone();
        next.models.insert(model.clone(), price);
        self.editing = None;
        self.error = None;
        self.commit(next, Some(model), window, cx);
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(model) = self.selected_model(cx) else {
            self.error = Some("Pick a model seen in usage.".into());
            cx.notify();
            return;
        };
        let price = match read_rates(
            [
                &self.input,
                &self.output,
                &self.cache_read,
                &self.cache_write,
            ],
            cx,
        ) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let mut next = self.pricing.clone();
        next.models.insert(model, price);
        self.error = None;
        self.commit(next, None, window, cx);
    }

    fn reset_row(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut next = self.pricing.clone();
        next.models.remove(&model);
        self.error = None;
        self.commit(next, Some(model), window, cx);
    }

    fn commit(
        &mut self,
        next: Pricing,
        changed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = kernel::core(cx).clone();
        let saved = next.clone();
        self.busy = true;
        let task = blocking::run(cx, move || core.set_usage_pricing(saved));
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.pricing = next;
                        if let Some(model) = changed
                            && this.selected_model(cx).as_deref() == Some(model.as_str())
                        {
                            let price = this.pricing.price_for(&model, None);
                            this.set_form_rates(price, window, cx);
                        }
                    }
                    Err(e) => {
                        this.error = Some(e.to_string());
                        Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let num_field = |id: &'static str, label: &'static str, state: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .w(tok::price_w())
                .child(
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(label),
                )
                .child(ui::input(state, cx).id(id))
        };

        let listed: BTreeSet<String> = self
            .seen_models
            .iter()
            .chain(self.pricing.models.keys())
            .cloned()
            .collect();

        let rows: Vec<_> = listed
            .into_iter()
            .enumerate()
            .map(|(i, model)| {
                let builtin = usage::lookup_builtin(&model);
                let overridden = self.pricing.models.get(&model).copied();
                let desc = SharedString::from(match (overridden, builtin) {
                    (Some(p), _) => format!("{} · overridden", fmt_price_line(p)),
                    (None, Some(b)) => match self.pricing.models.get(b.id) {
                        Some(p) => format!("{} · overridden ({})", fmt_price_line(*p), b.id),
                        None if b.id == model => format!("{} · built-in", fmt_price_line(b.base)),
                        None => format!("{} · built-in ({})", fmt_price_line(b.base), b.id),
                    },
                    (None, None) => "Unpriced · no built-in price".into(),
                });
                let title =
                    labeled(("usage.price.row", i), model.clone()).aria_description(desc.clone());

                if let Some(edit) = self.editing.as_ref().filter(|e| e.model == model) {
                    let row = item(title, Some(desc), cx);
                    let controls = [
                        num_field("usage.price.inline.input", "Input $/M", &edit.input)
                            .into_any_element(),
                        num_field("usage.price.inline.output", "Output $/M", &edit.output)
                            .into_any_element(),
                        num_field(
                            "usage.price.inline.cacheRead",
                            "Cache rd $/M",
                            &edit.cache_read,
                        )
                        .into_any_element(),
                        num_field(
                            "usage.price.inline.cacheWrite",
                            "Cache wr $/M",
                            &edit.cache_write,
                        )
                        .into_any_element(),
                        button(
                            "usage.price.inline.cancel",
                            "Cancel",
                            !self.busy,
                            cx,
                            |this, _, cx| this.cancel_edit(cx),
                        )
                        .into_any_element(),
                        primary(
                            "usage.price.inline.save",
                            "Save",
                            !self.busy,
                            cx,
                            Self::save_inline,
                        )
                        .into_any_element(),
                    ];
                    item_actions(row, controls).into_any_element()
                } else {
                    let edit_id = model.clone();
                    let reset_id = model.clone();
                    let mut row = item(title, Some(desc), cx).child(button(
                        ("usage.price.override", i),
                        "Override",
                        !self.busy,
                        cx,
                        move |this, w, cx| this.start_edit(edit_id.clone(), w, cx),
                    ));
                    if overridden.is_some() {
                        let reset_label = if builtin.is_some() {
                            "Reset to built-in"
                        } else {
                            "Remove"
                        };
                        row = row.child(button(
                            ("usage.price.reset", i),
                            reset_label,
                            !self.busy,
                            cx,
                            move |this, w, cx| this.reset_row(reset_id.clone(), w, cx),
                        ));
                    }
                    row.into_any_element()
                }
            })
            .collect();

        let table_title = format!("Built-in prices (as of {BUILTIN_PRICES_AS_OF})");
        let table_about = SharedString::from(
            "Models seen in usage with their current rates. Built-in prices are editable per model.",
        );
        let table = if rows.is_empty() {
            card(
                Some(&table_title),
                Some(table_about),
                vec![
                    div()
                        .px(space::MD)
                        .py(space::LG)
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(labeled(
                            "usage.price.empty",
                            "No models seen in usage yet. Built-in prices apply automatically as turns are recorded.",
                        ))
                        .into_any_element(),
                ],
                cx,
            )
        } else {
            card(Some(&table_title), Some(table_about), rows, cx)
        };

        let has_seen = !self.seen_models.is_empty();
        let can_save = !self.busy && self.selected_model(cx).is_some();
        let model_control = if has_seen {
            select(&self.model_pick, "usage.price.model", cx).into_any_element()
        } else {
            div()
                .id("usage.price.model.empty")
                .text_size(text::small())
                .text_color(t.muted)
                .child("No models seen in usage yet")
                .into_any_element()
        };

        let form = div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::MD)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(space::XXS)
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child("Seen model"),
                            )
                            .child(model_control),
                    )
                    .child(num_field("usage.price.input", "Input $/M", &self.input))
                    .child(num_field("usage.price.output", "Output $/M", &self.output))
                    .child(num_field(
                        "usage.price.cacheRead",
                        "Cache rd $/M",
                        &self.cache_read,
                    ))
                    .child(num_field(
                        "usage.price.cacheWrite",
                        "Cache wr $/M",
                        &self.cache_write,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "USD per million tokens. Built-in prices (as of {BUILTIN_PRICES_AS_OF}) are editable; overrides win over built-in rates."
                            )),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(primary(
                                "usage.price.add",
                                "Save override",
                                can_save,
                                cx,
                                Self::save_form,
                            ))
                            .child(ui::anchor("usage.price.add")),
                    ),
            );

        layout(
            "settings.usage",
            "Usage & pricing",
            format!(
                "Built-in model prices (as of {BUILTIN_PRICES_AS_OF}) estimate costs when providers omit them. Override any seen model or reset to built-in."
            ),
            None,
            cx,
        )
        .child(table)
        .child(card(
            Some("Override model price"),
            None,
            vec![form.into_any_element()],
            cx,
        ))
        .children(
            self.error
                .as_deref()
                .map(|e| error("usage.price.error", e.to_owned(), cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fmt_rate;

    #[test]
    fn formats_sub_cent_rates_up_to_four_decimals() {
        assert_eq!(fmt_rate(0.0), "0.00");
        assert_eq!(fmt_rate(3.0), "3.00");
        assert_eq!(fmt_rate(3.5), "3.50");
        assert_eq!(fmt_rate(3.75), "3.75");
        assert_eq!(fmt_rate(0.075), "0.075");
        assert_eq!(fmt_rate(0.004), "0.004");
        assert_eq!(fmt_rate(0.0005), "0.0005");
    }
}
