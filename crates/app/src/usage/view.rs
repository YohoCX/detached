//! What the agents spent across machines: the sums, the days, the limits and a table of what it
//! went to.

use std::collections::HashMap;
use std::rc::Rc;

use detached_core::store;
use detached_core::usage::{
    BLOCK, Period, Pricing, Report, SessionRow, load_remote_report, merge_reports,
    save_remote_report, today_iso,
};
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::{Machine as CallMachine, Scope, ScopeId};
use kernel::own::{Own, take_own};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, heading, row, scroll, section_keys, small, tiny, title};
use kit::controls::{FieldEvent, FieldState, button, field, icon_button, segmented, select};
use kit::patterns::{banner, empty};
use kit::theme::Tone;
use kit::tokens::{space, width};

use super::council::{Asked, Reviews};
use super::table::{Group, Order};
use super::{chart, table};
use crate::repos::{RepoScope, repo_menu};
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

#[derive(Clone, PartialEq, Eq)]
enum Target {
    All,
    One(CallMachine),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MachineNote {
    Counting {
        name: SharedString,
        saved_at_ms: Option<i64>,
    },
    AsOf {
        name: SharedString,
        saved_at_ms: i64,
    },
    Missing {
        name: SharedString,
        why: Option<String>,
    },
}

pub struct UsageView {
    machines: Vec<Machine>,
    connected: Vec<bool>,
    target: Target,
    picked: usize,
    period: Period,
    pub(super) group: Group,
    pub(super) order: Order,
    from: Entity<FieldState>,
    to: Entity<FieldState>,
    fault: Option<String>,
    report: Option<Rc<Report>>,
    notes: Vec<MachineNote>,
    session_scopes: HashMap<String, Scope>,
    mission_scopes: HashMap<String, Scope>,
    error: Option<String>,
    generation: u64,
    load: Option<Task<()>>,
    loading: bool,
    /// Turns ended since the report was asked for.
    stale: bool,
    body: ScrollHandle,
    focus: FocusHandle,
    repo: RepoScope,
    /// The numbers of Council in a repository of the open workspace.
    reviews: Option<((ScopeId, String), Entity<Reviews>, Subscription)>,
    asked: bool,
    /// Council is to be scrolled to when it can be.
    bring: bool,
    seen: bool,
    reload_on_seen: bool,
    _subs: [Subscription; 6],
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
        let connected = machines.iter().map(|m| m.scope.is_connected()).collect();
        let mut view = Self {
            machines,
            connected,
            target: Target::All,
            picked: 2,
            period: Period::Days30,
            group: Group::Agent,
            order: Order::default(),
            fault: None,
            report: None,
            notes: Vec::new(),
            session_scopes: HashMap::new(),
            mission_scopes: HashMap::new(),
            error: None,
            generation: 0,
            load: None,
            loading: false,
            stale: false,
            body: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            repo: RepoScope::default(),
            reviews: None,
            asked: false,
            bring: false,
            seen: true,
            reload_on_seen: false,
            _subs: [
                Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
                cx.observe_global::<Own<Asked>>(Self::answer),
                cx.observe_global::<kernel::usage::Recorded>(|this, cx| {
                    this.stale = true;
                    cx.notify();
                }),
                Settings::observe_shown(cx, |this, cx| {
                    if this.seen {
                        this.reload(cx);
                    } else {
                        this.reload_on_seen = true;
                    }
                }),
                cx.subscribe(&from, apply),
                cx.subscribe(&to, apply),
            ],
            from,
            to,
        };
        view.reload(cx);
        view.follow(cx);
        view.answer(cx);
        view
    }

    /// Goes to the numbers of the repository that was asked for.
    fn answer(&mut self, cx: &mut Context<Self>) {
        if let Some(Asked(repo)) = take_own(cx) {
            self.asked = true;
            self.repo = RepoScope::Pinned(repo);
            self.follow(cx);
            self.bring = true;
        }
    }

    /// Goes to Council once what stands above it and its own numbers have their height.
    fn bring_council(&mut self, cx: &App) {
        let counted = self.report.is_some() || self.error.is_some();
        let read = (self.reviews.as_ref()).is_some_and(|(_, reviews, _)| reviews.read(cx).read(cx));
        if self.bring && counted && read {
            self.bring = false;
            self.body.scroll_to_top_of_item(1);
        }
    }

    pub fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
            if std::mem::take(&mut self.reload_on_seen) {
                self.reload(cx);
            }
        }
        if let Some((_, reviews, _)) = &self.reviews {
            reviews.update(cx, |r, cx| r.set_seen(seen, cx));
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let repo = self.repo.resolve(w).map(str::to_owned);
        let of = repo.map(|repo| (w.scope().id().clone(), repo));
        if self.reviews.as_ref().map(|(of, ..)| of) == of.as_ref() {
            return;
        }
        self.reviews = of.map(|of| {
            let reviews = cx.new(|cx| Reviews::new(&of.1, cx));
            let drawn = cx.observe(&reviews, |_, _, cx| cx.notify());
            (of, reviews, drawn)
        });
        cx.notify();
    }

    /// The machines now; the one that is shown stays if it is there.
    pub fn set_machines(&mut self, machines: Vec<Machine>, cx: &mut Context<Self>) {
        let same = self.machines.len() == machines.len()
            && self
                .machines
                .iter()
                .zip(&machines)
                .all(|(old, new)| old.scope.id().machine == new.scope.id().machine);
        if same {
            let renamed = self
                .machines
                .iter()
                .zip(&machines)
                .any(|(old, new)| old.name != new.name);
            self.machines = machines;
            self.sync_links(cx);
            if renamed {
                cx.notify();
            }
            return;
        }
        let reload = match &self.target {
            Target::All => true,
            Target::One(machine) => !machines.iter().any(|m| m.scope.id().machine == *machine),
        };
        if reload && matches!(self.target, Target::One(_)) {
            self.target = Target::All;
        }
        self.connected = machines.iter().map(|m| m.scope.is_connected()).collect();
        self.machines = machines;
        if reload {
            self.report = None;
            self.reload(cx);
        }
        cx.notify();
    }

    /// Reloads when a remote host transitions from offline to connected.
    pub fn sync_links(&mut self, cx: &mut Context<Self>) {
        let now: Vec<bool> = self
            .machines
            .iter()
            .map(|m| m.scope.is_connected())
            .collect();
        let reconnected = now
            .iter()
            .zip(&self.connected)
            .any(|(&live, &was)| live && !was);
        self.connected = now;
        if reconnected {
            self.reload(cx);
        }
    }

    fn selected_machines(&self) -> Vec<Machine> {
        match &self.target {
            Target::All => self.machines.clone(),
            Target::One(machine) => self
                .machines
                .iter()
                .find(|m| m.scope.id().machine == *machine)
                .or_else(|| self.machines.first())
                .cloned()
                .into_iter()
                .collect(),
        }
    }

    fn fallback_scope(&self) -> Option<&Scope> {
        match &self.target {
            Target::One(machine) => self
                .machines
                .iter()
                .find(|m| m.scope.id().machine == *machine)
                .or_else(|| self.machines.first())
                .map(|m| &m.scope),
            Target::All => self.machines.first().map(|m| &m.scope),
        }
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
                if self.period != period {
                    self.report = None;
                }
                self.period = period;
                self.reload(cx);
            }
            Err(e) => self.fault = Some(e.to_string()),
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let targets = self.selected_machines();
        if targets.is_empty() {
            return;
        }
        self.loading = true;
        self.stale = false;
        let period = self.period;
        let mut pending = FuturesUnordered::new();
        let mut slots = Vec::with_capacity(targets.len());
        let mut scopes = Vec::with_capacity(targets.len());
        for (idx, m) in targets.into_iter().enumerate() {
            let task = m.scope.usage(cx, period);
            let host_id = match &m.scope.id().machine {
                CallMachine::Local => None,
                CallMachine::Host(id) => Some(id.clone()),
            };
            scopes.push(m.scope);
            slots.push((idx, host_id, m.name, Slot::Pending));
            pending.push(async move { (idx, task.await) });
        }
        let core = kernel::core(cx).clone();
        // Those that its button "Prices" opens.
        let prices = Settings::in_scope(cx, Workspace::get(cx).scope().id())
            .and_then(|s| s.block(BLOCK))
            .unwrap_or_default();
        self.generation += 1;
        let generation = self.generation;
        self.error = None;
        self.load = Some(kernel::spawn_entity(cx, async move |this, cx| {
            while let Some((idx, res)) = pending.next().await {
                let connected = scopes[idx].is_connected();
                let has_host = slots[idx].1.is_some();
                slots[idx].3 = Slot::Done(res.map_err(|e| {
                    let away = matches!(e, detached_core::error::Error::Link(_))
                        || (has_host && !connected);
                    (away, e.to_string())
                }));
                let more = !pending.is_empty();
                let (core, snapshot, prices) = (core.clone(), slots.clone(), prices.clone());
                let merged = cx
                    .update(|cx| {
                        blocking::run(cx, move || {
                            combine_reports(&core, period, snapshot, idx, &prices)
                        })
                    })
                    .await;
                let ok = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return false;
                    }
                    this.loading = more;
                    match merged {
                        Ok(Some((report, notes, session_idx, mission_idx))) => {
                            this.error = None;
                            this.report = Some(Rc::new(report));
                            this.notes = notes;
                            this.session_scopes = session_idx
                                .into_iter()
                                .filter_map(|(k, i)| Some((k, scopes.get(i)?.clone())))
                                .collect();
                            this.mission_scopes = mission_idx
                                .into_iter()
                                .filter_map(|(k, i)| Some((k, scopes.get(i)?.clone())))
                                .collect();
                        }
                        Ok(None) => {}
                        Err(e) => {
                            this.notes.clear();
                            this.error = Some(e);
                        }
                    }
                    cx.notify();
                    true
                });
                if !ok.unwrap_or(false) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    pub(super) fn picked(&self, n: usize, cx: &mut Context<Self>) {
        let Some(report) = &self.report else { return };
        match self.group {
            Group::Chat => {
                if let Some(row) = table::chats(report, self.order).get(n)
                    && let Some(scope) = self
                        .session_scopes
                        .get(&row.id)
                        .or_else(|| self.fallback_scope())
                {
                    cx.emit(Picked::Chat(scope.clone(), Box::new((*row).clone())));
                }
            }
            Group::Mission => {
                if let Some(row) = table::rows(report, self.group, self.order).get(n)
                    && !row.key.is_empty()
                    && let Some(scope) = self
                        .mission_scopes
                        .get(&row.key)
                        .or_else(|| self.fallback_scope())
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
        let stem = format!("detached-usage-{}-{}", self.period.slug(), group.as_str());
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder for usage CSV".into()),
        };
        kernel::spawn(cx, async move |cx| {
            let folder = crate::util::ask_paths(options, cx).await;
            let Some(folder) = folder.into_iter().flatten().next() else {
                return;
            };
            let saved = cx.update(|cx| {
                blocking::run(cx, move || {
                    store::fresh(&folder, &stem, "csv", csv.as_bytes())
                })
            });
            let saved = saved.await;
            cx.update(|cx| match saved {
                Ok(path) => kernel::activity::say(format!("Saved {}", path.display()), false, cx),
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
            let options = std::iter::once(SharedString::from("All machines"))
                .chain(self.machines.iter().map(|m| m.name.clone()));
            let picked = match &self.target {
                Target::All => 0,
                Target::One(machine) => self
                    .machines
                    .iter()
                    .position(|m| m.scope.id().machine == *machine)
                    .map_or(0, |i| i + 1),
            };
            select("usage.machine", "Machine", options)
                .picked(picked)
                .shrinks()
                .on_pick(move |n, _, cx| {
                    _ = this.update(cx, |v, cx| {
                        v.target = match n {
                            0 => Target::All,
                            n => v
                                .machines
                                .get(n - 1)
                                .map_or(Target::All, |m| Target::One(m.scope.id().machine.clone())),
                        };
                        v.report = None;
                        v.reload(cx);
                    });
                })
        });
        let no_export = if self.error.is_some() || self.fault.is_some() {
            Some("Usage could not be read")
        } else {
            match &self.report {
                Some(r) if r.totals.turns > 0 => None,
                Some(_) if self.loading => Some("Counting…"),
                Some(_) => Some("Nothing was spent"),
                None => Some("Counting…"),
            }
        };
        let export = button("usage.export", "Save as CSV")
            .quiet()
            .grey(no_export)
            .on_click(cx.listener(|this, _, _, cx| this.export(cx)));
        row()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .child(row().child(periods).children(machines))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .child(
                        button("usage.pricing", "Prices")
                            .quiet()
                            .on_click(|_, _, cx| settings::open(cx, "usage")),
                    )
                    .child(export)
                    .child(
                        icon_button("usage.refresh", Icon::Refresh, "Refresh")
                            .grey(self.fault.clone())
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

    fn council(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, reviews, _) = self.reviews.as_ref()?;
        let here = match &self.target {
            Target::All => true,
            Target::One(machine) => Workspace::get(cx).scope().id().machine == *machine,
        };
        if !here || !(self.asked || reviews.read(cx).any(cx)) {
            return None;
        }
        let this = cx.weak_entity();
        let pick = move |to, _: &mut Window, cx: &mut App| {
            _ = this.update(cx, |v, cx| {
                v.repo = to;
                v.follow(cx);
            });
        };
        let head = row()
            .justify_between()
            .child(heading("Council"))
            .children(repo_menu("usage.council.repo", &self.repo, false, pick, cx));
        let council = column().id("usage.council").test_support().gap(space::SM);
        Some(
            council
                .child(head)
                .child(reviews.clone())
                .into_any_element(),
        )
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
        if report.totals.turns == 0 {
            let text = match self.loading {
                true => "Counting…",
                false => "No agent worked in this period.",
            };
            let none = empty(text).id("usage.none");
            return column()
                .child(none)
                .children(chart::machines(&self.notes))
                .into_any_element();
        }
        column()
            .gap(space::XL)
            .child(
                column()
                    .gap(space::SM)
                    .child(
                        row()
                            .id("usage.scope")
                            .test_support()
                            .aria_label("Work done in Detached")
                            .justify_between()
                            .child(tiny("Work done in Detached").faint())
                            .children(self.loading.then(|| tiny("Counting…").faint())),
                    )
                    .child(chart::sums(&report.totals, &self.notes, cx)),
            )
            .children(chart::days(report, cx))
            .children(chart::limits(report, cx))
            .child(self.table(report, cx))
            .into_any_element()
    }
}

impl Focusable for UsageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale && !self.loading {
            self.reload(cx);
        }
        self.bring_council(cx);
        let bar = self.bar(cx);
        let dates = (self.picked == CUSTOM).then(|| self.dates(cx));
        let body = self.body(cx);
        let council = self.council(cx);
        let page = |inner: AnyElement| {
            row()
                .w_full()
                .justify_center()
                .px(space::XL)
                .child(div().w_full().min_w_0().max_w(width::page()).child(inner))
        };
        let step = cx.processor(|this, back: bool, _, cx| this.step_group(back, cx));
        section_keys(
            column()
                .id("usage")
                .test_support()
                .track_focus(&self.focus)
                .size_full()
                .min_h_0()
                .gap(space::MD)
                .child(page(title("Usage").into_any_element()))
                .child(page(bar))
                .when_some(dates, |c, dates| c.child(page(dates)))
                .child(
                    scroll("usage.body", page(body).pb(space::XL))
                        .track(&self.body)
                        .children(council.map(|council| page(council).pb(space::XL))),
                ),
            &self.focus,
            step,
        )
    }
}

#[derive(Clone)]
enum Slot {
    Pending,
    Done(Result<Report, (bool, String)>),
}

type RawSlot = (usize, Option<String>, SharedString, Slot);
type Combined = (
    Report,
    Vec<MachineNote>,
    HashMap<String, usize>,
    HashMap<String, usize>,
);

fn combine_reports(
    core: &detached_core::state::AppState,
    period: Period,
    raw: Vec<RawSlot>,
    arrived: usize,
    prices: &Pricing,
) -> Result<Option<Combined>, String> {
    let now_ms = detached_core::os::now_ms() as i64;
    let mut reports = Vec::new();
    let mut notes = Vec::new();
    let mut session_idx = HashMap::new();
    let mut mission_idx = HashMap::new();
    let mut first_err = None;
    let mut any_pending = false;
    for (idx, host_id, name, slot) in raw {
        let rep = match slot {
            Slot::Pending => {
                any_pending = true;
                let cached = host_id
                    .as_deref()
                    .and_then(|id| load_remote_report(core, id, period, now_ms));
                notes.push(MachineNote::Counting {
                    name,
                    saved_at_ms: cached.as_ref().map(|c| c.saved_at_ms),
                });
                cached.map(|c| c.report)
            }
            Slot::Done(Ok(report)) => {
                if idx == arrived
                    && let Some(id) = &host_id
                {
                    let _ = save_remote_report(core, id, period, &report, now_ms);
                }
                Some(report)
            }
            Slot::Done(Err((away, err))) => {
                let cached = host_id
                    .as_deref()
                    .and_then(|id| load_remote_report(core, id, period, now_ms));
                match cached {
                    Some(cached) => {
                        notes.push(MachineNote::AsOf {
                            name,
                            saved_at_ms: cached.saved_at_ms,
                        });
                        Some(cached.report)
                    }
                    None => {
                        notes.push(MachineNote::Missing {
                            name,
                            why: (!away).then(|| err.clone()),
                        });
                        first_err.get_or_insert(err);
                        None
                    }
                }
            }
        };
        if let Some(report) = rep {
            for s in &report.by_session {
                session_idx.entry(s.id.clone()).or_insert(idx);
            }
            for m in &report.by_mission {
                if !m.key.is_empty() {
                    mission_idx.entry(m.key.clone()).or_insert(idx);
                }
            }
            reports.push(report);
        }
    }
    if reports.is_empty() {
        if any_pending {
            return Ok(None);
        }
        if let Some(err) = first_err {
            return Err(err);
        }
    }
    let report = merge_reports(&reports, prices);
    Ok(Some((report, notes, session_idx, mission_idx)))
}

#[cfg(test)]
mod tests;
