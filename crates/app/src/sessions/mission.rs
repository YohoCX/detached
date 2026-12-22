//! The Mission tool: everything about a mission in one place, its next step first.

pub(super) mod acts;
mod card;
pub(super) mod facts;
pub(super) mod files;
mod group;
mod next;
mod sheets;
mod tasks;

use detached_core::sessions::{MAIN, MemberState, Overlap, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workset;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, scroll};
use kit::controls::button;
use kit::patterns::{Section, banner, empty, list_row, section};
use kit::tokens::space;

use super::{checks, provision, team};
use crate::dock::{self, DocKind};
use acts::How;
use facts::{Facts, set};
use sheets::Open;

/// The panel's first tab.
pub(super) struct Docs;

pub(super) fn register(cx: &mut App) {
    dock::register_doc(cx, "session-overview", Docs);
    dock::register_opener(cx, "mission", |w, cx| {
        dock::open_doc(Doc::SessionOverview, true, w, cx);
    });
}

impl DocKind for Docs {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(Mission::new).into()
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.session-overview".into()
    }

    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        match Workspace::get(cx).session_id() {
            MAIN => "Checkouts".into(),
            _ => "Mission".into(),
        }
    }
}

pub(crate) struct Mission {
    facts: Entity<Facts>,
    /// Whose overlaps with other missions, and they.
    overlaps: Option<Interest<Vec<Overlap>>>,
    tasks: tasks::Tasks,
    team: Entity<team::Members>,
    services: Entity<group::Services>,
    how: How,
    sheet: Option<Open>,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl Mission {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let facts = Facts::new(cx);
        let team = team::Members::new(cx);
        let services = group::Services::new(cx);
        let mut this = Self {
            tasks: tasks::Tasks::new(cx),
            overlaps: None,
            how: How::default(),
            sheet: None,
            busy: false,
            _subscriptions: vec![
                cx.observe(&facts, |_, _, cx| cx.notify()),
                cx.observe(&team, |_, _, cx| cx.notify()),
                cx.observe(&services, |_, _, cx| cx.notify()),
                Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            ],
            facts,
            team,
            services,
        };
        this.follow(cx);
        this
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let here = set(cx).filter(|set| !set.members.is_empty());
        let overlaps = here
            .map(|s| s.id.clone())
            .map(|id| workset::overlaps(cx, &id));
        if self.overlaps.as_ref().map(Interest::resource) != overlaps.as_ref() {
            self.overlaps = overlaps.map(|o| Interest::shared_view(o, cx));
            self.sheet = None;
        }
        self.tasks.follow(cx);
        cx.notify();
    }

    /// What other missions change in the same places.
    fn elsewhere(&self, cx: &App) -> Option<Section> {
        let overlaps = self.overlaps.as_ref()?.loaded(cx)?.value.as_ref()?;
        let w = Workspace::get(cx);
        let rows = overlaps.iter().enumerate().map(|(i, o)| {
            let (n, what) = match o.conflicts.len() {
                0 => (o.paths.len(), "file"),
                n => (n, "conflict"),
            };
            let of = w
                .sessions()
                .iter()
                .find(|s| s.name == o.session || s.id == o.session);
            let id = of.map(|s| s.id.clone());
            let end = if n == 1 { "" } else { "s" };
            let row = list_row(("mission.overlap", i), o.session.clone())
                .leading(Icon::Warning.size(kit::tokens::ICON_SMALL))
                .aside(format!("{n} {what}{end} in {}", w.name_of(&o.repo)));
            let row = match &o.merge_order[..] {
                [] | [_] => row,
                order => row.under(format!("Merge in this order: {}", order.join(", "))),
            };
            match id {
                Some(id) => row.on_click(move |_, w, cx| super::api::resume(&id, w, cx)),
                None => row,
            }
        });
        let rows: Vec<_> = rows.collect();
        (!rows.is_empty()).then(|| section("mission.overlaps", "Changed elsewhere too").rows(rows))
    }
}

/// Worktrees that are gone or could not be made, with what can be done about them.
fn trouble(set: &Workset, cx: &App) -> Option<impl IntoElement + use<>> {
    let w = Workspace::get(cx);
    let broken: Vec<_> = (set.members.iter())
        .filter(|m| m.state != MemberState::Ready && m.state != MemberState::Provisioning)
        .collect();
    let first = broken.first()?;
    let state = match first.state.is_gone() {
        true => "its worktree is gone".to_owned(),
        false => first.state.label().to_lowercase(),
    };
    let names: Vec<_> = broken.iter().map(|m| w.name_of(&m.repo)).collect();
    let repos: Vec<_> = broken.iter().map(|m| m.repo.clone()).collect();
    let (archived, dropped, whole) = (set.id.clone(), set.id.clone(), set.clone());
    let out = button("mission.archive", "Archive")
        .quiet()
        .on_click(move |_, _, cx| provision::archive_now(archived.clone(), cx));
    let less = button("mission.drop", "Go on without it")
        .quiet()
        .on_click(move |_, _, cx| provision::drop_members_now(dropped.clone(), repos.clone(), cx));
    let again = button("mission.recover", "Repair…")
        .on_click(move |_, w, cx| provision::recover(whole.clone(), w, cx));
    let words = format!("{}: {state}", names.join(", "));
    Some(
        banner("mission.trees", words)
            .tone(Tone::Waits)
            .button(out)
            .button(less)
            .button(again),
    )
}

impl Render for Mission {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let next = self.facts.read(cx).next(cx);
        let card = next.map(|next| self.card(&next, cx).into_any_element());
        let trouble = set(cx).and_then(|set| trouble(set, cx));
        let changed = files::changed(self.facts.read(cx), cx);
        let checks = checks::group(&self.facts, cx);
        let elsewhere = self.elsewhere(cx);
        let tasks = self.tasks.group(cx);
        let team = self.team.read(cx).group(cx);
        let services = self.services.read(cx).group(cx);
        let bare = changed.is_empty()
            && checks.is_none()
            && elsewhere.is_none()
            && tasks.is_none()
            && team.is_none()
            && services.is_none();
        let nothing = (bare && card.is_none() && trouble.is_none()).then(|| {
            let add = cx.listener(|this, _, window, cx| this.tasks.add(window, cx));
            let empty = empty("What the agent changes, checks and runs shows here.");
            match set(cx) {
                Some(_) => empty.button(button("mission.task", "Add a task").on_click(add)),
                None => empty,
            }
        });
        let groups = column()
            .gap(space::LG)
            .pb(space::MD)
            .when(!changed.is_empty(), |d| {
                d.child(column().gap_0().children(changed))
            })
            .children(elsewhere)
            .children(checks)
            .children(tasks)
            .children(team)
            .children(services);
        column()
            .id("mission.panel")
            .test_support()
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .children(trouble)
            .children(card)
            .children(nothing)
            .when(!bare, |d| d.child(scroll("mission.facts", groups)))
            .children(self.sheet(cx))
    }
}
