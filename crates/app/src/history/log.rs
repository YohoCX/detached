//! The Log panel: the current repo's commits with their graph, streamed in batches, its filters, and
//! the rows' context menu with its New Branch bar.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use detached_core::error::Error;
use detached_core::types::{LogQuery, LogRefs, LogRow};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IndexPath, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    FontWeight, Global, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels,
    Point, Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, UniformListScrollHandle, Window, canvas, div, prelude::FluentBuilder, px,
    uniform_list,
};

use super::graph::{self, LANE, ROW};
use super::{Chip, CommitDetails, Pick, chip, lanes, message, pick};
use crate::actions::{self, Group, Registration};
use crate::repos::{self, CheckoutTarget, RepoScope};
use crate::util::{ago, now, when};
use kernel::activity::{Activity, Level, Notice};
use kernel::blocking::QueryId;
use kernel::calls::{BranchEdit, BranchResult, CommitComparison, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use kernel::workspace::{Event, Workspace};
use ui::key_hints::{HintChange, HintClick};
use ui::{self, Edge, Icon, radius, space, text, theme};

/// Filters kept while the panel is closed.
#[derive(Clone, PartialEq)]
struct Filters {
    repo: Option<String>,
    refs: LogRefs,
    /// Text or hash, author and path, as typed.
    fields: [String; 3],
}

impl Default for Filters {
    fn default() -> Self {
        Filters {
            repo: None,
            refs: LogRefs::All,
            fields: Default::default(),
        }
    }
}

#[derive(Default)]
struct LogFilters(HashMap<ScopeId, Filters>);

impl Global for LogFilters {}

const PATH: usize = 2;

/// The inputs of `Filters::fields`: id, placeholder and width.
const FIELDS: [(&str, &str, f32); 3] = [
    ("log.text", "Text or hash", 180.),
    ("log.author", "Author", 120.),
    ("log.path", "Path", 120.),
];

const DEBOUNCE: Duration = Duration::from_millis(300);

/// Registers `vcs.fileHistory`, which works with the Log closed.
pub(super) fn register(cx: &mut App) -> Registration {
    let title = "Show History for File";
    actions::register(cx, "vcs.fileHistory", title, Group::Vcs, file_history)
}

/// The Log on the shown file's repo and path; refs, text and author stay.
fn file_history(window: &mut Window, cx: &mut App) {
    let (repo, path) = match Workspace::get(cx).shown() {
        Some(Doc::File(l)) => (l.repo.clone(), l.path.clone()),
        Some(Doc::Diff(d)) => (d.repo.clone(), d.path.clone()),
        _ => {
            return Activity::global(cx).update(cx, |a, cx| {
                a.say("Open a file to show its history", false, cx)
            });
        }
    };
    super::open_file_history(repo, path, window, cx);
}

#[derive(Clone)]
struct Refs(SharedString, LogRefs);

impl SelectItem for Refs {
    type Value = LogRefs;

    fn title(&self) -> SharedString {
        self.0.clone()
    }

    fn value(&self) -> &LogRefs {
        &self.1
    }
}

fn choices(names: &[String]) -> Vec<Refs> {
    let fixed = [("All branches", LogRefs::All), ("HEAD", LogRefs::Head)];
    let fixed = fixed.map(|(title, refs)| Refs(title.into(), refs));
    let branches = names.iter().map(|name| {
        let refs = LogRefs::Branch { name: name.clone() };
        Refs(name.clone().into(), refs)
    });
    fixed.into_iter().chain(branches).collect()
}

/// What reloads the log when it changes: HEAD moving or a fetch bringing commits.
type Head = Option<(Option<String>, Option<String>, u32)>;

fn head(cx: &App, scope: &ScopeId, repo: &str) -> Head {
    Repo::get_in(cx, scope, repo)?
        .status()
        .map(|st| (st.head.clone(), st.branch.clone(), st.behind))
}

fn say(cx: &mut App, text: impl Into<String>, error: bool) {
    Activity::global(cx).update(cx, |a, cx| a.say(text, error, cx));
}

struct NewBranch {
    sha: String,
    checkout: bool,
}

/// What a context menu item does with the repo and the row's SHA.
type Item = fn(&mut Log, &str, &str, &mut Window, &mut Context<Log>);

pub struct Log {
    scope: Scope,
    rows: Vec<LogRow>,
    /// The most lanes a row needs.
    lanes: usize,
    /// Whether the rows came with lanes: not under a text or author filter.
    graph: bool,
    fresh: bool,
    loading: bool,
    truncated: bool,
    error: Option<String>,
    head: Head,
    seq: u64,
    query: Option<(QueryId, Task<()>)>,
    scroll: UniformListScrollHandle,
    /// The list's width, which decides whether rows show the author.
    width: Pixels,
    filters: Filters,
    own: Option<Filters>,
    repo_scope: RepoScope,
    refs: Entity<SelectState<Vec<Refs>>>,
    names: Vec<String>,
    inputs: [Entity<InputState>; 3],
    /// A field's pending change, applied when its timer fires.
    timers: [Option<Task<()>>; 3],
    /// The selected rows by SHA, so a reload keeps them.
    sel: HashSet<String>,
    jump: Option<String>,
    /// Where Shift ranges and the arrows start.
    anchor: usize,
    focus: FocusHandle,
    comparison: CommitComparison,
    /// The side panel's commits, newest first, its comparison and the view.
    details: Option<(Vec<String>, CommitComparison, Entity<CommitDetails>)>,
    branch: Option<NewBranch>,
    name: Entity<InputState>,
    jira: crate::jira::JiraKeyCache,
    _subscriptions: Vec<Subscription>,
}

impl Log {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::for_repo(window, None, cx)
    }

    pub fn for_repo(window: &mut Window, repo: Option<String>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let inputs =
            FIELDS.map(|(_, hint, _)| cx.new(|cx| InputState::new(window, cx).placeholder(hint)));
        let first = Some(IndexPath::default());
        let refs = cx.new(|cx| SelectState::new(choices(&[]), first, window, cx));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"));
        let mut subscriptions = vec![
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.sync(window, cx)
            }),
            cx.subscribe_in(&workspace, window, |this, _, e: &Event, window, cx| {
                if let Event::Status(repo) = e
                    && this.filters.repo.as_ref() == Some(repo)
                    && head(cx, this.scope.id(), repo) != this.head
                {
                    this.load(cx);
                }
                this.sync(window, cx);
            }),
            cx.subscribe_in(&refs, window, |this, _, e: &SelectEvent<_>, window, cx| {
                if let SelectEvent::Confirm(Some(refs)) = e {
                    this.edit_filters(cx).refs = refs.clone();
                    this.sync(window, cx);
                }
            }),
            cx.subscribe(&name, |this, _, e: &InputEvent, cx| match e {
                InputEvent::PressEnter { .. } => this.create(cx),
                _ => cx.notify(),
            }),
        ];
        for (i, input) in inputs.iter().enumerate() {
            let typed = cx.subscribe_in(input, window, move |this, input, e, window, cx| {
                if !matches!(e, InputEvent::Change) {
                    return;
                }
                let value = input.read(cx).value().to_string();
                this.timers[i] = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    this.update_in(cx, |this, window, cx| {
                        this.edit_filters(cx).fields[i] = value;
                        this.sync(window, cx);
                    })
                    .ok();
                }));
            });
            subscriptions.push(typed);
        }
        let repo_scope = match &repo {
            Some(r) => RepoScope::Pinned(r.clone()),
            None => RepoScope::Follow,
        };
        let mut log = Log {
            scope: workspace.read(cx).scope().clone(),
            rows: vec![],
            lanes: 0,
            graph: true,
            fresh: true,
            loading: false,
            truncated: false,
            error: None,
            head: None,
            seq: 0,
            query: None,
            scroll: UniformListScrollHandle::new(),
            width: px(0.),
            filters: Filters::default(),
            own: repo.map(|repo| Filters {
                repo: Some(repo),
                ..Filters::default()
            }),
            repo_scope,
            refs,
            names: vec![],
            inputs,
            timers: Default::default(),
            sel: HashSet::new(),
            jump: None,
            anchor: 0,
            focus: cx.focus_handle().tab_stop(true),
            comparison: CommitComparison::Range,
            details: None,
            branch: None,
            name,
            jira: crate::jira::JiraKeyCache::default(),
            _subscriptions: subscriptions,
        };
        log.sync(window, cx);
        log
    }

    pub(super) fn picked_repo(&self) -> Option<String> {
        self.filters.repo.clone()
    }

    fn edit_filters<'a>(&'a mut self, cx: &'a mut App) -> &'a mut Filters {
        self.own.as_mut().unwrap_or_else(|| {
            cx.default_global::<LogFilters>()
                .0
                .entry(self.scope.id().clone())
                .or_default()
        })
    }

    /// Resets refs and path when the repo changes, brings the widgets to the filters and the
    /// repo's branches, and reloads when the filters changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = Workspace::get(cx).scope();
        let switched = self.own.is_none() && self.scope.id() != active.id();
        if switched {
            self.scope = active.clone();
            self.timers = Default::default();
        }
        let repo = match &self.own {
            Some(own) => own.repo.clone(),
            None => self
                .repo_scope
                .resolve(Workspace::get(cx))
                .map(String::from),
        };
        let names = repo
            .as_ref()
            .and_then(|r| Repo::get_in(cx, self.scope.id(), r)?.branch_names.as_ref());
        let names = (names.map_or(&[][..], Vec::as_slice) != self.names)
            .then(|| names.cloned().unwrap_or_default());
        let f = self.edit_filters(cx);
        if f.repo != repo {
            (f.repo, f.refs) = (repo, LogRefs::All);
            f.fields[PATH].clear();
        }
        let f = f.clone();
        let ranged = matches!(&f.refs, LogRefs::Lines { .. });
        let was_ranged = matches!(&self.filters.refs, LogRefs::Lines { .. });
        if names.is_some() || ranged != was_ranged || (ranged && f.refs != self.filters.refs) {
            if let Some(names) = names {
                self.names = names;
            }
            let mut items = choices(&self.names);
            if ranged {
                items.push(Refs("Selected lines".into(), f.refs.clone()));
            }
            self.refs.update(cx, |r, cx| {
                r.set_items(items, window, cx);
                r.set_selected_value(&f.refs, window, cx);
            });
        } else if f.refs != self.filters.refs {
            self.refs
                .update(cx, |r, cx| r.set_selected_value(&f.refs, window, cx));
        }
        if f == self.filters && !switched {
            return;
        }
        self.jump = None;
        let fields = self.filters.fields.iter().zip(&f.fields);
        for (input, (old, new)) in self.inputs.iter().zip(fields) {
            if old != new && input.read(cx).value().as_ref() != new {
                input.update(cx, |i, cx| i.set_value(new.clone(), window, cx));
            }
        }
        if f.repo != self.filters.repo || switched {
            self.rows.clear();
            self.sel.clear();
            self.details = None;
            self.branch = None;
            if let Some(repo) = f.repo.clone() {
                Repo::update_in(cx, self.scope.id(), &repo, |r, cx| r.load_branch_names(cx));
            }
        }
        self.filters = f;
        self.load(cx);
    }

    /// Starts a query in place of the running one. The rows on screen stay until its first batch,
    /// so a reload neither flickers nor loses the scroll position.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.query = None;
        self.seq += 1;
        let seq = self.seq;
        (self.loading, self.error, self.truncated) = (false, None, false);
        cx.notify();
        let f = &self.filters;
        let Some(repo) = f.repo.clone() else { return };
        let [text, author, path] = f.fields.each_ref().map(|v| {
            let v = v.trim();
            (!v.is_empty()).then(|| v.to_string())
        });
        let ranged = matches!(&f.refs, LogRefs::Lines { .. });
        let graph = !ranged && text.is_none() && author.is_none();
        let query = LogQuery {
            refs: f.refs.clone(),
            path: if ranged {
                Some(f.fields[PATH].clone())
            } else {
                path
            },
            text,
            author,
        };
        self.head = head(cx, self.scope.id(), &repo);
        let this = cx.weak_entity();
        self.fresh = true;
        let (id, done) = self.scope.log(cx, repo, query, move |rows, cx| {
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                if std::mem::take(&mut this.fresh) {
                    this.clear_rows(graph);
                }
                this.lanes = rows.iter().map(lanes).fold(this.lanes, usize::max);
                this.rows.extend(rows);
                this.reveal_commit();
                cx.notify();
            })
            .ok();
        });
        let task = cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                if this.fresh {
                    this.clear_rows(graph);
                }
                this.loading = false;
                match done {
                    Ok(truncated) => this.truncated = truncated,
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.show(cx);
                cx.notify();
            })
            .ok();
        });
        self.loading = true;
        self.query = Some((id, task));
    }

    fn clear_rows(&mut self, graph: bool) {
        self.rows.clear();
        self.lanes = 0;
        self.graph = graph;
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        filters.refs = LogRefs::All;
        filters.fields = Default::default();
        self.sync(window, cx);
        self.focus.focus(window, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(repo) = self.filters.repo.clone() {
            Repo::update_in(cx, self.scope.id(), &repo, |r, cx| r.load_branch_names(cx));
        }
        self.load(cx);
    }

    fn index(&self, sha: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.sha == sha)
    }

    pub(super) fn select_path(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        if matches!(filters.refs, LogRefs::Lines { .. }) {
            filters.refs = LogRefs::All;
        }
        filters.fields[PATH] = path;
        self.sync(window, cx);
    }

    pub(super) fn select_lines(
        &mut self,
        path: String,
        refs: LogRefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        filters.refs = refs;
        filters.fields[PATH] = path;
        self.sync(window, cx);
    }

    pub(super) fn select_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.sel = HashSet::from([sha.into()]);
        self.jump = Some(sha.into());
        self.comparison = CommitComparison::Range;
        self.reveal_commit();
        self.show(cx);
        cx.notify();
    }

    fn reveal_commit(&mut self) {
        if let Some(i) = self.jump.as_deref().and_then(|sha| self.index(sha)) {
            self.jump = None;
            self.anchor = i;
            self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    fn choose(&mut self, i: usize, how: Pick, worktree: bool, cx: &mut Context<Self>) {
        self.jump = None;
        self.sel = pick(&self.rows, &self.sel, self.anchor, i, how);
        if how != Pick::Range {
            self.anchor = i;
        }
        self.comparison = if worktree {
            CommitComparison::Worktree
        } else {
            CommitComparison::Range
        };
        self.show(cx);
    }

    /// Up or down from the anchor, or row 0 when nothing is selected.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let i = match (self.sel.is_empty(), down) {
            (true, _) => 0,
            (false, true) => self.anchor + 1,
            (false, false) => self.anchor.saturating_sub(1),
        }
        .min(last);
        self.choose(i, Pick::One, false, cx);
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
    }

    fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sel.clear();
        self.jump = None;
        self.details = None;
        self.comparison = CommitComparison::Range;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Puts the selected rows in the side panel in list order. A reload calls it once done, so
    /// the panel keeps its commits while the rows stream in.
    fn show(&mut self, cx: &mut Context<Self>) {
        let mut shas: Vec<String> = self
            .rows
            .iter()
            .filter(|r| self.sel.contains(&r.sha))
            .map(|r| r.sha.clone())
            .collect();
        if shas.is_empty() {
            shas.extend(self.jump.iter().cloned());
        }
        if shas.len() != 2 && self.comparison == CommitComparison::Between {
            self.comparison = CommitComparison::Range;
        }
        let comparison = self.comparison;
        let same = |d: &(Vec<String>, CommitComparison, _)| d.0 == shas && d.1 == comparison;
        if self.details.as_ref().map_or(shas.is_empty(), same) {
            return;
        }
        let repo = self.filters.repo.clone().unwrap_or_default();
        let log = cx.weak_entity();
        self.details = (!shas.is_empty()).then(|| {
            let view = cx.new(|cx| {
                CommitDetails::comparison(self.scope.clone(), repo, shas.clone(), comparison, cx)
                    .with_close(move |window, cx| {
                        log.update(cx, |this, cx| this.clear_selection(window, cx))
                            .ok();
                    })
            });
            (shas, comparison, view)
        });
        cx.notify();
    }

    fn keyboard_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, row)) = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| self.sel.contains(&row.sha))
            .min_by_key(|(index, _)| index.abs_diff(self.anchor))
        else {
            return;
        };
        let sha = row.sha.clone();
        let at = ui::menu::list_anchor(&self.scroll, index, theme::scale(px(ROW)));
        self.menu(&sha, at, window, cx);
    }

    fn menu(&mut self, sha: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(repo), Some(i)) = (self.filters.repo.clone(), self.index(sha)) else {
            return;
        };
        if !self.sel.contains(sha) {
            self.choose(i, Pick::One, false, cx);
        }
        let sha = sha.to_string();
        let short: String = sha.chars().take(8).collect();
        let scope = self.scope.id().clone();
        let log = cx.weak_entity();
        let item = move |f: Item| {
            let (log, repo, sha) = (log.clone(), repo.clone(), sha.clone());
            let scope = scope.clone();
            move |window: &mut Window, cx: &mut App| {
                log.update(cx, |this, cx| {
                    if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                        f(this, &repo, &sha, window, cx);
                    }
                })
                .ok();
            }
        };
        ui::Menu::default()
            .item(format!("Copy revision {short}"), item(Self::copy))
            .item(format!("New branch from {short}…"), item(Self::new_branch))
            .item(format!("Checkout {short}"), item(Self::checkout))
            .item(format!("Compare {short} with local"), item(Self::compare))
            .item_if(
                self.sel.len() == 2,
                "Compare Selected Revisions",
                item(Self::compare_selected),
            )
            .separator()
            .item(format!("Open {short} in browser"), item(Self::browse))
            .show(at, window, cx);
    }

    fn copy(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(sha.into()));
        say(cx, format!("Copied {sha}"), false);
    }

    fn new_branch(&mut self, _: &str, sha: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.branch = Some(NewBranch {
            sha: sha.into(),
            checkout: true,
        });
        self.name.update(cx, |name, cx| {
            name.set_value("", window, cx);
            name.focus(window, cx);
        });
        cx.notify();
    }

    fn checkout(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        repos::checkout_in(
            cx,
            &self.scope,
            repo,
            CheckoutTarget::Rev { sha: sha.into() },
        )
        .detach();
    }

    fn compare(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.index(sha) {
            self.choose(i, Pick::One, true, cx);
        }
    }

    fn compare_selected(&mut self, _: &str, _: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.len() == 2 {
            self.comparison = CommitComparison::Between;
            self.show(cx);
        }
    }

    fn browse(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        let url = self.scope.commit_url(cx, repo.into(), sha.into());
        kernel::spawn(cx, async move |cx| {
            let url = url.await;
            cx.update(|cx| match url {
                Ok(Some(url)) => cx.open_url(&url),
                Ok(None) => say(cx, "No web page is known for this repository", true),
                Err(e) => say(cx, e.to_string(), true),
            })
        })
        .detach();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let (Some(repo), Some(NewBranch { sha, checkout })) =
            (self.filters.repo.clone(), self.branch.take())
        else {
            return;
        };
        cx.notify();
        let scope = self.scope.id().clone();
        let from = repos::branch_before(cx, &scope, &repo);
        let made = self.scope.edit_branch(
            cx,
            repo.clone(),
            BranchEdit::Create {
                name: name.clone(),
                start: sha,
                checkout,
            },
        );
        kernel::spawn_entity(cx, async move |this, cx| {
            let made = made.await.and_then(|reply| match reply {
                BranchResult::Created(checkout) => Ok(checkout),
                _ => Err(Error::Other("Invalid branch creation result".into())),
            });
            cx.update(|cx| match made {
                Ok(checkout) => {
                    say(cx, format!("Created branch {name}"), false);
                    if let Some(result) = checkout {
                        repos::finish_checkout(
                            cx,
                            &scope,
                            &repo,
                            &name,
                            from,
                            false,
                            result.map_err(Error::Other),
                        );
                    }
                    if !scope.is_local() {
                        invalidate::status_in(cx, &scope, &repo).detach();
                    }
                    this.update(cx, |this, cx| {
                        if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                            this.refresh(cx);
                        }
                    })
                    .ok();
                }
                Err(e) => {
                    let details = e.to_string();
                    let failed = Notice {
                        level: Level::Error,
                        title: format!("New branch {name} failed"),
                        body: Some(detached_core::git::error_summary(&details)),
                        ..Default::default()
                    };
                    Activity::global(cx)
                        .update(cx, |a, cx| a.notify_with_details(failed, Some(details), cx));
                }
            })
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.branch = None;
        cx.notify();
    }

    fn bar(&self, b: &NewBranch, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let short = b.sha[..10].to_string();
        let blank = self.name.read(cx).value().trim().is_empty();
        div()
            .id("log.newBar")
            .test_support()
            .flex()
            .flex_none()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel(cx)))
            .child(
                div()
                    .id("log.new")
                    .test_support()
                    .aria_label(format!("New branch at {short}"))
                    .flex()
                    .flex_none()
                    .whitespace_nowrap()
                    .gap(space::XS)
                    .text_color(t.muted)
                    .child("New branch at")
                    .child(div().font_family(theme::mono(cx)).child(short)),
            )
            .child(
                field(Input::new(&self.name).id("log.branch"), cx)
                    .flex_1()
                    .min_w(theme::history::BRANCH_MIN)
                    .max_w(theme::history::branch_max()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        Checkbox::new("log.checkout")
                            .checked(b.checkout)
                            .label("Checkout")
                            .text_size(text::small())
                            .on_hint_change(
                                true,
                                cx.listener(|this, on: &bool, _, cx| {
                                    if let Some(b) = &mut this.branch {
                                        b.checkout = *on;
                                        cx.notify();
                                    }
                                }),
                            ),
                    )
                    .child(
                        ui::primary_button("log.create", "Create", cx)
                            .test_support()
                            .when(blank, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        ui::button("log.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
            )
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let t = theme(cx);
        let focused = self.focus.is_focused(window);
        let width = px(self.lanes.min(24) as f32 * LANE);
        let graph = self.graph;
        let author = self.width - if graph { width } else { px(0.) } > px(520.);
        let now = now();
        let scope = self.scope.clone();
        self.jira.sync(&scope, cx);
        let jira_hits: Vec<_> = self.rows[range.clone()]
            .iter()
            .map(|r| r.subject.clone())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|subject| self.jira.key_for(&scope, [subject.as_str()], cx))
            .collect();
        let pill = |id: SharedString, label: SharedString, tip: SharedString, color: Hsla| {
            div()
                .id(id)
                .test_support()
                .aria_label(tip.clone())
                .min_w_0()
                .max_w(px(120.))
                .px(space::SM)
                .rounded(radius::KBD)
                .border_1()
                .border_color(color.opacity(0.35))
                .bg(color.opacity(0.15))
                .text_color(color)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(theme::scale(px(16.)))
                .truncate()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(label)
        };
        let start = range.start;
        self.rows[range]
            .iter()
            .zip(start..)
            .zip(jira_hits)
            .map(|((r, i), jira_hit)| {
                let jira_chip = jira_hit.map(|(key, chip)| {
                    crate::jira::issue_chip(("log.jira", i), &key, &chip, scope.clone(), window, cx)
                });
                let chips = r.refs.iter().take(2).enumerate().map(|(j, full)| {
                    let (kind, label) = chip(full);
                    let color = match kind {
                        Chip::Head => t.accent,
                        Chip::Branch => t.success,
                        Chip::Tag => t.warning,
                    };
                    let id = format!("chip.{j}").into();
                    pill(id, label.to_string().into(), full.clone().into(), color)
                });
                let more = (r.refs.len() > 2).then(|| {
                    let (n, rest) = (r.refs.len() - 2, r.refs[2..].join("\n"));
                    pill(
                        "chip.more".into(),
                        format!("+{n}").into(),
                        rest.into(),
                        t.muted,
                    )
                    .flex_none()
                });
                let at = when(r.time);
                let on = self.sel.contains(&r.sha);
                // A click can land before the next paint, after a reload moved the rows.
                let sha = r.sha.clone();
                ui::list_row(("log.row", i), on, focused, cx)
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_label(r.subject.clone())
                    .aria_selected(on)
                    .w_full()
                    .h(theme::scale(px(ROW)))
                    .gap(space::MD)
                    .pl(space::XS)
                    .pr(space::MD)
                    .whitespace_nowrap()
                    .when(graph, |row| {
                        row.child(
                            div()
                                .id("graph")
                                .test_support()
                                .flex_none()
                                .w(width)
                                .h_full()
                                .overflow_hidden()
                                .child(graph::paint(r)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::XS)
                            .overflow_hidden()
                            .when(!r.refs.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("chips")
                                        .test_support()
                                        .flex()
                                        .min_w_0()
                                        // The chips give way to the subject three times as fast.
                                        .map(|mut d| {
                                            d.style().flex_shrink = Some(3.);
                                            d
                                        })
                                        .gap(space::XS)
                                        .overflow_hidden()
                                        .children(chips)
                                        .children(more),
                                )
                            })
                            .children(jira_chip)
                            .child(
                                div()
                                    .id("subject")
                                    .test_support()
                                    .min_w_0()
                                    .truncate()
                                    .child(r.subject.clone()),
                            ),
                    )
                    .when(author, |row| {
                        row.child(
                            div()
                                .id("author")
                                .test_support()
                                .flex_none()
                                .w(px(110.))
                                .truncate()
                                .text_color(t.muted)
                                .child(r.author.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("date")
                            .test_support()
                            .aria_label(at.clone())
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .tooltip(move |window, cx| Tooltip::new(at.clone()).build(window, cx))
                            .child(ago(r.time, now)),
                    )
                    .on_hint_click(cx.listener({
                        let sha = sha.clone();
                        move |this, e: &ClickEvent, window, cx| {
                            this.focus.focus(window, cx);
                            let m = e.modifiers();
                            let how = match (m.shift, m.secondary(cx)) {
                                (true, _) => Pick::Range,
                                (_, true) => Pick::Toggle,
                                _ => Pick::One,
                            };
                            if let Some(i) = this.index(&sha) {
                                this.choose(i, how, false, cx);
                            }
                        }
                    }))
                    .on_aux_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if e.is_secondary() {
                            this.menu(&sha, e.position(), window, cx)
                        }
                    }))
            })
            .collect()
    }
}

/// A kit input or select in the look of ours.
fn field<E: Styled + Sizable>(e: E, cx: &App) -> E {
    let t = theme(cx);
    e.small()
        .bg(t.input)
        .rounded(radius::ITEM)
        .text_size(text::small())
}

/// `1234567` as "1,234,567".
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Render for Log {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if self.filters.repo.is_none() {
            return message("log.message", "No repository", t.muted).into_any_element();
        }
        let status = match self.loading {
            true => "Loading…".to_string(),
            false => format!("{} commits", thousands(self.rows.len())),
        };
        let repo_picker = self
            .own
            .is_none()
            .then(|| {
                let entity = cx.entity();
                repos::repo_picker(
                    "log.repo",
                    &self.repo_scope,
                    false,
                    move |next, window, cx| {
                        entity.update(cx, |this, cx| {
                            if this.repo_scope != next {
                                this.repo_scope = next;
                                this.timers = Default::default();
                                this.sync(window, cx);
                                cx.notify();
                            }
                        });
                    },
                    window,
                    cx,
                )
            })
            .flatten();
        let refs = ui::key_hints::hint_select(
            field(Select::new(&self.refs).id("log.refs"), cx),
            &self.refs,
        );
        let range = match &self.filters.refs {
            LogRefs::Lines { start, end, .. } => Some(format!("Lines {start}–{end}")),
            _ => None,
        };
        let ranged = range.is_some();
        let inputs = self.inputs.iter().zip(FIELDS).map(|(input, (id, _, w))| {
            field(Input::new(input).id(id).disabled(ranged), cx)
                .flex_1()
                .min_w(theme::history::FILTER_MIN)
                .max_w(theme::scale(px(w)))
        });
        let bar = ui::band(div(), cx)
            .id("log.bar")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(space::SM)
            .h(theme::history::bar())
            .px(space::LG)
            .text_size(text::small())
            .children(repo_picker)
            .child(
                div()
                    .flex_1()
                    .min_w(theme::history::FILTER_MIN)
                    .max_w(theme::history::refs_max())
                    .child(refs),
            )
            .children(inputs)
            .when_some(range.clone(), |bar, range| {
                bar.child(
                    div()
                        .id("log.lineRange")
                        .test_support()
                        .aria_label(range.clone())
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(t.muted)
                        .child(range),
                )
            })
            .child(
                ui::metric(status.clone(), theme::history::status_min(), cx)
                    .id("log.status")
                    .test_support()
                    .aria_label(status)
                    .ml_auto()
                    .text_right()
                    .text_color(t.muted),
            )
            .when(self.truncated, |b| {
                let notice: SharedString = "History truncated at 100,000 commits".into();
                let tip = notice.clone();
                b.child(
                    div()
                        .id("log.truncated")
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .text_color(t.warning)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(notice),
                )
            })
            .child(
                ui::titled(ui::icon_button("log.refresh", Icon::Refresh, cx), "Refresh")
                    .test_support()
                    .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        let active_filters = match &self.filters.refs {
            LogRefs::Head => Some("Revision: HEAD".into()),
            LogRefs::Branch { name } => Some(format!("Branch: {name}")),
            LogRefs::Lines { .. } => range,
            LogRefs::All => None,
        }
        .into_iter()
        .chain(
            FIELDS
                .iter()
                .zip(&self.filters.fields)
                .enumerate()
                .filter_map(|(i, ((_, label, _), value))| {
                    let value = match (ranged, i) {
                        (true, PATH) => value.as_str(),
                        (true, _) => return None,
                        (false, _) => value.trim(),
                    };
                    (!value.is_empty()).then(|| format!("{label}: {value}"))
                }),
        )
        .collect::<Vec<_>>();
        let body: AnyElement = if let Some(e) = &self.error {
            message("log.message", e.clone(), t.error).into_any_element()
        } else if self.rows.is_empty() && self.loading {
            ui::loading(cx).id("log.loading").into_any_element()
        } else if self.rows.is_empty() && active_filters.is_empty() {
            message("log.message", "No commits in this repository", t.muted).into_any_element()
        } else if self.rows.is_empty() {
            let label = format!("No commits match · {}", active_filters.join(" · "));
            div()
                .track_focus(&self.focus)
                .flex()
                .flex_1()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(space::MD)
                .child(message("log.message", label, t.muted))
                .child(
                    ui::button("log.clearFilters", "Clear filters", cx)
                        .test_support()
                        .tab_index(0)
                        .on_hint_click(
                            cx.listener(|this, _, window, cx| this.clear_filters(window, cx)),
                        ),
                )
                .into_any_element()
        } else {
            let list = cx.processor(|this, range, window, cx| this.rows(range, window, cx));
            let this = cx.weak_entity();
            let measure = move |b: gpui_kit::Bounds<Pixels>, _: &mut Window, cx: &mut App| {
                this.update(cx, |log, cx| {
                    if log.width != b.size.width {
                        log.width = b.size.width;
                        cx.notify();
                    }
                })
                .ok();
            };
            div()
                .id("log.list")
                .test_support()
                .track_focus(&self.focus)
                .role(Role::ListBox)
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    let m = &e.keystroke.modifiers;
                    let key = e.keystroke.key.as_str();
                    if ui::menu::is_trigger(e) {
                        this.keyboard_menu(w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if key == "space"
                        && !m.control
                        && !m.alt
                        && !m.platform
                        && !this.rows.is_empty()
                        && let Some(repo) = this.filters.repo.clone()
                    {
                        let idx = this
                            .rows
                            .iter()
                            .position(|r| this.sel.contains(&r.sha))
                            .unwrap_or_else(|| this.anchor.min(this.rows.len() - 1));
                        let repo_name = Workspace::get(cx).name_of(&repo).to_string();
                        let start = idx.saturating_sub(50);
                        let end = (idx + 50).min(this.rows.len());
                        let slice = &this.rows[start..end];
                        let items: Vec<_> = slice
                            .iter()
                            .map(|r| crate::shell::popups::QuickLookItem::Commit {
                                repo: repo.clone(),
                                repo_name: repo_name.clone(),
                                sha: r.sha.clone(),
                                subject: r.subject.clone(),
                            })
                            .collect();
                        let weak = cx.weak_entity();
                        let on_select =
                            std::rc::Rc::new(move |next: usize, _: &mut Window, cx: &mut App| {
                                let row = start + next;
                                weak.update(cx, |log, cx| {
                                    if row < log.rows.len() {
                                        log.choose(row, Pick::One, false, cx);
                                        log.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                                    }
                                })
                                .ok();
                            });
                        crate::shell::popups::open_quick_look(
                            items,
                            idx - start,
                            Some(on_select),
                            w,
                            cx,
                        );
                        cx.stop_propagation();
                        return;
                    }
                    let down = match e.keystroke.key.as_str() {
                        "down" => true,
                        "up" => false,
                        _ => return,
                    };
                    cx.stop_propagation();
                    this.step(down, cx);
                }))
                .child(
                    uniform_list("log.rows", self.rows.len(), list)
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .px(space::SM),
                )
                .into_any_element()
        };
        let side = self.details.as_ref().map(|(_, _, view)| {
            ui::pane("log.side", Edge::Left, 420., 260., 1000.)
                .named("Commit details divider")
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(t.line)
                .child(view.clone())
        });
        let branch = self.branch.as_ref().map(|b| self.bar(b, cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .children(branch)
            .child(div().flex().flex_1().min_h_0().child(body).children(side))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_thousands() {
        let n = [0, 999, 1_000, 1_234, 100_000, 1_234_567].map(thousands);
        assert_eq!(n, ["0", "999", "1,000", "1,234", "100,000", "1,234,567"]);
    }
}
