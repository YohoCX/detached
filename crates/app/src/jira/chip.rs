//! An issue's key as a tag, what is known of each key, and the tag of the mission's branch.

use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::capped::CapMap;
use detached_core::tracker::{Board, TrackerSource, Transition, extract_keys};
use detached_core::types::RepoStatus;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Div, ElementId, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::calls::{self, JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::own::{owned, set_own};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::{Event as WorkspaceEvent, Workspace};
use kit::basis::{Icon, code};
use kit::colors;
use kit::controls::{Menu, item, menu, tag_menu, tip};
use kit::tokens::{ICON_SMALL, height, space, width};

use super::{apply_transition, open_in_browser, open_issue, transition_target};

#[derive(Clone, Default)]
pub(crate) struct JiraChipState {
    pub detail: Option<JiraIssueDetail>,
    pub source: Option<TrackerSource>,
    pub loading: bool,
    pub error: Option<String>,
}

const ISSUE_CAP: usize = 128;

/// Lazy per-key cache of tracker projects and issue details for any view rendering issue chips.
#[derive(Default)]
pub(crate) struct JiraKeyCache {
    scope: Option<ScopeId>,
    projects: Option<Interest<BTreeMap<String, TrackerSource>>>,
    issues: CapMap<String, (Option<TrackerSource>, Interest<JiraIssueDetail>), ISSUE_CAP>,
}

impl JiraKeyCache {
    pub fn sync<V: 'static>(&mut self, scope: &Scope, cx: &mut Context<V>) {
        if self.scope.as_ref() != Some(scope.id()) {
            self.scope = Some(scope.id().clone());
            self.projects = None;
            self.issues.clear();
        }
        if !kernel_jira::has_sources(cx, scope.id()) {
            self.projects = None;
            self.issues.clear();
            return;
        }
        if self.projects.is_none() {
            let res = kernel_jira::projects(cx, scope.clone());
            self.projects = Some(Interest::shared_view(res, cx));
        }
    }

    pub fn known_projects(&self, cx: &App) -> Option<HashSet<String>> {
        let map = self.projects.as_ref()?.read(cx).value.as_ref()?;
        Some(map.keys().cloned().collect())
    }

    pub fn source_for(&self, key: &str, cx: &App) -> Option<TrackerSource> {
        let project = key.split('-').next()?;
        self.projects
            .as_ref()?
            .read(cx)
            .value
            .as_ref()?
            .get(project)
            .cloned()
    }

    /// Read-only key detection across `texts` against cached known projects.
    pub fn detect_key<'a>(
        &self,
        texts: impl IntoIterator<Item = &'a str>,
        cx: &App,
    ) -> Option<String> {
        let known = self.known_projects(cx)?;
        texts
            .into_iter()
            .find_map(|text| extract_keys(text, &known).into_iter().next())
    }

    pub fn has_key(&self, key: &str, cx: &App) -> bool {
        let source = self.source_for(key, cx);
        self.issues
            .get(key)
            .is_some_and(|(cached, _)| *cached == source)
    }

    /// Detects the first known Jira key across `texts` and lazily ensures its detail Resource.
    pub fn key_for<'a, V: 'static>(
        &mut self,
        scope: &Scope,
        texts: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<V>,
    ) -> Option<(String, JiraChipState)> {
        self.sync(scope, cx);
        let key = self.detect_key(texts, cx)?;
        let state = self.ensure_key(scope, &key, cx);
        Some((key, state))
    }

    pub fn ensure_key<V: 'static>(
        &mut self,
        scope: &Scope,
        key: &str,
        cx: &mut Context<V>,
    ) -> JiraChipState {
        let source = self.source_for(key, cx);
        if self
            .issues
            .get(key)
            .is_none_or(|(cached, _)| *cached != source)
        {
            let res = kernel_jira::issue(cx, scope.clone(), source.clone(), key.to_string());
            self.issues
                .insert(key.to_string(), (source, Interest::shared_view(res, cx)));
        }
        self.state(key, cx)
    }

    /// Read-only lookup without starting a load (for pure render helpers).
    pub fn state(&self, key: &str, cx: &App) -> JiraChipState {
        let source = self.source_for(key, cx);
        match self.issues.get(key) {
            Some((cached, interest)) if *cached == source => {
                let r = interest.read(cx);
                JiraChipState {
                    detail: r.value.clone(),
                    source: source.or_else(|| r.value.as_ref()?.source.clone()),
                    loading: r.loading(),
                    error: r.error.clone(),
                }
            }
            _ => JiraChipState {
                detail: None,
                source,
                loading: true,
                error: None,
            },
        }
    }
}

/// The issue's key and state as a tag; its menu opens the issue and moves it.
pub(crate) fn issue_chip(
    id: impl Into<ElementId>,
    key: &str,
    state: &JiraChipState,
    scope: Scope,
    _: &mut Window,
    _: &mut App,
) -> Div {
    let failed = state.error.clone().filter(|_| !state.loading);
    let (aside, about) = match (&state.detail, &failed) {
        (Some(d), _) => {
            let who = d.issue.assignee.as_deref().unwrap_or("Unassigned");
            let about = format!("{} · {} · {who}", d.issue.summary, d.issue.status);
            (Some(d.issue.status.clone()), about)
        }
        (None, Some(why)) => (Some("unavailable".into()), why.clone()),
        (None, None) => (None, "Loading…".into()),
    };
    let (state, tip) = (state.clone(), format!("{key}: {about}"));
    let made = key.to_owned();
    let tag = tag_menu(id, key.to_owned(), move |_| {
        issue_menu(&made, &about, &state, &scope)
    });
    let tag = match aside {
        Some(word) => tag.aside(word),
        None => tag,
    };
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(tag.tip(tip))
}

fn issue_menu(key: &str, about: &str, state: &JiraChipState, scope: &Scope) -> Menu {
    let (of, source) = (key.to_owned(), state.source.clone());
    let all = menu().group(about.to_owned()).item(
        item("issue.open", "Open")
            .on_click(move |w, cx| open_issue(of.clone(), source.clone(), w, cx)),
    );
    let Some(detail) = &state.detail else {
        return all;
    };
    let url = detail.issue.web_url.clone();
    let mut all = all;
    if !url.is_empty() {
        all = all.item(
            item("issue.browser", "Open in browser")
                .on_click(move |_, cx| open_in_browser(url.clone(), cx)),
        );
    }
    if !detail.transitions.is_empty() {
        all = all.line().group("Move to");
        all = move_items(all, key, state.source.as_ref(), scope, &detail.transitions);
    } else if let Some(err) = &detail.transitions_error {
        all = all
            .line()
            .item(item("issue.move.error", "Transitions could not be read").off(Some(err.clone())));
    }
    all
}

/// `all` with a line for each status the issue can move to.
pub(super) fn move_items(
    all: Menu,
    key: &str,
    source: Option<&TrackerSource>,
    scope: &Scope,
    transitions: &[Transition],
) -> Menu {
    (transitions.iter().enumerate()).fold(all, |all, (i, tr)| {
        let (scope, source, key) = (scope.clone(), source.cloned(), key.to_owned());
        let (to, name) = (transition_target(source.as_ref(), tr), tr.name.clone());
        all.item(
            item(("issue.move", i), tr.name.clone()).on_click(move |_, cx| {
                let (scope, source) = (scope.clone(), source.clone());
                apply_transition(scope, source, key.clone(), to.clone(), name.clone(), cx);
            }),
        )
    })
}

/// Compact chip for a local/remote git branch linked to a Jira issue on a board card.
pub(crate) fn branch_link_chip(
    id: impl Into<ElementId>,
    branch: &str,
    repo_name: &str,
    cx: &App,
) -> Div {
    let c = colors(cx);
    let label = branch.to_string();
    let tip_text = format!("{repo_name} · {branch}");
    div().flex_none().child(
        div()
            .id(id)
            .test_support()
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(space::XS)
            .h(height::tag())
            .px(space::SM)
            .rounded_full()
            .bg(c.at)
            .text_color(c.t2)
            .tooltip(tip(tip_text))
            .child(Icon::Branch.size(ICON_SMALL))
            .child(div().min_w_0().max_w(width::tag()).child(code(label).dim())),
    )
}

/// Clickable chip for a merge request linked to a Jira issue on a board card.
pub(crate) fn mr_link_chip(
    id: impl Into<ElementId>,
    repo: String,
    number: u64,
    label: String,
    title: String,
    cx: &App,
) -> Div {
    let c = colors(cx);
    let tip_text = format!("{label} {title}");
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .h(height::tag())
                .px(space::SM)
                .gap(space::XS)
                .rounded_full()
                .bg(c.run.opacity(0.12))
                .text_color(c.run_word)
                .cursor_pointer()
                .hover(move |s| s.bg(c.sel))
                .tooltip(tip(tip_text))
                .on_click(move |_, w, cx| {
                    crate::window::sink(w, cx);
                    crate::forge::show_mr(cx, w, repo.clone(), number);
                })
                .child(Icon::Mr.size(ICON_SMALL))
                .child(div().flex_none().child(code(label))),
        )
}

#[derive(Clone, PartialEq, Eq)]
struct OwnRef {
    head: String,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
}

impl OwnRef {
    fn of(st: &RepoStatus) -> Option<Self> {
        Some(Self {
            head: st.head.clone()?,
            upstream: st.upstream.clone(),
            ahead: st.ahead,
            behind: st.behind,
        })
    }
}

#[derive(Default)]
struct OwnCommitEntry {
    seq: u64,
    in_flight: Option<(OwnRef, u64)>,
    loaded: Option<(OwnRef, u64)>,
    failed: Option<(OwnRef, u64)>,
    subjects: Vec<String>,
}

/// Shared observable cache of each repository's own non-merge commit subjects, one a window.
pub(super) struct OwnCommits {
    repos: HashMap<(ScopeId, String), OwnCommitEntry>,
    _workspace: Subscription,
}

impl OwnCommits {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(own) = owned::<Entity<Self>>(cx) {
            return own.clone();
        }
        let entity = cx.new(|cx| {
            let w = Workspace::global(cx);
            let _workspace =
                cx.subscribe(
                    &w,
                    |this: &mut Self, _, event: &WorkspaceEvent, cx| match event {
                        WorkspaceEvent::Status(path) => {
                            let w = Workspace::get(cx);
                            let scope_id = w.scope().id().clone();
                            let changed = this
                                .repos
                                .get_mut(&(scope_id.clone(), path.clone()))
                                .is_some_and(|entry| {
                                    let retry = entry.failed.take().is_some();
                                    let st =
                                        Repo::get_in(cx, &scope_id, path).and_then(Repo::status);
                                    let now = st.and_then(OwnRef::of).map(|r| (r, entry.seq));
                                    let had = entry.in_flight.as_ref().or(entry.loaded.as_ref());
                                    retry || now.as_ref() != had
                                });
                            if changed {
                                cx.notify();
                            }
                        }
                        WorkspaceEvent::Switched
                        | WorkspaceEvent::SessionChanged
                        | WorkspaceEvent::SessionBack
                        | WorkspaceEvent::SessionGone => {
                            for entry in this.repos.values_mut() {
                                entry.seq += 1;
                                entry.failed = None;
                            }
                            cx.notify();
                        }
                        _ => {}
                    },
                );
            Self {
                repos: HashMap::new(),
                _workspace,
            }
        });
        set_own(entity.clone(), cx);
        entity
    }

    fn ensure(
        &mut self,
        scope: &Scope,
        repo: &str,
        st: &RepoStatus,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        if !kernel_jira::has_sources(cx, scope.id()) {
            return Vec::new();
        }
        let key = (scope.id().clone(), repo.to_string());
        let entry = self.repos.entry(key.clone()).or_default();
        let Some(ref_key) = OwnRef::of(st) else {
            return Vec::new();
        };
        let want = (ref_key, entry.seq);
        let same = entry.loaded.as_ref().is_some_and(|(k, _)| k == &want.0);
        let need_load = entry.loaded.as_ref() != Some(&want)
            && entry.in_flight.as_ref() != Some(&want)
            && entry.failed.as_ref() != Some(&want);
        if need_load {
            entry.in_flight = Some(want.clone());
            let head = want.0.head.clone();
            let of = calls::OwnCommits::Rev {
                rev: head.clone(),
                upstream: want.0.upstream.clone(),
            };
            let own = scope.own_commits(cx, repo.to_string(), of);
            kernel::spawn_entity(cx, async move |this, cx| {
                let loaded = own.await;
                this.update(cx, |this, cx| {
                    let entry = this.repos.entry(key).or_default();
                    if entry.in_flight.as_ref() == Some(&want) {
                        entry.in_flight = None;
                        match loaded {
                            Ok(mut map) => {
                                entry.failed = None;
                                entry.loaded = Some(want);
                                entry.subjects = map.remove(&head).unwrap_or_default();
                                cx.notify();
                            }
                            Err(_) => {
                                entry.failed = Some(want);
                            }
                        }
                    }
                })
                .ok();
            })
            .detach();
        }
        if same {
            entry.subjects.clone()
        } else {
            Vec::new()
        }
    }

    fn entry(&self, scope: &ScopeId, repo: &str) -> Option<&OwnCommitEntry> {
        self.repos.get(&(scope.clone(), repo.to_owned()))
    }

    fn is_in_flight(&self, scope: &ScopeId, repo: &str, st: &RepoStatus) -> bool {
        let Some(entry) = self.entry(scope, repo) else {
            return false;
        };
        let Some(ref_key) = OwnRef::of(st) else {
            return false;
        };
        entry.in_flight.as_ref() == Some(&(ref_key, entry.seq))
    }

    fn key_for(
        &self,
        scope_id: &ScopeId,
        repo: &str,
        st: &RepoStatus,
        known: &HashSet<String>,
    ) -> Option<String> {
        let entry = self.entry(scope_id, repo)?;
        let want = OwnRef::of(st)?;
        if entry.loaded.as_ref().map(|(k, _)| k) != Some(&want) {
            return None;
        }
        entry
            .subjects
            .iter()
            .find_map(|s| extract_keys(s, known).into_iter().next())
    }

    /// Triggers own-commit loads for candidate repos up to the first branch-name match.
    /// Returns true while any needed candidate load is still in flight.
    pub fn ensure_for_projects(scope: &Scope, boards: &[Board], cx: &mut App) -> bool {
        if !kernel_jira::has_sources(cx, scope.id()) {
            return false;
        }
        let known: HashSet<String> = boards.iter().filter_map(|b| b.project.clone()).collect();
        if known.is_empty() {
            return false;
        }
        let scope_id = scope.id();
        let mut seen = HashSet::new();
        let candidates: Vec<(String, RepoStatus)> = {
            let w = Workspace::get(cx);
            w.session_current()
                .into_iter()
                .chain(w.repos().iter().map(|r| r.path.as_str()))
                .filter(|p| seen.insert(*p))
                .filter_map(|p| {
                    let st = Repo::get_in(cx, scope_id, p)?.status()?.clone();
                    Some((p.to_string(), st))
                })
                .collect()
        };
        let own = Self::global(cx);
        let mut pending = false;
        for (path, st) in candidates {
            if st
                .branch
                .as_deref()
                .is_some_and(|b| !extract_keys(b, &known).is_empty())
            {
                break;
            }
            let in_flight = own.update(cx, |c, cx| {
                let _ = c.ensure(scope, &path, &st, cx);
                c.is_in_flight(scope.id(), &path, &st)
            });
            pending |= in_flight;
        }
        pending
    }

    pub fn workspace_project_key(scope_id: &ScopeId, boards: &[Board], cx: &App) -> Option<String> {
        let known: HashSet<String> = boards.iter().filter_map(|b| b.project.clone()).collect();
        if known.is_empty() {
            return None;
        }
        let w = Workspace::get(cx);
        let own = owned::<Entity<Self>>(cx).map(|own| own.read(cx));
        let mut seen = HashSet::new();
        let candidates = w
            .session_current()
            .into_iter()
            .chain(w.repos().iter().map(|r| r.path.as_str()))
            .filter(|p| seen.insert(*p));
        for path in candidates {
            let Some(st) = Repo::get_in(cx, scope_id, path).and_then(Repo::status) else {
                continue;
            };
            if let Some(branch) = &st.branch
                && let Some(key) = extract_keys(branch, &known).into_iter().next()
            {
                return key.split('-').next().map(String::from);
            }
            if let Some(key) = own.and_then(|c| c.key_for(scope_id, path, st, &known)) {
                return key.split('-').next().map(String::from);
            }
        }
        None
    }
}

/// The issue of the mission's branch, beside its repositories.
pub(super) struct BranchJiraChip {
    cache: JiraKeyCache,
    _own: Subscription,
    _workspace: Subscription,
    _settings: Subscription,
}

impl BranchJiraChip {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = OwnCommits::global(cx);
        let _own = cx.observe(&own, |_, _, cx| cx.notify());
        let _workspace = Workspace::observe(cx, |_, cx| cx.notify());
        let _settings = cx.observe(&Settings::global(cx), |_, _, cx| cx.notify());
        Self {
            cache: JiraKeyCache::default(),
            _own,
            _workspace,
            _settings,
        }
    }
}

impl Render for BranchJiraChip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let Some(current) = w.session_current().map(str::to_owned) else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        let Some(st) = Repo::get(cx, &current).and_then(Repo::status).cloned() else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        self.cache.sync(&scope, cx);
        let branch = st.branch.as_deref().unwrap_or_default();
        let key = self.cache.detect_key([branch], cx).or_else(|| {
            let own = OwnCommits::global(cx);
            let subjects = own.update(cx, |c, cx| c.ensure(&scope, &current, &st, cx));
            self.cache
                .detect_key(subjects.iter().map(String::as_str), cx)
        });
        let Some(key) = key else {
            self.cache.issues.clear();
            return div().hidden().into_any_element();
        };
        let state = self.cache.ensure_key(&scope, &key, cx);
        self.cache.issues.retain(|k, _| *k == key);
        issue_chip("branch.jira", &key, &state, scope, window, cx).into_any_element()
    }
}
