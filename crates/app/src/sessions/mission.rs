//! The Mission tool: everything about a mission in one place, its next step first.

pub(super) mod acts;
mod behind;
mod card;
pub(super) mod checkouts;
pub(super) mod facts;
pub(super) mod files;
mod group;
mod message;
pub(super) mod next;
pub(super) mod tasks;
mod trouble;
mod waits;

use std::collections::HashSet;

use detached_core::sessions::{MAIN, Overlap};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, Styled, Subscription, Window,
};
use kernel::activity::Activity;
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::own::{owned, set_own, take_own};
use kernel::resource::{Interest, Known};
use kernel::ui_state;
use kernel::workset;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, scroll};
use kit::controls::button;
use kit::fmt::count;
use kit::patterns::{Section, empty, list_row, section};
use kit::tokens::space;

use super::state::agents_work;
use super::team::councils::Councils;
use super::{checks, team};
use crate::dock::{self, DocKind, chat_comes, chat_in_sight, focus_seen};
use crate::pages::Badge;
use facts::{Facts, set};
use next::{Act, Next};

pub(super) const LIMIT: usize = 5;

/// The sections the person opened, by mission; they do not fold by themselves while the app runs.
#[derive(Default)]
struct Opened(HashSet<(ScopeId, String, String)>);

impl Global for Opened {}

fn fold_slot(name: &str, cx: &App) -> (ScopeId, String, String) {
    let w = Workspace::get(cx);
    (
        w.scope().id().clone(),
        w.session_id().to_owned(),
        name.to_owned(),
    )
}

pub(super) fn folded(name: &str, all_done: bool, cx: &App) -> bool {
    let opened = |o: &Opened| o.0.contains(&fold_slot(name, cx));
    ui_state::get(&format!("mission.fold.{name}"), cx) == Some(true)
        || all_done && !cx.try_global::<Opened>().is_some_and(opened)
}

pub(super) fn set_folded(name: &str, folded: bool, cx: &mut App) {
    let key = format!("mission.fold.{name}");
    let slot = fold_slot(name, cx);
    if folded {
        ui_state::set(&key, true, cx);
        cx.default_global::<Opened>().0.remove(&slot);
    } else {
        ui_state::remove(&key, cx);
        cx.default_global::<Opened>().0.insert(slot);
    }
    cx.refresh_windows();
}

/// The task of a mission whose answer is written as soon as that mission shows.
struct Answers(ScopeId, String, u32);

pub(crate) fn answer(scope: ScopeId, mission: String, task: u32, cx: &mut App) {
    let win = Workspace::window_of(&scope, cx);
    let put = move |cx: &mut App| set_own(Answers(scope, mission, task), cx);
    match win {
        Some(win) => cx.at_window(Some(win), put),
        None => put(cx),
    }
}

/// Drops a pending Answer handoff once this window shows another workspace, mission or page.
pub(crate) fn sync_answer(page: Option<&crate::pages::Page>, cx: &mut App) {
    let Some(Answers(of, mission, _)) = owned::<Answers>(cx) else {
        return;
    };
    let w = Workspace::get(cx);
    let on = page.is_none_or(|p| p.id == crate::pages::MISSION && w.session_id() == *mission);
    if w.scope_id() != of || !on {
        take_own::<Answers>(cx);
    }
}

/// The panel's first tab.
pub(super) struct Docs;

pub(super) fn register(cx: &mut App) {
    dock::register_doc(cx, "session-overview", Docs);
    dock::register_opener(cx, "mission", open);
    crate::seen::on::<Mission>(Mission::set_seen, cx);
}

/// Opens the panel at what the current mission holds.
pub(crate) fn open(window: &mut Window, cx: &mut App) {
    dock::open_doc(Doc::SessionOverview, true, window, cx);
}

impl DocKind for Docs {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(Mission::new).into()
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.session-overview".into()
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        match Workspace::get(cx).session_id() {
            MAIN => "Checkouts".into(),
            _ => "Mission".into(),
        }
    }

    fn says(&self, _: &Doc, cx: &App) -> Option<Badge> {
        super::checks::badge(cx)
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        crate::seen::tell(view, visible, cx);
    }
}

pub(crate) struct Mission {
    facts: Entity<Facts>,
    /// Whose overlaps with other missions, and they.
    overlaps: Option<Interest<Vec<Overlap>>>,
    tasks: tasks::Tasks,
    team: Entity<team::Members>,
    councils: Councils,
    services: Entity<group::Services>,
    seen: bool,
    mission_id: String,
    unfolded_repos: HashSet<String>,
    /// The messages for the staged files are open.
    message: bool,
    /// Checkouts with a commit-message draft request in flight.
    drafting: HashSet<String>,
    /// Mission whose "Fix it" log fetch is in flight.
    fixing: Option<(ScopeId, String)>,
    acceptance: Option<(ScopeId, String, Subscription)>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Mission {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        let facts = Facts::shared(cx);
        facts.update(cx, |f, cx| f.hold_by(id, true, cx));
        let team = team::Members::new(cx);
        let services = group::Services::new(cx);
        let mut this = Self {
            tasks: tasks::Tasks::new(cx),
            scroll: ScrollHandle::new(),
            councils: Councils::default(),
            overlaps: None,
            seen: true,
            mission_id: String::new(),
            unfolded_repos: HashSet::new(),
            message: false,
            drafting: HashSet::new(),
            fixing: None,
            acceptance: None,
            _subscriptions: vec![
                cx.observe(&facts, |_, _, cx| cx.notify()),
                cx.observe(&team, |_, _, cx| cx.notify()),
                cx.observe(&services, |_, _, cx| cx.notify()),
                cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&kernel::waiting::Waiting::global(cx), |_, _, cx| {
                    cx.notify()
                }),
                Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            ],
            facts,
            team,
            services,
        };
        this.follow(cx);
        this
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        let id = cx.entity_id();
        self.facts.update(cx, |f, cx| f.hold_by(id, seen, cx));
        self.services.update(cx, |s, cx| s.set_seen(seen, cx));
        if seen {
            self.follow(cx);
        }
        if let Some(overlaps) = &mut self.overlaps {
            overlaps.hold(seen, cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let id = Workspace::get(cx).session_id();
        if self.mission_id != id {
            let id = id.to_owned();
            self.message = false;
            self.drafting.clear();
            self.mission_id = id;
            self.unfolded_repos.clear();
        }
        let here = set(cx)
            .filter(|set| !set.members.is_empty())
            .map(|s| s.id.clone());
        let target = here
            .as_ref()
            .map(|id| (Workspace::get(cx).scope().id().clone(), id.clone()));
        if self.acceptance.as_ref().map(|(s, id, _)| (s, id))
            != target.as_ref().map(|(s, id)| (s, id))
        {
            self.message = false;
            self.drafting.clear();
            self.acceptance = target.map(|(scope, id)| {
                let run = workset::acceptance::run(cx, &scope, &id);
                let sub = cx.observe(&run, |_, _, cx| cx.notify());
                (scope, id, sub)
            });
        }
        let overlaps = here.map(|id| workset::overlaps(cx, &id));
        if self.overlaps.as_ref().map(Interest::resource) != overlaps.as_ref() {
            self.overlaps = overlaps.map(|o| Interest::shared_view(o, cx));
        }
        self.tasks.follow(cx);
        self.councils.follow(cx);
        cx.notify();
    }

    pub(super) fn fixing(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        self.fixing.as_ref() == Some(&(w.scope().id().clone(), w.session_id().to_owned()))
    }

    pub(super) fn clear_fixing(&mut self, of: &(ScopeId, String), cx: &mut Context<Self>) {
        if self.fixing.as_ref() == Some(of) {
            self.fixing = None;
            cx.notify();
        }
    }

    /// Whether it has a change, a trouble, a task, an agent, a check or a service.
    fn holds(&self, cx: &App) -> bool {
        facts::changed(cx) > 0
            || !trouble::banners(self.facts.read(cx), cx).is_empty()
            || self.tasks.any(cx)
            || team::any(cx)
            || checks::group(&self.facts, cx).is_some()
            || self.services.read(cx).group(cx).is_some()
    }

    /// The step for its card: while agents work, only what they wait for.
    fn next(&self, cx: &App) -> Option<Next> {
        let facts = self.facts.read(cx);
        let next = facts.next(cx)?;
        let shows = match next.act {
            act if act.urgent() => true,
            Act::Open => false,
            Act::Push if next.of.iter().all(|&i| facts.repos[i].mr(cx).is_none()) => false,
            Act::Ready if !facts.looked(cx) => false,
            _ => !agents_work(set(cx), &self.mission_id, cx),
        };
        shows.then_some(next)
    }

    /// What other missions change in the same places.
    fn elsewhere(&self, cx: &App) -> Option<Section> {
        let compared = self.overlaps.as_ref()?;
        let known = compared.known(cx);
        let overlaps = match known {
            Known::Is(overlaps, _) => &overlaps[..],
            _ => &[],
        };
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let rows = overlaps.iter().enumerate().map(|(i, o)| {
            let what = match o.conflicts.len() {
                0 => count(o.paths.len(), "file", "files"),
                n => count(n, "conflict", "conflicts"),
            };
            let workspace = o.workspace.as_ref().unwrap_or(&scope.workspace).clone();
            let there = ScopeId {
                workspace,
                ..scope.clone()
            };
            // 0.11.3 sends only the name.
            let mut others = (w.sessions().iter()).filter(|s| s.id != w.session_id());
            let named = || Some(others.find(|s| s.name == o.session)?.id.clone());
            let id = o.session_id.clone().or_else(named);
            let order = (o.merge_order.len() > 1)
                .then(|| format!("Merge in this order: {}", o.merge_order.join(", ")));
            let said: Vec<_> = order.into_iter().chain(places(o)).collect();
            let row = list_row(("mission.overlap", i), o.session.clone())
                .leading(Icon::Warning.size(kit::tokens::ICON_SMALL))
                .aside(format!("{what} in {}", w.name_of(&o.repo)))
                .under(said.join(" · "))
                .tip(said.join("\n"));
            match id {
                Some(id) if there == scope => {
                    row.on_click(move |_, w, cx| super::api::resume(&id, w, cx))
                }
                Some(id) => row.on_click(move |_, w, cx| {
                    crate::repos::open_place(there.clone(), Some(id.clone()), w, cx);
                }),
                None => row,
            }
        });
        let failed = known.error().map(|why| {
            let compared = compared.resource().clone();
            let again = button("mission.overlaps.again", "Try again")
                .quiet()
                .on_click(move |_, _, cx| compared.update(cx, |r, cx| r.refresh(cx)));
            list_row("mission.overlaps.failed", "Could not be compared")
                .tone(Tone::Dim)
                .under(why.to_owned())
                .offers(again)
        });
        let rows: Vec<_> = rows.chain(failed).collect();
        (!rows.is_empty()).then(|| section("mission.overlaps", "Changed elsewhere too").rows(rows))
    }

    fn asked(&self, cx: &mut App) -> Option<(ScopeId, String, u32)> {
        let Answers(of, mission, task) = owned::<Answers>(cx)?;
        if *of != self.tasks.of || *mission != self.tasks.mission {
            return None;
        }
        let waiting = self.tasks.waiting(*task, cx)?;
        let Answers(of, mission, task) = take_own::<Answers>(cx)?;
        waiting.then_some((of, mission, task))
    }

    fn tell_asked(
        &mut self,
        of: &ScopeId,
        mission: &str,
        id: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.tasks.of == *of
            && self.tasks.mission == mission
            && crate::pages::is_open(crate::pages::MISSION, window, cx);
        if here && self.tasks.waiting(id, cx) == Some(true) {
            self.tasks.tell(id, window, cx);
        }
    }
}

/// Follows a mission until there is something in it to show.
struct Awaited {
    _mission: Entity<Mission>,
    _seen: Subscription,
}

impl Awaited {
    fn new(comes: fn(&mut App), cx: &mut Context<Self>) -> Self {
        let mission = cx.new(Mission::new);
        let seen = cx.observe(&mission, move |_, mission, cx| {
            if mission.read(cx).holds(cx) {
                comes(cx);
            }
        });
        mission.update(cx, |_, cx| cx.notify());
        Self {
            _mission: mission,
            _seen: seen,
        }
    }
}

/// Calls `comes` once the mission on screen has something to show; it waits while each frame asks.
pub(crate) fn await_first(comes: fn(&mut App), window: &mut Window, cx: &mut App) {
    let id = format!("mission.awaited.{}", Workspace::get(cx).session_id());
    window.use_keyed_state(SharedString::from(id), cx, |_, cx| Awaited::new(comes, cx));
}

/// The colliding lines of `o`, `file:line`, or the files when no conflict is known.
fn places(o: &Overlap) -> Vec<String> {
    let at = o.conflicts.iter().flat_map(|c| match &c.lines[..] {
        [] => vec![c.path.clone()],
        lines => lines.iter().map(|n| format!("{}:{n}", c.path)).collect(),
    });
    match o.conflicts.is_empty() {
        true => o.paths.clone(),
        false => at.collect(),
    }
}

impl Render for Mission {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The chat that comes takes the keyboard.
        if !chat_comes(cx)
            && let Some((of, mission, task)) = self.asked(cx)
        {
            cx.defer_in(window, move |this, window, cx| {
                this.tell_asked(&of, &mission, task, window, cx)
            });
        }
        let next = self.next(cx);
        let card = next.map(|next| self.card(&next, cx).into_any_element());
        let trouble = trouble::banners(self.facts.read(cx), cx);
        let plain = Workspace::get(cx).session_id() == MAIN;
        let answered = self.tasks.answered(&self.scroll, cx);
        let waits = waits::group(chat_in_sight(cx), answered, cx);
        let team = self.team.read(cx).group(cx);
        let councils = self.councils.group(self.facts.read(cx), cx);
        let tasks = self.tasks.group(&self.scroll, cx);
        let changed = match plain {
            true => checkouts::group(cx),
            false => files::changed(self.facts.read(cx), &self.unfolded_repos, cx.entity(), cx),
        };
        let elsewhere = self.elsewhere(cx);
        let checks = checks::group(&self.facts, cx);
        let services = self.services.read(cx).group(cx);
        let bare = waits.is_none()
            && team.is_none()
            && !self.tasks.shows(cx)
            && !self.councils.any(cx)
            && changed.is_none()
            && elsewhere.is_none()
            && checks.is_none()
            && services.is_none();
        let nothing = (bare && card.is_none() && trouble.is_empty()).then(|| {
            empty(match plain {
                true => "No repositories here yet.",
                false => "What the agent changes, checks and runs shows here.",
            })
        });
        let groups = column()
            .id("mission.facts.body")
            .test_support()
            .gap(space::MD)
            .pb(space::MD)
            .children(waits)
            .children(team)
            .children(councils)
            .children(tasks)
            .children(nothing)
            .children(changed)
            .children(elsewhere)
            .children(checks)
            .children(services);
        column()
            .id("mission.panel")
            .test_support()
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .child(column().gap(space::XS).children(card).children(trouble))
            .child(scroll("mission.facts", groups).track(&self.scroll))
            .children(self.message.then(|| self.message_sheet(cx)))
    }
}

#[cfg(test)]
mod tests;
