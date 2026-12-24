//! The Changes tool: what a mission changed, file by file, with notes for its agent.

mod notes;
mod pane;
mod turn;

use std::collections::{BTreeMap, HashSet};

use gpui_kit::base::{
    ElementExt, TestSupportExt,
    actions::{SelectDown, SelectUp},
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString, Styled, Subscription,
    Window, div, prelude::FluentBuilder, px,
};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, scroll};
use kit::controls::{Menu, button, icon_button, item, menu, menu_button, segmented, select};
use kit::frame::split;
use kit::patterns::{ListRow, Section, banner, empty, section, tab, tabs};
use kit::tokens::{ICON_SMALL, files as file_size, space};

use super::changed::{Changed, ChangedFile};
use super::mission;
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoTab};
use crate::{chat, files};
use pane::Pane;

pub(super) const NAME: &str = "changes";

const LIST_HIDDEN: &str = "changes.list.hidden";
const LIST_WIDTH: &str = "size.changes.tree";
/// From this width of its own a diff has two sides.
const SPLIT: Pixels = px(800.);
/// Letters of the first choice, with a branch in it, that three words side by side have room for.
const SEGMENT_MOST: usize = 22;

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
    panel::register_wide_tool(cx, NAME, |view, cx| {
        view.clone()
            .downcast::<Changes>()
            .is_ok_and(|v| v.read(cx).picked.is_some())
    });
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
pub(crate) fn show_all(window: &mut Window, cx: &mut App) {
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
    opened: Vec<DiffDoc>,
    /// The one of them that the next file takes the place of; a double click keeps it.
    passing: Option<DiffDoc>,
    over: bool,
    folded: HashSet<String>,
    list: FocusHandle,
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
            opened: Vec::new(),
            passing: None,
            over: false,
            folded: HashSet::new(),
            list: cx.focus_handle(),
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
        let was_open = self.picked.is_some();
        match &doc {
            Some(doc) => {
                if !self.opened.contains(doc) {
                    let passing = self.passing.replace(doc.clone());
                    match self
                        .opened
                        .iter_mut()
                        .find(|d| Some(&**d) == passing.as_ref())
                    {
                        Some(tab) => *tab = doc.clone(),
                        None => self.opened.push(doc.clone()),
                    }
                }
                self.over = false;
            }
            None => {
                self.opened.clear();
                self.over = false;
            }
        }
        self.picked = doc.clone();
        if let Some(file) = self.all(cx).iter().find(|f| Some(&f.doc) == doc.as_ref()) {
            files::select_change(&file.doc.repo, file.change.clone(), cx);
            self.see(file, true, cx);
        }
        self.pane.update(cx, |pane, cx| pane.show(doc, cx));
        if was_open != self.picked.is_some() {
            self.width = px(0.);
            cx.refresh_windows();
        }
        cx.notify();
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.opened.len() {
            return;
        }
        let closed = self.opened.remove(ix);
        if self.picked.as_ref() == Some(&closed) {
            let next = self
                .opened
                .get(ix)
                .or_else(|| ix.checked_sub(1).and_then(|i| self.opened.get(i)))
                .cloned();
            self.pick(next, cx);
        } else {
            cx.notify();
        }
    }

    fn narrow(&self) -> bool {
        self.width > px(0.) && self.width < file_size::tree(0.) + file_size::code_least()
    }

    fn strip(&self, list_shown: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let narrow = self.narrow();
        let words = if list_shown {
            "Hide the list"
        } else {
            "Show the list"
        };
        let toggle = icon_button("changes.tree", Icon::Tree, words)
            .toggles(list_shown)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !list_shown {
                    ui_state::set(LIST_HIDDEN, false, cx);
                    this.over = true;
                } else {
                    this.over = false;
                    if !narrow {
                        ui_state::set(LIST_HIDDEN, true, cx);
                    }
                }
                cx.notify();
            }));
        let at = self
            .picked
            .as_ref()
            .and_then(|doc| self.opened.iter().position(|d| d == doc))
            .unwrap_or(usize::MAX);
        let faces = self.opened.iter().enumerate().map(|(ix, doc)| {
            let name = doc.path.rsplit('/').next().unwrap_or(&doc.path).to_owned();
            tab(("changes.tab", ix), name)
                .tip(doc.path.clone())
                .passing(self.passing.as_ref() == Some(doc))
        });
        let (view_pick, view_close, view_keep) = (cx.entity(), cx.entity(), cx.entity());
        let strip = tabs("changes.tabs", faces)
            .picked(at)
            .on_pick(move |ix, _, cx| {
                view_pick.update(cx, |this, cx| {
                    if let Some(doc) = this.opened.get(ix).cloned() {
                        this.pick(Some(doc), cx);
                    }
                });
            })
            .on_again(move |ix, _, cx| {
                view_keep.update(cx, |this, cx| {
                    if this.passing.as_ref() == this.opened.get(ix) {
                        this.passing = None;
                        cx.notify();
                    }
                });
            })
            .on_close(move |ix, _, cx| {
                view_close.update(cx, |this, cx| this.close_tab(ix, cx));
            });
        row()
            .flex_none()
            .w_full()
            .min_w_0()
            .pb(space::XS)
            .gap(space::XS)
            .child(toggle)
            .child(div().flex_1().min_w_0().child(strip))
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

    /// With a file open the arrows go through the files, not only through their rows.
    fn walk(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list, cx);
        self.step(by, cx);
        cx.stop_propagation();
    }

    fn file(
        &self,
        id: String,
        file: &ChangedFile,
        seen: &Seen,
        beside: bool,
        cx: &Context<Self>,
    ) -> ListRow {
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
        // The diff beside it shows the lines; the name needs their room.
        let row = match beside {
            true => files::changed_row(SharedString::from(id), &file.doc.path, &file.change),
            false => mission::files::row(id, file),
        };
        row.leading(check)
            .picked(picked)
            .action(mark)
            .menu(move |cx| acts(&of, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(doc.clone()), cx)))
    }

    fn repo(&self, at: usize, seen: &Seen, beside: bool, cx: &Context<Self>) -> Option<Section> {
        let repo = Some(&self.repos[at]).filter(|repo| self.shows(repo))?;
        let files = self.files(repo, cx).filter(|files| !files.is_empty())?;
        let rows = files.iter().enumerate();
        let rows =
            rows.map(|(i, f)| self.file(format!("changes.file.{at}.{i}"), f, seen, beside, cx));
        let all = section(("changes.repo", at), repo.name.clone())
            .icon(Icon::Repo)
            .count(files.len())
            .rows(rows);
        if self.repos.len() < 2 {
            return Some(all);
        }
        let path = repo.path.clone();
        let fold = cx.listener(move |this, fold: &bool, _, cx| {
            match fold {
                true => this.folded.insert(path.clone()),
                false => this.folded.remove(&path),
            };
            cx.notify();
        });
        let folded = self.folded.contains(&repo.path);
        Some(
            all.folded(folded)
                .on_fold(move |to, window, cx| fold(&to, window, cx)),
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

    /// One menu instead of three words where the list stands `beside` a diff.
    fn head(&self, beside: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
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
        let on_pick = move |n: usize, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.from = FROM[n];
                this.follow(cx);
                this.pick(None, cx);
            });
        };
        let (id, label) = ("changes.from", "What to compare with");
        let pick = if beside || names[0].chars().count() > SEGMENT_MOST {
            let one = select(id, label, names).picked(at).on_pick(on_pick);
            div().flex().min_w_0().child(one)
        } else {
            let all = segmented(id, label, names).picked(at).on_pick(on_pick);
            div().flex_none().child(all)
        };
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

    fn body(
        &self,
        list_pane: impl IntoElement,
        has_diff: bool,
        narrow: bool,
        list_shown: bool,
        list_w: Pixels,
    ) -> AnyElement {
        if has_diff && !list_shown {
            return div()
                .size_full()
                .min_h_0()
                .min_w_0()
                .child(self.pane.clone())
                .into_any_element();
        }
        let diff_pane = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .pl(space::SM)
            .child(self.pane.clone());
        let avail =
            (self.width - space::WORDS * 2. + space::XS).max(list_w + file_size::code_least());
        let diff_w = (avail - list_w).max(file_size::code_least());
        let list_col = div()
            .size_full()
            .min_h_0()
            .when(has_diff && !narrow, |d| d.pr(space::SM))
            .child(list_pane);
        split(
            "changes.split",
            diff_w,
            list_col,
            diff_pane,
            move |to, _, cx| {
                let list = (avail - to).max(file_size::tree(0.));
                ui_state::set(LIST_WIDTH, file_size::tree_at(list), cx);
                cx.refresh_windows();
            },
        )
        .closed(!has_diff || narrow)
        .least(file_size::tree(0.), file_size::code_least())
        .into_any_element()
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
        let has_diff = self.picked.is_some();
        let narrow = self.narrow();
        let hidden = ui_state::get(LIST_HIDDEN, cx).unwrap_or(false);
        let list_shown = if narrow { self.over } else { !hidden };
        let beside = has_diff && !narrow && list_shown;
        let seen = self.seen(cx);
        let repos: Vec<_> = (0..self.repos.len())
            .filter_map(|at| self.repo(at, &seen, beside, cx))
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
        let list = scroll(
            "changes.files",
            column().gap_0().pb(space::MD).children(repos),
        );
        let list_pane = column()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap_0()
            .child(self.head(beside, cx))
            .children(others)
            .children(trouble)
            .when(bare, |d| d.child(empty(words)))
            .when(!bare, |d| {
                let list = div()
                    .track_focus(&self.list)
                    .when(has_diff, |d| {
                        d.capture_action(cx.listener(|this, _: &SelectDown, window, cx| {
                            this.walk(1, window, cx);
                        }))
                        .capture_action(
                            cx.listener(|this, _: &SelectUp, window, cx| this.walk(-1, window, cx)),
                        )
                    })
                    .child(list);
                d.child(list.flex_1().min_h_0())
            });
        let list_w = file_size::tree(ui_state::get(LIST_WIDTH, cx).unwrap_or(file_size::TREE));
        let own = if beside {
            self.width - list_w
        } else {
            self.width
        };
        self.pane
            .update(cx, |pane, cx| pane.split(own >= SPLIT, cx));
        let strip = has_diff.then(|| self.strip(list_shown, cx));
        let body = self.body(list_pane, has_diff, narrow, list_shown, list_w);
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
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !crate::keymap::navigating(window) || e.keystroke.modifiers.modified() {
                    return;
                }
                let listed = this.list.is_focused(window);
                match e.keystroke.key.as_str() {
                    "down" if listed => this.step(1, cx),
                    "up" if listed => this.step(-1, cx),
                    "j" => this.step(1, cx),
                    "k" => this.step(-1, cx),
                    "escape" => this.pick(None, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div().flex_none().children(strip))
            .child(div().flex_1().min_h_0().min_w_0().child(body))
            .children(notes::foot(cx))
    }
}
