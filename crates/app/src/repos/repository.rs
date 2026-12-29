//! The page of one repository: its name and branch, and a tab for each thing to look at in it.

use std::collections::HashMap;

use detached_core::git::error_summary;
use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{Scope, SyncOp};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, divider, row, tiny, title};
use kit::controls::{Button, button, icon_button, menu_button, tip};
use kit::patterns::{empty, tab, tabs};
use kit::tokens::{space, width};

use super::branches::{self, Intent};
use super::sync::{self, Kind};
use super::{list, relocate, start_mission, take_off};
use crate::pages::{self, Page, PageSpec, Place};

/// A tab of the page, given by the feature it shows.
#[derive(Clone, Copy)]
pub struct RepoTab {
    pub name: &'static str,
    pub title: &'static str,
    /// A lower one stands more to the left.
    pub order: i32,
    /// Built for the path of a repository, when its tab is first in sight.
    pub view: fn(&str, &mut Window, &mut App) -> AnyView,
}

#[derive(Default)]
struct Tabs(Vec<RepoTab>);

impl Global for Tabs {}

/// Adds a tab to the page of every repository.
pub fn register_tab(cx: &mut App, tab: RepoTab) {
    let tabs = &mut cx.default_global::<Tabs>().0;
    tabs.push(tab);
    tabs.sort_by_key(|t| t.order);
}

pub(super) fn register(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::REPOSITORY.into(),
            title: "Repository".into(),
            icon: Icon::Repo,
            place: Place::Hidden,
            badge: None,
            view: |page, _, cx| {
                let path = page.of.clone().unwrap_or_default();
                cx.new(|cx| Repository::new(path, cx)).into()
            },
            whole: false,
            floats: false,
        },
    );
    crate::seen::on::<Repository>(Repository::set_seen, cx);
}

/// Opens the page of the repository at `path`, which becomes the current one.
pub fn open(path: &str, window: &mut Window, cx: &mut App) {
    let current = Some(path.to_owned());
    Workspace::global(cx).update(cx, |w, cx| {
        w.switch_session(MAIN, cx);
        w.set_current(current, cx);
    });
    pages::open_page(Page::of(pages::REPOSITORY, path.to_owned()), window, cx);
}

/// Opens the page with the tab `name` in sight, and gives what the tab shows.
pub fn open_tab(
    path: &str,
    name: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyView> {
    open(path, window, cx);
    let page = pages::view(window, cx)?.downcast::<Repository>().ok()?;
    page.update(cx, |page, cx| {
        page.pick(name, cx);
        page.view(window, cx)
    })
}

/// Opens the page with the tab `name` made anew, so that it shows what was just asked of it.
pub(super) fn open_tab_anew(path: &str, name: &'static str, window: &mut Window, cx: &mut App) {
    open(path, window, cx);
    let page = pages::view(window, cx).and_then(|view| view.downcast::<Repository>().ok());
    if let Some(page) = page {
        page.update(cx, |page, cx| {
            page.views.remove(name);
            page.pick(name, cx);
        });
    }
}

/// The repository whose page is in sight, with the name of its tab.
pub fn shown(window: &Window, cx: &App) -> Option<(String, &'static str)> {
    if !pages::is_open(pages::REPOSITORY, window, cx) {
        return None;
    }
    let page = pages::shown_view(window, cx)?
        .downcast::<Repository>()
        .ok()?;
    let page = page.read(cx);
    Some((page.path.to_string(), page.at))
}

/// The repository page currently shown and its active tab, without building one.
pub fn showing(window: &Window, cx: &App) -> Option<(String, &'static str)> {
    if !pages::is_open(pages::REPOSITORY, window, cx) {
        return None;
    }
    let page = pages::shown_view(window, cx)?
        .downcast::<Repository>()
        .ok()?;
    let page = page.read(cx);
    Some((page.path.to_string(), page.at))
}

struct Repository {
    path: SharedString,
    at: &'static str,
    views: HashMap<&'static str, AnyView>,
    seen: bool,
    _subs: Vec<Subscription>,
}

fn tab_key(path: &str, cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    scope.ui_key("repository.tab", &[path])
}

impl Repository {
    fn new(path: SharedString, cx: &mut Context<Self>) -> Self {
        let kept = ui_state::get::<String>(&tab_key(&path, cx), cx);
        let tabs = &cx.default_global::<Tabs>().0;
        let at = tabs.iter().find(|t| Some(t.name) == kept.as_deref());
        Self {
            at: at.or(tabs.first()).map_or("", |t| t.name),
            path,
            views: HashMap::new(),
            seen: true,
            _subs: vec![
                Workspace::observe(cx, |_: &mut Self, cx| cx.notify()),
                cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            ],
        }
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if let Some(view) = self.views.get(self.at).cloned() {
            crate::seen::tell(&view, seen, cx);
        }
    }

    fn pick(&mut self, name: &'static str, cx: &mut Context<Self>) {
        let prev = self.at;
        self.at = name;
        ui_state::set(&tab_key(&self.path, cx), name, cx);
        if prev != name {
            if let Some(old) = self.views.get(prev).cloned() {
                crate::seen::tell(&old, false, cx);
            }
            if self.seen
                && let Some(new) = self.views.get(name).cloned()
            {
                crate::seen::tell(&new, true, cx);
            }
        }
        cx.notify();
    }

    fn view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyView> {
        if let Some(view) = self.views.get(self.at) {
            return Some(view.clone());
        }
        let tabs = &cx.default_global::<Tabs>().0;
        let make = tabs.iter().find(|t| t.name == self.at)?.view;
        let view = make(&self.path, window, cx);
        if !self.seen {
            crate::seen::tell(&view, false, cx);
        }
        self.views.insert(self.at, view.clone());
        Some(view)
    }

    fn pull(&self, cx: &App) -> Option<Button> {
        let scope = Workspace::get(cx).scope().id();
        let activity = Activity::global(cx).read(cx);
        let mut ops = activity.ops_in(scope);
        let busy = ops.any(|op| op.label == SyncOp::Pull.label() && op.repo == *self.path);
        let repo = self.path.to_string();
        (busy || list::can_pull(&self.path, cx)).then(|| {
            button("repository.pull", "Pull")
                .icon(Icon::Pull)
                .busy(busy)
                .on_click(move |_, _, cx| sync::sync_one(Kind::Pull, repo.clone(), cx))
        })
    }

    /// Why nothing of it can be read.
    fn broken(&self, cx: &App) -> Option<String> {
        let status = Repo::get(cx, &self.path)?.status.as_ref()?;
        let reachable = Workspace::get(cx).scope().is_connected();
        let error = status.as_ref().err().filter(|_| reachable)?;
        Some(error_summary(error))
    }

    /// What can be done with a folder that is no repository any more.
    fn repair(&self, why: String, cx: &App) -> impl IntoElement + use<> {
        let scope = Workspace::get(cx).scope().clone();
        let again = button("repository.again", "Try again").on_click({
            let (scope, path) = (scope.id().clone(), self.path.clone());
            move |_, _, cx| kernel::invalidate::status_in(cx, &scope, &path).detach()
        });
        let locate = scope.id().is_local().then(|| {
            let (scope, path) = (scope.clone(), self.path.to_string());
            button("repository.locate", "Locate…")
                .on_click(move |_, window, cx| locate(scope.clone(), path.clone(), window, cx))
        });
        let path = self.path.to_string();
        let remove = button("repository.remove", "Remove from the list");
        let remove = remove.on_click(move |_, window, cx| {
            take_off(&scope, path.clone(), cx);
            pages::open(pages::REPOSITORIES, window, cx);
        });
        let name = Workspace::get(cx).name_of(&self.path);
        let words = empty(format!("{name} cannot be read: {why}."));
        let acts = row().justify_center().gap(space::SM);
        column()
            .id("repository.broken")
            .test_support()
            .child(words)
            .child(acts.child(again).children(locate).child(remove))
    }

    fn head(&self, broken: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let w = Workspace::get(cx);
        let info = w.repos().iter().find(|r| *r.path == *self.path);
        let read_only = info.is_some_and(|r| r.read_only);
        let status = Repo::get(cx, &self.path).and_then(Repo::status);
        let branch = status.and_then(|s| s.branch.clone());
        let branch = branch.unwrap_or_else(|| "No branch".into());
        let (path, of) = (self.path.clone(), self.path.clone());
        let start = self.path.to_string();
        let more = icon_button("repository.more", Icon::More, "More");
        // The state gives way first, then the name: a branch is short or cut at its most.
        row()
            .flex_none()
            .w_full()
            .px(space::LG)
            .pt(space::MD)
            .gap(space::MD)
            .child(
                div()
                    .id("repository.name")
                    .test_support()
                    .min_w_0()
                    .flex_shrink(1e3)
                    .tooltip(tip(self.path.clone()))
                    .child(title(w.name_of(&self.path).to_owned())),
            )
            .children((!broken).then(|| {
                button("repository.branch", branch)
                    .icon(Icon::Branch)
                    .opens()
                    .shrinks(width::letters(32))
                    .disabled(read_only || status.is_none())
                    .on_click(move |_, w, cx| {
                        branches::open_for(Intent::Checkout, Some(path.to_string()), w, cx);
                    })
            }))
            .children(list::state_of(&self.path, cx).map(|state| {
                div()
                    .id("repository.state")
                    .test_support()
                    .aria_label(state.text.clone())
                    .min_w_0()
                    .flex_shrink(1e6)
                    .when_some(state.tip, |d, words| d.tooltip(tip(words)))
                    .child(tiny(state.text).tone(state.tone))
            }))
            .child(div().flex_1())
            .children(self.pull(cx))
            .child(menu_button(more, move |cx| list::menu_of(&of, cx)))
            .when(!read_only && !broken, |d| {
                d.child(
                    button("repository.mission", "New mission here")
                        .main()
                        .on_click(move |_, w, cx| start_mission(start.clone(), w, cx)),
                )
            })
    }
}

/// Asks where the repository is now.
pub(super) fn locate(scope: Scope, path: String, window: &mut Window, cx: &mut App) {
    let options = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    };
    crate::spawn_window(window, cx, async move |cx| {
        let Some(paths) = crate::util::ask_paths(options, cx).await else {
            return;
        };
        let now = paths.first().map(|p| p.to_string_lossy().into_owned());
        let Some(now) = now.filter(|now| *now != path) else {
            return;
        };
        _ = cx.update(|window, cx| {
            relocate(&scope, path, now, cx);
            pages::open(pages::REPOSITORIES, window, cx);
        });
    })
    .detach();
}

impl Render for Repository {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let known = Workspace::get(cx).repos();
        let known = known.iter().any(|r| *r.path == *self.path);
        let page = column()
            .id("repository.page")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_0();
        if !known {
            let back = button("repository.back", "Repositories")
                .on_click(|_, w, cx| pages::open(pages::REPOSITORIES, w, cx));
            return page.child(empty("This repository is not on the list.").button(back));
        }
        // Back and forward come here from a mission too.
        if Workspace::get(cx).session_id() != MAIN {
            let path = self.path.clone();
            window.defer(cx, move |window, cx| open(&path, window, cx));
        }
        if let Some(why) = self.broken(cx) {
            return page.child(self.head(true, cx)).child(self.repair(why, cx));
        }
        let view = self.view(window, cx);
        let inside = view.iter().map(AnyView::entity_id).collect();
        crate::window::shows(cx.entity_id(), inside, cx);
        let all = cx.default_global::<Tabs>().0.clone();
        let at = all.iter().position(|t| t.name == self.at);
        let strip = tabs(
            "repository.tabs",
            all.iter().map(|t| {
                let id = SharedString::from(format!("repository.tab.{}", t.name));
                tab(id, t.title)
            }),
        );
        let this: Entity<Self> = cx.entity();
        let strip = strip.picked(at.unwrap_or(0)).on_pick(move |n, _, cx| {
            this.update(cx, |this, cx| this.pick(all[n].name, cx));
        });
        page.child(self.head(false, cx))
            .child(div().flex_none().px(space::SM).py(space::SM).child(strip))
            .child(divider(cx))
            .child(div().flex_1().min_h_0().min_w_0().children(view))
    }
}
