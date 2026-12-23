//! The page of repositories: a quiet list by folder with what waits in each.

mod add;
mod menus;
mod rows;

use std::collections::BTreeSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::repo::Repo;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row, tiny};
use kit::controls::{
    FieldEvent, FieldState, button, dot, icon_button, menu, menu_button, search, tip,
};
use kit::patterns::{ListRow, Section, empty, list_row, page, section};
use kit::tokens::{space, width};

use super::State;
use super::status::{CheckoutStatus, listing_note};
use super::sync::{Kind as Sync, sync_repos_in};
use crate::pages::{self, PageSpec, Place};
use add::Add;
use rows::{Group, Kind, Row, ahead_behind, groups, trouble};

const FOLDED: &str = "repositories.folded";

pub(super) fn register(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::REPOSITORIES.into(),
            title: "Repositories".into(),
            icon: Icon::Repo,
            place: Place::Menu(20),
            badge: None,
            view: |_, w, cx| -> AnyView { cx.new(|cx| Repositories::new(w, cx)).into() },
            whole: false,
        },
    );
}

/// Opens the page with the window that adds repositories over it.
pub(crate) fn open_add(window: &mut Window, cx: &mut App) {
    pages::open(pages::REPOSITORIES, window, cx);
    let view = pages::view(window, cx).and_then(|v| v.downcast::<Repositories>().ok());
    if let Some(view) = view {
        view.update(cx, |this, cx| this.open_add(window, cx));
    }
}

/// The menu of the repository at `path`.
pub(super) fn menu_of(path: &str, cx: &mut App) -> kit::controls::Menu {
    let w = Workspace::get(cx);
    let repo = w.repos().iter().find(|r| r.path == path);
    match repo.map(Row::of) {
        Some(row) => menus::repository(&row, cx),
        None => menu(),
    }
}

struct Repositories {
    folded: BTreeSet<String>,
    find: Entity<FieldState>,
    add: Option<Entity<Add>>,
    _subs: [Subscription; 4],
}

impl Repositories {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| {
            let state = FieldState::new(window, cx).placeholder("Find a repository");
            state.clean_on_escape()
        });
        let scope = Workspace::get(cx).scope().id().clone();
        let state = State::global(cx);
        Self {
            folded: ui_state::get(&folded_key(&scope), cx)
                .unwrap_or_else(|| BTreeSet::from(["removed".to_owned()])),
            add: None,
            _subs: [
                Workspace::observe(cx, |_: &mut Self, cx| cx.notify()),
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&state, |_, _, cx| cx.notify()),
                cx.subscribe(&find, |_, _, _: &FieldEvent, cx| cx.notify()),
            ],
            find,
        }
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        self.add = Some(cx.new(|cx| Add::new(this, window, cx)));
        cx.notify();
    }

    fn close_add(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        cx.notify();
    }

    fn fold(&mut self, key: String, folded: bool, cx: &mut Context<Self>) {
        if folded {
            self.folded.insert(key);
        } else {
            self.folded.remove(&key);
        }
        let scope = Workspace::get(cx).scope().id().clone();
        ui_state::set(&folded_key(&scope), &self.folded, cx);
        cx.notify();
    }

    fn group(&self, group: &Group, first: usize, open: bool, cx: &mut Context<Self>) -> Section {
        let folded = !open && self.folded.contains(&group.key);
        let this = cx.weak_entity();
        let key = group.key.clone();
        let rows = group
            .rows
            .iter()
            .zip(first..)
            .map(|(row, id)| match group.kind {
                Kind::Removed => removed(id, row),
                _ => repository(id, row, cx),
            });
        let rows: Vec<_> = rows.collect();
        let section = section(SharedString::from(group.key.clone()), group.name.clone())
            .rows(rows)
            .folded(folded)
            .on_fold(move |folded, _, cx| {
                let fold = |s: &mut Self, cx: &mut Context<Self>| s.fold(key.clone(), folded, cx);
                _ = this.update(cx, fold);
            })
            .when(folded, |s| s.count(group.rows.len()));
        let Kind::Folder(path) = &group.kind else {
            return section;
        };
        let more = icon_button(
            SharedString::from(format!("folder:{path}")),
            Icon::More,
            "More",
        );
        let path = path.clone();
        section
            .icon(Icon::Folder)
            .action(menu_button(more, move |cx| menus::folder(&path, cx)))
    }
}

fn folded_key(scope: &ScopeId) -> String {
    scope.ui_key(FOLDED, &[])
}

/// The repositories with commits to pull.
fn behind(cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let behind = w.repos().iter().filter(|r| {
        let status = Repo::get(cx, &r.path).and_then(Repo::status);
        status.is_some_and(|s| s.behind > 0)
    });
    behind.map(|r| r.path.clone()).collect()
}

fn removed(ix: usize, row: &Row) -> ListRow {
    let path = row.path.clone();
    list_row(("repository", ix), row.name.clone())
        .tone(Tone::Dim)
        .tip(path.clone())
        .aside(crate::util::shorten_home(&path))
        .action(
            button(("put-back", ix), "Put back")
                .quiet()
                .on_click(move |_, _, cx| menus::put_back(path.clone(), cx)),
        )
}

fn repository(ix: usize, r: &Row, cx: &App) -> ListRow {
    let repo = Repo::get(cx, &r.path);
    let status = CheckoutStatus::read(&r.path, cx);
    let icon = match (r.read_only, r.worktree) {
        (true, _) => Icon::Book,
        (_, true) => Icon::Branch,
        _ => Icon::Repo,
    };
    let trouble = repo.and_then(trouble);
    let (open, of) = (r.path.clone(), r.clone());
    let fact = |id: &'static str, width, text: SharedString, words: SharedString| {
        div()
            .id((id, ix))
            .test_support()
            .aria_label(words.clone())
            .flex_none()
            .w(width)
            .when(!words.is_empty(), |d| d.tooltip(tip(words)))
            .child(tiny(text).dim())
    };
    let facts = status.value().map(|s| {
        let branch: SharedString = s.branch.clone().unwrap_or_default().into();
        let (arrows, commits) = ahead_behind(s);
        let changed = match s.changes.len() {
            0 => SharedString::default(),
            n => kit::fmt::count(n, "change", "changes").into(),
        };
        row()
            .flex_none()
            .gap(space::MD)
            .child(fact("branch", width::letters(22), branch.clone(), branch))
            .child(fact(
                "commits",
                width::letters(7),
                arrows.into(),
                commits.into(),
            ))
            .child(fact(
                "changes",
                width::letters(11),
                changed.clone(),
                changed,
            ))
    });
    let name = list_row(("repository", ix), r.name.clone())
        .folder(r.under.clone())
        .tip(r.path.clone())
        .leading(icon)
        .when_some(facts, |l, facts| l.facts(facts))
        .on_click(move |_, w, cx| super::repository::open(&open, w, cx))
        .menu(move |cx| menus::repository(&of, cx));
    match (trouble, status) {
        (Some((tone, text)), _) => name.under(text.clone()).trailing(dot(tone, text)),
        (None, CheckoutStatus::Loading) => name.aside("Reading…"),
        (None, CheckoutStatus::Offline(None)) => name.aside("Offline"),
        _ => name,
    }
}

impl Render for Repositories {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find = self.find.read(cx).value();
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let settings = Settings::in_scope(cx, scope.id());
        let workspace = settings.and_then(|s| {
            let mut all = s.workspaces.iter();
            all.find(|x| Some(x.id.as_str()) == w.id())
        });
        let groups = groups(w.repos(), workspace, &find);
        let many = w.repos().len() > 8;
        let running = State::global(cx).read(cx).sync.get(scope.id()).copied();
        let pulls = running.filter(|b| b.kind == Sync::Pull);
        let behind = behind(cx);
        let mut first = 0;
        let sections: Vec<_> = groups
            .iter()
            .map(|g| {
                let section = self.group(g, first, !find.is_empty(), cx);
                first += g.rows.len();
                section
            })
            .collect();
        let pull = (pulls.is_some() || !behind.is_empty()).then(|| {
            let label = match pulls {
                Some(b) => format!("Pulling {} of {}", b.done, b.total),
                None => "Pull all".into(),
            };
            button("pull-all", label)
                .icon(Icon::Pull)
                .busy(pulls.is_some())
                .disabled(running.is_some())
                .tip(kit::fmt::count(
                    behind.len(),
                    "repository has commits to pull",
                    "repositories have commits to pull",
                ))
                .on_click(move |_, _, cx| {
                    sync_repos_in(scope.clone(), Sync::Pull, behind.clone(), cx);
                })
        });
        let add = button("add", "Add")
            .main()
            .icon(Icon::Plus)
            .on_click(cx.listener(|this, _, w, cx| this.open_add(w, cx)));
        let nothing = if !find.is_empty() {
            Some("No repository has this in its name.")
        } else {
            let empty = "No repositories yet. Add a folder with them, or a link to one.";
            listing_note(cx).or(Some(empty))
        };
        let more = icon_button("repositories.more", Icon::More, "More");
        div()
            .id("repositories.page")
            .test_support()
            .size_full()
            .child(
                page("repositories", "Repositories")
                    .when_some(pull, |p, pull| p.action(pull))
                    .action(menu_button(more, menus::all))
                    .action(add)
                    .when(many, |p| {
                        p.child(search(
                            "repositories.find",
                            &self.find,
                            "Find a repository",
                            cx,
                        ))
                    })
                    .when(sections.is_empty(), |p| p.children(nothing.map(empty)))
                    .children(sections),
            )
            .children(self.add.clone())
    }
}
