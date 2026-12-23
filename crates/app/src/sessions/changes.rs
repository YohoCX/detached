//! The Changes tool: what a mission changed, file by file, with notes for its agent.

mod notes;
mod pane;
mod turn;

use std::collections::BTreeMap;

use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, scroll};
use kit::controls::{Menu, button, icon_button, item, menu, menu_button, segmented};
use kit::patterns::{ListRow, Section, banner, empty, section};
use kit::theme::colors;
use kit::tokens::{ICON_SMALL, space};

use super::changed::{Changed, ChangedFile};
use super::mission;
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoTab};
use crate::{chat, files};
use pane::Pane;

pub(super) const NAME: &str = "changes";

/// From this width the diff stands beside the list.
const BESIDE: Pixels = px(900.);
/// From this width of its own a diff has two sides.
const SPLIT: Pixels = px(800.);

pub(super) fn register(cx: &mut App) {
    let tool = ToolSpec {
        name: NAME,
        id: "tool.Changes",
        title: "Changes",
        icon: Icon::Changes,
        shelf: Shelf::Pinned(20),
        action: Some("panel.changes"),
        badge: Some(|cx| {
            let n = super::mission::facts::changed(cx);
            (n > 0).then_some(Badge::Count(n))
        }),
        view: |window, cx| cx.new(|cx| Changes::new(window, cx)).into(),
        shown: None,
        repo: Some(|view, cx| {
            let view = view.clone().downcast::<Changes>().ok()?;
            Some(view.read(cx).picked.as_ref()?.repo.clone())
        }),
    };
    panel::register_tool(cx, tool);
    let tab = RepoTab {
        name: NAME,
        title: "Changes",
        order: 20,
        view: |repo, _, cx| cx.new(|cx| Changes::of_repo(repo.to_owned(), cx)).into(),
    };
    repos::register_tab(cx, tab);
}

/// What another view asked for.
#[derive(Clone)]
enum Want {
    All,
    File(DiffDoc),
    Repo(String),
    /// All that the mission changed in a repository.
    Work(String),
}

#[derive(Default)]
struct Wanted(Option<Want>);

impl Global for Wanted {}

/// Shows every changed file of the mission in Changes.
pub(super) fn show_all(window: &mut Window, cx: &mut App) {
    cx.set_global(Wanted(Some(Want::All)));
    panel::open_tool(NAME, window, cx);
}

/// Shows a file's diff in Changes.
pub(super) fn show(doc: DiffDoc, window: &mut Window, cx: &mut App) {
    cx.set_global(Wanted(Some(Want::File(doc))));
    panel::open_tool(NAME, window, cx);
}

/// Shows what `repo` has not committed, or what it has over its main branch, in Changes.
pub(super) fn show_repo(repo: String, window: &mut Window, cx: &mut App) {
    cx.set_global(Wanted(Some(Want::Repo(repo))));
    panel::open_tool(NAME, window, cx);
}

/// Shows all that the mission changed in `repo`, in Changes.
pub(super) fn show_work(repo: String, window: &mut Window, cx: &mut App) {
    cx.set_global(Wanted(Some(Want::Work(repo))));
    panel::open_tool(NAME, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    Base,
    Commit,
    Turn,
}

const FROM: [From; 3] = [From::Base, From::Commit, From::Turn];

/// The lines a file had changed when it was seen, by its place.
type Seen = BTreeMap<String, Option<(usize, usize)>>;

struct RepoChanges {
    path: String,
    name: String,
    since_base: Changed,
    since_commit: Changed,
    main: Interest<Option<String>>,
}

struct Changes {
    from: From,
    /// Whose files these are.
    of: String,
    repos: Vec<RepoChanges>,
    /// The one repository shown.
    only: Option<String>,
    /// It is the only one there can be: the tab of its page.
    fixed: bool,
    picked: Option<DiffDoc>,
    pane: Entity<Pane>,
    width: Pixels,
    _subscriptions: Vec<Subscription>,
}

fn follow(this: &mut Changes, cx: &mut Context<Changes>) {
    this.follow(cx);
}

fn place(file: &ChangedFile) -> String {
    format!("{}\0{}", file.doc.repo, file.doc.path)
}

impl Changes {
    fn of_repo(repo: String, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(cx);
        (this.only, this.fixed, this.from) = (Some(repo), true, From::Commit);
        this.follow(cx);
        this
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(cx);
        let wanted = cx.observe_global_in::<Wanted>(window, |this, _, cx| this.take(cx));
        this._subscriptions.push(wanted);
        this.follow(cx);
        this.take(cx);
        this
    }

    fn empty(cx: &mut Context<Self>) -> Self {
        let pane = cx.new(Pane::new);
        Self {
            from: From::Base,
            of: String::new(),
            repos: Vec::new(),
            only: None,
            fixed: false,
            picked: None,
            _subscriptions: vec![
                Workspace::observe(cx, follow),
                chat::observe_open(cx),
                cx.observe(&pane, |_, _, cx| cx.notify()),
            ],
            pane,
            width: px(0.),
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let of = w.scope().id().ui_key("changes", &[w.session_id()]);
        if self.of != of {
            self.of = of;
            self.repos.clear();
            self.only = self.only.take().filter(|_| self.fixed);
            self.pick(None, cx);
        }
        let listed: Vec<_> = (Workspace::get(cx).session_checkouts())
            .filter(|r| !self.fixed || self.only.as_ref() == Some(&r.path))
            .map(|r| (r.path.clone(), r.name.clone()))
            .collect();
        let mut old = std::mem::take(&mut self.repos);
        for (path, name) in listed {
            let mut repo = match old.iter().position(|r| r.path == path) {
                Some(at) => old.swap_remove(at),
                None => {
                    Repo::update(cx, &path, |repo, cx| repo.load_branch_names(cx));
                    let scope = Workspace::get(cx).scope().clone();
                    let main = kernel::forge::default_branch(cx, scope, &path);
                    RepoChanges {
                        path,
                        name,
                        since_base: Changed::default(),
                        since_commit: Changed::default(),
                        main: Interest::observe_view(main, true, |_, cx| cx.notify(), cx),
                    }
                }
            };
            match self.from {
                From::Base => repo.since_base.follow(&repo.path, true, follow, cx),
                From::Commit => repo.since_commit.follow(&repo.path, false, follow, cx),
                From::Turn => {}
            }
            self.repos.push(repo);
        }
        cx.notify();
    }

    /// Takes what another view asked for.
    fn take(&mut self, cx: &mut Context<Self>) {
        let Some(want) = cx.try_global::<Wanted>().and_then(|w| w.0.clone()) else {
            return;
        };
        cx.global_mut::<Wanted>().0 = None;
        let doc = match want {
            Want::All => {
                self.from = From::Base;
                self.only = None;
                self.follow(cx);
                return self.pick(None, cx);
            }
            Want::File(doc) => doc,
            Want::Repo(repo) => {
                let status = Repo::get(cx, &repo).and_then(Repo::status);
                let from = match status.is_some_and(|s| s.changes.is_empty()) {
                    true => From::Base,
                    false => From::Commit,
                };
                return self.show_only(repo, from, cx);
            }
            Want::Work(repo) => return self.show_only(repo, From::Base, cx),
        };
        let from = match (&doc.left, &doc.right) {
            (files::Side::Head, _) => From::Commit,
            (_, files::Side::Worktree) => From::Base,
            _ => From::Turn,
        };
        self.from = from;
        self.only = None;
        self.follow(cx);
        self.pick(Some(doc), cx);
    }

    fn show_only(&mut self, repo: String, from: From, cx: &mut Context<Self>) {
        self.from = from;
        self.follow(cx);
        self.only = Some(repo);
        self.pick(None, cx);
    }

    fn files(&self, repo: &RepoChanges, cx: &App) -> Option<Vec<ChangedFile>> {
        match self.from {
            From::Base => repo.since_base.files(&repo.path, cx),
            From::Commit => repo.since_commit.files(&repo.path, cx),
            From::Turn => Some(turn::files(&repo.path, cx)),
        }
    }

    fn shows(&self, repo: &RepoChanges) -> bool {
        self.only.as_ref().is_none_or(|only| *only == repo.path)
    }

    fn all(&self, cx: &App) -> Vec<ChangedFile> {
        let shown = self.repos.iter().filter(|repo| self.shows(repo));
        let files = shown.filter_map(|repo| self.files(repo, cx));
        files.flatten().collect()
    }

    fn pick(&mut self, doc: Option<DiffDoc>, cx: &mut Context<Self>) {
        self.picked = doc.clone();
        if let Some(file) = self.all(cx).iter().find(|f| Some(&f.doc) == doc.as_ref()) {
            files::select_change(&file.doc.repo, file.change.clone(), cx);
            self.see(file, true, cx);
        }
        self.pane.update(cx, |pane, cx| pane.show(doc, cx));
        cx.notify();
    }

    fn seen(&self, cx: &App) -> Seen {
        ui_state::get(&self.of, cx).unwrap_or_default()
    }

    fn see(&self, file: &ChangedFile, seen: bool, cx: &mut App) {
        let mut all = self.seen(cx);
        match seen {
            true => all.insert(place(file), file.lines),
            false => all.remove(&place(file)),
        };
        ui_state::set(&self.of, all, cx);
    }

    /// Goes `by` files up or down the list.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let all = self.all(cx);
        let at = all
            .iter()
            .position(|f| Some(&f.doc) == self.picked.as_ref());
        let to = at.map_or(0, |at| at.saturating_add_signed(by));
        if let Some(file) = all.get(to) {
            self.pick(Some(file.doc.clone()), cx);
        }
    }

    fn file(&self, id: String, file: &ChangedFile, seen: &Seen, cx: &Context<Self>) -> ListRow {
        let is_seen = seen.get(&place(file)).is_some_and(|at| *at == file.lines);
        let picked = self.picked.as_ref() == Some(&file.doc);
        let (one, doc, of) = (file.clone(), file.doc.clone(), file.doc.clone());
        let mark = match is_seen {
            true => ("Mark as not seen", Icon::EyeOff),
            false => ("Mark as seen", Icon::Check),
        };
        let mark =
            icon_button("seen", mark.1, mark.0).on_click(cx.listener(move |this, _, _, cx| {
                this.see(&one, !is_seen, cx);
                cx.notify();
            }));
        let check = div().size(ICON_SMALL).text_color(Tone::Faint.color(cx));
        let check = check.children(is_seen.then(|| Icon::Check.size(ICON_SMALL)));
        mission::files::row(id, file)
            .leading(check)
            .picked(picked)
            .action(mark)
            .menu(move |cx| acts(&of, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(doc.clone()), cx)))
    }

    fn repo(&self, at: usize, seen: &Seen, cx: &Context<Self>) -> Option<Section> {
        let repo = Some(&self.repos[at]).filter(|repo| self.shows(repo))?;
        let files = self.files(repo, cx).filter(|files| !files.is_empty())?;
        let rows = files.iter().enumerate();
        let rows = rows.map(|(i, f)| self.file(format!("changes.file.{at}.{i}"), f, seen, cx));
        Some(
            section(("changes.repo", at), repo.name.clone())
                .icon(Icon::Repo)
                .count(files.len())
                .rows(rows),
        )
    }

    fn trouble(&self, cx: &App) -> Option<AnyElement> {
        let faults = self.repos.iter().filter_map(|repo| {
            let status = Repo::get(cx, &repo.path)?.status.as_ref();
            let status = status.and_then(|s| s.as_ref().err()).map(String::as_str);
            let since = (self.from == From::Base)
                .then(|| repo.since_base.error(cx))
                .flatten();
            Some(format!("{}: {}", repo.name, since.or(status)?))
        });
        let faults: Vec<_> = faults.collect();
        let repos: Vec<_> = self.repos.iter().map(|repo| repo.path.clone()).collect();
        let again = button("changes.again", "Try again").on_click(move |_, _, cx| {
            let scope = Workspace::get(cx).scope().id().clone();
            for repo in &repos {
                invalidate::status_in(cx, &scope, repo).detach();
            }
        });
        (!faults.is_empty()).then(|| {
            banner("changes.trouble", faults.join("\n"))
                .tone(Tone::Bad)
                .button(again)
                .into_any_element()
        })
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let main = |r: &'_ RepoChanges| r.main.loaded(cx)?.value.clone().flatten();
        let against = self
            .repos
            .iter()
            .find_map(|r| match r.since_base.against(cx)? {
                // Where the remote's main branch was when the work began.
                "HEAD" => main(r),
                name => Some(name.to_owned()),
            });
        let against = format!("Against {}", against.as_deref().unwrap_or("main"));
        let names = [
            SharedString::from(against),
            "Uncommitted".into(),
            "Last turn".into(),
        ];
        let view = cx.entity();
        let at = FROM.iter().position(|f| *f == self.from).unwrap_or(0);
        let pick = segmented("changes.from", "What to compare with", names)
            .picked(at)
            .on_pick(move |n, _, cx| {
                view.update(cx, |this, cx| {
                    this.from = FROM[n];
                    this.follow(cx);
                    this.pick(None, cx);
                });
            });
        let repos: Vec<_> = self
            .repos
            .iter()
            .map(|r| (r.path.clone(), r.name.clone()))
            .collect();
        let more = icon_button("changes.base", Icon::More, "Compare with another branch");
        row()
            .flex_none()
            .pb(space::SM)
            .justify_between()
            .child(pick)
            .child(menu_button(more, move |cx| branches(&repos, cx)))
    }
}

/// What can be done with a changed file.
fn acts(doc: &DiffDoc, cx: &App) -> Menu {
    let at = Location {
        repo: doc.repo.clone(),
        rev: None,
        path: doc.path.clone(),
        line: None,
        doc: None,
    };
    let edit = item("edit", "Edit")
        .on_click(move |window, cx| panel::open_doc(Doc::File(at.clone()), window, cx));
    let all = menu()
        .item(edit)
        .item(files::history_item(&doc.repo, &doc.path))
        .line();
    let full = crate::util::checkout_path(&doc.repo, &doc.path);
    files::path_items(all, Some(&doc.path), &full, cx)
}

/// Every branch the work can be compared with, by repository.
fn branches(repos: &[(String, String)], cx: &App) -> Menu {
    repos.iter().fold(menu(), |all, (path, name)| {
        let Some(repo) = Repo::get(cx, path) else {
            return all;
        };
        let chosen = repo.compare.clone().unwrap_or_default();
        let names = repo.branch_names.iter().flatten().take(40);
        let own = std::iter::once((String::new(), "Where the work began".to_owned()));
        let names = own.chain(names.map(|n| (n.clone(), n.clone())));
        let inside = names.fold(menu(), |inside, (branch, label)| {
            let (path, picked) = (path.clone(), branch == chosen);
            let id = SharedString::from(label.clone());
            inside.item(item(id, label).checked(picked).on_click(move |_, cx| {
                Repo::update(cx, &path, |repo, cx| {
                    repo.compare = Some(branch.clone());
                    cx.notify();
                });
            }))
        });
        all.item(item(SharedString::from(path.clone()), name.clone()).inside(inside))
    })
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let seen = self.seen(cx);
        let repos: Vec<_> = (0..self.repos.len())
            .filter_map(|at| self.repo(at, &seen, cx))
            .collect();
        let known = self.repos.iter().all(|r| self.files(r, cx).is_some());
        let words = match (known, self.from) {
            (false, _) => "Reading the changes…",
            (_, From::Base) => "Nothing has changed yet.",
            (_, From::Commit) => "Everything is committed.",
            (_, From::Turn) => "The last turn changed nothing.",
        };
        let others = (self.only.is_some() && self.repos.len() > 1).then(|| {
            button("changes.all", "Show the other repositories")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.only = None;
                    cx.notify();
                }))
        });
        let others = others.map(|all| row().flex_none().child(all));
        let trouble = self.trouble(cx);
        let bare = repos.is_empty() && trouble.is_none();
        let beside = self.width >= BESIDE;
        let own = if beside {
            self.width - list_width()
        } else {
            self.width
        };
        self.pane
            .update(cx, |pane, cx| pane.split(own >= SPLIT, cx));
        let list = scroll(
            "changes.files",
            column().gap_0().pb(space::MD).children(repos),
        );
        let list = div()
            .flex()
            .min_h_0()
            .min_w_0()
            .map(|d| match (&self.picked, beside) {
                (None, _) => d.flex_1(),
                (_, true) => d.flex_none().w(list_width()).h_full(),
                (_, false) => d.flex_none().max_h(gpui_kit::relative(0.4)),
            })
            .child(list);
        let line = colors(cx).line;
        let diff = self.picked.is_some().then(|| {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .border_color(line)
                .map(|d| {
                    if beside {
                        d.border_l_1()
                    } else {
                        d.border_t_1()
                    }
                })
                .child(self.pane.clone())
        });
        let view = cx.entity();
        column()
            .id("changes")
            .test_support()
            .key_context("Changes")
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .on_prepaint(move |bounds, _, cx| {
                let (view, width) = (view.clone(), bounds.size.width);
                if view.read(cx).width != width {
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| {
                            this.width = width;
                            cx.notify();
                        })
                    });
                }
            })
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                if !crate::keymap::navigating(window) || e.keystroke.modifiers.modified() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "j" => this.step(1, cx),
                    "k" => this.step(-1, cx),
                    "escape" => this.pick(None, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(self.head(cx))
            .children(others)
            .children(trouble)
            .when(bare, |d| d.child(empty(words)))
            .when(!bare, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .when(!beside, |d| d.flex_col())
                        .child(list)
                        .children(diff),
                )
            })
            .children(notes::foot(cx))
    }
}

/// The list's width beside the diff.
fn list_width() -> Pixels {
    kit::tokens::window::panel()
}
