//! The top bar's branch widget and its popup: check out, create, delete and track branches.

use std::ops::Range;
use std::rc::Rc;

use detached_core::error::Error;
use detached_core::types::{CommitSummary, DeleteResult, LocalBranch, RemoteBranch};
use gpui_kit::base::{ElementExt, ObservedElement, TestSupportExt};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Enter, Escape, InputEvent, InputState, MoveDown, MoveRight, MoveUp,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Action, AnyElement, AnyView, App, AppContext, BoxShadow, Context, Div, Entity, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseMoveEvent, ParentElement,
    Pixels, Point, Render, Role, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, relative, transparent_black, uniform_list,
};

use super::api::{branch_before, checkout_in, finish_checkout};
use super::{CheckoutTarget, State, caret, say, sync, widget};
use crate::util::fuzzy;
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, Scope};
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use ui::key_hints::{HintChange, HintClick};
use ui::{self, Icon, RepoScope, radius, text, theme, theme::mono};

/// What the popup was opened for; a new intent mounts a new popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Checkout,
    New,
    Delete,
}

/// None closes it.
pub fn open(intent: Option<Intent>, cx: &mut App) {
    State::global(cx).update(cx, |s, cx| {
        s.branches = intent.map(|i| (i, None));
        cx.notify();
    });
}

/// Opens the popup pinned to `repo` (or following `session_current()` when `None`).
pub fn open_for(intent: Intent, repo: Option<String>, cx: &mut App) {
    State::global(cx).update(cx, |s, cx| {
        s.branches = Some((intent, repo));
        cx.notify();
    });
}

/// The branch widget; disabled with no current repo.
pub fn branches(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let state = State::global(cx);
        let _subscriptions = vec![
            Workspace::observe(cx, |this: &mut Widget, cx| {
                if this.open.as_ref().is_some_and(|(_, _, popup)| {
                    popup.read(cx).scope.id() != Workspace::get(cx).scope().id()
                }) {
                    open(None, cx);
                }
                cx.notify();
            }),
            cx.observe_in(&state, window, |this: &mut Widget, _, window, cx| {
                this.sync(window, cx)
            }),
        ];
        Widget {
            open: None,
            _subscriptions,
        }
    })
    .into()
}

struct Widget {
    open: Option<(Intent, Option<String>, Entity<Popup>)>,
    _subscriptions: Vec<Subscription>,
}

impl Widget {
    /// Mounts a fresh popup when the intent or target repo changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = State::global(cx).read(cx).branches.clone();
        let shown = self.open.as_ref().map(|(i, r, _)| (*i, r.clone()));
        if shown != target {
            self.open = target.map(|(i, r)| {
                let popup = cx.new(|cx| Popup::new(i, r.clone(), window, cx));
                (i, r, popup)
            });
            cx.notify();
        }
    }
}

impl Render for Widget {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let current = w.session_current();
        let st = current
            .and_then(|p| Repo::get(cx, p))
            .and_then(Repo::status);
        let repo_name = (w.session_repos().len() > 1)
            .then(|| current.map(|p| w.name_of(p).to_owned()))
            .flatten();
        let label = st.map_or("—".to_string(), |st| {
            let head = st.head.as_deref().map_or("?", |h| h.get(..8).unwrap_or(h));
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
        let trigger = widget("branches", "Branches", aria, self.open.is_some(), cx)
            .max_w(theme::control::branch_max())
            .map(|b| match current.is_some() {
                false => b.opacity(0.5),
                true => b.on_hint_click(cx.listener(|this, _, window, cx| {
                    let shown = State::global(cx).read(cx).branches.is_some();
                    open((!shown).then_some(Intent::Checkout), cx);
                    this.sync(window, cx);
                })),
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_color(t.accent)
                    .child(Icon::Branch.size(theme::control::ICON)),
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
            .children(counts.into_iter().map(|c| {
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(c)
            }))
            .child(caret(cx));
        let content = self.open.as_ref().map(|o| o.2.clone().into_any_element());
        ui::popup(
            "branches",
            trigger,
            content,
            |_, cx| open(None, cx),
            window,
            cx,
        )
        .into_any_element()
    }
}

#[derive(Clone)]
enum Branch {
    Local(LocalBranch),
    /// With its `remote/name`.
    Remote(RemoteBranch, String),
}

impl Branch {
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

#[derive(Clone)]
enum Item {
    Header(&'static str),
    New,
    Prune,
    /// With the chars the query matched.
    Branch(Branch, Vec<usize>),
}

#[derive(Clone)]
enum Sub {
    List,
    Menu(Branch),
    New {
        start: String,
        label: String,
    },
    /// Picks the upstream of this local branch.
    Track(String),
    NotMerged {
        name: String,
        commits: Vec<CommitSummary>,
    },
    DeleteRemote(RemoteBranch, String),
}

#[derive(Clone, Copy)]
enum Entry {
    Checkout,
    NewFrom,
    DeleteRemote,
    Track,
    Untrack,
    Delete,
}

fn menu(b: &Branch) -> Vec<(String, Entry)> {
    let mut out = vec![];
    if !b.current() {
        out.push(("Checkout".into(), Entry::Checkout));
    }
    out.push((format!("New Branch from '{}'…", b.full()), Entry::NewFrom));
    match b {
        Branch::Remote(..) => out.push(("Delete on Remote…".into(), Entry::DeleteRemote)),
        Branch::Local(l) => {
            out.push(("Set Tracking Branch…".into(), Entry::Track));
            if l.upstream.is_some() {
                out.push(("Unset Tracking Branch".into(), Entry::Untrack));
            }
            if !l.current {
                out.push(("Delete".into(), Entry::Delete));
            }
        }
    }
    out
}

/// What an act leads to once it worked.
enum Next {
    List,
    Close,
    Go(Sub),
}

struct Popup {
    scope: Scope,
    repo_scope: RepoScope,
    repo: Option<String>,
    intent: Intent,
    head: String,
    load_seq: u64,
    focus: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    branches: Option<(Vec<Branch>, Vec<Branch>)>,
    error: Option<String>,
    query: Entity<InputState>,
    items: Rc<Vec<Item>>,
    sel: usize,
    scroll: UniformListScrollHandle,
    /// Where the pointer last moved: content scrolled under a resting pointer does not select.
    mouse: Option<Point<Pixels>>,
    /// The query an Enter before the load was for; typing drops it.
    pending: Option<SharedString>,
    sub: Sub,
    /// The selection in the menu and track views.
    menu_sel: usize,
    /// The new branch's name, or the track view's query.
    text: Entity<InputState>,
    and_checkout: bool,
    focus_on_mount: bool,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

fn head_branch(scope: &Scope, repo: Option<&str>, cx: &App) -> String {
    repo.and_then(|r| Repo::get_in(cx, scope.id(), r)?.status()?.branch.clone())
        .unwrap_or_else(|| "HEAD".into())
}

impl Popup {
    fn new(
        intent: Intent,
        repo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repo_scope = match repo {
            Some(path) => RepoScope::Pinned(path),
            None => RepoScope::Follow,
        };
        let repo = repo_scope.resolve(w).map(String::from);
        let head = head_branch(&scope, repo.as_deref(), cx);
        let placeholder = match intent {
            Intent::Delete => "Delete branch…",
            _ => "Search branches",
        };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let text = cx.new(|cx| InputState::new(window, cx));
        let _subscriptions = vec![
            cx.subscribe(&query, |this, query, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    if this.pending != Some(query.read(cx).value()) {
                        this.pending = None;
                    }
                    this.relist(cx);
                }
            }),
            cx.subscribe(&text, |this, _, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.menu_sel = 0;
                    cx.notify();
                }
            }),
        ];
        let mut this = Popup {
            scope,
            repo_scope,
            repo,
            intent,
            head: head.clone(),
            load_seq: 0,
            focus: cx.focus_handle(),
            cancel: cx.focus_handle().tab_index(0).tab_stop(true),
            confirm: cx.focus_handle().tab_index(0).tab_stop(true),
            branches: None,
            error: None,
            query,
            items: Rc::default(),
            sel: 0,
            scroll: UniformListScrollHandle::new(),
            mouse: None,
            pending: None,
            sub: Sub::List,
            menu_sel: 0,
            text,
            and_checkout: true,
            focus_on_mount: true,
            busy: false,
            _subscriptions,
        };
        let sub = match intent {
            Intent::New => Sub::New {
                start: "HEAD".into(),
                label: head,
            },
            _ => Sub::List,
        };
        this.go(sub, window, cx);
        this.load(window, cx);
        this
    }

    fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.sub {
            _ if self.repo.is_none() => window.focus(&self.focus, cx),
            Sub::List => self.query.update(cx, |s, cx| s.focus(window, cx)),
            Sub::New { .. } | Sub::Track(_) => self.text.update(cx, |s, cx| s.focus(window, cx)),
            Sub::NotMerged { .. } | Sub::DeleteRemote(..) => window.focus(&self.cancel, cx),
            Sub::Menu(_) => window.focus(&self.focus, cx),
        }
    }

    fn switch_repo(&mut self, next: RepoScope, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            self.focus_current(window, cx);
            return;
        }
        let prev = self.repo.clone();
        self.repo_scope = next;
        let repo = self
            .repo_scope
            .resolve(Workspace::get(cx))
            .map(String::from);
        if repo == prev {
            self.focus_current(window, cx);
            return;
        }
        self.repo = repo;
        self.head = head_branch(&self.scope, self.repo.as_deref(), cx);
        self.branches = None;
        self.error = None;
        self.items = Rc::default();
        self.sel = 0;
        self.pending = None;
        let sub = match self.intent {
            Intent::New => Sub::New {
                start: "HEAD".into(),
                label: self.head.clone(),
            },
            _ => Sub::List,
        };
        self.go(sub, window, cx);
        self.load(window, cx);
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        self.load_seq += 1;
        let seq = self.load_seq;
        let done = self.scope.branches(cx, repo);
        cx.spawn_in(window, async move |this, cx| {
            let loaded = done.await;
            this.update_in(cx, |this, window, cx| {
                if this.load_seq != seq {
                    return;
                }
                match loaded {
                    Ok(b) => {
                        let local = b.local.into_iter().map(Branch::Local).collect();
                        let remote = b.remote.into_iter().map(|r| {
                            let full = format!("{}/{}", r.remote, r.name);
                            Branch::Remote(r, full)
                        });
                        this.branches = Some((local, remote.collect()));
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                this.relist(cx);
                if this.branches.is_some()
                    && this.pending.take().is_some()
                    && let Some(it) = this.items.get(this.sel).cloned()
                {
                    this.choose(it, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Rebuilds the list and selects its first item.
    fn relist(&mut self, cx: &mut Context<Self>) {
        let mut out = vec![];
        if let Some((local, remote)) = &self.branches {
            let query = self.query.read(cx).value();
            if query.is_empty() && self.intent != Intent::Delete {
                out.extend([Item::New, Item::Prune]);
            }
            let hits = |list: &[Branch]| {
                let hits = fuzzy::filter(list, &query, Branch::full).into_iter();
                hits.map(|h| Item::Branch(h.item.clone(), h.indices))
                    .collect::<Vec<_>>()
            };
            let mut section = |label, list: Vec<Item>| {
                if !list.is_empty() {
                    out.push(Item::Header(label));
                    out.extend(list);
                }
            };
            let locals = hits(local);
            if query.is_empty() {
                let state = State::global(cx).read(cx);
                let recent = self
                    .repo
                    .as_ref()
                    .and_then(|repo| state.recent.get(&(self.scope.id().clone(), repo.clone())));
                let recent = recent.into_iter().flatten().filter_map(|name| {
                    locals.iter().find(
                        |it| matches!(it, Item::Branch(b, _) if b.full() == name && !b.current()),
                    )
                });
                section("RECENT", recent.cloned().collect());
            }
            section("LOCAL", locals);
            section("REMOTE", hits(remote));
        }
        self.items = Rc::new(out);
        self.sel = self
            .items
            .iter()
            .position(|it| !matches!(it, Item::Header(_)))
            .unwrap_or(0);
        cx.notify();
    }

    fn go(&mut self, sub: Sub, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_sel = 0;
        match &sub {
            _ if self.repo.is_none() => window.focus(&self.focus, cx),
            Sub::List => self.query.update(cx, |s, cx| s.focus(window, cx)),
            Sub::New { .. } | Sub::Track(_) => self.text.update(cx, |s, cx| {
                let placeholder = match sub {
                    Sub::Track(_) => "Remote branch",
                    _ => "Branch name",
                };
                s.set_placeholder(placeholder, window, cx);
                s.set_value("", window, cx);
                s.focus(window, cx);
            }),
            Sub::NotMerged { .. } | Sub::DeleteRemote(..) => window.focus(&self.cancel, cx),
            Sub::Menu(_) => window.focus(&self.focus, cx),
        }
        self.sub = sub;
        cx.notify();
    }

    /// The popup's one key handler; false lets the key through.
    fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let d = match key {
            "up" => -1,
            "down" => 1,
            _ => 0,
        };
        let clamp =
            |sel: usize, len: usize| sel.saturating_add_signed(d).min(len.saturating_sub(1));
        match self.sub.clone() {
            Sub::List if key == "escape" => open(None, cx),
            _ if key == "escape" && self.intent == Intent::New => open(None, cx),
            _ if key == "escape" => self.go(Sub::List, window, cx),
            Sub::List => {
                let it = self.items.get(self.sel).cloned();
                if d != 0 {
                    self.step(d);
                } else if key == "enter" && self.branches.is_none() {
                    self.pending = Some(self.query.read(cx).value());
                } else if key == "enter"
                    && let Some(it) = it
                {
                    self.choose(it, window, cx);
                } else if key == "right"
                    && let Some(Item::Branch(b, _)) = it
                {
                    self.go(Sub::Menu(b), window, cx);
                } else {
                    return false;
                }
            }
            Sub::Menu(b) => {
                let entries = menu(&b);
                if d != 0 {
                    self.menu_sel = clamp(self.menu_sel, entries.len());
                } else if key == "enter" {
                    if let Some(&(_, e)) = entries.get(self.menu_sel) {
                        self.run(b, e, window, cx);
                    }
                } else if key == "left" {
                    self.go(Sub::List, window, cx);
                } else {
                    return false;
                }
            }
            Sub::Track(branch) => {
                let (tracking, _) = self.tracking(cx);
                if d != 0 {
                    self.menu_sel = clamp(self.menu_sel, tracking.len());
                } else if key == "enter"
                    && let Some((full, _)) = tracking.into_iter().nth(self.menu_sel)
                {
                    self.set_upstream(branch, Some(full), window, cx);
                } else {
                    return false;
                }
            }
            Sub::New { start, .. } if key == "enter" => self.create(start, window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Moves to the next item that is not a header, without wrapping.
    fn step(&mut self, d: isize) {
        let item = |i: &usize| !matches!(self.items[*i], Item::Header(_));
        let next = match d {
            1 => (self.sel + 1..self.items.len()).find(item),
            _ => (0..self.sel).rev().find(item),
        };
        if let Some(i) = next {
            self.sel = i;
            self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    fn choose(&mut self, it: Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        match it {
            Item::Header(_) => {}
            Item::New => {
                let label = self.head.clone();
                let start = "HEAD".into();
                self.go(Sub::New { start, label }, window, cx);
            }
            Item::Prune => {
                open(None, cx);
                sync::prune_in(self.scope.clone(), repo, cx);
            }
            Item::Branch(Branch::Local(b), _) if self.intent == Intent::Delete => {
                self.del(b.name, false, window, cx)
            }
            Item::Branch(Branch::Remote(b, full), _) if self.intent == Intent::Delete => {
                self.go(Sub::DeleteRemote(b, full), window, cx)
            }
            Item::Branch(b, _) if b.current() => self.go(Sub::Menu(b), window, cx),
            Item::Branch(b, _) => self.checkout(&b, cx),
        }
    }

    fn run(&mut self, b: Branch, e: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let full = b.full().to_string();
        match (e, b) {
            (Entry::Checkout, b) => self.checkout(&b, cx),
            (Entry::NewFrom, _) => {
                let label = full.clone();
                self.go(Sub::New { start: full, label }, window, cx)
            }
            (Entry::DeleteRemote, Branch::Remote(b, full)) => {
                self.go(Sub::DeleteRemote(b, full), window, cx)
            }
            (Entry::Track, _) => self.go(Sub::Track(full), window, cx),
            (Entry::Untrack, _) => self.set_upstream(full, None, window, cx),
            (Entry::Delete, _) => self.del(full, false, window, cx),
            (Entry::DeleteRemote, Branch::Local(_)) => {}
        }
    }

    fn checkout(&self, b: &Branch, cx: &mut App) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        open(None, cx);
        let target = match b {
            Branch::Local(b) => CheckoutTarget::Local {
                name: b.name.clone(),
            },
            Branch::Remote(b, _) => CheckoutTarget::Remote {
                remote: b.remote.clone(),
                name: b.name.clone(),
            },
        };
        checkout_in(cx, &self.scope, &repo, target).detach();
    }

    fn act(
        &mut self,
        edit: BranchEdit,
        then: impl FnOnce(BranchResult, &mut App) -> Next + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        self.busy = true;
        cx.notify();
        let done = self.scope.edit_branch(cx, repo.clone(), edit);
        let scope = self.scope.id().clone();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            cx.update(|window, cx| {
                let next = match done {
                    Ok(v) => Some(then(v, cx)),
                    Err(e) => {
                        let details = e.to_string();
                        let n = Notice {
                            level: Level::Error,
                            title: "Branch operation failed".into(),
                            body: Some(detached_core::git::error_summary(&details)),
                            ..Notice::default()
                        };
                        Activity::global(cx)
                            .update(cx, |a, cx| a.notify_with_details(n, Some(details), cx));
                        None
                    }
                };
                if !scope.is_local() {
                    invalidate::status_in(cx, &scope, &repo).detach();
                }
                this.update(cx, |this, cx| {
                    this.busy = false;
                    match next {
                        Some(Next::Go(sub)) => this.go(sub, window, cx),
                        Some(Next::Close) => open(None, cx),
                        Some(Next::List) => {
                            this.go(Sub::List, window, cx);
                            this.load(window, cx);
                        }
                        None => cx.notify(),
                    }
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    fn create(&mut self, start: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.text.read(cx).value().trim().to_string();
        let Some(repo) = self.repo.clone().filter(|_| !name.is_empty() && !self.busy) else {
            return;
        };
        let scope = self.scope.id().clone();
        let from = branch_before(cx, &scope, &repo);
        if self.and_checkout {
            say(format!("Creating and checking out {name}…"), false, cx);
        }
        self.act(
            BranchEdit::Create {
                name: name.clone(),
                start,
                checkout: self.and_checkout,
            },
            move |result, cx| {
                say(format!("Created branch {name}"), false, cx);
                if let BranchResult::Created(Some(result)) = result {
                    finish_checkout(
                        cx,
                        &scope,
                        &repo,
                        &name,
                        from,
                        false,
                        result.map_err(Error::Other),
                    );
                }
                Next::Close
            },
            window,
            cx,
        );
    }

    fn del(&mut self, name: String, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.act(
            BranchEdit::Delete {
                name: name.clone(),
                force,
            },
            move |r, cx| match r {
                BranchResult::Deleted(DeleteResult::NotMerged { commits }) => {
                    Next::Go(Sub::NotMerged { name, commits })
                }
                BranchResult::Deleted(DeleteResult::Deleted) => {
                    say(format!("Deleted branch {name}"), false, cx);
                    Next::List
                }
                _ => Next::List,
            },
            window,
            cx,
        );
    }

    fn set_upstream(
        &mut self,
        branch: String,
        upstream: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.act(
            BranchEdit::SetUpstream { branch, upstream },
            |_, _| Next::List,
            window,
            cx,
        );
    }

    fn delete_remote(&self, b: &RemoteBranch, full: &str, cx: &mut App) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        open(None, cx);
        let (remote, name, full) = (b.remote.clone(), b.name.clone(), full.to_string());
        let activity = Activity::global(cx);
        let done = self
            .scope
            .edit_branch(cx, repo, BranchEdit::DeleteRemote { remote, name });
        cx.spawn(async move |cx| {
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

    /// The remote branches matching the track view's query, at most 200.
    fn tracking(&self, cx: &App) -> (Vec<(String, Vec<usize>)>, bool) {
        let Some((_, remote)) = &self.branches else {
            return (vec![], false);
        };
        let query = self.text.read(cx).value();
        let mut hits = fuzzy::filter(remote, &query, Branch::full).into_iter();
        let rows = (&mut hits)
            .take(200)
            .map(|h| (h.item.full().to_string(), h.indices))
            .collect();
        (rows, hits.next().is_some())
    }

    /// A 28px row of the list, or with `menu` of the menu or track view; the pointer selects it
    /// when it really moves, not when content scrolls under it.
    fn item(
        &self,
        id: &'static str,
        i: usize,
        menu: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        let selected = i == if menu { self.menu_sel } else { self.sel };
        let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring)
            .spread_radius(px(1.))
            .inset();
        div()
            .id((id, i))
            .test_support()
            .flex()
            .items_center()
            .gap(ui::space::MD)
            .h(ui::theme::control::height())
            .mx(ui::space::MD)
            .pl(ui::space::MD)
            .pr(ui::space::MD)
            .rounded(radius::ITEM)
            .when(selected, |d| d.bg(t.popover_selected).shadow(vec![ring]))
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let sel = if menu {
                    &mut this.menu_sel
                } else {
                    &mut this.sel
                };
                if this.mouse.replace(e.position) != Some(e.position) && *sel != i {
                    *sel = i;
                    cx.notify();
                }
            }))
    }

    fn row(&self, i: usize, it: &Item, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let selected = i == self.sel;
        let row = self
            .item("branches.row", i, false, cx)
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if let Some(it) = this.items.get(i).cloned() {
                    this.choose(it, window, cx);
                }
            }));
        let fixed = |row: ObservedElement<Stateful<Div>>, icon: Icon, label: &'static str| {
            row.aria_label(label)
                .child(icon.size(px(14.)))
                .child(div().flex_1().min_w_0().child(label))
        };
        let row = match it {
            Item::Header(label) => {
                return div()
                    .id(("branches.row", i))
                    .test_support()
                    .aria_label(*label)
                    .flex()
                    .items_end()
                    .h(ui::theme::control::height())
                    .px(ui::space::XL)
                    .pb(ui::space::SM)
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .child(*label)
                    .into_any_element();
            }
            Item::New => fixed(row, Icon::Plus, "New Branch…"),
            Item::Prune => fixed(row, Icon::Minus, "Prune Remote Branches"),
            Item::Branch(b, hits) => {
                let current = b.current();
                let local = match b {
                    Branch::Local(l) => Some(l),
                    Branch::Remote(..) => None,
                };
                let menu = b.clone();
                row.aria_label(b.full().to_string())
                    .child(
                        div()
                            .flex()
                            .when(current, |d| d.text_color(t.accent))
                            .child(Icon::Branch.size(px(14.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(current, |d| {
                                d.text_color(t.accent).font_weight(FontWeight::BOLD)
                            })
                            .child(ui::highlighted(b.full().to_string(), hits, cx)),
                    )
                    .when_some(local, |row, l| {
                        let counts = [("↑", l.ahead), ("↓", l.behind)].into_iter();
                        let counts = counts.filter(|(_, n)| *n > 0);
                        row.when_some(l.upstream.clone(), |row, up| row.aria_description(up))
                            .when(l.upstream_gone, |row| {
                                let gone = ui::badge("gone", transparent_black(), cx)
                                    .border_1()
                                    .border_color(t.warning)
                                    .text_color(t.warning);
                                let tip = |window: &mut Window, cx: &mut App| {
                                    Tooltip::new("Upstream branch is gone").build(window, cx)
                                };
                                row.child(gone.id("gone").tooltip(tip))
                            })
                            .children(counts.map(|(a, n)| div().child(format!("{a}{n}"))))
                            .children(l.upstream.clone().map(|up| {
                                div()
                                    .max_w(px(140.))
                                    .truncate()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(up)
                            }))
                    })
                    .child(
                        ui::titled(
                            ui::icon_button("actions", Icon::Chevron.size(px(12.)), cx),
                            "Actions",
                        )
                        .test_support()
                        .h(px(20.))
                        .min_w(px(20.))
                        .when(!selected, |b| b.invisible())
                        .on_hint_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.go(Sub::Menu(menu.clone()), window, cx);
                            },
                        )),
                    )
            }
        };
        row.into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let n = self.items.len();
        let body = if let Some(e) = &self.error {
            pad(e.clone(), cx).text_color(t.error).into_any_element()
        } else if self.branches.is_none() {
            pad("Loading…", cx).into_any_element()
        } else if n == 0 {
            pad("No branches match.", cx)
                .id("branches.empty")
                .test_support()
                .aria_label("No branches match.")
                .into_any_element()
        } else {
            let items = self.items.clone();
            uniform_list(
                "branches.rows",
                n,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    // A list item is laid out on its own, so it takes the width itself.
                    let row = |i| div().w_full().child(this.row(i, &items[i], cx));
                    range.map(row).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_initial()
            .h(px(n.min(16) as f32 * 28.))
            .min_h_0()
            .into_any_element()
        };
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .child(search(&self.query, "branches.query", cx))
            .child(body)
            .into_any_element()
    }

    fn menu_view(&self, b: &Branch, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let last = b.last();
        let sha = last.sha.get(..8).unwrap_or(&last.sha);
        let back = ui::icon_button("branches.back", "‹", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Back")
            .on_hint_click(cx.listener(|this, _, window, cx| this.go(Sub::List, window, cx)));
        let summary = format!("{sha} {}", last.subject);
        let summary_tip: SharedString = summary.clone().into();
        let head = title(
            Some(back.into_any_element()),
            b.full().to_string(),
            Some(
                div()
                    .id("branches.summary")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .tooltip(move |window, cx| Tooltip::new(summary_tip.clone()).build(window, cx))
                    .child(summary)
                    .into_any_element(),
            ),
        );
        let entries = menu(b).into_iter().enumerate().map(|(i, (label, e))| {
            let (b, tip) = (b.clone(), SharedString::from(label.clone()));
            self.item("branches.menu", i, true, cx)
                .aria_label(label.clone())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_hint_click(
                    cx.listener(move |this, _, window, cx| this.run(b.clone(), e, window, cx)),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
        });
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .child(head)
            .child(
                div()
                    .id("branches.menu.list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(entries),
            )
            .into_any_element()
    }

    fn new_view(&self, start: &str, label: &str, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.text.read(cx).value().trim().is_empty();
        let start = start.to_string();
        let create =
            ui::primary_button("branches.create", "Create", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Create")
                .map(|b| match self.busy || empty {
                    true => b.opacity(0.5),
                    false => b.on_hint_click(cx.listener(move |this, _, window, cx| {
                        this.create(start.clone(), window, cx)
                    })),
                });
        let checkbox = Checkbox::new("branches.checkout")
            .label("Checkout branch")
            .checked(self.and_checkout)
            .on_hint_change(
                true,
                cx.listener(|this, on: &bool, _, cx| {
                    this.and_checkout = *on;
                    cx.notify();
                }),
            );
        let name = ui::input(&self.text, cx)
            .id("branches.name")
            .aria_label("Branch name")
            .disabled(self.busy);
        div()
            .flex()
            .flex_col()
            .child(title(None, format!("New branch from {label}"), None))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(ui::space::MD)
                    .px(ui::space::XL)
                    .py(ui::space::SM)
                    .child(div().w_full().child(Styled::h(name, px(34.))))
                    .child(checkbox)
                    .child(create),
            )
            .into_any_element()
    }

    fn track_view(&self, branch: &str, cx: &mut Context<Self>) -> AnyElement {
        let (tracks, limited) = self.tracking(cx);
        let rows = tracks
            .into_iter()
            .enumerate()
            .map(|(i, (full, hits))| {
                let (b, up) = (branch.to_string(), full.clone());
                self.item("branches.track", i, true, cx)
                    .aria_label(full.clone())
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        this.set_upstream(b.clone(), Some(up.clone()), window, cx)
                    }))
                    .child(Icon::Branch.size(px(14.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(ui::highlighted(full, &hits, cx)),
                    )
            })
            .collect::<Vec<_>>();
        let query = self.text.read(cx).value();
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .child(title(None, format!("Tracking branch for {branch}"), None))
            .child(search(&self.text, "branches.remote", cx))
            .when(rows.is_empty(), |d| {
                let message = if query.trim().is_empty() {
                    "No remote branches available."
                } else {
                    "No remote branches match the filter."
                };
                d.child(pad(message, cx))
                    .when(!query.trim().is_empty(), |d| {
                        d.child(
                            ui::quiet_button("branches.track.clear", "Clear filter", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(cx.listener(|this, _, window, cx| {
                                    this.text.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                        input.focus(window, cx);
                                    });
                                    this.menu_sel = 0;
                                    cx.notify();
                                })),
                        )
                    })
            })
            .when(limited, |d| {
                d.child(pad(
                    "Showing the first 200 matches. Refine the filter for more.",
                    cx,
                ))
            })
            .child(
                div()
                    .id("branches.tracks")
                    .flex_1()
                    .min_h_0()
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn not_merged_view(
        &self,
        name: &str,
        commits: &[CommitSummary],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let rows = commits.iter().enumerate().map(|(i, c)| {
            let sha = c.sha.get(..8).unwrap_or(&c.sha);
            let subject_tip: SharedString = c.subject.clone().into();
            let author_tip: SharedString = c.author.clone().into();
            div()
                .id(("branches.commit", i))
                .test_support()
                .aria_label(format!("{sha} {} {}", c.subject, c.author))
                .flex()
                .min_w_0()
                .overflow_hidden()
                .gap(ui::space::SM)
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
        let n = name.to_string();
        let force =
            danger("branches.force", "Delete anyway", &self.confirm, cx).map(|b| match self.busy {
                true => b.opacity(0.5),
                false => b.on_hint_click(
                    cx.listener(move |this, _, window, cx| this.del(n.clone(), true, window, cx)),
                ),
            });
        let body = div()
            .min_w_0()
            .px(ui::space::XL)
            .py(ui::space::SM)
            .flex()
            .flex_col()
            .gap(ui::space::SM)
            .child(div().text_color(t.muted).child(format!(
                "These commits are only on {name}; deleting it loses them:"
            )))
            .child(
                div()
                    .id("branches.commits")
                    .border_1()
                    .border_color(t.line)
                    .rounded(radius::WIDGET)
                    .px(ui::space::MD)
                    .py(ui::space::SM)
                    .children(rows),
            );
        let footer = div()
            .px(ui::space::XL)
            .py(ui::space::SM)
            .child(buttons(cancel(&self.cancel, cx), force))
            .into_any_element();
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(title(None, format!("{name} is not fully merged"), None))
            .child(ui::pinned(body, footer, cx))
            .into_any_element()
    }

    fn delete_remote_view(
        &self,
        b: &RemoteBranch,
        full: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (r, full) = (b.clone(), full.to_string());
        let confirm = danger("branches.confirm", "Delete on remote", &self.confirm, cx)
            .on_hint_click(cx.listener(move |this, _, _, cx| this.delete_remote(&r, &full, cx)));
        div()
            .flex()
            .flex_col()
            .child(title(
                None,
                format!("Delete {} on {}?", b.name, b.remote),
                None,
            ))
            .child(
                div()
                    .px(ui::space::XL)
                    .py(ui::space::SM)
                    .child(buttons(cancel(&self.cancel, cx), confirm)),
            )
            .into_any_element()
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let header = ui::repo_picker(
            "branches.repo",
            &self.repo_scope,
            false,
            move |next, window, cx| {
                entity.update(cx, |this, cx| this.switch_repo(next, window, cx));
            },
            window,
            cx,
        )
        .map(|picker| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(ui::space::SM)
                .px(ui::space::MD)
                .pb(ui::space::SM)
                .child(
                    div()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme(cx).muted)
                        .child("Repository"),
                )
                .child(picker)
        });
        let body = match &self.sub {
            _ if self.repo.is_none() => pad("Select a repository first.", cx).into_any_element(),
            Sub::List => self.list(cx),
            Sub::Menu(b) => self.menu_view(b, cx),
            Sub::New { start, label } => self.new_view(start, label, cx),
            Sub::Track(branch) => self.track_view(branch, cx),
            Sub::NotMerged { name, commits } => self.not_merged_view(name, commits, cx),
            Sub::DeleteRemote(b, full) => self.delete_remote_view(b, full, cx),
        };
        let body = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            // The text fields bind these keys; the rest reach the key down handler.
            .capture_action(on::<MoveUp>("up", cx))
            .capture_action(on::<MoveDown>("down", cx))
            .capture_action(on::<MoveRight>("right", cx))
            .capture_action(on::<Enter>("enter", cx))
            .capture_action(on::<Escape>("escape", cx))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.key(&e.keystroke.key, window, cx) {
                    // Keeps a focused button from taking Enter as a click.
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(body);
        let focus = std::mem::take(&mut self.focus_on_mount);
        let this = cx.weak_entity();
        div()
            .id("branches.popup")
            .test_support()
            .when(focus, |d| {
                d.on_prepaint(move |_, w, cx| {
                    let this = this.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = this.update(cx, |this, cx| this.focus_current(w, cx));
                    });
                })
            })
            .role(Role::Dialog)
            .aria_label("Branches")
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .w(px(440.))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.key("escape", window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .children(header)
            .child(body)
    }
}

/// Hands a text field's key action to the popup's key handler.
fn on<A: Action>(
    key: &'static str,
    cx: &Context<Popup>,
) -> impl Fn(&A, &mut Window, &mut App) + use<A> {
    let this = cx.weak_entity();
    move |_, window, cx| {
        this.update(cx, |this, cx| {
            if this.key(key, window, cx) {
                cx.stop_propagation();
            }
        })
        .ok();
    }
}

fn search(input: &Entity<InputState>, id: &'static str, cx: &App) -> Div {
    div().flex_none().px(ui::space::MD).pb(ui::space::SM).child(
        Styled::h(ui::input(input, cx), px(36.))
            .id(id)
            .text_size(text::title()),
    )
}

fn title(back: Option<AnyElement>, text: String, trailing: Option<AnyElement>) -> Div {
    let tip: SharedString = text.clone().into();
    let label = div()
        .id("branches.title")
        .test_support()
        .aria_label(text.clone())
        .min_w_0()
        .map(|d| match trailing.is_some() {
            true => d.max_w(relative(0.6)),
            false => d.flex_1(),
        })
        .truncate()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(text);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(ui::space::SM)
        .min_w_0()
        .overflow_hidden()
        .px(ui::space::XL)
        .pt(ui::space::XXS)
        .pb(ui::space::MD)
        .font_weight(FontWeight::BOLD)
        .children(back)
        .child(label)
        .children(trailing)
}

fn pad(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(ui::space::XL)
        .py(ui::space::SM)
        .text_color(theme(cx).muted)
        .child(text.into())
}

fn buttons(cancel: impl IntoElement, confirm: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(ui::space::MD)
        .child(cancel)
        .child(confirm)
}

fn cancel(focus: &FocusHandle, cx: &mut Context<Popup>) -> impl IntoElement + use<> {
    let t = theme(cx);
    ui::button("branches.cancel", "Cancel", cx)
        .test_support()
        .track_focus(focus)
        .focus(|s| s.border_color(t.selected_ring))
        .role(Role::Button)
        .aria_label("Cancel")
        .on_hint_click(cx.listener(|this, _, window, cx| this.go(Sub::List, window, cx)))
}

fn danger(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    ui::button(id, label, cx)
        .test_support()
        .track_focus(focus)
        .text_color(t.error)
        .focus(|s| s.border_color(t.selected_ring))
        .role(Role::Button)
        .aria_label(label)
}
