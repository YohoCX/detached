//! The History page: the missions of every machine, what was said in them and what they spent.

mod bulk;
mod chats;
mod missions;
mod reader;
mod transcript;

use detached_core::adapters::PROVIDERS;
use detached_core::sessions::ledger::Line;
use detached_core::usage::SessionRow;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Empty, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div,
};
use kernel::calls::{Earlier, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::remote::Remote;
use kernel::resource::{self, Interest, On};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::{column, row, title};
use kit::controls::{FieldEvent, FieldState};
use kit::patterns::{tab, tabs};
use kit::tokens::{space, width};

use crate::dock::DocKind;
use crate::pages;
use crate::usage::{Machine, Picked, UsageView};
pub(super) use bulk::{deletion, goes, remove_trees, said};
use transcript::Past;

pub(super) struct PastChats;

impl DocKind for PastChats {
    fn view(&self, doc: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::PastChat {
            repo,
            provider,
            id,
            title,
        } = doc
        else {
            return cx.new(|_| Empty).into();
        };
        let chat = Earlier {
            provider: provider.clone(),
            repo: repo.clone(),
            id: id.clone(),
            title: title.clone(),
        };
        cx.new(|cx| {
            PastDoc(cx.new(|cx| Past::new(Workspace::get(cx).scope().clone(), chat, None, cx)))
        })
        .into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::PastChat { id, .. } => format!("archive.chat.{id}").into(),
            _ => "archive.chat".into(),
        }
    }

    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        match doc {
            Doc::PastChat { title, .. } => title.clone().into(),
            _ => "Chat".into(),
        }
    }
}

/// A past conversation in a tab of its own.
struct PastDoc(Entity<Past>);

impl Render for PastDoc {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        middle(self.0.clone()).size_full().py(space::XL)
    }
}

/// What is not read wider than a page, in the middle of its place.
fn middle(inner: impl IntoElement) -> gpui_kit::Div {
    let inner = column().size_full().max_w(width::page()).child(inner);
    row()
        .w_full()
        .items_stretch()
        .justify_center()
        .px(space::XL)
        .child(inner)
}

/// A machine and the lines of its missions.
struct Shelf {
    machine: Machine,
    lines: Interest<Vec<Line>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Missions,
    Usage,
}

const TABS: [(Tab, &str, &str); 2] = [
    (Tab::Missions, "history.missions", "Missions"),
    (Tab::Usage, "history.usage", "Usage"),
];

pub(super) struct Archive {
    tab: Tab,
    shelves: Vec<Shelf>,
    words: Entity<FieldState>,
    filter: missions::Filter,
    open: Option<reader::Open>,
    sheet: Option<bulk::Sheet>,
    /// The missions of the active workspace as last seen; a change reads the lines again.
    seen: Vec<(String, String, Option<i64>)>,
    usage: Option<(Entity<UsageView>, Subscription)>,
    _subs: [Subscription; 4],
}

impl Archive {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| FieldState::new(window, cx).placeholder("Find a mission"));
        let hosts = crate::remote::Hosts::global(cx);
        let mut view = Self {
            tab: Tab::Missions,
            shelves: vec![],
            _subs: [
                Workspace::observe(cx, Self::sync),
                cx.observe(&Settings::global(cx), |this, _, cx| this.sync(cx)),
                cx.observe(&hosts, |this, _, cx| this.sync(cx)),
                cx.subscribe_in(&words, window, |this, _, event, window, cx| match event {
                    FieldEvent::Change => cx.notify(),
                    FieldEvent::PressEnter { .. } => this.pick_first(window, cx),
                    _ => {}
                }),
            ],
            words,
            filter: missions::Filter::default(),
            open: None,
            sheet: None,
            seen: vec![],
            usage: None,
        };
        view.sync(cx);
        view
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let machines = machines(cx);
        let ids = |machines: &[Machine]| {
            machines
                .iter()
                .map(|m| m.scope.id().clone())
                .collect::<Vec<_>>()
        };
        if ids(&machines) != ids(&self.machines()) {
            self.shelves = machines
                .iter()
                .map(|machine| {
                    let lines = resource::named_for_view(
                        cx,
                        machine.scope.clone(),
                        "ledger".into(),
                        kernel::session::history_policy(),
                        vec![On::ChatHistory],
                        |scope, cx| scope.ledger(cx),
                    );
                    Shelf {
                        machine: machine.clone(),
                        lines: Interest::view(lines, cx),
                    }
                })
                .collect();
            if let Some((usage, _)) = &self.usage {
                usage.update(cx, |u, cx| u.set_machines(machines, cx));
            }
        } else if let Some((usage, _)) = &self.usage {
            usage.update(cx, |u, cx| u.sync_links(cx));
        }
        let sets = Workspace::get(cx).sessions().iter();
        let seen: Vec<_> = sets
            .map(|s| (s.id.clone(), s.name.clone(), s.archived))
            .collect();
        if self.seen != seen {
            if !self.seen.is_empty() {
                self.reload(cx);
            }
            let stands = |all: &[(String, String, Option<i64>)], id: &str, archived| {
                all.iter()
                    .any(|(at, _, when)| at == id && when.is_some() == archived)
            };
            // A mission brought back is worked in, not read.
            self.open.take_if(|open| {
                open.mission
                    .as_ref()
                    .is_some_and(|id| stands(&self.seen, id, true) && stands(&seen, id, false))
            });
            self.seen = seen;
        }
        cx.notify();
    }

    fn machines(&self) -> Vec<Machine> {
        self.shelves.iter().map(|s| s.machine.clone()).collect()
    }

    fn reload(&self, cx: &mut App) {
        for shelf in &self.shelves {
            shelf.lines.refresh(cx);
        }
    }

    fn show(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Usage && self.usage.is_none() {
            let machines = self.machines();
            let usage = cx.new(|cx| UsageView::new(machines, window, cx));
            let picked =
                cx.subscribe_in(&usage, window, |this, _, picked, window, cx| match picked {
                    Picked::Chat(scope, row) => this.read_spent(scope, row, cx),
                    Picked::Mission(scope, id) => this.find(scope, id, window, cx),
                });
            self.usage = Some((usage, picked));
        }
        cx.notify();
    }

    /// Reads the chat of a row of Usage.
    fn read_spent(&mut self, scope: &Scope, row: &SessionRow, cx: &mut Context<Self>) {
        if !PROVIDERS.iter().any(|p| p.id == row.provider) {
            return kernel::activity::say(format!("Unknown agent {}", row.provider), true, cx);
        }
        let chat = Earlier {
            provider: row.provider.clone(),
            repo: row.cwd.clone().unwrap_or_default(),
            id: row.id.clone(),
            title: row.title.clone(),
        };
        self.tab = Tab::Missions;
        self.read_chat(scope.clone(), chat, Some(row.last_at_ms / 1000), cx);
    }

    /// Opens the mission `id` of a machine wherever it stands.
    fn find(&mut self, scope: &Scope, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self
            .entries(cx)
            .into_iter()
            .find(|e| e.scope.machine == scope.id().machine && e.line.id == id);
        if let Some(entry) = entry {
            self.tab = Tab::Missions;
            self.pick(entry, window, cx);
        }
    }
}

fn machines(cx: &App) -> Vec<Machine> {
    let own = Workspace::get(cx).local_id().workspace.clone();
    let own = Machine {
        name: crate::remote::pair::this_device_label().into(),
        scope: Scope::local(own),
    };
    let hosts = crate::remote::hosts(cx).into_iter().map(|h| Machine {
        name: h.name.into(),
        scope: h.remote.read(cx).scope().clone(),
    });
    std::iter::once(own).chain(hosts).collect()
}

/// The scope of a workspace on a machine; none for a host's that nothing has opened.
fn reach(id: &ScopeId, cx: &App) -> Option<Scope> {
    if let Some(scope) = Workspace::get(cx).scope_in(id) {
        return Some(scope.clone());
    }
    if id.is_local() {
        return Some(Scope::local(id.workspace.clone()));
    }
    Remote::get(id, cx).map(|remote| remote.read(cx).scope().clone())
}

/// Standalone Usage page (and float), keeping machine sync and chat/mission drill-in.
pub(super) struct UsagePage {
    usage: Entity<UsageView>,
    machine_ids: Vec<ScopeId>,
    _subs: [Subscription; 4],
}

impl UsagePage {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = machines(cx);
        let machine_ids: Vec<_> = list.iter().map(|m| m.scope.id().clone()).collect();
        let usage = cx.new(|cx| UsageView::new(list, window, cx));
        let hosts = crate::remote::Hosts::global(cx);
        let subs = [
            Workspace::observe(cx, Self::sync),
            cx.observe(&Settings::global(cx), |this, _, cx| this.sync(cx)),
            cx.observe(&hosts, |this, _, cx| this.sync(cx)),
            cx.subscribe_in(&usage, window, |_, _, picked, window, cx| match picked {
                Picked::Chat(scope, row) => open_usage_chat(scope, row, window, cx),
                Picked::Mission(scope, id) => open_usage_mission(scope, id, window, cx),
            }),
        ];
        Self {
            usage,
            machine_ids,
            _subs: subs,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let list = machines(cx);
        let ids: Vec<_> = list.iter().map(|m| m.scope.id().clone()).collect();
        if ids != self.machine_ids {
            self.machine_ids = ids;
            self.usage.update(cx, |u, cx| u.set_machines(list, cx));
        } else {
            self.usage.update(cx, |u, cx| u.sync_links(cx));
        }
    }
}

impl Focusable for UsagePage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.usage.focus_handle(cx)
    }
}

impl Render for UsagePage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        column()
            .id("usage.page")
            .test_support()
            .aria_label("Usage")
            .size_full()
            .min_h_0()
            .pt(space::XL)
            .child(self.usage.clone())
    }
}

fn open_usage_chat(scope: &Scope, row: &SessionRow, window: &mut Window, cx: &mut App) {
    if !PROVIDERS.iter().any(|p| p.id == row.provider) {
        return kernel::activity::say(format!("Unknown agent {}", row.provider), true, cx);
    }
    let chat = Earlier {
        provider: row.provider.clone(),
        repo: row.cwd.clone().unwrap_or_default(),
        id: row.id.clone(),
        title: row.title.clone(),
    };
    let at = Some(row.last_at_ms / 1000);
    if pages::is_floating(window, cx) {
        let title: SharedString = row.title.clone().into();
        let scope = scope.clone();
        let view = cx
            .new(|cx| PastDoc(cx.new(|cx| Past::new(scope, chat, at, cx))))
            .into();
        pages::push_over(title, view, None, window, cx);
        return;
    }
    let scope = scope.clone();
    with(window, cx, |this, _, cx| {
        this.tab = Tab::Missions;
        this.read_chat(scope, chat, at, cx);
    });
}

fn open_usage_mission(scope: &Scope, id: &str, window: &mut Window, cx: &mut App) {
    pages::close_over(window, cx);
    let w = Workspace::get(cx);
    if w.scope().id().machine == scope.id().machine
        && w.sessions().iter().any(|s| s.id == id && s.visible())
    {
        super::resume(id, window, cx);
        return;
    }
    open_session(id, window, cx);
}

/// Opens History, on Usage when `usage`.
pub(super) fn open(usage: bool, window: &mut Window, cx: &mut App) {
    with(window, cx, |this, window, cx| {
        this.show(if usage { Tab::Usage } else { Tab::Missions }, window, cx);
        if !usage {
            this.open = None;
            this.words.update(cx, |words, cx| words.focus(window, cx));
        }
    });
}

pub(super) fn open_session(id: &str, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    with(window, cx, |this, _, cx| {
        this.tab = Tab::Missions;
        this.read_mission(scope, id, cx);
    });
}

fn with(
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut Archive, &mut Window, &mut Context<Archive>),
) {
    crate::window::sink(window, cx);
    pages::open(pages::HISTORY, window, cx);
    if let Some(view) = pages::view(window, cx)
        && let Ok(view) = view.downcast::<Archive>()
    {
        view.update(cx, |this, cx| f(this, window, cx));
    }
}

impl Render for Archive {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = column()
            .id("history.page")
            .test_support()
            .aria_label("History")
            .size_full()
            .min_h_0()
            .gap(space::MD)
            .pt(space::XL)
            .children(self.sheet(cx));
        if self.tab == Tab::Missions && self.open.is_some() {
            return page.child(middle(self.reader(cx)).flex_1().min_h_0().pb(space::XL));
        }
        let this = cx.weak_entity();
        let picked = TABS.iter().position(|(tab, ..)| *tab == self.tab);
        let tabs = tabs("history.tabs", TABS.map(|(_, id, name)| tab(id, name)))
            .picked(picked.unwrap_or(0))
            .on_pick(move |n, window, cx| {
                _ = this.update(cx, |this, cx| this.show(TABS[n].0, window, cx));
            });
        let head = column().gap(space::MD).child(title("History")).child(tabs);
        let body = match (self.tab, &self.usage) {
            (Tab::Usage, Some((usage, _))) => usage.clone().into_any_element(),
            _ => div()
                .size_full()
                .px(space::XL)
                .pb(space::XL)
                .child(self.missions(window, cx))
                .into_any_element(),
        };
        let head = match self.tab {
            Tab::Usage => middle(head),
            Tab::Missions => div().px(space::XL).child(head),
        };
        page.child(head.flex_none())
            .child(div().flex_1().min_h_0().child(body))
    }
}
