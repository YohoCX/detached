//! What the agents spent on one machine: the sums, the days, the limits and a table of what it
//! went to.

use std::rc::Rc;

use detached_core::usage::{Period, Report, SessionRow, today_iso};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, Render, SharedString, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::settings::Settings;
use kit::basis::{Icon, column, row, scroll, small};
use kit::controls::{FieldEvent, FieldState, button, field, icon_button, segmented, select};
use kit::patterns::{banner, empty};
use kit::theme::Tone;
use kit::tokens::{space, width};

use super::table::{Group, Order};
use super::{chart, table};
use crate::settings;

const PERIODS: [(&str, Option<Period>); 5] = [
    ("Today", Some(Period::Today)),
    ("7 days", Some(Period::Days7)),
    ("30 days", Some(Period::Days30)),
    ("All", Some(Period::All)),
    ("Custom", None),
];
const CUSTOM: usize = PERIODS.len() - 1;
const DATE: usize = 14;

/// A machine whose spending can be shown.
#[derive(Clone)]
pub struct Machine {
    pub name: SharedString,
    pub scope: Scope,
}

/// A row that leads somewhere was picked.
pub enum Picked {
    Chat(Scope, Box<SessionRow>),
    Mission(Scope, String),
}

pub struct UsageView {
    machines: Vec<Machine>,
    machine: usize,
    picked: usize,
    period: Period,
    pub(super) group: Group,
    pub(super) order: Order,
    from: Entity<FieldState>,
    to: Entity<FieldState>,
    fault: Option<String>,
    report: Option<Rc<Report>>,
    error: Option<String>,
    generation: u64,
    _subs: [Subscription; 3],
}

impl EventEmitter<Picked> for UsageView {}

impl UsageView {
    pub fn new(machines: Vec<Machine>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut date = || {
            cx.new(|cx| {
                FieldState::new(window, cx)
                    .placeholder("YYYY-MM-DD")
                    .default_value(today_iso())
            })
        };
        let (from, to) = (date(), date());
        let apply =
            |this: &mut Self, _: Entity<FieldState>, event: &FieldEvent, cx: &mut Context<Self>| {
                if matches!(event, FieldEvent::PressEnter { .. }) {
                    this.pick_period(CUSTOM, cx);
                }
            };
        let mut view = Self {
            machines,
            machine: 0,
            picked: 2,
            period: Period::Days30,
            group: Group::Agent,
            order: Order::default(),
            fault: None,
            report: None,
            error: None,
            generation: 0,
            _subs: [
                cx.observe(&Settings::global(cx), |this, _, cx| this.reload(cx)),
                cx.subscribe(&from, apply),
                cx.subscribe(&to, apply),
            ],
            from,
            to,
        };
        view.reload(cx);
        view
    }

    /// The machines now; the one that is shown stays if it is there.
    pub fn set_machines(&mut self, machines: Vec<Machine>, cx: &mut Context<Self>) {
        let shown = self.scope().map(|s| s.id().clone());
        let same = |m: &Machine| Some(m.scope.id()) == shown.as_ref();
        let machine = machines.iter().position(same);
        self.machines = machines;
        self.machine = machine.unwrap_or(0);
        if machine.is_none() {
            self.report = None;
            self.reload(cx);
        }
        cx.notify();
    }

    fn scope(&self) -> Option<&Scope> {
        self.machines.get(self.machine).map(|m| &m.scope)
    }

    fn pick_period(&mut self, n: usize, cx: &mut Context<Self>) {
        self.picked = n;
        self.fault = None;
        let period = PERIODS[n].1.map_or_else(
            || {
                let day = |field: &Entity<FieldState>| field.read(cx).value().to_string();
                Period::from_dates(&day(&self.from), &day(&self.to))
            },
            Ok,
        );
        match period {
            Ok(period) => {
                self.period = period;
                self.reload(cx);
            }
            Err(e) => self.fault = Some(e.to_string()),
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.scope() else { return };
        let loaded = scope.usage(cx, self.period);
        self.generation += 1;
        let generation = self.generation;
        self.error = None;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = loaded.await;
            _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(report) => this.report = Some(Rc::new(report)),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn picked(&self, n: usize, cx: &mut Context<Self>) {
        let (Some(report), Some(scope)) = (&self.report, self.scope()) else {
            return;
        };
        match self.group {
            Group::Chat => {
                if let Some(row) = table::chats(report, self.order).get(n) {
                    cx.emit(Picked::Chat(scope.clone(), Box::new((*row).clone())));
                }
            }
            Group::Mission => {
                if let Some(row) = table::rows(report, self.group, self.order).get(n)
                    && !row.key.is_empty()
                {
                    cx.emit(Picked::Mission(scope.clone(), row.key.clone()));
                }
            }
            _ => {}
        }
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.report else { return };
        let group = self.group.of();
        let csv = report.csv(group);
        let name = format!(
            "detached-usage-{}-{}.csv",
            self.period.slug(),
            group.as_str()
        );
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder for usage CSV".into()),
        });
        kernel::spawn(cx, async move |cx| {
            let folder = picked.await.ok().and_then(Result::ok).flatten();
            let Some(folder) = folder.into_iter().flatten().next() else {
                return;
            };
            let path = folder.join(name);
            let saved = cx.update(|cx| {
                let path = path.clone();
                blocking::run(cx, move || {
                    detached_core::store::atomic(&path, csv.as_bytes())
                })
            });
            let saved = saved.await;
            cx.update(|cx| match saved {
                Ok(()) => kernel::activity::say(format!("Saved {}", path.display()), false, cx),
                Err(e) => {
                    kernel::activity::say(format!("Could not save the CSV: {e}"), true, cx);
                }
            });
        })
        .detach();
    }

    fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let periods = segmented("usage.period", "Period", PERIODS.map(|(name, _)| name))
            .picked(self.picked)
            .on_pick(move |n, _, cx| {
                _ = this.update(cx, |v, cx| v.pick_period(n, cx));
            });
        let this = cx.weak_entity();
        let machines = (self.machines.len() > 1).then(|| {
            select(
                "usage.machine",
                "Machine",
                self.machines.iter().map(|m| m.name.clone()),
            )
            .picked(self.machine)
            .on_pick(move |n, _, cx| {
                _ = this.update(cx, |v, cx| {
                    v.machine = n;
                    v.report = None;
                    v.reload(cx);
                });
            })
        });
        let export = button("usage.export", "Save as CSV")
            .quiet()
            .disabled(self.report.is_none())
            .on_click(cx.listener(|this, _, _, cx| this.export(cx)));
        row()
            .flex_none()
            .justify_between()
            .child(
                row()
                    .child(
                        div()
                            .relative()
                            .child(periods)
                            .child(ui::anchor("usage.period")),
                    )
                    .children(machines),
            )
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .child(
                        button("usage.pricing", "Prices")
                            .quiet()
                            .on_click(|_, _, cx| settings::open(cx, "usage")),
                    )
                    .child(
                        div()
                            .relative()
                            .child(export)
                            .child(ui::anchor("usage.export")),
                    )
                    .child(
                        icon_button("usage.refresh", Icon::Refresh, "Refresh")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .into_any_element()
    }

    fn dates(&self, cx: &mut Context<Self>) -> AnyElement {
        let day = |id: &'static str, name: &'static str, state| {
            row()
                .child(small(name).dim())
                .child(div().w(width::letters(DATE)).child(field(id, state, name)))
        };
        row()
            .id("usage.custom")
            .test_support()
            .flex_none()
            .child(day("usage.custom.from", "From", &self.from))
            .child(day("usage.custom.to", "To", &self.to))
            .child(
                button("usage.custom.apply", "Show")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_period(CUSTOM, cx))),
            )
            .children(self.fault.clone().map(|e| small(e).tone(Tone::Bad)))
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.error {
            return banner("usage.error", error.clone())
                .tone(Tone::Bad)
                .button(
                    button("usage.retry", "Retry")
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element();
        }
        let Some(report) = &self.report else {
            return empty("Counting…").into_any_element();
        };
        column()
            .gap(space::XL)
            .child(chart::sums(&report.totals, cx))
            .child(chart::days(report, cx))
            .children(chart::limits(report, cx))
            .child(self.table(report, cx))
            .into_any_element()
    }
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.bar(cx);
        let dates = (self.picked == CUSTOM).then(|| self.dates(cx));
        let body = self.body(cx);
        let page = |inner: AnyElement| {
            row()
                .w_full()
                .justify_center()
                .px(space::XL)
                .child(div().w_full().min_w_0().max_w(width::page()).child(inner))
        };
        column()
            .id("usage")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(space::MD)
            .child(page(bar))
            .when_some(dates, |c, dates| c.child(page(dates)))
            .child(scroll("usage.body", page(body).pb(space::XL)))
    }
}
