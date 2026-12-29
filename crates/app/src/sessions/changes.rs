//! The Changes tool: what a mission changed, file by file, with notes for its agent.

mod compare;
mod notes;
mod opened;
mod pane;
mod turn;

use std::collections::{BTreeSet, HashMap, HashSet};

use gpui_kit::base::{
    ElementExt, TestSupportExt,
    actions::{SelectDown, SelectUp},
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Render, SharedString, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::calls::FileStamp;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::invalidate;
use kernel::own::{Own, set_own};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::{self, Workspace};
use kit::Tone;
use kit::basis::{Icon, column, filter_keys, row, scroll};
use kit::controls::{
    FieldEvent, FieldState, Menu, button, icon_button, item, menu, search, segmented, select,
};
use kit::frame::split;
use kit::patterns::{ListRow, Section, banner, empty, section, tab, tabs};
use kit::tokens::{ICON_SMALL, files as file_size, space};

use super::changed::{Changed, ChangedFile};
use super::mission;
use crate::keymap::act_item;
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoTab};
use crate::sizes;
use crate::util::{MANY, fuzzy};
use crate::{chat, files};
use pane::Pane;

pub(super) const NAME: &str = "changes";

pub(super) const LIST_HIDDEN: &str = "changes.list.hidden";
const LIST_WIDTH: &str = "size.changes.tree";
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
        keys: None,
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
        view: |repo, window, cx| {
            cx.new(|cx| Changes::of_repo(repo.to_owned(), window, cx))
                .into()
        },
    };
    repos::register_tab(cx, tab);
}

/// What another view asked for.
enum Want {
    All,
    File(DiffDoc),
    Repo(String),
    /// All that the mission changed in a repository.
    Work(String),
}

/// Shows every changed file of the mission in Changes.
pub(crate) fn show_all(window: &mut Window, cx: &mut App) {
    set_own(Want::All, cx);
    panel::open_tool(NAME, window, cx);
}

/// Shows a file's diff in Changes.
pub(super) fn show(doc: DiffDoc, window: &mut Window, cx: &mut App) {
    set_own(Want::File(doc), cx);
    panel::open_tool(NAME, window, cx);
}

/// Shows what `repo` has not committed, or what it has over its main branch, in Changes.
pub(super) fn show_repo(repo: String, window: &mut Window, cx: &mut App) {
    set_own(Want::Repo(repo), cx);
    panel::open_tool(NAME, window, cx);
}

/// Shows all that the mission changed in `repo`, in Changes.
pub(super) fn show_work(repo: String, window: &mut Window, cx: &mut App) {
    set_own(Want::Work(repo), cx);
    panel::open_tool(NAME, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum From {
    Base,
    Commit,
    Turn,
}

const FROM: [From; 3] = [From::Base, From::Commit, From::Turn];

type Stamps = Interest<HashMap<String, Option<FileStamp>>>;

pub(super) struct RepoChanges {
    pub(super) path: String,
    name: String,
    since_base: Changed,
    since_commit: Changed,
    main: Interest<Option<String>>,
    pub(super) stamps: Option<(Vec<String>, Stamps)>,
}

struct Changes {
    from: From,
    /// Whose files these are.
    of: String,
    /// The mission in whose panel it stands: every open one has such a view.
    at: String,
    /// The tabs of the other missions.
    kept: HashMap<String, opened::Tabs>,
    repos: Vec<RepoChanges>,
    /// The one repository shown.
    only: Option<String>,
    /// It is the only one there can be: the tab of its page.
    fixed: bool,
    picked: Option<DiffDoc>,
    auto_see: Option<DiffDoc>,
    pending_seen: HashSet<(From, String)>,
    opened: Vec<DiffDoc>,
    /// The one of them that the next file takes the place of; a double click keeps it.
    passing: Option<DiffDoc>,
    over: bool,
    folded: HashSet<String>,
    /// Narrows the list.
    find: Entity<FieldState>,
    /// The list is of something else since the words were typed.
    anew: bool,
    list: FocusHandle,
    pane: Entity<Pane>,
    width: Pixels,
    _subscriptions: Vec<Subscription>,
}

fn follow(this: &mut Changes, cx: &mut Context<Changes>) {
    this.follow(cx);
}

fn mission_key(cx: &App) -> String {
    let w = Workspace::get(cx);
    w.scope().id().ui_key("changes", &[w.session_id()])
}

fn place(file: &ChangedFile) -> String {
    format!("{}\0{}", file.doc.repo, file.doc.path)
}

impl Changes {
    fn of_repo(repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(window, cx);
        // An empty name is the ask to compare with the main branch, once.
        let asked = Repo::update(cx, &repo, |r, _| r.compare.take_if(|name| name.is_empty()));
        this.from = asked.flatten().map_or(From::Commit, |_| From::Base);
        (this.only, this.fixed) = (Some(repo), true);
        this.follow(cx);
        this
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(window, cx);
        let wanted = cx.observe_global_in::<Own<Want>>(window, |this, _, cx| this.take(cx));
        this._subscriptions.push(wanted);
        this.follow(cx);
        this.take(cx);
        this
    }

    fn empty(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pane = cx.new(Pane::new);
        let find = cx.new(|cx| FieldState::new(window, cx).placeholder(files::FIND));
        Self {
            from: From::Base,
            of: String::new(),
            at: mission_key(cx),
            kept: HashMap::new(),
            repos: Vec::new(),
            only: None,
            fixed: false,
            picked: None,
            auto_see: None,
            pending_seen: HashSet::new(),
            opened: Vec::new(),
            passing: None,
            over: false,
            folded: HashSet::new(),
            list: cx.focus_handle(),
            _subscriptions: vec![
                Workspace::observe(cx, follow),
                chat::observe_open(cx),
                cx.observe(&pane, |_, _, cx| cx.notify()),
                cx.subscribe(&pane, |this, _, _: &files::Landed, cx| this.seen_landed(cx)),
                cx.subscribe(&find, |this, _, e: &FieldEvent, cx| match e {
                    FieldEvent::PressEnter { .. } => this.step(0, cx),
                    _ => cx.notify(),
                }),
            ],
            find,
            anew: false,
            pane,
            width: px(0.),
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let of = mission_key(cx);
        if self.of != of {
            let picked = self.change_tabs(of);
            self.anew = true;
            self.auto_see = None;
            self.pending_seen.clear();
            self.repos.clear();
            self.only = self.only.take().filter(|_| self.fixed);
            self.pick(picked, false, cx);
        }
        let mut old = std::mem::take(&mut self.repos);
        for (path, name) in self.listed(cx) {
            let mut repo = match old.iter().position(|r| r.path == path) {
                Some(at) => RepoChanges {
                    name,
                    ..old.swap_remove(at)
                },
                None => {
                    let scope = Workspace::get(cx).scope().clone();
                    let main = kernel::forge::default_branch(cx, scope, &path);
                    RepoChanges {
                        path,
                        name,
                        since_base: Changed::default(),
                        since_commit: Changed::default(),
                        main: Interest::view(main, cx),
                        stamps: None,
                    }
                }
            };
            match self.from {
                From::Base => repo.since_base.follow(&repo.path, true, true, follow, cx),
                From::Commit => repo
                    .since_commit
                    .follow(&repo.path, false, false, follow, cx),
                From::Turn => {}
            }
            if let Some(files) = match self.from {
                From::Base => repo.since_base.files(&repo.path, cx),
                From::Commit => repo.since_commit.files(&repo.path, cx),
                From::Turn => None,
            } {
                let paths: Vec<String> = files.into_iter().map(|f| f.doc.path).collect();
                if repo.stamps.as_ref().map(|(p, _)| p) != Some(&paths) {
                    repo.stamps = (!paths.is_empty()).then(|| {
                        let stamps = kernel::repo::file_stamps(cx, &repo.path, paths.clone());
                        (paths, Interest::observe_view(stamps, true, follow, cx))
                    });
                }
            }
            self.repos.push(repo);
        }
        self.adopt_seen(cx);
        cx.notify();
    }

    fn compare(&mut self, from: From, cx: &mut Context<Self>) {
        self.from = from;
        self.follow(cx);
        self.pick(None, false, cx);
    }

    fn show_only(&mut self, repo: String, from: From, cx: &mut Context<Self>) {
        self.compare(from, cx);
        self.only = Some(repo);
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

    fn shown(&self) -> impl Iterator<Item = &RepoChanges> {
        self.repos.iter().filter(|r| self.shows(r))
    }

    fn all(&self, cx: &App) -> Vec<ChangedFile> {
        self.shown()
            .filter_map(|repo| self.files(repo, cx))
            .flatten()
            .collect()
    }

    /// The files of `repo` that the list is narrowed to.
    fn found(&self, repo: &RepoChanges, cx: &App) -> Option<Vec<ChangedFile>> {
        let files = self.files(repo, cx)?;
        let typed = self.find.read(cx).value();
        let found = fuzzy::filter(&files, &typed, |f| &f.doc.path).into_iter();
        Some(found.map(|hit| hit.item.clone()).collect())
    }

    fn pick(&mut self, doc: Option<DiffDoc>, mark: bool, cx: &mut Context<Self>) {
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
            }
            None => self.opened.clear(),
        }
        self.over = false;
        self.picked = doc.clone();
        let file = self
            .all(cx)
            .into_iter()
            .find(|f| Some(&f.doc) == doc.as_ref());
        if let Some(file) = &file {
            files::select_change(&file.doc.repo, file.change.clone(), cx);
        }
        let already = mark && doc.is_some() && self.pane.read(cx).shown(cx) == doc.as_ref();
        self.auto_see = if mark && !already { doc.clone() } else { None };
        self.pane.update(cx, |pane, cx| pane.show(doc, cx));
        if already && let Some(file) = &file {
            self.see(file, true, cx);
        }
        if was_open != self.picked.is_some() {
            self.width = px(0.);
            cx.refresh_windows();
        }
        cx.notify();
    }

    pub(super) fn narrow(&self) -> bool {
        self.width > px(0.) && self.width < file_size::tree() + file_size::code_least()
    }

    fn strip(&self, list_shown: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let narrow = self.narrow();
        let words = match list_shown {
            true => "Hide the list",
            false => "Show the list",
        };
        let toggle = icon_button("changes.tree", Icon::Tree, words)
            .toggles(list_shown)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !list_shown {
                    workspace::keep(LIST_HIDDEN, false, cx);
                    this.over = true;
                } else {
                    this.over = false;
                    if !narrow {
                        workspace::keep(LIST_HIDDEN, true, cx);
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
                .file()
                .tip(doc.path.clone())
                .passing(self.passing.as_ref() == Some(doc))
        });
        let (view_pick, view_close, view_keep) = (cx.entity(), cx.entity(), cx.entity());
        let view_move = cx.entity();
        let strip = tabs("changes.tabs", faces)
            .picked(at)
            .on_pick(move |ix, _, cx| {
                view_pick.update(cx, |this, cx| {
                    if let Some(doc) = this.opened.get(ix).cloned() {
                        this.pick(Some(doc), true, cx);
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
            })
            .on_move(move |from, to, _, cx| {
                view_move.update(cx, |this, cx| this.move_tab(from, to, cx));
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
        seen: &opened::Seen,
        beside: bool,
        cx: &Context<Self>,
    ) -> ListRow {
        let is_seen = self.is_seen(file, seen, cx);
        let picked = self.picked.as_ref() == Some(&file.doc);
        let (one, doc, of) = (file.clone(), file.doc.clone(), file.doc.clone());
        let text = self.pane.read(cx).text(cx).filter(|_| picked);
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
            true => files::changed_row(SharedString::from(id), &file.change),
            false => mission::files::row(id, file),
        };
        row.leading(check)
            .picked(picked)
            .action(mark)
            .menu(move |cx| acts(&of, text.clone(), cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick(Some(doc.clone()), true, cx);
                this.focus_list(window, cx);
            }))
    }

    fn repo(
        &self,
        at: usize,
        seen: &opened::Seen,
        beside: bool,
        cx: &Context<Self>,
    ) -> Option<Section> {
        let repo = Some(&self.repos[at]).filter(|repo| self.shows(repo))?;
        let files = self.found(repo, cx).filter(|files| !files.is_empty())?;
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
        // What is looked for is not left in a folded group.
        let looks = self.find.read(cx).text().len() > 0;
        let folded = self.folded.contains(&repo.path) && !looks;
        Some(
            all.folded(folded)
                .on_fold(move |to, window, cx| fold(&to, window, cx)),
        )
    }

    fn trouble(&self, cx: &App) -> Option<AnyElement> {
        let shown: Vec<_> = self.shown().collect();
        let faults = shown.iter().filter_map(|repo| {
            let status = Repo::get(cx, &repo.path)?.status.as_ref();
            let status = status.and_then(|s| s.as_ref().err()).map(String::as_str);
            let since = (self.from == From::Base)
                .then(|| repo.since_base.error(cx))
                .flatten();
            Some(format!("{}: {}", repo.name, since.or(status)?))
        });
        let faults: Vec<_> = faults.collect();
        let repos: Vec<_> = shown.iter().map(|repo| repo.path.clone()).collect();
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
        let main = |r: &'_ RepoChanges| r.main.read(cx).value.clone().flatten();
        let shown: Vec<_> = self.shown().collect();
        let against = shown.iter().filter_map(|r| {
            let name = r.since_base.against(&r.path, cx);
            match name.as_deref() {
                // Where the remote's main branch was when the work began.
                Some("origin/HEAD") | None => main(r),
                Some(name) => Some(name.strip_prefix("origin/").unwrap_or(name).to_owned()),
            }
        });
        let against: BTreeSet<_> = against.collect();
        let against = match against.len() {
            0 | 1 => against.first().map_or("the base", String::as_str),
            _ => "their bases",
        };
        let names = [
            SharedString::from(format!("Against {against}")),
            "Uncommitted".into(),
            "Last turn".into(),
        ];
        let view = cx.entity();
        let at = FROM.iter().position(|f| *f == self.from).unwrap_or(0);
        let on_pick = {
            let view = view.clone();
            move |n: usize, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.compare(FROM[n], cx));
            }
        };
        let (id, label) = ("changes.from", "What to compare with");
        let pick = if beside || names[0].chars().count() > SEGMENT_MOST {
            let one = select(id, label, names).picked(at).on_pick(on_pick);
            div().flex().min_w_0().child(one)
        } else {
            let all = segmented(id, label, names).picked(at).on_pick(on_pick);
            div().flex_none().child(all)
        };
        let repo = |r: &RepoChanges| (r.path.clone(), r.name.clone());
        let repos: Vec<_> = shown.into_iter().map(repo).collect();
        row()
            .flex_none()
            .pb(space::SM)
            .justify_between()
            .child(pick)
            .children((!repos.is_empty()).then(|| compare::button(view, repos)))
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
        let list_col = div()
            .size_full()
            .min_h_0()
            .when(has_diff && !narrow, |d| d.pr(space::SM))
            .child(list_pane);
        // The diff is at the side, so that the list stays as it is when there is none.
        let diff_w = relative(1. - list_w / self.width.max(px(1.)));
        let keep = sizes::keep(LIST_WIDTH);
        split(
            "changes.split",
            diff_w,
            list_col,
            diff_pane,
            move |diff, w, cx| {
                keep(diff.map(|part| 1. - part), w, cx);
            },
        )
        .closed(!has_diff || narrow)
        .into_any_element()
    }
}

/// What can be done with a changed file.
/// `text` has the keyboard of its diff when that is in sight.
fn acts(doc: &DiffDoc, text: Option<FocusHandle>, cx: &App) -> Menu {
    let at = Location {
        repo: doc.repo.clone(),
        rev: None,
        path: doc.path.clone(),
        line: None,
        doc: None,
    };
    let edit = item("edit", "Edit")
        .on_click(move |window, cx| panel::open_doc(Doc::File(at.clone()), window, cx));
    let find = text.map(|text| {
        act_item("find.here", "Find in the diff", cx)
            .on_click(move |window, cx| kit::find::open_at(text.clone(), window, cx))
    });
    let all = find.into_iter().fold(menu().item(edit), Menu::item);
    let all = all.item(files::history_item(&doc.repo, &doc.path)).line();
    let full = crate::util::checkout_path(&doc.repo, &doc.path);
    let reveal = doc.right == files::Side::Worktree;
    files::path_items(all, Some(&doc.path), &full, reveal, cx)
}

impl Render for Changes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.anew) {
            self.find.update(cx, |f, cx| f.set_value("", window, cx));
        }
        let has_diff = self.picked.is_some();
        let narrow = self.narrow();
        let list_shown = self.list_shown(cx);
        let beside = has_diff && !narrow && list_shown;
        let seen = self.seen(cx);
        let repos: Vec<_> = (0..self.repos.len())
            .filter_map(|at| self.repo(at, &seen, beside, cx))
            .collect();
        let looks = self.find.read(cx).text().len() > 0;
        let find = (looks || self.all(cx).len() > MANY).then(|| {
            let find = search("changes.find", &self.find, files::FIND, cx);
            div().flex_none().pb(space::SM).child(find)
        });
        let known =
            Workspace::get(cx).loaded() && self.shown().all(|r| self.files(r, cx).is_some());
        let words = match (known, self.from) {
            (false, _) => "Reading the changes…",
            _ if looks => "No changed file has these words.",
            (_, From::Base) => "Nothing has changed yet.",
            (_, From::Commit) => "Everything is committed.",
            (_, From::Turn) => "The last turn changed no files.",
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
            .children(find)
            .when(bare, |d| d.child(empty(words)))
            .when(!bare, |d| {
                let list = column()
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
        let list_w = sizes::share(LIST_WIDTH, cx).map_or(file_size::tree(), |s| self.width * s);
        let own = self.width - if beside { list_w } else { Pixels::ZERO };
        let split = own >= file_size::diff_split();
        self.pane.update(cx, |pane, cx| pane.split(split, cx));
        let strip = has_diff.then(|| self.strip(list_shown, cx));
        let diff = has_diff && !(narrow && list_shown) && self.pane.read(cx).has_diff(cx);
        let ctx = if diff { "Changes Diff" } else { "Changes" };
        let body = self.body(list_pane, has_diff, narrow, list_shown, list_w);
        let view = cx.entity();
        filter_keys(
            column()
                .id("changes")
                .test_support()
                .key_context(ctx)
                .size_full()
                .gap_0()
                .px(space::WORDS - space::XS / 2.)
                // The tabs of a repository's page end with a line.
                .when(self.fixed, |d| d.pt(space::SM))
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
                        "escape" if this.close_picked(cx) => this.focus_list(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(div().flex_none().children(strip))
                .child(div().flex_1().min_h_0().min_w_0().child(body))
                .children(notes::foot(cx)),
            &self.find,
            &self.list,
        )
    }
}
