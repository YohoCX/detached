//! The History page: the missions of every machine, what was said in them and what they spent.

mod bulk;
mod chats;
mod missions;
mod note;
mod reader;
mod transcript;

use detached_core::adapters::PROVIDERS;
use detached_core::sessions::ledger::Record;
use detached_core::usage::SessionRow;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Empty, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::calls::{Earlier, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::remote::Remote;
use kernel::resource::{self, Interest, On};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::{column, row, title};
use kit::controls::{FieldEvent, FieldState};
use kit::tokens::{space, width};

use crate::dock::DocKind;
use crate::pages;
use crate::usage::{Machine, Picked, UsageView};
use transcript::Past;

pub(super) struct PastChats;

impl DocKind for PastChats {
    fn view(&self, doc: &mut Doc, read_only: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let scope = Workspace::get(cx).scope().id().clone();
        self.view_in(&scope, doc, read_only, window, cx)
    }

    fn view_in(
        &self,
        scope: &ScopeId,
        doc: &mut Doc,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let Doc::PastChat {
            repo,
            provider,
            id,
            title,
        } = doc
        else {
            return cx.new(|_| Empty).into();
        };
        let scope = (!scope.workspace.is_empty())
            .then(|| reach(scope, cx))
            .flatten()
            .unwrap_or_else(|| Workspace::get(cx).scope().clone());
        let chat = Earlier {
            provider: provider.clone(),
            repo: repo.clone(),
            id: id.clone(),
            title: title.clone(),
        };
        cx.new(|cx| PastDoc(cx.new(|cx| Past::new(scope, chat, None, cx))))
            .into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::PastChat { id, .. } => format!("archive.chat.{id}").into(),
            _ => "archive.chat".into(),
        }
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

/// A machine and its missions, as it gave them last.
struct Shelf {
    machine: Machine,
    record: Interest<Record>,
}

/// Id, name and when it was archived.
type SeenMission = (String, String, Option<i64>);

pub(super) struct Archive {
    shelves: Vec<Shelf>,
    words: Entity<FieldState>,
    focus: FocusHandle,
    from_usage: bool,
    filter: missions::Filter,
    open: Option<reader::Open>,
    /// Bumped when the person navigates inside History, so a late resume does not yank them away.
    nav: u64,
    /// A mission clicked from Usage before its machine's ledger was read.
    wanted: Option<(Scope, String, AnyWindowHandle)>,
    /// The missions of the active workspace as last seen; a change in the same workspace reads the
    /// lines again.
    seen: Option<(ScopeId, Vec<SeenMission>)>,
    shown: bool,
    _subs: [Subscription; 5],
}

impl Archive {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| FieldState::new(window, cx).placeholder("Find a mission"));
        let hosts = crate::remote::Hosts::global(cx);
        let mut view = Self {
            shelves: vec![],
            _subs: [
                Workspace::observe(cx, Self::sync),
                Workspace::observe_listings(cx, Self::sync),
                cx.observe(&Settings::global(cx), |this, _, cx| this.sync(cx)),
                cx.observe(&hosts, |this, _, cx| this.sync(cx)),
                cx.subscribe_in(&words, window, |this, _, event, window, cx| match event {
                    FieldEvent::Change => cx.notify(),
                    FieldEvent::PressEnter { .. } => this.pick_first(window, cx),
                    _ => {}
                }),
            ],
            words,
            focus: cx.focus_handle().tab_stop(true),
            from_usage: false,
            filter: missions::Filter::default(),
            open: None,
            nav: 0,
            wanted: None,
            seen: None,
            shown: true,
        };
        view.sync(cx);
        view
    }

    pub(super) fn set_seen(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.sync(cx);
        } else {
            self.wanted = None;
            self.from_usage = false;
        }
        for shelf in &mut self.shelves {
            shelf.record.hold(shown, cx);
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        let machines = machines(cx);
        let mut old = std::mem::take(&mut self.shelves);
        self.shelves = machines
            .into_iter()
            .map(|machine| {
                let id = machine.scope.id();
                if let Some(at) = old
                    .iter()
                    .position(|s| s.machine.scope.id().machine == id.machine)
                {
                    let mut shelf = old.remove(at);
                    let keep = id.is_local()
                        || shelf.machine.scope.id() == id
                        || Remote::get(shelf.machine.scope.id(), cx).is_some();
                    if keep {
                        shelf.machine = machine;
                        return shelf;
                    }
                }
                let record = resource::named_for_view(
                    cx,
                    machine.scope.clone(),
                    "ledger".into(),
                    kernel::session::history_policy(),
                    vec![On::ChatHistory, On::Turns],
                    kernel::session::missions_of,
                );
                Shelf {
                    machine,
                    record: Interest::observe_view(record, true, Self::shelf_changed, cx),
                }
            })
            .collect();
        let w = Workspace::get(cx);
        let seen: Vec<_> = w
            .sessions()
            .iter()
            .map(|s| (s.id.clone(), s.name.clone(), s.archived))
            .collect();
        let next = (w.scope().id().clone(), seen);
        if self.seen.as_ref() != Some(&next) {
            if let Some((was_scope, was_seen)) = &self.seen
                && *was_scope == next.0
            {
                self.reload(cx);
                let stands = |all: &[SeenMission], id: &str, archived| {
                    all.iter()
                        .any(|(at, _, when)| at == id && when.is_some() == archived)
                };
                // A mission brought back is worked in, not read.
                self.open.take_if(|open| {
                    open.mission
                        .as_ref()
                        .is_some_and(|id| stands(was_seen, id, true) && stands(&next.1, id, false))
                });
            }
            self.seen = Some(next);
        }
        self.sync_open(cx);
        self.prune_filter(cx);
        self.resolve_wanted(cx);
        cx.notify();
    }

    fn shelf_changed(&mut self, cx: &mut Context<Self>) {
        self.prune_filter(cx);
        self.resolve_wanted(cx);
    }

    fn shelf_loading(&self, machine: &kernel::calls::Machine, cx: &App) -> bool {
        self.shelves
            .iter()
            .any(|s| s.machine.scope.id().machine == *machine && s.record.read(cx).loading())
    }

    fn resolve_wanted(&mut self, cx: &mut Context<Self>) {
        let found = {
            let Some((scope, id, _)) = &self.wanted else {
                return;
            };
            let of =
                |e: &missions::Entry| e.scope.machine == scope.id().machine && e.line.id == *id;
            self.entries(cx).into_iter().find(of)
        };
        if let Some(entry) = found {
            if let Some((_, _, handle)) = self.wanted.take() {
                let this = cx.entity();
                cx.defer(move |cx| {
                    _ = handle.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.pick(entry, window, cx));
                    });
                });
            }
        } else if let Some((scope, _, _)) = &self.wanted
            && !self.shelf_loading(&scope.id().machine, cx)
            && let Some((scope, id, _)) = self.wanted.take()
        {
            self.read_mission(scope, &id, cx);
        }
    }

    fn reload(&self, cx: &mut App) {
        for shelf in &self.shelves {
            shelf.record.refresh(cx);
        }
    }

    /// Opens the mission `id` of a machine wherever it stands.
    fn find(&mut self, scope: &Scope, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = None;
        self.nav += 1;
        let of = |e: &missions::Entry| e.scope.machine == scope.id().machine && e.line.id == id;
        if let Some(entry) = self.entries(cx).into_iter().find(of) {
            return self.pick(entry, window, cx);
        }
        if let Some(shelf) = self
            .shelves
            .iter()
            .find(|s| s.machine.scope.id().machine == scope.id().machine)
        {
            if !shelf.record.read(cx).loading() {
                shelf.record.refresh(cx);
            }
            self.open = None;
            self.wanted = Some((scope.clone(), id.to_owned(), window.window_handle()));
            cx.notify();
        } else {
            self.read_mission(scope.clone(), id, cx);
        }
    }
}

fn machines(cx: &App) -> Vec<Machine> {
    let own = Workspace::get(cx).local_id().workspace.clone();
    let own = Machine {
        name: crate::util::LOCAL_NAME.into(),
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
    seen: bool,
    _subs: [Subscription; 4],
}

impl UsagePage {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = machines(cx);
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
            seen: true,
            _subs: subs,
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.usage.update(cx, |u, cx| u.set_seen(seen, cx));
        if seen {
            self.sync(cx);
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let list = machines(cx);
        self.usage.update(cx, |u, cx| u.set_machines(list, cx));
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

fn workspace_of_chat(scope: &Scope, row: &SessionRow, cx: &App) -> Option<String> {
    let settings = Settings::in_scope(cx, scope.id());
    let known = |ws: &str| {
        !ws.is_empty() && settings.is_none_or(|s| s.workspaces.iter().any(|w| w.id == ws))
    };
    if let Some(ws) = row.workspace.as_deref().filter(|ws| known(ws)) {
        return Some(ws.to_owned());
    }
    let cwd = row.cwd.as_deref().filter(|c| !c.is_empty())?;
    let w = Workspace::get(cx);
    for id in w.scopes_on(scope.id()) {
        let has_repo = w
            .repos_in(id)
            .iter()
            .any(|r| detached_core::any_path::inside(cwd, &r.path).is_some());
        let has_member = w.sessions_in(id).iter().any(|s| {
            s.members.iter().any(|m| {
                detached_core::any_path::inside(cwd, &m.path).is_some()
                    || detached_core::any_path::inside(cwd, &m.repo).is_some()
            })
        });
        if (has_repo || has_member) && !id.workspace.is_empty() {
            return Some(id.workspace.clone());
        }
    }
    let settings = settings?;
    let mut best: Option<(usize, &str)> = None;
    for ws in &settings.workspaces {
        if ws
            .excluded_repos
            .iter()
            .any(|ex| detached_core::any_path::inside(cwd, ex).is_some())
        {
            continue;
        }
        for folder in &ws.folders {
            if detached_core::any_path::inside(cwd, folder).is_some()
                && best.is_none_or(|(was, _)| folder.len() > was)
            {
                best = Some((folder.len(), ws.id.as_str()));
            }
        }
    }
    best.map(|(_, id)| id.to_owned())
}

fn chat_scope(scope: &Scope, row: &SessionRow, cx: &App) -> (Scope, Option<String>) {
    let Some(ws) = workspace_of_chat(scope, row, cx).filter(|ws| *ws != scope.id().workspace)
    else {
        return (scope.clone(), None);
    };
    let target = ScopeId {
        machine: scope.id().machine.clone(),
        workspace: ws.clone(),
    };
    match reach(&target, cx) {
        Some(live) => (live, None),
        None => (scope.clone(), Some(ws)),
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
    let (scope, target_ws) = chat_scope(scope, row, cx);
    if pages::is_floating(window, cx) {
        let title: SharedString = row.title.clone().into();
        let view = cx
            .new(|cx| PastDoc(cx.new(|cx| Past::new(scope, chat, at, cx).in_workspace(target_ws))))
            .into();
        pages::push_over(title, view, None, window, cx);
        return;
    }
    with(window, cx, |this, window, cx| {
        this.wanted = None;
        this.open = None;
        this.from_usage = true;
        this.nav += 1;
        this.read_chat(scope, target_ws, chat, at, cx);
        window.focus(&this.focus, cx);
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
    with(window, cx, |this, window, cx| {
        this.from_usage = true;
        this.find(scope, id, window, cx);
        window.focus(&this.focus, cx);
    });
}

/// Opens History on its list.
pub(super) fn open(window: &mut Window, cx: &mut App) {
    with(window, cx, |this, window, cx| {
        this.wanted = None;
        this.open = None;
        this.from_usage = false;
        this.nav += 1;
        this.words.update(cx, |words, cx| words.focus(window, cx));
        cx.notify();
    });
}

impl Focusable for Archive {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.open.is_some() || self.wanted.is_some() {
            self.focus.clone()
        } else {
            self.words.focus_handle(cx)
        }
    }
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
            .pt(space::XL);
        if self.open.is_some() || self.wanted.is_some() {
            return page.child(middle(self.reader(cx)).flex_1().min_h_0().pb(space::XL));
        }
        let head = div().flex_none().px(space::XL).child(title("History"));
        let list = div().size_full().px(space::XL).pb(space::XL);
        page.child(head).child(
            div()
                .flex_1()
                .min_h_0()
                .child(list.child(self.missions(window, cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::TestAppContext;

    use super::*;

    fn wait(cx: &mut gpui_kit::VisualTestContext, mut ready: impl FnMut(&App) -> bool) {
        let started = Instant::now();
        while !cx.read(&mut ready) {
            assert!(
                started.elapsed() < detached_core::testutil::scaled(Duration::from_secs(15)),
                "timed out waiting for archive"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
    }

    #[gpui_kit::test]
    fn switching_local_workspaces_keeps_ledger_shelves(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let ws1 = sb.state.save_workspace("First".into(), None).unwrap();
        let ws2 = sb.state.save_workspace("Second".into(), None).unwrap();
        let Sandbox { dir: _dir, state } = sb;

        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            kernel::ui_state::install(Default::default(), cx);
            cx.set_global(kernel::plugins::CatalogSource {
                url: String::new(),
                key: String::new(),
            });
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        kernel::wait_until(cx, |cx| {
            Settings::global(cx).read(cx).revision().is_some()
                && !kernel::invalidate::rescanning(cx)
                && Workspace::get(cx).id().is_some()
        });

        let (base, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Archive::new(window, cx));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let archive =
            cx.update(|_, cx| base.read(cx).view().clone().downcast::<Archive>().unwrap());
        wait(cx, |cx| {
            archive
                .read(cx)
                .shelves
                .first()
                .and_then(|s| s.record.read(cx).at)
                .is_some()
        });
        let (record_id, at_before, other) = cx.read(|cx| {
            let shelf = &archive.read(cx).shelves[0];
            let next = if Workspace::get(cx).id() == Some(ws1.as_str()) {
                ws2.clone()
            } else {
                ws1.clone()
            };
            (
                shelf.record.resource().entity_id(),
                shelf.record.read(cx).at,
                next,
            )
        });

        cx.update(|_, cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx));
        });
        wait(cx, |cx| {
            Workspace::get(cx).id() == Some(other.as_str()) && !kernel::invalidate::rescanning(cx)
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let shelf = &archive.read(cx).shelves[0];
            assert_eq!(shelf.record.resource().entity_id(), record_id);
            assert_eq!(shelf.record.read(cx).at, at_before);
            assert_eq!(shelf.machine.scope.id().workspace, other);
        });
        cx.update(|_, cx| kernel::end(cx));
    }
}
