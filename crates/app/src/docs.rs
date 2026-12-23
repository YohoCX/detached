//! The Docs page: the current repo's index, plans, decisions by date and contracts, each doc's
//! sections and the places they cite, and what may have made a doc stale.

mod api;
mod preview;
mod rows;

pub use api::*;

use std::collections::{HashMap, HashSet};

use detached_core::docs::{Doc, Docs, Kind};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::doc::Location;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::{Icon, code, column, row, scroll, small, spinner, tiny, title};
use kit::controls::{FieldEvent, FieldState, button, icon_button, search, tip};
use kit::patterns::{Empty, ListRow, banner, empty, list_row};
use kit::tokens::{CHEVRON, radius, space, width};
use kit::{Tone, colors};
use ui::Signal;
use ui::overlay;
use ui::screen::{Row, Screen};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::pages;
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoScope, RepoTab, apply_repo_scope};
use crate::window;
use rows::{at, doc_folder, doc_title, screen_detail, stale_note};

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
        shown: None,
        repo: Some(|v, cx| v.clone().downcast::<DocsApp>().ok()?.read(cx).repo.clone()),
    };
    panel::register_tool(cx, docs);
    let tab = RepoTab {
        name: "docs",
        title: "Docs",
        order: 60,
        view: |repo, w, cx| cx.new(|cx| DocsApp::of_repo(repo.to_owned(), w, cx)).into(),
    };
    repos::register_tab(cx, tab);
    window::overlay(cx, preview::overlay);
    vec![actions::register(
        cx,
        "panel.docs",
        "Docs",
        Group::View,
        toggle_screen,
    )]
}

fn empty_block(id: &'static str, label: &'static str, state: Empty) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(label)
        .w_full()
        .child(state)
        .into_any_element()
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

struct DocsScreenState {
    scope: ScopeId,
    repos: Vec<String>,
    docs: HashMap<String, Interest<Docs>>,
    _workspace: Subscription,
}

impl DocsScreenState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let mut this = Self {
            scope: Workspace::get(cx).scope().id().clone(),
            repos: Vec::new(),
            docs: HashMap::new(),
            _workspace,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        if scope != self.scope {
            self.scope = scope;
            self.docs.clear();
        }
        let active: HashSet<&str> = repos.iter().map(String::as_str).collect();
        self.docs.retain(|r, _| active.contains(r.as_str()));
        for repo in &repos {
            self.docs
                .entry(repo.clone())
                .or_insert_with(|| Interest::view(kernel::docs::get(cx, repo), cx));
        }
        self.repos = repos;
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        for i in self.docs.values() {
            i.refresh(cx);
        }
    }

    fn rows(&self, kind: Option<Kind>, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
        let multi = self.repos.len() > 1;
        let mut out = Vec::new();
        for repo in &self.repos {
            let Some(docs) = self.docs.get(repo).and_then(|i| i.read(cx).value.as_ref()) else {
                continue;
            };
            for d in docs.all.iter().filter(|d| kind.is_none_or(|k| d.kind == k)) {
                let date = d
                    .path
                    .strip_prefix("docs/decisions/")
                    .unwrap_or(&d.path)
                    .get(..10)
                    .unwrap_or_default();
                let label = match d.kind {
                    Kind::Decision => format!("{date} · {}", d.title),
                    _ => d.path.clone(),
                };
                let mut detail = d.when.as_ref().map(|w| format!("Read when {w}"));
                if multi {
                    let rname = w.name_of(repo);
                    detail = Some(match detail {
                        Some(text) => format!("{rname} · {text}"),
                        None => rname.to_string(),
                    });
                }
                let signal = if d.error.is_some() {
                    Some(Signal::Fail)
                } else if !d.newer.is_empty() {
                    Some(Signal::Wait)
                } else {
                    None
                };
                let (open_repo, open_path) = (repo.clone(), d.path.clone());
                let mut row = Row::new(label)
                    .id(format!("{repo}\0{}", d.path))
                    .search(format!(
                        "{} {} {}",
                        d.path,
                        d.title,
                        d.when.as_deref().unwrap_or("")
                    ))
                    .open(move |window, cx| {
                        overlay::close(window, cx);
                        let loc = at(&open_repo, &open_path, None);
                        kernel::nav::visit(cx, &loc);
                        dock::open_doc(loc.into(), true, window, cx);
                    });
                if let Some(detail) = detail {
                    row = row.detail(detail);
                }
                if !d.newer.is_empty() {
                    row = row.meta(format!("stale ({})", d.newer.len()));
                }
                if let Some(signal) = signal {
                    row = row.signal(signal);
                }
                if !d.sections.is_empty() {
                    let (s_repo, s_path, s_title, sections) = (
                        repo.clone(),
                        d.path.clone(),
                        d.title.clone(),
                        d.sections.clone(),
                    );
                    row = row.drill(move |_, _| {
                        let (s_repo, s_path, sections) =
                            (s_repo.clone(), s_path.clone(), sections.clone());
                        Screen::new("docs.sections", s_title.clone())
                            .picker()
                            .list_first()
                            .open_label("Open section")
                            .section("Sections", move |_| {
                                sections
                                    .iter()
                                    .map(|s| {
                                        let (r, p, line) =
                                            (s_repo.clone(), s_path.clone(), s.line as u32);
                                        Row::new(s.heading.clone()).meta(format!(":{line}")).open(
                                            move |window, cx| {
                                                overlay::close(window, cx);
                                                let loc = at(&r, &p, Some(line));
                                                kernel::nav::visit(cx, &loc);
                                                dock::open_doc(loc.into(), true, window, cx);
                                            },
                                        )
                                    })
                                    .collect()
                            })
                    });
                }
                out.push(row);
            }
        }
        out
    }

    fn detail(&self, row_id: &str, cx: &App) -> AnyElement {
        let Some((repo, path)) = row_id.split_once('\0') else {
            return small("Select a doc.").dim().into_any_element();
        };
        let Some(doc) = self
            .docs
            .get(repo)
            .and_then(|i| i.read(cx).value.as_ref())
            .and_then(|docs| docs.all.iter().find(|d| d.path == path))
        else {
            return small("No doc details.").dim().into_any_element();
        };
        screen_detail(doc)
    }
}

struct DocsApp {
    scope: Option<ScopeId>,
    repo_scope: RepoScope,
    /// A tab of the repository's page, which does not choose another.
    fixed: bool,
    repo: Option<String>,
    docs: Option<Interest<Docs>>,
    filter: Entity<FieldState>,
    /// The docs whose sections show.
    open: HashSet<String>,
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
        let _filter = cx.subscribe(&filter, |_, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Change) {
                cx.notify();
            }
        });
        let mut app = DocsApp {
            scope: None,
            repo_scope: RepoScope::Follow,
            fixed: false,
            repo: None,
            docs: None,
            filter,
            open: HashSet::new(),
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

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope().id().clone();
        if self.scope.as_ref() != Some(&scope) && !self.fixed {
            self.repo_scope = RepoScope::Follow;
        }
        let repo = self.repo_scope.resolve(workspace).map(String::from);
        if self.scope.as_ref() != Some(&scope) || self.repo != repo {
            self.docs = repo
                .as_ref()
                .map(|r| Interest::view(kernel::docs::get(cx, r), cx));
            (self.scope, self.repo, self.open) = (Some(scope), repo, HashSet::new());
        }
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        if let Some(i) = &self.docs {
            i.refresh(cx);
        }
    }

    fn head(&self, loading: bool, cx: &mut Context<Self>) -> Div {
        let refresh = icon_button("docs.refresh", Icon::Refresh, "Refresh docs")
            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.refresh(cx)));
        let left = row()
            .flex_1()
            .min_w_0()
            .gap(space::SM)
            .child(title("Docs"))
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

    fn doc_row(&self, repo: &str, d: &Doc, expandable: bool, cx: &mut Context<Self>) -> ListRow {
        let open = self.open.contains(&d.path);
        // A doc with no sections to list opens on a click.
        let leaf = d.kind == Kind::Decision || d.sections.is_empty();
        let mut row = list_row(
            SharedString::from(format!("docs.doc.{}", d.path)),
            doc_title(d).to_owned(),
        )
        .picked(open);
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
            if leaf {
                kernel::nav::open(cx, at(&repo, &path, None));
            } else {
                this.update(cx, |v, cx| {
                    if !v.open.remove(&path) {
                        v.open.insert(path.clone());
                    }
                    cx.notify();
                })
                .ok();
            }
        })
    }

    fn doc_detail(&self, repo: &str, d: &Doc, cx: &App) -> AnyElement {
        let c = colors(cx);
        let link = |id: String, label: String, dim: bool, indent: bool, loc: Location| {
            let text = if dim {
                code(label.clone()).dim()
            } else {
                code(label.clone())
            };
            div()
                .id(SharedString::from(id))
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .cursor_pointer()
                .min_w_0()
                .rounded(radius::ROW)
                .pl(if indent { space::XL } else { space::SM })
                .pr(space::SM)
                .py(space::XS)
                .hover(move |s| s.bg(c.hov))
                .on_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()))
                .child(text)
        };
        let sections = d.sections.iter().map(|s| {
            let place = format!("{}:{}", d.path, s.line);
            let cites = s.cites.iter().map(|(p, l)| {
                let cite = format!("{p}:{l}");
                let id = format!("docs.cite.{}:{}.{cite}", d.path, s.line);
                link(id, cite, true, true, at(repo, p, Some(*l)))
            });
            column()
                .gap_0()
                .child(link(
                    format!("docs.section.{place}"),
                    format!("{place} {}", s.heading),
                    false,
                    false,
                    at(repo, &d.path, Some(s.line as u32)),
                ))
                .children(cites)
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
        query: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(repo) = self.repo.clone() else {
            let mut state = empty("Select a repository.");
            if Workspace::get(cx).repos().is_empty() {
                state =
                    state
                        .button(button("docs.repos", "Open Repositories").on_click(
                            |_, window, cx| pages::open(pages::REPOSITORIES, window, cx),
                        ));
            }
            return column().gap(space::LG).child(empty_block(
                "docs.message",
                "Select a repository.",
                state,
            ));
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
                let state = empty("Loading docs…");
                items.push(empty_block("docs.message", "Loading docs…", state));
            }
            return column().gap(space::LG).children(items);
        };
        if !docs.index {
            items.push(self.no_index(&repo, docs.all.is_empty(), cx));
        }
        if docs.all.is_empty() {
            if docs.index {
                let state = empty("No docs yet.");
                items.push(empty_block("docs.empty", "No docs yet.", state));
            }
            return column().gap(space::LG).children(items);
        }
        items.extend(self.sections_view(&repo, docs, query, cx));
        column().gap(space::LG).children(items)
    }
}

impl Render for DocsApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (docs, error, loading) = match (&self.repo, &self.docs) {
            (Some(_), Some(i)) => {
                let r = i.read(cx);
                (r.value.clone(), r.error.clone(), r.loading())
            }
            _ => (None, None, false),
        };
        let has_docs = docs.as_ref().is_some_and(|d| !d.all.is_empty());
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let body = self.body(docs.as_ref(), error, loading, &query, cx);
        let head = self.head(loading, cx);
        let middle = |inner: Div| {
            let inner = inner.w_full().max_w(width::page());
            row().w_full().justify_center().px(space::XL).child(inner)
        };
        column()
            .id("docs.app")
            .test_support()
            .role(Role::Main)
            .aria_label("Docs")
            .size_full()
            .min_h_0()
            .gap_0()
            .child(middle(head).flex_none().pt(space::XL).pb(space::LG))
            .when(has_docs, |d| {
                let find = search("docs.search", &self.filter, "Filter docs", cx);
                d.child(middle(div().w_full().child(find)).flex_none().pb(space::MD))
            })
            .child(scroll("docs.list", middle(body).pb(space::XL)))
    }
}
