//! The top bar's branch pill and the Branches picker on `ui::screen` (Mod+B, Leader B).

use detached_core::error::Error;
use detached_core::types::{CommitSummary, DeleteResult, LocalBranch, RemoteBranch};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Enter as InputEnter, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};

use super::api::{branch_before, checkout_in, finish_checkout};
use super::{CheckoutTarget, RepoScope, State, caret, repo_picker, sync, widget};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, Scope};
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use ui::key_hints::{HintChange, HintClick};
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen::{self, Row, Screen};
use ui::{self, Icon, Signal, radius, space, text, theme, theme::mono};

pub const SCREEN_ID: &str = "branches.picker";
const ACTIONS_ID: &str = "branches.actions";
const TRACK_ID: &str = "branches.track";
const NEW_ID: &str = "branches.new";
const NOT_MERGED_ID: &str = "branches.notMerged";
const DELETE_REMOTE_ID: &str = "branches.deleteRemote";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Checkout,
    New,
    Delete,
}

pub(crate) fn is_open(window: &Window, cx: &App) -> bool {
    overlay::of(window, cx).is_some_and(|o| {
        o.read(cx)
            .active()
            .is_some_and(|id| id == SCREEN_ID || id.starts_with("branches."))
    })
}

pub fn toggle(window: &mut Window, cx: &mut App) {
    if is_open(window, cx) {
        overlay::close(window, cx);
        return;
    }
    open_for(Intent::Checkout, None, window, cx);
}

pub fn open_for(intent: Intent, repo: Option<String>, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let target = repo.as_deref().or_else(|| w.session_current());
    if let Some(path) = target.filter(|p| w.is_read_only(p)) {
        let name = w.name_of(path).to_owned();
        kernel::activity::say(
            format!("{name} is a read-only knowledge base repository."),
            true,
            cx,
        );
        return;
    }
    if is_open(window, cx) {
        overlay::close(window, cx);
    }
    let state = cx.new(|cx| BranchState::new(intent, repo, cx));
    match intent {
        Intent::New => {
            let head = state.read(cx).head.clone();
            open_new_sheet(state, "HEAD".into(), head, window, cx);
        }
        Intent::Checkout | Intent::Delete => {
            let picker = build_picker(state, cx);
            screen::open(picker, window, cx);
        }
    }
}

/// The top bar's branch pill; disabled with no current repo.
pub fn branches(_window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Widget {
        _workspace: Workspace::observe(cx, |_: &mut Widget, cx| cx.notify()),
    })
    .into()
}

struct Widget {
    _workspace: Subscription,
}

impl Render for Widget {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let current = w.session_current();
        let read_only = current.is_some_and(|p| w.is_read_only(p));
        let st = current
            .and_then(|p| Repo::get(cx, p))
            .and_then(Repo::status);
        let repo_name = (w.session_repos().len() > 1)
            .then(|| current.map(|p| w.name_of(p).to_owned()))
            .flatten();
        let label = st.map_or("—".to_string(), |st| {
            let head = st.head.as_deref().map_or("?", |h| ui::fmt::short_sha(h, 8));
            st.branch.clone().unwrap_or(format!("{head} (detached)"))
        });
        let counts: Vec<_> = st.map_or(vec![], |st| {
            [("↑", st.ahead), ("↓", st.behind)]
                .into_iter()
                .filter(|(_, n)| *n > 0)
                .map(|(a, n)| format!("{a}{n}"))
                .collect()
        });
        let display = match &repo_name {
            Some(name) => format!("{name} · {label}"),
            None => label.clone(),
        };
        let aria = if counts.is_empty() {
            display
        } else {
            format!("{display} {}", counts.join(" "))
        };
        let enabled = current.is_some() && !read_only;
        let pill = widget("branches", "Branches", aria, is_open(window, cx), cx)
            .max_w(theme::control::branch_max())
            .map(|b| match enabled {
                false => b.opacity(if read_only { 0.85 } else { 0.5 }),
                true => b.on_hint_click(|_, window, cx| toggle(window, cx)),
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_color(if read_only { t.muted } else { t.accent })
                    .child(
                        if read_only { Icon::Book } else { Icon::Branch }
                            .size(theme::control::ICON),
                    ),
            )
            .when_some(repo_name, |b, name| {
                b.child(
                    div()
                        .flex_initial()
                        .min_w_0()
                        .max_w(theme::control::repo_chip_max())
                        .truncate()
                        .text_color(t.muted)
                        .child(name),
                )
            })
            .child(div().min_w_0().truncate().child(label))
            .children(read_only.then(|| ui::badge("Read only", t.muted, cx)))
            .children(counts.into_iter().map(|c| {
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(c)
            }))
            .when(!read_only, |b| b.child(caret(cx)));
        ui::disabled(pill, !enabled).test_support()
    }
}

#[derive(Clone)]
enum Branch {
    Local(LocalBranch),
    Remote(RemoteBranch, String),
}

impl Branch {
    fn id(&self) -> String {
        match self {
            Branch::Local(b) => format!("local:{}", b.name),
            Branch::Remote(_, full) => format!("remote:{full}"),
        }
    }

    fn full(&self) -> &str {
        match self {
            Branch::Local(b) => &b.name,
            Branch::Remote(_, full) => full,
        }
    }

    fn current(&self) -> bool {
        matches!(self, Branch::Local(b) if b.current)
    }

    fn last(&self) -> &CommitSummary {
        match self {
            Branch::Local(b) => &b.last_commit,
            Branch::Remote(b, _) => &b.last_commit,
        }
    }
}

struct BranchState {
    scope: Scope,
    repo_scope: RepoScope,
    repo: Option<String>,
    intent: Intent,
    head: String,
    load_seq: u64,
    branches: Option<(Vec<Branch>, Vec<Branch>)>,
    jira: crate::jira::JiraKeyCache,
    busy: bool,
    _workspace: Subscription,
    _settings: Subscription,
}

fn head_branch(scope: &Scope, repo: Option<&str>, cx: &App) -> String {
    repo.and_then(|r| Repo::get_in(cx, scope.id(), r)?.status()?.branch.clone())
        .unwrap_or_else(|| "HEAD".into())
}

impl BranchState {
    fn new(intent: Intent, repo: Option<String>, cx: &mut Context<Self>) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repo_scope = match repo {
            Some(path) => RepoScope::Pinned(path),
            None => RepoScope::Follow,
        };
        let repo = repo_scope.resolve(w).map(String::from);
        let head = head_branch(&scope, repo.as_deref(), cx);
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| {
            let w = Workspace::get(cx);
            if w.scope().id() != this.scope.id() {
                this.branches = None;
                this.repo = None;
                cx.notify();
            } else {
                this.head = head_branch(&this.scope, this.repo.as_deref(), cx);
                cx.notify();
            }
        });
        let _settings = cx.observe(
            &kernel::settings::Settings::global(cx),
            |this: &mut Self, _, cx| {
                let scope = this.scope.clone();
                this.jira.sync(&scope, cx);
                cx.notify();
            },
        );
        let mut this = Self {
            scope,
            repo_scope,
            repo,
            intent,
            head,
            load_seq: 0,
            branches: None,
            jira: crate::jira::JiraKeyCache::default(),
            busy: false,
            _workspace,
            _settings,
        };
        this.jira.sync(&this.scope.clone(), cx);
        this.load(cx);
        this
    }

    fn switch_repo(&mut self, next: RepoScope, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let prev = self.repo.clone();
        self.repo_scope = next;
        let repo = self
            .repo_scope
            .resolve(Workspace::get(cx))
            .map(String::from);
        if repo == prev {
            return;
        }
        self.repo = repo;
        self.head = head_branch(&self.scope, self.repo.as_deref(), cx);
        self.branches = None;
        self.load(cx);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        self.load_seq += 1;
        let seq = self.load_seq;
        let done = self.scope.branches(cx, repo);
        kernel::spawn_entity(cx, async move |this, cx| {
            let loaded = done.await;
            this.update(cx, |this, cx| {
                if this.load_seq != seq {
                    return;
                }
                match loaded {
                    Ok(b) => {
                        let local: Vec<Branch> = b.local.into_iter().map(Branch::Local).collect();
                        let remote: Vec<Branch> = b
                            .remote
                            .into_iter()
                            .map(|r| {
                                let full = format!("{}/{}", r.remote, r.name);
                                Branch::Remote(r, full)
                            })
                            .collect();
                        this.branches = Some((local, remote));
                    }
                    Err(e) => notify_error("Couldn't load branches", e.to_string(), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn has_recent(&self, cx: &App) -> bool {
        let Some(repo) = &self.repo else {
            return false;
        };
        State::recent_for(self.scope.id(), repo, cx)
            .iter()
            .any(|n| n != &self.head)
    }

    fn recent(&self, cx: &App) -> Vec<Branch> {
        let Some((local, _)) = &self.branches else {
            return vec![];
        };
        let Some(repo) = &self.repo else {
            return vec![];
        };
        State::recent_for(self.scope.id(), repo, cx)
            .into_iter()
            .filter_map(|name| {
                local
                    .iter()
                    .find(|b| b.full() == name && !b.current())
                    .cloned()
            })
            .collect()
    }

    fn find_by_id(&self, id: &str) -> Option<Branch> {
        let (local, remote) = self.branches.as_ref()?;
        local
            .iter()
            .chain(remote.iter())
            .find(|b| b.id() == id)
            .cloned()
    }
}

fn branch_row(b: Branch, state: Entity<BranchState>, intent: Intent, cx: &App) -> Row {
    let jira_key = state
        .read(cx)
        .jira
        .detect_key([b.full(), b.last().subject.as_str()], cx);
    let detail = match &b {
        Branch::Local(l) => match (&l.upstream, l.upstream_gone) {
            (Some(up), true) => Some(format!("{up} (gone)")),
            (Some(up), false) => Some(up.clone()),
            (None, _) => None,
        },
        Branch::Remote(..) => None,
    };
    let meta = match &b {
        Branch::Local(l) => {
            let mut parts: Vec<String> = Vec::new();
            if l.ahead > 0 {
                parts.push(format!("↑{}", l.ahead));
            }
            if l.behind > 0 {
                parts.push(format!("↓{}", l.behind));
            }
            (!parts.is_empty()).then(|| parts.join(" "))
        }
        Branch::Remote(..) => None,
    };
    let open_state = state.clone();
    let open_b = b.clone();
    let drill_state = state.clone();
    let drill_b = b.clone();
    let mut row = Row::new(b.full().to_string())
        .id(b.id())
        .open(move |window, cx| {
            let b = open_b.clone();
            match (intent, b) {
                (Intent::Delete, Branch::Local(l)) if !l.current => {
                    delete_local(open_state.clone(), l.name, false, window, cx);
                }
                (Intent::Delete, Branch::Remote(r, full)) => {
                    open_delete_remote(open_state.clone(), r, full, window, cx);
                }
                (_, b) if b.current() => {
                    screen::open(actions_screen(open_state.clone(), b, cx), window, cx);
                }
                (_, b) => checkout_branch(&open_state, &b, window, cx),
            }
        })
        .drill(move |_, cx| actions_screen(drill_state.clone(), drill_b.clone(), cx));
    if b.current() {
        row = row.signal(Signal::Ready).signal_label("Current branch");
    }
    if let Some(key) = jira_key {
        let st = state;
        row = row.badge(move |ix, window, cx| {
            let scope = st.read(cx).scope.clone();
            if !st.read(cx).jira.has_key(&key, cx) {
                let st = st.clone();
                let scope = scope.clone();
                let key = key.clone();
                window.defer(cx, move |_, cx| {
                    st.update(cx, |s, cx| {
                        let _ = s.jira.ensure_key(&scope, &key, cx);
                    });
                });
            }
            let chip = st.read(cx).jira.state(&key, cx);
            crate::jira::issue_chip(("branches.row.jira", ix), &key, &chip, scope, window, cx)
                .into_any_element()
        });
    }
    if let Some(detail) = detail {
        row = row.detail(detail);
    }
    if let Some(meta) = meta {
        row = row.meta(meta);
    }
    row
}

fn section_rows(
    list: Vec<Branch>,
    state: Entity<BranchState>,
    intent: Intent,
    cx: &App,
) -> Vec<Row> {
    list.into_iter()
        .map(|b| branch_row(b, state.clone(), intent, cx))
        .collect()
}

fn build_picker(state: Entity<BranchState>, cx: &mut App) -> Screen {
    let intent = state.read(cx).intent;
    let title = match intent {
        Intent::Delete => "Delete Branch",
        _ => "Branches",
    };
    let has_recent = state.read(cx).has_recent(cx);
    let header_state = state.clone();
    let local_state = state.clone();
    let remote_state = state.clone();
    let search_state = state.clone();
    let new_state = state.clone();
    let del_state = state.clone();
    let prune_state = state.clone();

    let mut picker = Screen::new(SCREEN_ID, title)
        .picker()
        .list_first()
        .action("vcs.checkout")
        .empty("No branches match.")
        .open_label(if intent == Intent::Delete {
            "Delete"
        } else {
            "Checkout"
        })
        .header_extra(move |refocus, window, cx| {
            let repo_scope = header_state.read(cx).repo_scope.clone();
            let switch = header_state.clone();
            let refocus = refocus.clone();
            repo_picker(
                "branches.repo",
                &repo_scope,
                false,
                move |next, window, cx| {
                    switch.update(cx, |s, cx| s.switch_repo(next, cx));
                    refocus.focus(window, cx);
                },
                window,
                cx,
            )
            .map_or_else(|| div().into_any_element(), |p| p.into_any_element())
        });
    if has_recent {
        let recent_state = state.clone();
        picker = picker.section("Recent", move |cx| {
            let list = recent_state.read(cx).recent(cx);
            section_rows(list, recent_state.clone(), intent, cx)
        });
    }
    picker
        .section("Local", move |cx| {
            let list = local_state
                .read(cx)
                .branches
                .as_ref()
                .map(|(l, _)| l.clone())
                .unwrap_or_default();
            section_rows(list, local_state.clone(), intent, cx)
        })
        .section("Remote", move |cx| {
            let list = remote_state
                .read(cx)
                .branches
                .as_ref()
                .map(|(_, r)| r.clone())
                .unwrap_or_default();
            section_rows(list, remote_state.clone(), intent, cx)
        })
        .search_rows(move |cx| {
            let list = search_state
                .read(cx)
                .branches
                .as_ref()
                .map(|(l, r)| l.iter().chain(r.iter()).cloned().collect())
                .unwrap_or_default();
            section_rows(list, search_state.clone(), intent, cx)
        })
        .screen_key("n", "New", move |window, cx| {
            let head = new_state.read(cx).head.clone();
            open_new_sheet(new_state.clone(), "HEAD".into(), head, window, cx);
        })
        .key("d", "Delete", move |row, window, cx| {
            let Some(b) = del_state.read(cx).find_by_id(&row.id) else {
                return;
            };
            match b {
                Branch::Local(l) if !l.current => {
                    delete_local(del_state.clone(), l.name, false, window, cx);
                }
                Branch::Remote(r, full) => {
                    open_delete_remote(del_state.clone(), r, full, window, cx);
                }
                Branch::Local(_) => {}
            }
        })
        .screen_key("p", "Prune", move |window, cx| {
            let (scope, repo) = {
                let s = prune_state.read(cx);
                (s.scope.clone(), s.repo.clone())
            };
            if let Some(repo) = repo {
                overlay::close(window, cx);
                sync::prune_in(scope, repo, cx);
            }
        })
        .watch(&state)
}

fn actions_screen(state: Entity<BranchState>, b: Branch, _cx: &mut App) -> Screen {
    let last = b.last();
    let sha = ui::fmt::short_sha(&last.sha, 8);
    let summary = format!("{sha} {}", last.subject);
    let title = b.full().to_string();
    let rows_state = state.clone();
    let rows_b = b.clone();
    let header_state = state.clone();
    let header_b = b.clone();
    Screen::new(ACTIONS_ID, title)
        .picker()
        .list_first()
        .header_extra(move |_, window, cx| {
            let t = theme(cx);
            let tip: SharedString = summary.clone().into();
            let scope = header_state.read(cx).scope.clone();
            let jira_chip = header_state
                .read(cx)
                .jira
                .detect_key([header_b.full(), header_b.last().subject.as_str()], cx)
                .map(|key| {
                    if !header_state.read(cx).jira.has_key(&key, cx) {
                        let st = header_state.clone();
                        let scope = scope.clone();
                        let key = key.clone();
                        window.defer(cx, move |_, cx| {
                            st.update(cx, |s, cx| {
                                let _ = s.jira.ensure_key(&scope, &key, cx);
                            });
                        });
                    }
                    let chip = header_state.read(cx).jira.state(&key, cx);
                    crate::jira::issue_chip("branches.jira", &key, &chip, scope, window, cx)
                });
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .children(jira_chip)
                .child(
                    div()
                        .id("branches.summary")
                        .test_support()
                        .max_w(theme::control::branch_max())
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::small())
                        .text_color(t.muted)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(summary.clone()),
                )
                .into_any_element()
        })
        .section("Actions", move |_| {
            let full = rows_b.full().to_string();
            let mut rows = Vec::new();
            if !rows_b.current() {
                let st = rows_state.clone();
                let b = rows_b.clone();
                rows.push(
                    Row::new("Checkout")
                        .open(move |window, cx| checkout_branch(&st, &b, window, cx)),
                );
            }
            {
                let st = rows_state.clone();
                let start = full.clone();
                let label = full.clone();
                rows.push(Row::new("New branch from here…").open(move |window, cx| {
                    open_new_sheet(st.clone(), start.clone(), label.clone(), window, cx);
                }));
            }
            match &rows_b {
                Branch::Remote(r, full) => {
                    let st = rows_state.clone();
                    let r = r.clone();
                    let full = full.clone();
                    rows.push(Row::new("Delete on Remote…").open(move |window, cx| {
                        open_delete_remote(st.clone(), r.clone(), full.clone(), window, cx);
                    }));
                }
                Branch::Local(l) => {
                    let st = rows_state.clone();
                    let name = full.clone();
                    rows.push(
                        Row::new("Set Tracking Branch…")
                            .open(move |window, cx| {
                                screen::open(track_screen(st.clone(), name.clone()), window, cx);
                            })
                            .drill({
                                let st = rows_state.clone();
                                let name = full.clone();
                                move |_, _| track_screen(st.clone(), name.clone())
                            }),
                    );
                    if l.upstream.is_some() {
                        let st = rows_state.clone();
                        let name = full.clone();
                        rows.push(Row::new("Unset Tracking Branch").open(move |window, cx| {
                            set_upstream(st.clone(), name.clone(), None, window, cx);
                        }));
                    }
                    if !l.current {
                        let st = rows_state.clone();
                        let name = full;
                        rows.push(Row::new("Delete").open(move |window, cx| {
                            delete_local(st.clone(), name.clone(), false, window, cx);
                        }));
                    }
                }
            }
            rows
        })
        .watch(&state)
}

fn track_screen(state: Entity<BranchState>, branch: String) -> Screen {
    let rows_state = state.clone();
    Screen::new(TRACK_ID, format!("Tracking branch for {branch}"))
        .picker()
        .empty("No remote branches available.")
        .open_label("Set tracking")
        .section("Remote", move |cx| {
            let remotes = rows_state
                .read(cx)
                .branches
                .as_ref()
                .map(|(_, r)| r.clone())
                .unwrap_or_default();
            remotes
                .into_iter()
                .take(200)
                .map(|r| {
                    let full = r.full().to_string();
                    let st = rows_state.clone();
                    let br = branch.clone();
                    let up = full.clone();
                    Row::new(full).open(move |window, cx| {
                        set_upstream(st.clone(), br.clone(), Some(up.clone()), window, cx);
                    })
                })
                .collect()
        })
        .watch(&state)
}

fn checkout_branch(state: &Entity<BranchState>, b: &Branch, window: &mut Window, cx: &mut App) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    overlay::close(window, cx);
    let target = match b {
        Branch::Local(b) => CheckoutTarget::Local {
            name: b.name.clone(),
        },
        Branch::Remote(b, _) => CheckoutTarget::Remote {
            remote: b.remote.clone(),
            name: b.name.clone(),
        },
    };
    checkout_in(cx, &scope, &repo, target).detach();
}

fn run_edit(
    state: Entity<BranchState>,
    edit: BranchEdit,
    then: impl FnOnce(BranchResult, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        if s.busy {
            return;
        }
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    state.update(cx, |s, cx| {
        s.busy = true;
        cx.notify();
    });
    let done = scope.edit_branch(cx, repo.clone(), edit);
    let scope_id = scope.id().clone();
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.busy = false;
                cx.notify();
            });
            if !scope_id.is_local() {
                invalidate::status_in(cx, &scope_id, &repo).detach();
            }
            match done {
                Ok(v) => then(v, window, cx),
                Err(e) => notify_error("Branch operation failed", e.to_string(), cx),
            }
        })
        .ok();
    })
    .detach();
}

fn return_to_picker(state: &Entity<BranchState>, window: &mut Window, cx: &mut App) {
    state.update(cx, BranchState::load);
    while let Some(active) = overlay::of(window, cx).and_then(|o| o.read(cx).active()) {
        if active == SCREEN_ID {
            break;
        }
        let can_back = overlay::of(window, cx).is_some_and(|o| o.read(cx).can_back());
        if !can_back {
            overlay::close(window, cx);
            break;
        }
        overlay::back(window, cx);
    }
}

fn delete_local(
    state: Entity<BranchState>,
    name: String,
    force: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    run_edit(
        state,
        BranchEdit::Delete {
            name: name.clone(),
            force,
        },
        move |r, window, cx| match r {
            BranchResult::Deleted(DeleteResult::NotMerged { commits }) => {
                open_not_merged(st, name, commits, window, cx);
            }
            BranchResult::Deleted(DeleteResult::Deleted) => {
                kernel::activity::say(format!("Deleted branch {name}"), false, cx);
                return_to_picker(&st, window, cx);
            }
            _ => return_to_picker(&st, window, cx),
        },
        window,
        cx,
    );
}

fn notify_error(title: impl Into<String>, details: String, cx: &mut App) {
    let n = Notice {
        level: Level::Error,
        title: title.into(),
        body: Some(detached_core::git::error_summary(&details)),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| a.notify_with_details(n, Some(details), cx));
}

fn set_upstream(
    state: Entity<BranchState>,
    branch: String,
    upstream: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    run_edit(
        state,
        BranchEdit::SetUpstream { branch, upstream },
        move |_, window, cx| return_to_picker(&st, window, cx),
        window,
        cx,
    );
}

fn delete_remote(
    state: &Entity<BranchState>,
    b: &RemoteBranch,
    full: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    overlay::close(window, cx);
    let (remote, name, full) = (b.remote.clone(), b.name.clone(), full.to_string());
    let activity = Activity::global(cx);
    let done = scope.edit_branch(cx, repo, BranchEdit::DeleteRemote { remote, name });
    kernel::spawn(cx, async move |cx| {
        let done = done.await;
        activity.update(cx, |a, cx| match done {
            Ok(_) => a.say(format!("Deleted {full} on the remote"), false, cx),
            Err(e) => {
                let details = e.to_string();
                let n = Notice {
                    level: Level::Error,
                    title: format!("Delete of {full} failed"),
                    body: Some(detached_core::git::error_summary(&details)),
                    ..Notice::default()
                };
                a.notify_with_details(n, Some(details), cx);
            }
        })
    })
    .detach();
}

struct NewBranchForm {
    state: Entity<BranchState>,
    start: String,
    input: Entity<InputState>,
    and_checkout: bool,
    _sub: Subscription,
}

impl NewBranchForm {
    fn new(
        state: Entity<BranchState>,
        start: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"));
        let _sub = cx.subscribe(&input, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            state,
            start,
            input,
            and_checkout: true,
            _sub,
        }
    }

    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        let (scope_id, repo, busy) = {
            let s = self.state.read(cx);
            (s.scope.id().clone(), s.repo.clone(), s.busy)
        };
        let Some(repo) = repo.filter(|_| !name.is_empty() && !busy) else {
            return;
        };
        let from = branch_before(cx, &scope_id, &repo);
        let and_checkout = self.and_checkout;
        if and_checkout {
            kernel::activity::say(format!("Creating and checking out {name}…"), false, cx);
        }
        run_edit(
            self.state.clone(),
            BranchEdit::Create {
                name: name.clone(),
                start: self.start.clone(),
                checkout: and_checkout,
            },
            move |result, window, cx| {
                kernel::activity::say(format!("Created branch {name}"), false, cx);
                if let BranchResult::Created(Some(result)) = result {
                    finish_checkout(
                        cx,
                        &scope_id,
                        &repo,
                        &name,
                        from,
                        false,
                        result.map_err(Error::Other),
                    );
                }
                overlay::close(window, cx);
            },
            window,
            cx,
        );
    }
}

fn open_new_sheet(
    state: Entity<BranchState>,
    start: String,
    label: String,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| NewBranchForm::new(state.clone(), start, window, cx));
    let focus_form = form.clone();
    let body_form = form.clone();
    let footer_form = form.clone();
    let primary_form = form.clone();
    let layer = Layer::new(
        NEW_ID,
        format!("New branch from {label}"),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let f = body_form.read(cx);
            let busy = f.state.read(cx).busy;
            let submit_form = body_form.clone();
            let toggle_form = body_form.clone();
            let name = ui::input(&f.input, cx)
                .id("branches.name")
                .aria_label("Branch name")
                .disabled(busy);
            let checkbox = Checkbox::new("branches.checkout")
                .label("Checkout branch")
                .checked(f.and_checkout)
                .on_hint_change(true, move |on: &bool, _, cx| {
                    let on = *on;
                    toggle_form.update(cx, |this, cx| {
                        this.and_checkout = on;
                        cx.notify();
                    });
                });
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::MD)
                .px(space::XL)
                .py(space::LG)
                .capture_action(move |_: &InputEnter, window, cx| {
                    submit_form.update(cx, |f, cx| f.submit(window, cx));
                    cx.stop_propagation();
                })
                .child(div().w_full().child(name))
                .child(checkbox)
                .into_any_element()
        },
    )
    .watch(&form)
    .watch(&state)
    .focus_with(move |cx| focus_form.read(cx).input.read(cx).focus_handle(cx))
    .footer(move |_, cx| {
        let f = footer_form.read(cx);
        let empty = f.input.read(cx).value().trim().is_empty();
        let busy = f.state.read(cx).busy;
        let submit_form = footer_form.clone();
        let create = ui::disabled(
            ui::primary_button("branches.create", "Create", cx)
                .role(Role::Button)
                .aria_label("Create")
                .map(|b| match busy || empty {
                    true => b.opacity(0.5),
                    false => b.on_hint_click(move |_, window, cx| {
                        submit_form.update(cx, |f, cx| f.submit(window, cx));
                    }),
                }),
            busy || empty,
        )
        .test_support();
        let cancel = ui::button("branches.cancel", "Cancel", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Cancel")
            .on_hint_click(|_, window, cx| overlay::back(window, cx));
        div()
            .px(space::XL)
            .py(space::MD)
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(space::MD)
            .child(cancel)
            .child(create)
            .into_any_element()
    })
    .primary(move |window, cx| primary_form.update(cx, |f, cx| f.submit(window, cx)));
    if let Some(overlay) = overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

struct ConfirmFocus {
    cancel: FocusHandle,
    confirm: FocusHandle,
}

fn confirm_focus(cx: &mut App) -> Entity<ConfirmFocus> {
    cx.new(|cx| ConfirmFocus {
        cancel: cx.focus_handle().tab_index(0).tab_stop(true),
        confirm: cx.focus_handle().tab_index(0).tab_stop(true),
    })
}

fn open_not_merged(
    state: Entity<BranchState>,
    name: String,
    commits: Vec<CommitSummary>,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = confirm_focus(cx);
    let focus_init = focus.clone();
    let footer_focus = focus.clone();
    let body_name = name.clone();
    let force_name = name.clone();
    let force_state = state.clone();
    let layer = Layer::new(
        NOT_MERGED_ID,
        format!("{name} is not fully merged"),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let t = theme(cx);
            let rows = commits.iter().enumerate().map(|(i, c)| {
                let sha = ui::fmt::short_sha(&c.sha, 8);
                let subject_tip: SharedString = c.subject.clone().into();
                let author_tip: SharedString = c.author.clone().into();
                div()
                    .id(("branches.commit", i))
                    .test_support()
                    .aria_label(format!("{sha} {} {}", c.subject, c.author))
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(space::SM)
                    .text_size(text::small())
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_color(t.muted)
                            .child(sha.to_string()),
                    )
                    .child(
                        div()
                            .id(("branches.subject", i))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tooltip(move |window, cx| {
                                Tooltip::new(subject_tip.clone()).build(window, cx)
                            })
                            .child(c.subject.clone()),
                    )
                    .child(
                        div()
                            .id(("branches.author", i))
                            .test_support()
                            .flex_none()
                            .min_w_0()
                            .max_w(theme::repos::author_max())
                            .truncate()
                            .text_color(t.muted)
                            .tooltip(move |window, cx| {
                                Tooltip::new(author_tip.clone()).build(window, cx)
                            })
                            .child(c.author.clone()),
                    )
            });
            div()
                .min_w_0()
                .px(space::XL)
                .py(space::MD)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(div().text_color(t.muted).child(format!(
                    "These commits are only on {body_name}; deleting it loses them:"
                )))
                .child(
                    div()
                        .id("branches.commits")
                        .border_1()
                        .border_color(t.line)
                        .rounded(radius::WIDGET)
                        .px(space::MD)
                        .py(space::SM)
                        .children(rows),
                )
                .into_any_element()
        },
    )
    .watch(&state)
    .focus_with(move |cx| focus_init.read(cx).cancel.clone())
    .footer(move |_, cx| {
        let t = theme(cx);
        let busy = force_state.read(cx).busy;
        let f = footer_focus.read(cx);
        let cancel = ui::button("branches.cancel", "Cancel", cx)
            .test_support()
            .track_focus(&f.cancel)
            .focus(|s| s.border_color(t.selected_ring))
            .role(Role::Button)
            .aria_label("Cancel")
            .on_hint_click(|_, window, cx| overlay::back(window, cx))
            .on_key_down(|e, window, cx| {
                if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                    overlay::back(window, cx);
                    cx.stop_propagation();
                }
            });
        let st = force_state.clone();
        let n = force_name.clone();
        let st_key = force_state.clone();
        let n_key = force_name.clone();
        let force = ui::disabled(
            ui::button("branches.force", "Delete anyway", cx)
                .text_color(t.error)
                .focus(|s| s.border_color(t.selected_ring))
                .role(Role::Button)
                .aria_label("Delete anyway")
                .map(|b| match busy {
                    true => b.opacity(0.5),
                    false => b
                        .on_hint_click(move |_, window, cx| {
                            delete_local(st.clone(), n.clone(), true, window, cx);
                        })
                        .on_key_down(move |e, window, cx| {
                            if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                                delete_local(st_key.clone(), n_key.clone(), true, window, cx);
                                cx.stop_propagation();
                            }
                        }),
                }),
            busy,
        )
        .test_support()
        .track_focus(&f.confirm);
        div()
            .px(space::XL)
            .py(space::MD)
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(space::MD)
            .child(cancel)
            .child(force)
            .into_any_element()
    });
    if let Some(overlay) = overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

fn open_delete_remote(
    state: Entity<BranchState>,
    b: RemoteBranch,
    full: String,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = confirm_focus(cx);
    let focus_init = focus.clone();
    let footer_focus = focus.clone();
    let title = format!("Delete {} on {}?", b.name, b.remote);
    let body_full = full.clone();
    let layer = Layer::new(
        DELETE_REMOTE_ID,
        title,
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            div()
                .px(space::XL)
                .py(space::LG)
                .text_color(theme(cx).muted)
                .child(format!("This deletes {body_full} on the remote."))
                .into_any_element()
        },
    )
    .watch(&state)
    .focus_with(move |cx| focus_init.read(cx).cancel.clone())
    .footer(move |_, cx| {
        let t = theme(cx);
        let f = footer_focus.read(cx);
        let busy = state.read(cx).busy;
        let cancel = ui::button("branches.cancel", "Cancel", cx)
            .test_support()
            .track_focus(&f.cancel)
            .focus(|s| s.border_color(t.selected_ring))
            .role(Role::Button)
            .aria_label("Cancel")
            .on_hint_click(|_, window, cx| overlay::back(window, cx))
            .on_key_down(|e, window, cx| {
                if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                    overlay::back(window, cx);
                    cx.stop_propagation();
                }
            });
        let st = state.clone();
        let rb = b.clone();
        let full_click = full.clone();
        let st_key = state.clone();
        let rb_key = b.clone();
        let full_key = full.clone();
        let confirm = ui::disabled(
            ui::button("branches.confirm", "Delete on remote", cx)
                .text_color(t.error)
                .focus(|s| s.border_color(t.selected_ring))
                .role(Role::Button)
                .aria_label("Delete on remote")
                .map(|b| match busy {
                    true => b.opacity(0.5),
                    false => b
                        .on_hint_click(move |_, window, cx| {
                            delete_remote(&st, &rb, &full_click, window, cx)
                        })
                        .on_key_down(move |e, window, cx| {
                            if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                                delete_remote(&st_key, &rb_key, &full_key, window, cx);
                                cx.stop_propagation();
                            }
                        }),
                }),
            busy,
        )
        .test_support()
        .track_focus(&f.confirm);
        div()
            .px(space::XL)
            .py(space::MD)
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(space::MD)
            .child(cancel)
            .child(confirm)
            .into_any_element()
    });
    if let Some(overlay) = overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}
