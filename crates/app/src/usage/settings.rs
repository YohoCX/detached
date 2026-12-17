//! Settings › Usage: per-model USD per million tokens table for estimated cost.

use detached_core::usage::{BLOCK, ModelPrice, Pricing};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::settings::Settings;
use ui::page::{button, card, error, item, labeled, layout, primary};
use ui::{self, space, text, theme, theme::usage as tok};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let pricing: Pricing = Settings::get(cx).block(BLOCK).unwrap_or_default();
        Page {
            pricing,
            model: cx.new(|cx| InputState::new(window, cx).placeholder("model id")),
            input: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            output: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            cache_read: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            cache_write: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            error: None,
            busy: false,
            _settings: cx.observe(&Settings::global(cx), |this: &mut Page, s, cx| {
                this.pricing = s.read(cx).block(BLOCK).unwrap_or_default();
                cx.notify();
            }),
        }
    })
    .into()
}

struct Page {
    pricing: Pricing,
    model: Entity<InputState>,
    input: Entity<InputState>,
    output: Entity<InputState>,
    cache_read: Entity<InputState>,
    cache_write: Entity<InputState>,
    error: Option<String>,
    busy: bool,
    _settings: Subscription,
}

fn fmt_rate(v: f64) -> String {
    let mut s = format!("{v:.4}");
    let min_len = s.find('.').map_or(s.len(), |i| i + 3);
    while s.len() > min_len && s.ends_with('0') {
        s.pop();
    }
    s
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

impl Page {
    fn save_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let model = self.model.read(cx).value().trim().to_owned();
        if model.is_empty() {
            self.error = Some("Enter a model id.".into());
            cx.notify();
            return;
        }
        let parsed = (|| -> Result<ModelPrice, String> {
            Ok(ModelPrice {
                input: parse_rate(&self.input.read(cx).value(), "Input")?,
                output: parse_rate(&self.output.read(cx).value(), "Output")?,
                cache_read: parse_rate(&self.cache_read.read(cx).value(), "Cache read")?,
                cache_write: parse_rate(&self.cache_write.read(cx).value(), "Cache write")?,
            })
        })();
        let price = match parsed {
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
        self.commit(next, Some(window), cx);
    }

    fn remove_row(&mut self, model: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut next = self.pricing.clone();
        next.models.remove(&model);
        self.error = None;
        self.commit(next, None, cx);
    }

    fn commit(&mut self, next: Pricing, clear_in: Option<&mut Window>, cx: &mut Context<Self>) {
        let core = kernel::core(cx).clone();
        let saved = next.clone();
        self.busy = true;
        if let Some(window) = clear_in {
            for field in [
                &self.model,
                &self.input,
                &self.output,
                &self.cache_read,
                &self.cache_write,
            ] {
                field.update(cx, |i, cx| i.set_value("", window, cx));
            }
        }
        let task = blocking::run(cx, move || core.set_usage_pricing(saved));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.pricing = next,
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
        let rows: Vec<_> = self
            .pricing
            .models
            .iter()
            .enumerate()
            .map(|(i, (model, p))| {
                let remove_id = model.clone();
                let desc = SharedString::from(format!(
                    "in ${} · out ${} · cache read ${} · cache write ${} / 1M",
                    fmt_rate(p.input),
                    fmt_rate(p.output),
                    fmt_rate(p.cache_read),
                    fmt_rate(p.cache_write),
                ));
                item(
                    labeled(("usage.price.row", i), model.clone()),
                    Some(desc),
                    cx,
                )
                .child(button(
                    ("usage.price.remove", i),
                    "Remove",
                    !self.busy,
                    cx,
                    move |this, _, cx| this.remove_row(remove_id.clone(), cx),
                ))
                .into_any_element()
            })
            .collect();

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

        let form =
            div()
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
                                        .child("Model"),
                                )
                                .child(ui::input(&self.model, cx).id("usage.price.model")),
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
                        .child(div().text_size(text::label()).text_color(t.muted).child(
                            "USD per million tokens. Empty by default; no prices are guessed.",
                        ))
                        .child(
                            div()
                                .relative()
                                .child(primary(
                                    "usage.price.add",
                                    "Save price",
                                    !self.busy,
                                    cx,
                                    Self::save_row,
                                ))
                                .child(ui::anchor("usage.price.add")),
                        ),
                );

        let table_title = format!("Configured models ({})", self.pricing.models.len());
        let table = if rows.is_empty() {
            card(
                Some(&table_title),
                None,
                vec![
                    div()
                        .px(space::MD)
                        .py(space::LG)
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(labeled(
                            "usage.price.empty",
                            "No model prices configured. Reported provider costs are still shown.",
                        ))
                        .into_any_element(),
                ],
                cx,
            )
        } else {
            card(Some(&table_title), None, rows, cx)
        };

        layout(
            "settings.usage",
            "Usage & pricing",
            "Set USD per million tokens per model to show estimated costs alongside provider-reported costs.",
            None,
            cx,
        )
        .child(table)
        .child(card(
            Some("Add or update model price"),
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
