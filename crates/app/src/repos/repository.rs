//! The page of one repository: its name and branch, and a tab for each thing to look at in it.

use std::collections::HashMap;

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, divider, row, title};
use kit::controls::{button, icon_button, menu_button, tip};
use kit::patterns::{empty, tab, tabs};
use kit::tokens::{space, width};

use super::branches::{self, Intent};
use super::{list, start_mission};
use crate::pages::{self, Page, PageSpec, Place};
use crate::util::folder_name;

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

/// Opens the page with the tab `name` in sight.
pub fn open_tab(path: &str, name: &'static str, window: &mut Window, cx: &mut App) {
    open(path, window, cx);
    let page = pages::view(window, cx).and_then(|v| v.downcast::<Repository>().ok());
    if let Some(page) = page {
        page.update(cx, |page, cx| page.pick(name, cx));
    }
}

/// The repository whose page is in sight, with the name of its tab.
pub fn shown(window: &mut Window, cx: &mut App) -> Option<(String, &'static str)> {
    if !pages::is_open(pages::REPOSITORY, window, cx) {
        return None;
    }
    let page = pages::view(window, cx)?.downcast::<Repository>().ok()?;
    let page = page.read(cx);
    Some((page.path.to_string(), page.at))
}

struct Repository {
    path: SharedString,
    at: &'static str,
    views: HashMap<&'static str, AnyView>,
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
            _subs: vec![Workspace::observe(cx, |_: &mut Self, cx| cx.notify())],
        }
    }

    fn pick(&mut self, name: &'static str, cx: &mut Context<Self>) {
        self.at = name;
        ui_state::set(&tab_key(&self.path, cx), name, cx);
        cx.notify();
    }

    fn view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyView> {
        if let Some(view) = self.views.get(self.at) {
            return Some(view.clone());
        }
        let tabs = &cx.default_global::<Tabs>().0;
        let make = tabs.iter().find(|t| t.name == self.at)?.view;
        let view = make(&self.path, window, cx);
        self.views.insert(self.at, view.clone());
        Some(view)
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let w = Workspace::get(cx);
        let info = w.repos().iter().find(|r| *r.path == *self.path);
        let read_only = info.is_some_and(|r| r.read_only);
        let status = Repo::get(cx, &self.path).and_then(Repo::status);
        let branch = status.and_then(|s| s.branch.clone());
        let branch = branch.unwrap_or_else(|| "No branch".into());
        let (path, of) = (self.path.clone(), self.path.clone());
        let start = self.path.to_string();
        let more = icon_button("repository.more", Icon::More, "More");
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
                    .tooltip(tip(self.path.clone()))
                    .child(title(folder_name(&self.path).to_owned())),
            )
            .child(
                div().min_w_0().max_w(width::letters(32)).child(
                    button("repository.branch", branch)
                        .icon(Icon::Branch)
                        .opens()
                        .disabled(read_only || status.is_none())
                        .on_click(move |_, w, cx| {
                            branches::open_for(Intent::Checkout, Some(path.to_string()), w, cx);
                        }),
                ),
            )
            .child(div().flex_1())
            .child(menu_button(more, move |cx| list::menu_of(&of, cx)))
            .when(!read_only, |d| {
                d.child(
                    button("repository.mission", "New mission here")
                        .main()
                        .on_click(move |_, w, cx| start_mission(start.clone(), w, cx)),
                )
            })
    }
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
        let view = self.view(window, cx);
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
        page.child(self.head(cx))
            .child(div().flex_none().px(space::SM).py(space::SM).child(strip))
            .child(divider(cx))
            .child(div().flex_1().min_h_0().min_w_0().children(view))
    }
}
