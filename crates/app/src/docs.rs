//! The Docs page: the current repo's index, plans, decisions by date and contracts, each doc's
//! sections and the places they cite, and what may have made a doc stale.

mod preview;
mod rows;

use std::collections::HashSet;
use std::rc::Rc;

use detached_core::docs::{Doc, Docs};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::{
    Icon, code, column, filter_keys, list_keys, row, scroll, small, spinner, tiny, title,
};
use kit::controls::{FieldEvent, FieldState, button, icon_button, search, tip};
use kit::patterns::{ListRow, banner, empty, list_row};
use kit::tokens::{CHEVRON, radius, space, width};
use kit::{Tone, colors};

use crate::actions::{self, Registration};
use crate::pages;
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoScope, RepoTab, apply_repo_scope};
use crate::window;
use rows::{at, doc_folder, doc_title, folds, groups, stale_note};

pub fn register(cx: &mut App) -> Vec<Registration> {
    let docs = ToolSpec {
        name: "docs",
        id: "tab.docs",
        title: "Docs",
        icon: Icon::Book,
        shelf: Shelf::Add(70),
        action: Some("panel.docs"),
        badge: None,
        view: |w, cx| cx.new(|cx| DocsApp::new(w, cx)).into(),
        keys: None,
        repo: Some(|v, cx| v.clone().downcast::<DocsApp>().ok()?.read(cx).repo.clone()),
    };
    panel::register_tool(cx, docs);
    pages::focuses(cx, pages::DOCS, pages::focus_for::<DocsApp>);
    crate::seen::on::<DocsApp>(DocsApp::set_seen, cx);
    let tab = RepoTab {
        name: "docs",
        title: "Docs",
        order: 60,
        view: |repo, w, cx| cx.new(|cx| DocsApp::of_repo(repo.to_owned(), w, cx)).into(),
    };
    repos::register_tab(cx, tab);
    window::overlay(cx, preview::overlay);
    vec![actions::register(cx, "panel.docs", |window, cx| {
        pages::over(pages::Page::new(pages::DOCS), window, cx)
    })]
}

fn task_box(text: &'static str, cx: &App) -> AnyElement {
    div()
        .id("docs.index-preview.task")
        .test_support()
        .role(Role::Group)
        .aria_label(text)
        .w_full()
        .min_w_0()
        .p(space::MD)
        .rounded(radius::ROW)
        .bg(colors(cx).code)
        .child(small(text).wraps())
        .into_any_element()
}

struct DocsApp {
    scope: Option<ScopeId>,
    repo_scope: RepoScope,
    /// A tab of the repository's page, which does not choose another.
    fixed: bool,
    repo: Option<String>,
    docs: Option<Interest<Docs>>,
    filter: Entity<FieldState>,
    focus: FocusHandle,
    picked: Option<String>,
    /// The docs whose sections show.
    open: HashSet<String>,
    /// The groups that are folded.
    folded: HashSet<&'static str>,
    seen: bool,
    _filter: Subscription,
    _workspace: Subscription,
}

impl DocsApp {
    fn of_repo(repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = Self::new(window, cx);
        app.fixed = true;
        app.set_repo_scope(RepoScope::Pinned(repo), cx);
        app
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FieldState::new(window, cx).placeholder("Filter docs"));
        let _filter = cx.subscribe(&filter, |v, _, event: &FieldEvent, cx| match event {
            FieldEvent::Change => cx.notify(),
            FieldEvent::PressEnter { .. } => v.open_first(cx),
            _ => {}
        });
        let focus = cx.focus_handle().tab_stop(true);
        let mut app = DocsApp {
            scope: None,
            repo_scope: RepoScope::Follow,
            fixed: false,
            repo: None,
            docs: None,
            filter,
            focus,
            picked: None,
            open: HashSet::new(),
            folded: HashSet::new(),
            seen: true,
            _filter,
            _workspace: Workspace::observe(cx, |v: &mut Self, cx| {
                v.follow(cx);
                cx.notify();
            }),
        };
        app.follow(cx);
        app
    }

    fn set_repo_scope(&mut self, scope: RepoScope, cx: &mut Context<Self>) {
        apply_repo_scope(self, scope, |v| &mut v.repo_scope, Self::follow, cx);
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
        }
        if let Some(docs) = &mut self.docs {
            docs.hold(seen, cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let workspace = Workspace::get(cx);
        let route = workspace.scope().clone();
        let scope = route.id().clone();
        if self.scope.as_ref() != Some(&scope) && !self.fixed {
            self.repo_scope = RepoScope::Follow;
        }
        let repo = self.repo_scope.resolve(workspace).map(String::from);
        if self.scope.as_ref() != Some(&scope) || self.repo != repo {
            self.docs = repo
                .as_ref()
                .map(|r| Interest::view(kernel::docs::get(cx, route.clone(), r), cx));
            (self.scope, self.repo, self.open) = (Some(scope), repo, HashSet::new());
        }
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        if let Some(i) = &self.docs {
            i.refresh(cx);
        }
    }

    /// What is looked for is not left in a folded group.
    fn is_folded(&self, group: &str, cx: &App) -> bool {
        self.folded.contains(group) && self.query(cx).is_empty()
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_owned()
    }

    /// Opens the first doc that has the words of the filter.
    fn open_first(&self, cx: &mut Context<Self>) {
        let docs = self.docs.as_ref().and_then(|i| i.read(cx).value.as_ref());
        let first = docs.and_then(|docs| {
            let (_, found) = groups(docs, &self.query(cx)).next()?;
            Some(found[0].path.clone())
        });
        if let (Some(repo), Some(path)) = (&self.repo, first) {
            kernel::nav::open(cx, at(repo, &path, None));
        }
    }

    fn head(&self, finds: bool, loading: bool, cx: &mut Context<Self>) -> Div {
        let refresh = icon_button("docs.refresh", Icon::Refresh, "Refresh docs")
            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.refresh(cx)));
        let left = row()
            .flex_1()
            .min_w_0()
            .gap(space::SM)
            .when(!self.fixed, |r| r.child(title("Docs")))
            .when(self.fixed && finds, |r| r.child(self.finder(cx)))
            .when(loading, |r| {
                r.child(
                    div()
                        .id("docs.loading")
                        .test_support()
                        .role(Role::Status)
                        .aria_label("Loading docs")
                        .flex_none()
                        .child(spinner(colors(cx).t3)),
                )
            });
        let right = row()
            .flex_none()
            .gap(space::XS)
            .children((!self.fixed).then(|| self.repo_picker(cx)).flatten())
            .child(refresh);
        row().gap(space::LG).child(left).child(right)
    }

    fn finder(&self, cx: &App) -> Div {
        let find = search("docs.search", &self.filter, "Filter docs", cx);
        div().flex_1().min_w_0().child(find)
    }

    fn activate_doc(&mut self, repo: &str, path: &str, leaf: bool, cx: &mut Context<Self>) {
        self.picked = Some(path.to_owned());
        if leaf {
            kernel::nav::open(cx, at(repo, path, None));
        } else {
            if !self.open.remove(path) {
                self.open.insert(path.to_owned());
            }
            cx.notify();
        }
    }

    fn doc_row(
        &self,
        repo: &str,
        d: &Doc,
        expandable: bool,
        ringed: bool,
        cx: &mut Context<Self>,
    ) -> ListRow {
        let open = self.open.contains(&d.path);
        // One that does not fold opens on a click.
        let leaf = !folds(d);
        let mut row = list_row(
            SharedString::from(format!("docs.doc.{}", d.path)),
            doc_title(d).to_owned(),
        )
        .picked(open)
        .ringed(ringed);
        if let Some(folder) = doc_folder(d) {
            row = row.folder(folder);
        }
        if expandable {
            let mark = match (leaf, open) {
                (true, _) => div().size(CHEVRON).into_any_element(),
                (false, true) => Icon::Down.size(CHEVRON).into_any_element(),
                (false, false) => Icon::Chevron.size(CHEVRON).into_any_element(),
            };
            row = row.leading(mark);
        }
        if let Some(err) = &d.error {
            row = row.under(err.clone()).trailing(
                div()
                    .id(SharedString::from(format!("docs.error.{}", d.path)))
                    .test_support()
                    .aria_label(err.clone())
                    .tooltip(tip(err.clone()))
                    .child(tiny("unreadable").tone(Tone::Bad)),
            );
        } else {
            if let Some(when) = &d.when {
                row = row.under(format!("Read when {when}."));
            }
            if !d.newer.is_empty() {
                let note = stale_note(d.newer.len());
                row = row.trailing(
                    div()
                        .id(SharedString::from(format!("docs.stale.{}", d.path)))
                        .test_support()
                        .aria_label(note.clone())
                        .tooltip(tip(note))
                        .child(tiny("stale").tone(Tone::Waits)),
                );
            }
        }
        let (repo, path, this) = (repo.to_string(), d.path.clone(), cx.weak_entity());
        row.on_click(move |_, _, cx| {
            this.update(cx, |v, cx| v.activate_doc(&repo, &path, leaf, cx))
                .ok();
        })
    }

    fn doc_detail(&self, repo: &str, d: &Doc, cx: &App) -> AnyElement {
        let c = colors(cx);
        let sections = d.sections.iter().map(|s| {
            let place = format!("{}:{}", d.path, s.line);
            let cites = s.cites.iter().map(|(p, l)| {
                let cite = format!("{p}:{l}");
                let id = SharedString::from(format!("docs.cite.{}:{}.{cite}", d.path, s.line));
                let loc = at(repo, p, Some(*l));
                div().pl(space::LG).child(
                    list_row(id, cite)
                        .tone(Tone::Dim)
                        .on_click(move |_, _, cx| kernel::nav::open(cx, loc.clone())),
                )
            });
            let loc = at(repo, &d.path, Some(s.line as u32));
            let id = SharedString::from(format!("docs.section.{place}"));
            let row = list_row(id, s.heading.clone())
                .folder(format!("{place} "))
                .on_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()));
            column().gap_0().child(row).children(cites)
        });
        let stale = d.newer.iter().map(|commit| {
            let sha: String = commit.sha.chars().take(8).collect();
            row()
                .gap(space::SM)
                .px(space::SM)
                .child(div().flex_none().child(code(sha).faint()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(tiny(commit.subject.clone()).dim()),
                )
        });
        let stale_head = tiny("Covered files changed since its last commit:").tone(Tone::Waits);
        column()
            .id(SharedString::from(format!("docs.open.{}", d.path)))
            .test_support()
            .w_full()
            .gap(space::XS)
            .my(space::XS)
            .p(space::MD)
            .rounded(radius::CARD)
            .bg(c.code)
            .when(!d.newer.is_empty(), |b| {
                b.child(div().px(space::SM).child(stale_head))
                    .children(stale)
            })
            .children(sections)
            .into_any_element()
    }

    fn body(
        &self,
        docs: Option<&Docs>,
        error: Option<String>,
        loading: bool,
        ringed: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.query(cx);
        let Some(repo) = self.repo.clone() else {
            let mut state = empty("Select a repository.").id("docs.message");
            if Workspace::get(cx).repos().is_empty() {
                state =
                    state
                        .button(button("docs.repos", "Open Repositories").on_click(
                            |_, window, cx| pages::open(pages::REPOSITORIES, window, cx),
                        ));
            }
            return column().gap(space::LG).child(state);
        };
        let mut items = Vec::new();
        if let Some(err) = error {
            let retry = button("docs.retry", "Try again")
                .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.refresh(cx)));
            items.push(
                banner("docs.message", err)
                    .tone(Tone::Bad)
                    .button(retry)
                    .into_any_element(),
            );
        }
        let Some(docs) = docs else {
            if items.is_empty() && loading {
                let state = empty("Loading docs…").id("docs.message");
                items.push(state.into_any_element());
            }
            return column().gap(space::LG).children(items);
        };
        if !docs.index {
            items.push(self.no_index(&repo, docs.all.is_empty(), cx));
        } else if docs.unread > 0 {
            let one = "line of docs/INDEX.md was";
            let lines = kit::fmt::count(docs.unread, one, "lines of docs/INDEX.md were");
            items.push(
                banner("docs.unread", format!("{lines} not understood."))
                    .tone(Tone::Waits)
                    .into_any_element(),
            );
        }
        if docs.all.is_empty() {
            if docs.index && docs.unread == 0 {
                items.push(empty("No docs yet.").id("docs.empty").into_any_element());
            }
            return column().gap(space::LG).children(items);
        }
        items.extend(self.sections_view(&repo, docs, &query, ringed, cx));
        column().gap(space::LG).children(items)
    }
}

impl Focusable for DocsApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DocsApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (docs, error, loading) = match (&self.repo, &self.docs) {
            (Some(_), Some(i)) => {
                let r = i.read(cx);
                (r.value.clone(), r.error.clone(), r.loading())
            }
            _ => (None, None, false),
        };
        let finds = docs.as_ref().map_or(loading, |d| !d.all.is_empty());
        let query = self.query(cx);
        let mut flat: Vec<(String, bool)> = Vec::new();
        let mut sections: Vec<usize> = Vec::new();
        if let Some(docs) = docs.as_ref() {
            let open = groups(docs, &query).filter(|(name, _)| !self.is_folded(name, cx));
            for (_, found) in open {
                sections.push(flat.len());
                flat.extend(found.into_iter().map(|d| (d.path.clone(), !folds(d))));
            }
        }
        let at = self
            .picked
            .as_deref()
            .and_then(|p| flat.iter().position(|(path, _)| path == p))
            .unwrap_or(0);
        let ringed = (self.focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| flat.get(at).map(|(p, _)| p.as_str()))
            .flatten();
        let body = self.body(docs.as_ref(), error, loading, ringed, cx);
        let head = self.head(finds, loading, cx);
        let middle = |inner: Div| {
            let inner = inner.w_full().max_w(width::page());
            row().w_full().justify_center().px(space::XL).child(inner)
        };
        let top = if self.fixed { space::MD } else { space::XL };
        let flat = Rc::new(flat);
        let count = flat.len();
        let go_flat = flat.clone();
        let go = cx.processor(move |this, to: usize, window, cx| {
            if let Some((path, _)) = go_flat.get(to) {
                this.picked = Some(path.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        let run_flat = flat.clone();
        let run = cx.processor(move |this, to: usize, _, cx| {
            if let (Some(repo), Some((path, leaf))) = (this.repo.clone(), run_flat.get(to)) {
                this.activate_doc(&repo, path, *leaf, cx);
            }
        });
        let look_repo = self.repo.clone();
        let look = move |to: usize, window: &mut Window, cx: &mut App| {
            if let Some(repo) = look_repo.clone() {
                let paths: Vec<String> = flat.iter().map(|(p, _)| p.clone()).collect();
                window::quick_look_files(repo, paths, to, window, cx);
            }
        };
        let root = column()
            .id("docs.app")
            .test_support()
            .role(Role::Main)
            .aria_label("Docs")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .gap_0()
            .child(middle(head).flex_none().pt(top).pb(space::LG))
            .when(finds && !self.fixed, |d| {
                d.child(
                    middle(row().child(self.finder(cx)))
                        .flex_none()
                        .pb(space::MD),
                )
            })
            .child(scroll("docs.list", middle(body).pb(space::XL)));
        let root = list_keys(at, count, &self.focus, go)
            .on_run(run)
            .on_look(look)
            .sections(sections)
            .filter(&self.filter)
            .on(root);
        filter_keys(root, &self.filter, &self.focus)
    }
}
