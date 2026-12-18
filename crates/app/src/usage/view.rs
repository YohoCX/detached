//! Usage report screen & dock view: period filter, summary header, stacked daily bar chart,
//! limit shares, sortable breakdown tables, session open, and CSV export.

use std::path::PathBuf;

use detached_core::adapters::PROVIDERS;
use detached_core::usage::{
    self, DayRow, GroupBy, Period, Report, SessionRow, Totals, WindowShare,
};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::input::{Enter as InputEnter, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
    relative,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::settings::Settings;
use ui::key_hints::HintClick;
use ui::theme::{control, mono, usage as tok};
use ui::{self, Icon, radius, space, text, theme};

use super::open_as_tab;
use crate::{chat, settings, shell};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PeriodChoice {
    Today,
    Days7,
    Days30,
    All,
    Custom,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Provider,
    Model,
    Repo,
    Kind,
    Session,
}

impl Tab {
    const fn group(self) -> GroupBy {
        match self {
            Self::Provider => GroupBy::Provider,
            Self::Model => GroupBy::Model,
            Self::Repo => GroupBy::Repo,
            Self::Kind => GroupBy::Kind,
            Self::Session => GroupBy::Session,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Turns,
    Input,
    Output,
    Cache,
    Time,
    Cost,
}

pub struct UsageView {
    period_choice: PeriodChoice,
    period: Period,
    tab: Tab,
    sort: (SortCol, bool),
    from_input: Entity<InputState>,
    to_input: Entity<InputState>,
    custom_error: Option<String>,
    report: Option<Report>,
    error: Option<String>,
    generation: u64,
    in_overlay: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl UsageView {
    pub fn new(in_overlay: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let today = usage::today_iso();
        let from_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("YYYY-MM-DD")
                .default_value(today.clone())
        });
        let to_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("YYYY-MM-DD")
                .default_value(today)
        });
        let _settings = cx.observe(&Settings::global(cx), |this, _, cx| this.reload(cx));
        let mut view = Self {
            period_choice: PeriodChoice::Days30,
            period: Period::Days30,
            tab: Tab::Provider,
            sort: (SortCol::Input, false),
            from_input,
            to_input,
            custom_error: None,
            report: None,
            error: None,
            generation: 0,
            in_overlay,
            focus: cx.focus_handle(),
            _subs: vec![_settings],
        };
        view.reload(cx);
        view
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn pick_period(&mut self, choice: PeriodChoice, cx: &mut Context<Self>) {
        self.period_choice = choice;
        self.custom_error = None;
        match choice {
            PeriodChoice::Today => {
                self.period = Period::Today;
                self.reload(cx);
            }
            PeriodChoice::Days7 => {
                self.period = Period::Days7;
                self.reload(cx);
            }
            PeriodChoice::Days30 => {
                self.period = Period::Days30;
                self.reload(cx);
            }
            PeriodChoice::All => {
                self.period = Period::All;
                self.reload(cx);
            }
            PeriodChoice::Custom => self.apply_custom(cx),
        }
    }

    fn apply_custom(&mut self, cx: &mut Context<Self>) {
        let from = self.from_input.read(cx).value().to_string();
        let to = self.to_input.read(cx).value().to_string();
        match Period::from_dates(&from, &to) {
            Ok(period) => {
                self.custom_error = None;
                self.period = period;
                self.reload(cx);
            }
            Err(e) => {
                self.custom_error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let seq = self.generation;
        let period = self.period;
        let core = kernel::core(cx).clone();
        self.error = None;
        let task = blocking::run(cx, move || usage::report(&core, period));
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != seq {
                    return;
                }
                match result {
                    Ok(report) => this.report = Some(report),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_sort(&mut self, col: SortCol, cx: &mut Context<Self>) {
        if self.sort.0 == col {
            self.sort.1 = !self.sort.1;
        } else {
            self.sort = (col, col == SortCol::Name);
        }
        cx.notify();
    }

    fn export_csv(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.report.clone() else {
            return;
        };
        let csv = report.csv(self.tab.group());
        let filename = format!(
            "detached-usage-{}-{}.csv",
            self.period.slug(),
            self.tab.group().as_str()
        );
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder for usage CSV".into()),
        });
        kernel::spawn(cx, async move |cx| {
            let folder: Option<PathBuf> = picked
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut v| v.drain(..).next());
            let Some(folder) = folder else { return };
            let path = folder.join(filename);
            let write_path = path.clone();
            let done = cx.update(|cx| blocking::run(cx, move || std::fs::write(&write_path, csv)));
            let result = done.await;
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| match result {
                    Ok(()) => a.say(
                        format!("Exported usage CSV to {}", path.display()),
                        false,
                        cx,
                    ),
                    Err(e) => a.say(format!("Could not export CSV: {e}"), true, cx),
                });
            });
        })
        .detach();
    }

    fn open_session(&self, row: &SessionRow, window: &mut Window, cx: &mut App) {
        let Some(provider) = PROVIDERS.iter().find(|p| p.id == row.provider).copied() else {
            Activity::global(cx).update(cx, |a, cx| {
                a.say(format!("Unknown provider {}", row.provider), true, cx);
            });
            return;
        };
        let Some(cwd) = row.cwd.clone().filter(|s| !s.is_empty()) else {
            Activity::global(cx).update(cx, |a, cx| {
                a.say("This session has no directory to reopen.", false, cx);
            });
            return;
        };
        if self.in_overlay {
            ui::overlay::close(window, cx);
        }
        shell::enter_session(window, cx);
        chat::resume(cwd, provider, row.id.clone(), cx);
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let this = cx.weak_entity();
        let periods = ui::segmented(
            "usage.period",
            &[
                (PeriodChoice::Today, "Today"),
                (PeriodChoice::Days7, "7d"),
                (PeriodChoice::Days30, "30d"),
                (PeriodChoice::All, "All"),
                (PeriodChoice::Custom, "Custom"),
            ],
            self.period_choice,
            move |choice, _, cx| {
                this.update(cx, |v, cx| v.pick_period(choice, cx)).ok();
            },
            cx,
        )
        .test_support()
        .relative()
        .child(ui::anchor("usage.period"));
        let export = ui::button("usage.export", "Export CSV", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Export CSV")
            .relative()
            .child(ui::anchor("usage.export"))
            .on_hint_click(cx.listener(|this, _, _, cx| this.export_csv(cx)));
        let pricing = ui::quiet_button("usage.pricing", "Pricing…", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Pricing settings")
            .on_hint_click(cx.listener(|this, _, w, cx| {
                if this.in_overlay {
                    ui::overlay::close(w, cx);
                }
                settings::open(cx, "usage");
            }));
        let refresh = ui::titled(
            ui::icon_button("usage.refresh", Icon::Refresh.size(control::ICON), cx),
            "Refresh",
        )
        .test_support()
        .on_hint_click(cx.listener(|this, _, _, cx| this.reload(cx)));

        let open_tab = self.in_overlay.then(|| {
            ui::quiet_button("usage.openTab", "Open as tab", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Open as tab")
                .on_hint_click(|_, w, cx| open_as_tab(w, cx))
        });

        let custom_row = (self.period_choice == PeriodChoice::Custom).then(|| {
            let apply = ui::button("usage.custom.apply", "Apply", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Apply custom range")
                .on_hint_click(cx.listener(|this, _, _, cx| this.apply_custom(cx)));
            div()
                .id("usage.custom")
                .test_support()
                .flex()
                .items_center()
                .gap(space::SM)
                .px(space::LG)
                .pb(space::SM)
                .on_action(cx.listener(|this, _: &InputEnter, _, cx| {
                    this.apply_custom(cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("From"),
                )
                .child(
                    div()
                        .w(tok::date_w())
                        .child(ui::input(&self.from_input, cx).id("usage.custom.from")),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("To"),
                )
                .child(
                    div()
                        .w(tok::date_w())
                        .child(ui::input(&self.to_input, cx).id("usage.custom.to")),
                )
                .child(apply)
                .children(self.custom_error.as_ref().map(|e| {
                    div()
                        .text_size(text::small())
                        .text_color(t.error)
                        .child(e.clone())
                }))
        });

        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .px(space::LG)
                    .py(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .child(
                                div()
                                    .text_size(text::heading())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Usage"),
                            )
                            .child(periods),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(pricing)
                            .child(export)
                            .child(refresh)
                            .children(open_tab),
                    ),
            )
            .children(custom_row)
            .into_any_element()
    }

    fn header(&self, totals: &Totals, cx: &App) -> AnyElement {
        let t = theme(cx);
        let tokens_value = fmt_tokens(totals.total_tokens());
        let prompt = totals.prompt_tokens();
        let cache = totals
            .cache_read_tokens
            .saturating_add(totals.cache_write_tokens);
        let tokens_sub = if cache > 0 {
            let uncached = if totals.input_includes_cache_turns > 0 {
                "uncached*"
            } else {
                "uncached"
            };
            format!(
                "{} in ({} {uncached}, {} cache) · {} out",
                fmt_tokens(prompt),
                fmt_tokens(totals.input_tokens),
                fmt_tokens(cache),
                fmt_tokens(totals.output_tokens),
            )
        } else {
            format!(
                "{} in · {} out",
                fmt_tokens(prompt),
                fmt_tokens(totals.output_tokens),
            )
        };
        let (cost_value, cost_sub) = fmt_cost_pair(totals);
        let turns_value = totals.turns.to_string();
        let time_value = fmt_duration(totals.duration_ms);

        let card = |id: &'static str, title: &'static str, value: String, sub: String| {
            div()
                .id(id)
                .test_support()
                .aria_label(format!("{title}: {value}"))
                .aria_description(sub.clone())
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(space::XXS)
                .p(space::MD)
                .rounded(radius::WIDGET)
                .bg(t.card)
                .border_1()
                .border_color(t.line)
                .child(
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(title),
                )
                .child(
                    div()
                        .font_family(mono(cx))
                        .text_size(text::page())
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(value),
                )
                .child(
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .truncate()
                        .child(sub),
                )
        };

        div()
            .id("usage.header")
            .test_support()
            .flex()
            .gap(space::MD)
            .child(card(
                "usage.total.tokens",
                "Tokens",
                tokens_value,
                tokens_sub,
            ))
            .child(card("usage.total.cost", "Cost", cost_value, cost_sub))
            .child(card(
                "usage.total.turns",
                "Turns",
                turns_value,
                "recorded".into(),
            ))
            .child(card(
                "usage.total.time",
                "Agent time",
                time_value,
                "active duration".into(),
            ))
            .into_any_element()
    }

    fn chart(&self, report: &Report, cx: &App) -> AnyElement {
        let t = theme(cx);
        let providers: Vec<String> = report.by_provider.iter().map(|r| r.key.clone()).collect();
        let max_tokens = report
            .by_day
            .iter()
            .map(|d| d.totals.total_tokens())
            .max()
            .unwrap_or(0)
            .max(1);

        let legend = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::MD)
            .children(providers.iter().enumerate().map(|(i, p)| {
                let color = provider_color(p, i, cx);
                div()
                    .flex()
                    .items_center()
                    .gap(space::XS)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(div().size(tok::DOT).rounded(radius::PILL).bg(color))
                    .child(usage::provider_label(p))
            }));

        let bars: AnyElement = if report.by_day.is_empty() {
            div()
                .h(tok::CHART_H)
                .flex()
                .items_center()
                .justify_center()
                .text_size(text::small())
                .text_color(t.muted)
                .child("No turns in this period.")
                .into_any_element()
        } else {
            let cols: Vec<_> = report
                .by_day
                .iter()
                .enumerate()
                .map(|(di, day)| day_bar(di, day, &providers, max_tokens, cx))
                .collect();
            let first = report
                .by_day
                .first()
                .map(|d| d.day.clone())
                .unwrap_or_default();
            let last = report
                .by_day
                .last()
                .map(|d| d.day.clone())
                .unwrap_or_default();
            let axis = div()
                .flex()
                .justify_between()
                .text_size(text::label())
                .font_family(mono(cx))
                .text_color(t.muted)
                .child(first.clone())
                .when(last != first, |d| d.child(last));
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(space::XS)
                .child(
                    div()
                        .id("usage.chart.bars")
                        .test_support()
                        .w_full()
                        .min_w_0()
                        .h(tok::CHART_H)
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .flex()
                        .items_end()
                        .gap(space::XXS)
                        .pt(space::XS)
                        .border_b_1()
                        .border_color(t.line)
                        .children(cols),
                )
                .child(axis)
                .into_any_element()
        };

        div()
            .id("usage.chart")
            .test_support()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(space::SM)
            .p(space::MD)
            .rounded(radius::WIDGET)
            .bg(t.card)
            .border_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Daily tokens by provider"),
                    )
                    .child(legend),
            )
            .child(bars)
            .into_any_element()
    }

    fn limit_shares(&self, report: &Report, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let items: Vec<_> = report
            .by_provider
            .iter()
            .filter(|r| !r.totals.limit_share.is_empty())
            .flat_map(|r| {
                let name = r.label.clone();
                r.totals
                    .limit_share
                    .iter()
                    .map(move |(w, share)| (name.clone(), w.clone(), share.clone()))
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        Some(
            div()
                .id("usage.limits")
                .test_support()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::SM)
                .px(space::MD)
                .py(space::SM)
                .rounded(radius::WIDGET)
                .bg(t.card)
                .border_1()
                .border_color(t.line)
                .child(
                    div()
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("Limit share used"),
                )
                .children(items.into_iter().enumerate().map(|(i, (p, w, share))| {
                    let label = if share.count() > 1 {
                        format!(
                            "{p} · {w}: {:.1}% latest · {:.1}% max ({} periods)",
                            share.latest(),
                            share.max(),
                            share.count()
                        )
                    } else {
                        format!("{p} · {w}: {:.1}%", share.latest())
                    };
                    let tip = SharedString::from(limit_share_tooltip(&share));
                    div()
                        .id(("usage.limit", i))
                        .test_support()
                        .aria_label(label.clone())
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .px(space::SM)
                        .py(space::XXS)
                        .rounded(radius::BADGE)
                        .bg(t.panel_bg)
                        .border_1()
                        .border_color(t.line)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .child(label)
                }))
                .into_any_element(),
        )
    }

    fn table(&self, report: &Report, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let this = cx.weak_entity();
        let tabs = ui::segmented(
            "usage.tab",
            &[
                (Tab::Provider, "Providers"),
                (Tab::Model, "Models"),
                (Tab::Repo, "Repos"),
                (Tab::Kind, "Kinds"),
                (Tab::Session, "Top sessions"),
            ],
            self.tab,
            move |tab, _, cx| {
                this.update(cx, |v, cx| {
                    v.tab = tab;
                    cx.notify();
                })
                .ok();
            },
            cx,
        )
        .test_support();

        let col_btn =
            |col: SortCol, title: &'static str, width: Option<gpui_kit::Pixels>, right: bool| {
                let arrow = if self.sort.0 == col {
                    if self.sort.1 { " ↑" } else { " ↓" }
                } else {
                    ""
                };
                let d = div()
                    .id(("usage.sort", col as usize))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Sort by {title}"))
                    .cursor_pointer()
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if self.sort.0 == col { t.fg } else { t.muted })
                    .hover(|s| s.text_color(t.fg))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(col, cx)))
                    .child(format!("{title}{arrow}"));
                let d = match width {
                    Some(w) => d.flex_none().w(w),
                    None => d.flex_1().min_w_0(),
                };
                if right { d.flex().justify_end() } else { d }
            };

        let header = div()
            .flex()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(t.line)
            .bg(t.header_bg)
            .child(col_btn(SortCol::Name, "Name", None, false))
            .child(col_btn(
                SortCol::Turns,
                "Turns",
                Some(tok::col_turns()),
                true,
            ))
            .child(col_btn(SortCol::Input, "Input", Some(tok::col_num()), true))
            .child(col_btn(
                SortCol::Output,
                "Output",
                Some(tok::col_num()),
                true,
            ))
            .child(col_btn(SortCol::Cache, "Cache", Some(tok::col_num()), true))
            .child(col_btn(SortCol::Time, "Time", Some(tok::col_time()), true))
            .child(col_btn(SortCol::Cost, "Cost", Some(tok::col_cost()), true));

        let rows: Vec<AnyElement> = match self.tab {
            Tab::Session => {
                let mut list: Vec<&SessionRow> = report.by_session.iter().collect();
                list.sort_by(|a, b| {
                    cmp_totals(&a.title, &a.totals, &b.title, &b.totals, self.sort)
                });
                list.into_iter()
                    .take(100)
                    .enumerate()
                    .map(|(i, s)| {
                        let cloned = s.clone();
                        let sub = match &s.repo {
                            Some(r) => format!("{} · {r}", usage::provider_label(&s.provider)),
                            None => usage::provider_label(&s.provider),
                        };
                        table_row(("usage.row", i), &s.title, Some(&sub), &s.totals, true, cx)
                            .on_hint_click(cx.listener(move |this, _, w, cx| {
                                this.open_session(&cloned, w, cx);
                            }))
                            .into_any_element()
                    })
                    .collect()
            }
            _ => {
                let source = match self.tab {
                    Tab::Provider => &report.by_provider,
                    Tab::Model => &report.by_model,
                    Tab::Repo => &report.by_repo,
                    Tab::Kind => &report.by_kind,
                    Tab::Session => unreachable!(),
                };
                let mut list: Vec<_> = source.iter().collect();
                list.sort_by(|a, b| {
                    cmp_totals(&a.label, &a.totals, &b.label, &b.totals, self.sort)
                });
                list.into_iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let sub =
                            (self.tab == Tab::Repo && !r.key.is_empty()).then_some(r.key.as_str());
                        table_row(("usage.row", i), &r.label, sub, &r.totals, false, cx)
                            .into_any_element()
                    })
                    .collect()
            }
        };

        let empty = rows.is_empty().then(|| {
            div()
                .id("usage.empty")
                .test_support()
                .p(space::XL)
                .text_size(text::small())
                .text_color(t.muted)
                .child("No usage records for this period.")
        });

        let footnote = cache_footnote(&report.totals).map(|note| {
            div()
                .id("usage.cache.note")
                .test_support()
                .aria_label(note.clone())
                .text_size(text::label())
                .text_color(t.muted)
                .child(note)
        });

        div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(div().flex().items_center().justify_between().child(tabs))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(radius::WIDGET)
                    .border_1()
                    .border_color(t.line)
                    .overflow_hidden()
                    .bg(t.panel_bg)
                    .child(header)
                    .children(rows)
                    .children(empty),
            )
            .children(footnote)
            .into_any_element()
    }
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body: AnyElement = if let Some(err) = &self.error {
            div()
                .p(space::XL)
                .text_size(text::small())
                .text_color(t.error)
                .child(err.clone())
                .into_any_element()
        } else if let Some(report) = self.report.clone() {
            div()
                .id("usage.body")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .p(space::LG)
                .gap(space::LG)
                .child(self.header(&report.totals, cx))
                .child(self.chart(&report, cx))
                .children(self.limit_shares(&report, cx))
                .child(self.table(&report, cx))
                .into_any_element()
        } else {
            div()
                .p(space::XL)
                .text_size(text::small())
                .text_color(t.muted)
                .child("Loading usage…")
                .into_any_element()
        };

        div()
            .id("usage")
            .test_support()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(t.panel_bg)
            .text_color(t.fg)
            .child(self.toolbar(cx))
            .child(body)
    }
}

fn day_bar(
    index: usize,
    day: &DayRow,
    providers: &[String],
    max_tokens: u64,
    cx: &App,
) -> AnyElement {
    let total = day.totals.total_tokens();
    let frac = (total as f32 / max_tokens as f32).clamp(0.02, 1.0);
    let mut tip = format!("{}: {} tokens", day.day, fmt_tokens(total));
    let mut segments = Vec::new();
    for (pi, p) in providers.iter().enumerate() {
        if let Some(pt) = day.by_provider.get(p) {
            let n = pt.total_tokens();
            if n > 0 {
                tip.push_str(&format!(
                    "\n{}: {}",
                    usage::provider_label(p),
                    fmt_tokens(n)
                ));
                let share = (n as f32 / total.max(1) as f32).clamp(0.02, 1.0);
                segments.push(
                    div()
                        .w_full()
                        .h(relative(share))
                        .bg(provider_color(p, pi, cx)),
                );
            }
        }
    }
    let tip = SharedString::from(tip);
    div()
        .id(("usage.day", index))
        .test_support()
        .aria_label(format!("{} {}", day.day, fmt_tokens(total)))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .flex_1()
        .min_w(tok::BAR_MIN_W)
        .max_w(tok::BAR_MAX_W)
        .h_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .w_full()
                .h(relative(frac))
                .rounded_t(radius::BADGE)
                .overflow_hidden()
                .flex()
                .flex_col()
                .justify_end()
                .children(segments),
        )
        .into_any_element()
}

fn table_row(
    id: (&'static str, usize),
    label: &str,
    sub: Option<&str>,
    totals: &Totals,
    clickable: bool,
    cx: &App,
) -> ObservedElement<gpui_kit::Stateful<gpui_kit::Div>> {
    let t = theme(cx);
    let prompt = totals.prompt_tokens();
    let cache = totals
        .cache_read_tokens
        .saturating_add(totals.cache_write_tokens);
    let unrecorded = totals.cache_unrecorded_turns + totals.input_includes_cache_turns;
    let input_text = if unrecorded > 0 {
        format!("{}*", fmt_tokens(prompt))
    } else {
        fmt_tokens(prompt)
    };
    let cache_text = if cache == 0 && unrecorded > 0 {
        "—".into()
    } else if unrecorded > 0 {
        format!("{}*", fmt_tokens(cache))
    } else {
        fmt_tokens(cache)
    };
    let cost = fmt_cost_inline(totals);
    let aria = format!(
        "{label} · {} turns · {} tokens · {cost}",
        totals.turns,
        fmt_tokens(totals.total_tokens())
    );
    let caveat = cache_footnote(totals);
    let desc = match &caveat {
        Some(note) => format!(
            "in {input_text} · out {} · cache {cache_text} · {note}",
            fmt_tokens(totals.output_tokens)
        ),
        None => format!(
            "in {input_text} · out {} · cache {cache_text}",
            fmt_tokens(totals.output_tokens)
        ),
    };
    let input_tip = input_tooltip(totals, cache);
    let cache_tip = cache_tooltip(totals, cache);
    let num = |s: String, w: gpui_kit::Pixels| {
        div()
            .flex_none()
            .w(w)
            .flex()
            .justify_end()
            .font_family(mono(cx))
            .text_size(text::small())
            .text_color(t.muted)
            .child(s)
    };
    let num_tip = |cell_id: (&'static str, usize), s: String, tip: Option<String>| {
        let base = num(s, tok::col_num()).id(cell_id);
        match tip {
            Some(text) => {
                let tip = SharedString::from(text);
                base.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            }
            None => base,
        }
    };
    div()
        .id(id)
        .test_support()
        .aria_label(aria)
        .aria_description(desc)
        .when(clickable, |d| d.role(Role::Button).cursor_pointer())
        .flex()
        .items_center()
        .gap(space::SM)
        .min_h(tok::row())
        .px(space::MD)
        .py(space::XS)
        .border_b_1()
        .border_color(t.line)
        .hover(|s| s.bg(t.hover))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(text::small())
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(label.to_owned()),
                )
                .children(sub.map(|s| {
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .truncate()
                        .child(s.to_owned())
                })),
        )
        .child(num(totals.turns.to_string(), tok::col_turns()))
        .child(num_tip(("usage.row.in", id.1), input_text, input_tip))
        .child(num(fmt_tokens(totals.output_tokens), tok::col_num()))
        .child(num_tip(("usage.row.cache", id.1), cache_text, cache_tip))
        .child(num(fmt_duration(totals.duration_ms), tok::col_time()))
        .child(
            div()
                .flex_none()
                .w(tok::col_cost())
                .flex()
                .justify_end()
                .font_family(mono(cx))
                .text_size(text::small())
                .text_color(if cost == "—" { t.muted } else { t.fg })
                .truncate()
                .child(cost),
        )
}

const MAX_LIMIT_TOOLTIP_PERIODS: usize = 10;

fn limit_share_tooltip(share: &WindowShare) -> String {
    let mut lines: Vec<String> = share
        .periods
        .iter()
        .rev()
        .take(MAX_LIMIT_TOOLTIP_PERIODS)
        .map(|(&reset_ms, &pct)| {
            format!(
                "{:.1}% (reset {})",
                pct,
                detached_core::limits::reset_time(reset_ms)
            )
        })
        .collect();
    if let Some(rest) = share.periods.len().checked_sub(MAX_LIMIT_TOOLTIP_PERIODS)
        && rest > 0
    {
        let noun = if rest == 1 { "period" } else { "periods" };
        lines.push(format!("… and {rest} earlier {noun}"));
    }
    lines.join("\n")
}

fn cache_footnote(t: &Totals) -> Option<String> {
    let mut parts = Vec::new();
    if t.cache_unrecorded_turns > 0 {
        parts.push(format!(
            "Cache not recorded for {} turn(s).",
            t.cache_unrecorded_turns
        ));
    }
    if t.input_includes_cache_turns > 0 {
        parts.push(format!(
            "Input includes cache for {} older turn(s) (not recorded separately).",
            t.input_includes_cache_turns
        ));
    }
    (!parts.is_empty()).then(|| format!("* {}", parts.join(" ")))
}

fn input_tooltip(t: &Totals, cache: u64) -> Option<String> {
    let mut lines = Vec::new();
    if cache > 0 {
        let uncached = if t.input_includes_cache_turns > 0 {
            "uncached*"
        } else {
            "uncached"
        };
        lines.push(format!(
            "{} {uncached} + {} cache",
            fmt_tokens(t.input_tokens),
            fmt_tokens(cache)
        ));
    }
    if t.cache_unrecorded_turns > 0 {
        lines.push(format!(
            "Cache not recorded for {} turn(s).",
            t.cache_unrecorded_turns
        ));
    }
    if t.input_includes_cache_turns > 0 {
        lines.push(format!(
            "Input includes cache for {} older turn(s).",
            t.input_includes_cache_turns
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn cache_tooltip(t: &Totals, cache: u64) -> Option<String> {
    let mut lines = Vec::new();
    if cache > 0 {
        lines.push(format!(
            "{} read / {} write",
            fmt_tokens(t.cache_read_tokens),
            fmt_tokens(t.cache_write_tokens)
        ));
    }
    if t.cache_unrecorded_turns > 0 {
        lines.push(format!(
            "Cache not recorded for {} turn(s).",
            t.cache_unrecorded_turns
        ));
    }
    if t.input_includes_cache_turns > 0 {
        lines.push(format!(
            "Input includes cache for {} older turn(s); not recorded separately.",
            t.input_includes_cache_turns
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn provider_color(id: &str, fallback_index: usize, cx: &App) -> Hsla {
    let t = theme(cx);
    let slot = match id {
        "claude" => 0,
        "codex" => 1,
        "antigravity" => 2,
        _ => (fallback_index + 3) % t.lanes.len(),
    };
    t.lanes[slot % t.lanes.len()]
}

fn cmp_totals(
    a_name: &str,
    a: &Totals,
    b_name: &str,
    b: &Totals,
    (col, asc): (SortCol, bool),
) -> std::cmp::Ordering {
    let cost_of = |t: &Totals| match (t.reported_cost, t.estimated_cost) {
        (Some(r), Some(e)) => r + e,
        (Some(r), None) => r,
        (None, Some(e)) => e,
        (None, None) => -1.0,
    };
    let ord = match col {
        SortCol::Name => a_name.to_lowercase().cmp(&b_name.to_lowercase()),
        SortCol::Turns => a.turns.cmp(&b.turns),
        SortCol::Input => a.prompt_tokens().cmp(&b.prompt_tokens()),
        SortCol::Output => a.output_tokens.cmp(&b.output_tokens),
        SortCol::Cache => (a.cache_read_tokens + a.cache_write_tokens)
            .cmp(&(b.cache_read_tokens + b.cache_write_tokens)),
        SortCol::Time => a.duration_ms.cmp(&b.duration_ms),
        SortCol::Cost => cost_of(a).total_cmp(&cost_of(b)),
    };
    if asc { ord } else { ord.reverse() }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{},{:03}", n / 1_000, n % 1_000)
    } else {
        n.to_string()
    }
}

fn fmt_usd(v: f64) -> String {
    if v >= 0.01 || v == 0.0 {
        format!("${v:.2}")
    } else {
        format!("${v:.4}")
    }
}

fn fmt_cost_pair(t: &Totals) -> (String, String) {
    match (t.reported_cost, t.estimated_cost) {
        (Some(r), Some(e)) => (
            format!("{} reported", fmt_usd(r)),
            format!("~{} est. from prices", fmt_usd(e)),
        ),
        (Some(r), None) => (fmt_usd(r), "provider reported".into()),
        (None, Some(e)) => (format!("~{}", fmt_usd(e)), "estimated from prices".into()),
        (None, None) => ("—".into(), "no reported cost or prices".into()),
    }
}

fn fmt_cost_inline(t: &Totals) -> String {
    match (t.reported_cost, t.estimated_cost) {
        (Some(r), Some(e)) => format!("{} (~{} est.)", fmt_usd(r), fmt_usd(e)),
        (Some(r), None) => fmt_usd(r),
        (None, Some(e)) => format!("~{} est.", fmt_usd(e)),
        (None, None) => "—".into(),
    }
}

fn fmt_duration(ms: u64) -> String {
    let secs = ms / 1_000;
    let h = secs / 3_600;
    let m = (secs % 3_600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_share_tooltip_caps_to_recent_periods() {
        let mut share = WindowShare::default();
        for i in 1..=10u64 {
            share.periods.insert(i * 1_000, i as f64);
        }
        assert_eq!(limit_share_tooltip(&share).lines().count(), 10);

        share.periods.insert(11_000, 11.0);
        assert_eq!(
            limit_share_tooltip(&share).lines().last(),
            Some("… and 1 earlier period")
        );

        for i in 12..=13u64 {
            share.periods.insert(i * 1_000, i as f64);
        }
        let tip = limit_share_tooltip(&share);
        let lines: Vec<&str> = tip.lines().collect();
        assert_eq!(lines.len(), MAX_LIMIT_TOOLTIP_PERIODS + 1);
        assert!(lines[0].starts_with("13.0%"), "{tip}");
        assert!(lines[9].starts_with("4.0%"), "{tip}");
        assert_eq!(lines[10], "… and 3 earlier periods");
    }
}
