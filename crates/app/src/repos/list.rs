//! The page of repositories: a three-level tree by folder, repository and worktree.

mod add;
mod menus;
mod rows;

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row, small, tiny, unselecting};
use kit::controls::{FieldEvent, FieldState, button, icon_button, menu, menu_button, search, tip};
use kit::patterns::{ListRow, Section, empty, list_row, page, section};
use kit::tokens::{height, space, width};

use super::repository::locate;
use super::status::listing_note;
use super::sync::{Bulk, Kind as Sync, pull_button, sync_repos_in};
use super::{State, take_off};
use crate::pages::{self, PageSpec, Place};
use crate::settings;
use add::Add;
pub(crate) use rows::behind;
use rows::{
    Badge, Group, Kind, Row, WorktreeRow, groups, is_merged_into, matches_find, repo_state,
};
pub(super) use rows::{can_pull, state_of};

const FOLDED: &str = "repos.folded";
const OLD_FOLDED: &str = "repositories.folded";
const OPEN: &str = "repos.open";

type Toggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct MergedKey {
    scope: ScopeId,
    main: String,
    wt_head: String,
    main_head: Option<String>,
    main_branch: Option<String>,
    main_upstream: Option<String>,
    main_counts: Option<(u32, u32)>,
    fetched: u64,
    wt_branch: String,
}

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
            floats: false,
        },
    );
    crate::seen::on::<Repositories>(Repositories::set_seen, cx);
}

pub(crate) fn open_add(window: &mut Window, cx: &mut App) {
    pages::open(pages::REPOSITORIES, window, cx);
    let view = pages::view(window, cx).and_then(|v| v.downcast::<Repositories>().ok());
    if let Some(view) = view {
        view.update(cx, |this, cx| this.open_add(window, cx));
    }
}

pub(super) fn menu_of(path: &str, cx: &mut App) -> kit::controls::Menu {
    let w = Workspace::get(cx);
    let repo = w.repos().iter().find(|r| r.path == path);
    match repo.map(Row::of) {
        Some(row) => menus::repository(&row, cx),
        None => menu(),
    }
}

struct Repositories {
    scope: ScopeId,
    folded: BTreeSet<String>,
    opened: BTreeSet<String>,
    closed: BTreeSet<String>,
    needs_hand: bool,
    /// Whether there is room for whole names of branches.
    wide: bool,
    find: Entity<FieldState>,
    /// The sheet that adds, and whether it shows: closed, it keeps what was typed.
    add: Option<(Entity<Add>, bool)>,
    /// By worktree; nothing when it has no commits of its own.
    merged: HashMap<String, (MergedKey, Option<bool>)>,
    checking: HashMap<String, MergedKey>,
    tasks: Option<Interest<Tasks>>,
    seen: bool,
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
        let mut this = Self {
            folded: load_folded(&scope, cx),
            opened: ui_state::get(&open_key(&scope), cx).unwrap_or_default(),
            closed: BTreeSet::new(),
            needs_hand: false,
            wide: false,
            add: None,
            merged: HashMap::new(),
            checking: HashMap::new(),
            tasks: None,
            seen: true,
            _subs: [
                Workspace::observe(cx, |this: &mut Self, cx| {
                    this.sync_worktrees(cx);
                    cx.notify();
                }),
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&state, |this: &mut Self, _, cx| {
                    this.sync_worktrees(cx);
                    cx.notify();
                }),
                cx.subscribe(&find, |_, _, _: &FieldEvent, cx| cx.notify()),
            ],
            scope,
            find,
        };
        this.sync_worktrees(cx);
        this
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let kept = self.add.take().map(|(add, _)| add);
        let add = kept.filter(|add| add.read(cx).is_of(Workspace::get(cx).scope()));
        let add = add.unwrap_or_else(|| cx.new(|cx| Add::new(this, window, cx)));
        self.add = Some((add, true));
        cx.notify();
    }

    fn close_add(&mut self, done: bool, cx: &mut Context<Self>) {
        self.add = self
            .add
            .take()
            .filter(|_| !done)
            .map(|(add, _)| (add, false));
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

    fn toggle_repo(&mut self, path: String, open: bool, cx: &mut Context<Self>) {
        if open {
            self.opened.insert(path.clone());
            self.closed.remove(&path);
        } else {
            self.opened.remove(&path);
            self.closed.insert(path);
        }
        let scope = Workspace::get(cx).scope().id().clone();
        ui_state::set(&open_key(&scope), &self.opened, cx);
        cx.notify();
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.sync_worktrees(cx);
        }
        if let Some(tasks) = &mut self.tasks {
            tasks.hold(seen, cx);
        }
    }

    fn sync_worktrees(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let scope_id = scope.id().clone();
        if self.scope != scope_id {
            self.scope = scope_id.clone();
            self.folded = load_folded(&scope_id, cx);
            self.opened = ui_state::get(&open_key(&scope_id), cx).unwrap_or_default();
            self.closed.clear();
            self.merged.clear();
            self.checking.clear();
            self.tasks = None;
        }
        if w.id().is_some() && self.tasks.is_none() {
            let res = tasks::get(cx, scope.clone());
            self.tasks = Some(Interest::view(res, cx));
        }

        let w = Workspace::get(cx);
        let paths: BTreeSet<String> = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_some())
            .map(|r| r.path.clone())
            .collect();
        self.merged.retain(|p, _| paths.contains(p));
        self.checking.retain(|p, _| paths.contains(p));
        if scope.is_connected() {
            self.check_merged(&scope, cx);
        }
    }

    fn check_merged(&mut self, scope: &kernel::calls::Scope, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope_id = scope.id().clone();
        let mut to_check = Vec::new();
        for wt in w.repos().iter().filter(|r| r.worktree_of.is_some()) {
            let Some(main) = wt.worktree_of.as_ref() else {
                continue;
            };
            let Some(st) = Repo::get(cx, &wt.path).and_then(Repo::status) else {
                continue;
            };
            if !st.changes.is_empty() || st.in_progress.is_some() {
                self.merged.remove(&wt.path);
                self.checking.remove(&wt.path);
                continue;
            }
            let (Some(wt_branch), Some(wt_head)) = (st.branch.clone(), st.head.clone()) else {
                self.merged.remove(&wt.path);
                self.checking.remove(&wt.path);
                continue;
            };
            let main_st = Repo::get(cx, main).and_then(Repo::status);
            let key = MergedKey {
                scope: scope_id.clone(),
                main: main.clone(),
                wt_head,
                main_head: main_st.and_then(|s| s.head.clone()),
                main_branch: main_st.and_then(|s| s.branch.clone()),
                main_upstream: main_st.and_then(|s| s.upstream.clone()),
                main_counts: main_st.map(|s| (s.ahead, s.behind)),
                fetched: State::fetched(&scope_id, cx),
                wt_branch,
            };
            let fresh = self.merged.get(&wt.path).is_some_and(|(k, _)| k == &key);
            let active = self.checking.get(&wt.path) == Some(&key);
            if !fresh && !active {
                to_check.push((wt.path.clone(), key));
            }
        }
        for (path, key) in to_check {
            self.checking.insert(path.clone(), key.clone());
            let (main, head) = (key.main.clone(), key.wt_head.clone());
            let done = scope.branches_containing(cx, main, head, Some(path.clone()));
            kernel::spawn_entity(cx, async move |this, cx| {
                let branches = done.await.ok();
                let _ = this.update(cx, |this, cx| {
                    if this.checking.get(&path) != Some(&key) {
                        return;
                    }
                    this.checking.remove(&path);
                    if let Some(branches) = branches {
                        let merged = (!branches.is_empty()).then(|| {
                            is_merged_into(
                                &branches,
                                &key.wt_branch,
                                key.main_branch.as_deref(),
                                key.main_upstream.as_deref(),
                            )
                        });
                        this.merged.insert(path, (key, merged));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn is_merged_clean(&self, path: &str, cx: &App) -> bool {
        let clean = Repo::get(cx, path)
            .and_then(Repo::status)
            .is_some_and(|s| s.changes.is_empty() && s.in_progress.is_none() && s.branch.is_some());
        clean && self.merged.get(path).is_some_and(|(_, m)| *m == Some(true))
    }

    fn repo_open(&self, path: &str, wt_needs_hand: bool, wt_found: bool, external: bool) -> bool {
        if wt_found || (self.needs_hand && wt_needs_hand) {
            return true;
        }
        if self.opened.contains(path) {
            return true;
        }
        (external || wt_needs_hand) && !self.closed.contains(path)
    }

    fn group_rows(
        &self,
        group: &Group,
        find: &str,
        cx: &mut Context<Self>,
    ) -> (Vec<ListRow>, usize) {
        let mut rows = Vec::new();
        let mut repo_count = 0usize;
        for r in &group.rows {
            if group.kind == Kind::Removed {
                if self.needs_hand || (!find.is_empty() && !matches_find(&group.name, r, find).0) {
                    continue;
                }
                repo_count += 1;
                let w = Workspace::get(cx);
                let local = w.scope().id().is_local();
                rows.push(menus::removed_row(r, local, w.excluded_missing(&r.path)));
                continue;
            }
            let (matched, wt_hit) = matches_find(&group.name, r, find);
            if !matched {
                continue;
            }
            let st = if r.external {
                rows::CheckoutState {
                    branch: None,
                    state: None,
                    needs_hand: false,
                }
            } else {
                repo_state(&r.path, false, &r.name, false, cx)
            };
            let wt_states: Vec<_> = r
                .worktrees
                .iter()
                .map(|wt| {
                    let merged = self.is_merged_clean(&wt.path, cx);
                    let mut ws = repo_state(&wt.path, true, &wt.name, merged, cx);
                    if self.merged.get(&wt.path).is_some_and(|(_, m)| m.is_none()) {
                        ws.state.get_or_insert_with(|| Badge {
                            tone: Tone::Dim,
                            text: "no commits of its own".into(),
                            tip: None,
                        });
                    }
                    (wt, ws)
                })
                .collect();
            let wt_needs = wt_states.iter().any(|(_, ws)| ws.needs_hand);
            if self.needs_hand && !st.needs_hand && !wt_needs {
                continue;
            }
            let open =
                !r.worktrees.is_empty() && self.repo_open(&r.path, wt_needs, wt_hit, r.external);
            repo_count += 1;
            let this = cx.weak_entity();
            let toggle_path = r.path.clone();
            let on_toggle: Toggle = Rc::new(move |to, _, cx| {
                let p = toggle_path.clone();
                let _ = this.update(cx, |s, cx| s.toggle_repo(p, to, cx));
            });
            rows.push(repository_row(r, &st, open, self.wide, on_toggle, cx));
            if open {
                for (wt, ws) in wt_states {
                    if self.needs_hand && !ws.needs_hand {
                        continue;
                    }
                    rows.push(worktree_row(wt, &ws, self.wide));
                }
            }
        }
        (rows, repo_count)
    }

    fn build_group(&self, group: &Group, find: &str, cx: &mut Context<Self>) -> Option<Section> {
        let (rows, repo_count) = self.group_rows(group, find, cx);
        let keep_empty = matches!(group.kind, Kind::Folder { added: true, .. })
            && find.is_empty()
            && !self.needs_hand;
        if rows.is_empty() && !keep_empty {
            return None;
        }
        let force_open = !find.is_empty() || self.needs_hand;
        let folded = !force_open && self.folded.contains(&group.key);
        let this = cx.weak_entity();
        let key = group.key.clone();
        let empty = match &group.kind {
            Kind::Folder { path, .. }
                if keep_empty
                    && repo_count == 0
                    && !Workspace::get(cx)
                        .repos()
                        .iter()
                        .any(|r| crate::util::in_folder(&r.path, path))
                    && listing_note(cx).is_none() =>
            {
                Some(no_repositories(path, cx))
            }
            _ => None,
        };
        let mut section = section(SharedString::from(group.key.clone()), group.name.clone())
            .rows(rows)
            .folded(folded);
        if repo_count > 0 || empty.is_some() {
            section = section
                .on_fold(move |folded, _, cx| {
                    let fold =
                        |s: &mut Self, cx: &mut Context<Self>| s.fold(key.clone(), folded, cx);
                    let _ = this.update(cx, fold);
                })
                .when(folded, |s| s.count(repo_count));
        }

        let Kind::Folder { path, added } = &group.kind else {
            return Some(section);
        };
        let more = icon_button(
            SharedString::from(format!("folder:{path}")),
            Icon::More,
            "More",
        );
        let (path, added) = (path.clone(), *added);
        Some(
            section
                .children(empty)
                .icon(Icon::Folder)
                .action(menu_button(more, move |cx| menus::folder(&path, added, cx))),
        )
    }

    fn render_cleanup(clean: Vec<(String, String)>) -> Option<impl IntoElement> {
        if clean.is_empty() {
            return None;
        }
        let trees = kit::fmt::count(clean.len(), "worktree is", "worktrees are");
        let text = format!("{trees} merged and clean");
        let review = button("repositories.cleanup.review", "Review…")
            .on_click(move |_, window, cx| settings::remove_worktrees(&clean, window, cx));
        Some(
            row()
                .id("repositories.cleanup")
                .test_support()
                .aria_label(text.clone())
                .w_full()
                .min_h(height::row())
                .px(space::SM)
                .gap(space::SM)
                .child(div().flex_1().min_w_0().child(small(text).dim()))
                .child(review),
        )
    }
}

fn load_folded(scope: &ScopeId, cx: &App) -> BTreeSet<String> {
    ui_state::get(&folded_key(scope), cx)
        .or_else(|| ui_state::get(&scope.ui_key(OLD_FOLDED, &[]), cx))
        .unwrap_or_else(|| BTreeSet::from(["removed".to_owned()]))
}

fn folded_key(scope: &ScopeId) -> String {
    scope.ui_key(FOLDED, &[])
}

fn open_key(scope: &ScopeId) -> String {
    scope.ui_key(OPEN, &[])
}

fn badge_cell(
    id: &'static str,
    w: gpui_kit::Pixels,
    badge: Option<&Badge>,
) -> impl IntoElement + use<> {
    let (text, tone, tooltip) = match badge {
        Some(b) => (SharedString::from(b.text.clone()), b.tone, b.tip.clone()),
        None => (SharedString::default(), Tone::Dim, None),
    };
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .min_w_0()
        .w(w)
        .when_some(tooltip.filter(|t| !t.is_empty()), |d, t| d.tooltip(tip(t)))
        .child(tiny(text).tone(tone).whole())
}

/// A row keeps its open menu when others come or go over it.
fn row_id(path: &str) -> SharedString {
    format!("repository:{path}").into()
}

fn repository_row(
    r: &Row,
    st: &rows::CheckoutState,
    open: bool,
    wide: bool,
    on_toggle: Toggle,
    cx: &App,
) -> ListRow {
    let c = kit::colors(cx);
    let icon = if r.read_only { Icon::Book } else { Icon::Repo };
    let (open_path, of) = (r.path.clone(), r.clone());
    let has_trees = !r.worktrees.is_empty();
    let worktrees_cell = div()
        .flex_none()
        .w(width::letters(11))
        .flex()
        .justify_end()
        .children(has_trees.then(|| {
            let label: SharedString =
                kit::fmt::count(r.worktrees.len(), "worktree", "worktrees").into();
            let toggle = on_toggle.clone();
            unselecting(div().id("worktrees"))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label.clone())
                .cursor_pointer()
                .text_color(c.t2)
                .hover(move |s| s.text_color(c.t1))
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    toggle(!open, w, cx);
                })
                .child(tiny(label))
        }));
    let facts = row()
        .gap(space::MD)
        .child(badge_cell(
            "repository.branch",
            width::letters(if wide { 30 } else { 14 }),
            st.branch.as_ref(),
        ))
        .child(badge_cell(
            "repository.state",
            width::letters(18),
            st.state.as_ref(),
        ))
        .child(worktrees_cell);
    let item = list_row(row_id(&r.path), r.name.clone())
        .when(!r.parent.is_empty(), |l| l.folder(r.parent.clone()))
        .tip(r.path.clone())
        .branch(1, has_trees.then_some(open))
        .when(has_trees, |l| {
            let toggle = on_toggle.clone();
            l.on_fold(move |to, w, cx| toggle(to, w, cx))
        })
        .leading(icon)
        .facts(facts);
    if r.external {
        item.on_click(move |_, w, cx| on_toggle(!open, w, cx))
    } else {
        item.on_click(move |_, w, cx| super::repository::open(&open_path, w, cx))
            .menu(move |cx| menus::repository(&of, cx))
    }
}

fn worktree_row(wt: &WorktreeRow, st: &rows::CheckoutState, wide: bool) -> ListRow {
    let open_path = wt.path.clone();
    let of = Row {
        path: wt.path.clone(),
        parent: String::new(),
        name: wt.name.clone(),
        solo: false,
        read_only: wt.read_only,
        external: false,
        worktrees: vec![],
    };
    let owner: SharedString = wt.owner.label().into();
    let owner_cell = div()
        .id("owner")
        .test_support()
        .aria_label(owner.clone())
        .min_w_0()
        .w(width::letters(22))
        .tooltip(tip(owner.clone()))
        .child(tiny(owner).dim());
    let facts = row()
        .gap(space::MD)
        .child(owner_cell)
        .child(badge_cell(
            "repository.branch",
            width::letters(if wide { 30 } else { 12 }),
            st.branch.as_ref(),
        ))
        .child(badge_cell(
            "repository.state",
            width::letters(16),
            st.state.as_ref(),
        ));
    list_row(row_id(&wt.path), wt.name.clone())
        .tip(wt.path.clone())
        .branch(2, None)
        .facts(facts)
        .on_click(move |_, w, cx| super::repository::open(&open_path, w, cx))
        .menu(move |cx| menus::repository(&of, cx))
}

impl Repositories {
    fn summarize(&self, all_groups: &[Group], cx: &App) -> (usize, Vec<(String, String)>) {
        let mut troubled = 0usize;
        let mut clean = Vec::new();
        for g in all_groups {
            if g.kind == Kind::Removed {
                continue;
            }
            for r in &g.rows {
                if !r.external && repo_state(&r.path, false, &r.name, false, cx).needs_hand {
                    troubled += 1;
                }
                for wt in &r.worktrees {
                    let merged = self.is_merged_clean(&wt.path, cx);
                    if repo_state(&wt.path, true, &wt.name, merged, cx).needs_hand {
                        troubled += 1;
                    }
                    if merged && !wt.held && wt.owner.removable() {
                        clean.push((wt.main.clone(), wt.path.clone()));
                    }
                }
            }
        }
        (troubled, clean)
    }

    fn filter_bar(&self, troubled: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let needs = button("repositories.needs-hand", "Needs a hand")
            .toggles(self.needs_hand)
            .when(troubled > 0, |b| b.aside(troubled.to_string()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.needs_hand = !this.needs_hand;
                cx.notify();
            }));
        row()
            .w_full()
            .gap(space::SM)
            .child(div().flex_1().min_w_0().child(search(
                "repositories.find",
                &self.find,
                "Find a repository",
                cx,
            )))
            .child(needs)
    }

    fn sync_actions(&self, cx: &mut App) -> (kit::controls::Button, kit::controls::Button) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let (mains, linked): (Vec<_>, Vec<_>) =
            w.repos().iter().partition(|r| r.worktree_of.is_none());
        let mut seen = BTreeSet::new();
        let targets: Vec<String> = mains
            .into_iter()
            .chain(linked)
            .filter(|r| seen.insert(w.path_key(r.worktree_of.as_deref().unwrap_or(&r.path))))
            .map(|r| r.path.clone())
            .collect();
        let state = State::global(cx);
        let running = state.read(cx).sync.get(scope.id()).map(Bulk::progress);
        let fetching = running.filter(|(kind, _, _)| *kind == Sync::Fetch);

        let fetch = button(
            "fetch-all",
            match fetching {
                Some((_, done, total)) => format!("Fetching {done} of {total}"),
                None => "Fetch".into(),
            },
        )
        .icon(Icon::Fetch)
        .busy(fetching.is_some())
        .disabled(running.is_some())
        .grey(targets.is_empty().then_some("There are no repositories"))
        .on_click(move |_, _, cx| {
            sync_repos_in(scope.clone(), Sync::Fetch, targets.clone(), cx);
        });

        (fetch, pull_button("pull-all", "Pull", behind(cx), cx))
    }
}

impl Render for Repositories {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.wide = window.viewport_size().width > width::table();
        let find = self.find.read(cx).value().trim().to_owned();
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let has_repos = !w.repos().is_empty();
        let settings = Settings::in_scope(cx, scope.id());
        let workspace =
            settings.and_then(|s| s.workspaces.iter().find(|x| Some(x.id.as_str()) == w.id()));
        let task_map = self
            .tasks
            .as_ref()
            .and_then(|interest| interest.read(cx).value.as_ref());
        let all_groups = groups(
            w.repos(),
            workspace,
            w.sessions(),
            task_map,
            |a, b| w.path_key(a) == w.path_key(b),
            |p| Repo::get(cx, p)?.branch(),
        );
        let (troubled, clean_trees) = self.summarize(&all_groups, cx);
        let (fetch, pull) = self.sync_actions(cx);

        let sections: Vec<Section> = all_groups
            .iter()
            .filter_map(|g| self.build_group(g, &find, cx))
            .collect();

        let add = button("add", "Add")
            .main()
            .icon(Icon::Plus)
            .on_click(cx.listener(|this, _, w, cx| this.open_add(w, cx)));
        let more = icon_button("repositories.more", Icon::More, "More");
        let filter_bar = has_repos.then(|| self.filter_bar(troubled, cx));
        let nothing = if !find.is_empty() {
            Some(add::NOT_FOUND)
        } else if self.needs_hand {
            Some("Nothing needs a hand.")
        } else {
            let empty_msg = "No repositories yet. Add a folder with them, or a link to one.";
            listing_note(cx).or(Some(empty_msg))
        };
        let cleanup_row = (find.is_empty() && !self.needs_hand)
            .then(|| Self::render_cleanup(clean_trees))
            .flatten();

        div()
            .id("repositories.page")
            .test_support()
            .size_full()
            .child(
                page("repositories", "Repositories")
                    .wide()
                    .action(fetch)
                    .action(pull)
                    .action(menu_button(more, menus::all))
                    .action(add)
                    .children(filter_bar)
                    .when(sections.is_empty(), |p| p.children(nothing.map(empty)))
                    .children(sections)
                    .children(cleanup_row),
            )
            .children(
                self.add
                    .as_ref()
                    .filter(|(_, on)| *on)
                    .map(|(add, _)| add.clone()),
            )
    }
}

/// What stands under an added folder that was moved, deleted or holds no repository.
fn no_repositories(path: &str, cx: &App) -> AnyElement {
    let scope = Workspace::get(cx).scope().clone();
    let id = |act| SharedString::from(format!("{act}:{path}"));
    let locate = scope.id().is_local().then(|| {
        let (scope, path) = (scope.clone(), path.to_owned());
        button(id("locate"), "Locate…")
            .on_click(move |_, w, cx| locate(scope.clone(), path.clone(), w, cx))
    });
    let from = path.to_owned();
    let remove = button(id("take-off"), "Remove from the list")
        .on_click(move |_, _, cx| take_off(&scope, from.clone(), cx));
    row()
        .gap(space::SM)
        .child(small("There is no repository in this folder now").dim())
        .children(locate)
        .child(remove)
        .into_any_element()
}
