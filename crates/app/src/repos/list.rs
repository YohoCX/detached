//! The page of repositories: a three-level tree by folder, repository and worktree.

mod add;
mod cleanup;
mod menus;
mod rows;

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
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

use super::State;
use super::status::listing_note;
use super::sync::{Kind as Sync, sync_repos_in};
use crate::pages::{self, PageSpec, Place};
use add::Add;
use cleanup::{CleanWorktree, Cleanup};
use rows::{
    Badge, Group, Kind, Row, WorktreeRow, can_fast_forward, groups, is_merged_into, matches_find,
    repo_state,
};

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
    find: Entity<FieldState>,
    add: Option<Entity<Add>>,
    cleanup: Option<Entity<Cleanup>>,
    merged: HashMap<String, (MergedKey, bool)>,
    checking: HashMap<String, MergedKey>,
    tasks: Option<Interest<Tasks>>,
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
            add: None,
            cleanup: None,
            merged: HashMap::new(),
            checking: HashMap::new(),
            tasks: None,
            _subs: [
                Workspace::observe(cx, |this: &mut Self, cx| {
                    this.sync_worktrees(cx);
                    cx.notify();
                }),
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&state, |_, _, cx| cx.notify()),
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
        self.add = Some(cx.new(|cx| Add::new(this, window, cx)));
        cx.notify();
    }

    fn close_add(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        cx.notify();
    }

    fn open_cleanup(&mut self, items: Vec<CleanWorktree>, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let this = cx.weak_entity();
        self.cleanup = Some(cx.new(|_| Cleanup::new(this, scope, items)));
        cx.notify();
    }

    fn close_cleanup(&mut self, cx: &mut Context<Self>) {
        self.cleanup = None;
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

    fn sync_worktrees(&mut self, cx: &mut Context<Self>) {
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
            let done = scope.branches_containing(cx, key.main.clone(), key.wt_head.clone());
            kernel::spawn_entity(cx, async move |this, cx| {
                let branches = done.await.ok();
                let _ = this.update(cx, |this, cx| {
                    if this.checking.get(&path) != Some(&key) {
                        return;
                    }
                    this.checking.remove(&path);
                    if let Some(branches) = branches {
                        let merged = is_merged_into(
                            &branches,
                            &key.wt_branch,
                            key.main_branch.as_deref(),
                            key.main_upstream.as_deref(),
                        );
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
        clean && self.merged.get(path).is_some_and(|(_, m)| *m)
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
        next_id: &mut usize,
        cx: &mut Context<Self>,
    ) -> (Vec<ListRow>, usize) {
        let mut rows = Vec::new();
        let mut repo_count = 0usize;
        for r in &group.rows {
            if group.kind == Kind::Removed {
                if self.needs_hand || (!find.is_empty() && !matches_find(&group.name, r, find).0) {
                    continue;
                }
                let id = *next_id;
                *next_id += 1;
                repo_count += 1;
                rows.push(removed_row(id, r));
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
                    let ws = repo_state(&wt.path, true, &wt.name, merged, cx);
                    (wt, ws)
                })
                .collect();
            let wt_needs = wt_states.iter().any(|(_, ws)| ws.needs_hand);
            if self.needs_hand && !st.needs_hand && !wt_needs {
                continue;
            }
            let open =
                !r.worktrees.is_empty() && self.repo_open(&r.path, wt_needs, wt_hit, r.external);
            let id = *next_id;
            *next_id += 1;
            repo_count += 1;
            let this = cx.weak_entity();
            let toggle_path = r.path.clone();
            let on_toggle: Toggle = Rc::new(move |to, _, cx| {
                let p = toggle_path.clone();
                let _ = this.update(cx, |s, cx| s.toggle_repo(p, to, cx));
            });
            rows.push(repository_row(id, r, &st, open, on_toggle, cx));
            if open {
                for (wt, ws) in wt_states {
                    if self.needs_hand && !ws.needs_hand {
                        continue;
                    }
                    let wt_id = *next_id;
                    *next_id += 1;
                    rows.push(worktree_row(wt_id, wt, &ws));
                }
            }
        }
        (rows, repo_count)
    }

    fn build_group(
        &self,
        group: &Group,
        find: &str,
        next_id: &mut usize,
        cx: &mut Context<Self>,
    ) -> Option<Section> {
        let (rows, repo_count) = self.group_rows(group, find, next_id, cx);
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
        let section = section(SharedString::from(group.key.clone()), group.name.clone())
            .rows(rows)
            .folded(folded)
            .on_fold(move |folded, _, cx| {
                let fold = |s: &mut Self, cx: &mut Context<Self>| s.fold(key.clone(), folded, cx);
                let _ = this.update(cx, fold);
            })
            .when(folded, |s| s.count(repo_count));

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
                .icon(Icon::Folder)
                .action(menu_button(more, move |cx| menus::folder(&path, added, cx))),
        )
    }

    fn render_cleanup(
        &self,
        clean: Vec<CleanWorktree>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if clean.is_empty() {
            return None;
        }
        let text = match clean.len() {
            1 => "1 worktree is merged and clean".to_owned(),
            n => format!("{n} worktrees are merged and clean"),
        };
        let review = button("repositories.cleanup.review", "Review…")
            .on_click(cx.listener(move |this, _, _, cx| this.open_cleanup(clean.clone(), cx)));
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

fn behind(cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    w.repos()
        .iter()
        .filter(|r| {
            Repo::get(cx, &r.path)
                .and_then(Repo::status)
                .is_some_and(can_fast_forward)
        })
        .map(|r| r.path.clone())
        .collect()
}

fn badge_cell(
    id: &'static str,
    ix: usize,
    w: gpui_kit::Pixels,
    badge: Option<&Badge>,
) -> impl IntoElement + use<> {
    let (text, tone, tooltip) = match badge {
        Some(b) => (SharedString::from(b.text.clone()), b.tone, b.tip.clone()),
        None => (SharedString::default(), Tone::Dim, None),
    };
    div()
        .id((id, ix))
        .test_support()
        .aria_label(text.clone())
        .flex_none()
        .w(w)
        .when_some(tooltip.filter(|t| !t.is_empty()), |d, t| d.tooltip(tip(t)))
        .child(tiny(text).tone(tone))
}

fn removed_row(ix: usize, row: &Row) -> ListRow {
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

fn repository_row(
    ix: usize,
    r: &Row,
    st: &rows::CheckoutState,
    open: bool,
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
            unselecting(div().id(("worktrees", ix)))
                .test_support()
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
        .flex_none()
        .gap(space::MD)
        .child(badge_cell(
            "branch",
            ix,
            width::letters(14),
            st.branch.as_ref(),
        ))
        .child(badge_cell(
            "state",
            ix,
            width::letters(18),
            st.state.as_ref(),
        ))
        .child(worktrees_cell);
    let item = list_row(("repository", ix), r.name.clone())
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

fn worktree_row(ix: usize, wt: &WorktreeRow, st: &rows::CheckoutState) -> ListRow {
    let open_path = wt.path.clone();
    let of = Row {
        path: wt.path.clone(),
        parent: String::new(),
        name: wt.name.clone(),
        solo: false,
        read_only: false,
        external: false,
        worktrees: vec![],
    };
    let owner: SharedString = wt.owner.label().into();
    let owner_cell = div()
        .id(("owner", ix))
        .test_support()
        .aria_label(owner.clone())
        .flex_none()
        .w(width::letters(22))
        .tooltip(tip(owner.clone()))
        .child(tiny(owner).dim());
    let branch_cell = st.branch.as_ref().map(|b| {
        div()
            .id(("branch", ix))
            .test_support()
            .aria_label(b.text.clone())
            .flex_none()
            .max_w(width::letters(12))
            .when_some(b.tip.clone(), |d, t| d.tooltip(tip(t)))
            .child(tiny(b.text.clone()).tone(b.tone))
    });
    let facts = row()
        .flex_none()
        .gap(space::MD)
        .child(owner_cell)
        .children(branch_cell)
        .child(badge_cell(
            "state",
            ix,
            width::letters(16),
            st.state.as_ref(),
        ));
    list_row(("repository", ix), wt.name.clone())
        .tip(wt.path.clone())
        .branch(2, None)
        .facts(facts)
        .on_click(move |_, w, cx| super::repository::open(&open_path, w, cx))
        .menu(move |cx| menus::repository(&of, cx))
}

impl Repositories {
    fn summarize(&self, all_groups: &[Group], cx: &App) -> (usize, Vec<CleanWorktree>) {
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
                    if merged && wt.owner.removable() {
                        clean.push(CleanWorktree {
                            path: wt.path.clone(),
                            repo: wt.main.clone(),
                            repo_name: r.name.clone(),
                            name: wt.name.clone(),
                            owner: wt.owner.label(),
                        });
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
        let mains: Vec<String> = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .map(|r| r.path.clone())
            .collect();
        let behind = behind(cx);
        let behind_count = behind.len();
        let running = State::global(cx).read(cx).sync.get(scope.id()).copied();
        let fetching = running.filter(|b| b.kind == Sync::Fetch);
        let pulling = running.filter(|b| b.kind == Sync::Pull);

        let fetch_scope = scope.clone();
        let fetch = button(
            "fetch-all",
            match fetching {
                Some(b) => format!("Fetching {} of {}", b.done, b.total),
                None => "Fetch".into(),
            },
        )
        .icon(Icon::Fetch)
        .busy(fetching.is_some())
        .disabled(running.is_some() || mains.is_empty())
        .on_click(move |_, _, cx| {
            sync_repos_in(fetch_scope.clone(), Sync::Fetch, mains.clone(), cx);
        });

        let pull_label = match pulling {
            Some(b) => format!("Pulling {} of {}", b.done, b.total),
            None => "Pull".into(),
        };
        let pull = button("pull-all", pull_label)
            .icon(Icon::Pull)
            .when(pulling.is_none() && behind_count > 0, |b| {
                b.aside(behind_count.to_string())
            })
            .busy(pulling.is_some())
            .disabled(running.is_some() || behind_count == 0)
            .tip(kit::fmt::count(
                behind_count,
                "repository has commits to pull",
                "repositories have commits to pull",
            ))
            .on_click(move |_, _, cx| {
                sync_repos_in(scope.clone(), Sync::Pull, behind.clone(), cx);
            });
        (fetch, pull)
    }
}

impl Render for Repositories {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find = self.find.read(cx).value().trim().to_lowercase();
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
            |p| {
                Repo::get(cx, p)
                    .and_then(Repo::status)
                    .and_then(|s| s.branch.clone())
            },
        );
        let (troubled, clean_trees) = self.summarize(&all_groups, cx);
        let (fetch, pull) = self.sync_actions(cx);

        let mut next_id = 0usize;
        let sections: Vec<Section> = all_groups
            .iter()
            .filter_map(|g| self.build_group(g, &find, &mut next_id, cx))
            .collect();

        let add = button("add", "Add")
            .main()
            .icon(Icon::Plus)
            .on_click(cx.listener(|this, _, w, cx| this.open_add(w, cx)));
        let more = icon_button("repositories.more", Icon::More, "More");
        let filter_bar = has_repos.then(|| self.filter_bar(troubled, cx));
        let nothing = if !find.is_empty() {
            Some("No repository has this in its name.")
        } else if self.needs_hand {
            Some("Nothing needs a hand.")
        } else {
            let empty_msg = "No repositories yet. Add a folder with them, or a link to one.";
            listing_note(cx).or(Some(empty_msg))
        };
        let cleanup_row = (find.is_empty() && !self.needs_hand)
            .then(|| self.render_cleanup(clean_trees, cx))
            .flatten();

        div()
            .id("repositories.page")
            .test_support()
            .size_full()
            .child(
                page("repositories", "Repositories")
                    .action(fetch)
                    .action(pull)
                    .action(menu_button(more, menus::all))
                    .action(add)
                    .children(filter_bar)
                    .when(sections.is_empty(), |p| p.children(nothing.map(empty)))
                    .children(sections)
                    .children(cleanup_row),
            )
            .children(self.add.clone())
            .children(self.cleanup.clone())
    }
}
