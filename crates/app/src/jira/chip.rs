//! Reusable interactive Jira issue chip, lazy per-key cache, and top-bar branch chip.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use detached_core::capped::CapMap;
use detached_core::git::branches::own_commit_subjects;
use detached_core::tracker::{Board, StatusCategory, TrackerSource, extract_keys};
use detached_core::types::RepoStatus;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Div, ElementId, Entity, FontWeight, Global, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{JiraIssueDetail, Scope, ScopeId};
use kernel::jira as kernel_jira;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::{Event as WorkspaceEvent, Workspace};
use ui::{self, DrawnMenu, radius, space, text, theme, theme::mono};

use super::{
    apply_transition, open_in_browser, open_issue, status_bg, status_color, transition_target,
};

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
                    source,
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

/// Interactive Jira chip: shows `<KEY>` + status colored by status category; hover shows tooltip,
/// click opens a menu with summary, assignee, status, Open in Jira, Open in Jira app & transitions.
pub(crate) fn issue_chip(
    id: impl Into<ElementId>,
    key: &str,
    state: &JiraChipState,
    scope: Scope,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let t = theme(cx);
    let id = id.into();
    let menu_id = SharedString::from(format!("{id}.menu"));
    let detail = state.detail.as_ref();
    let cat = detail.map_or(StatusCategory::Unknown, |d| d.issue.status_category);
    let ink = status_color(cat, cx);
    let bg = status_bg(cat, cx);

    let (status_label, tip, aria) = match detail {
        Some(d) => {
            let assignee = d.issue.assignee.as_deref().unwrap_or("Unassigned");
            let tip = format!(
                "{}: {} · {} · {}",
                d.issue.key, d.issue.summary, d.issue.status, assignee
            );
            let aria = format!("{} {}", d.issue.key, d.issue.status);
            (Some(d.issue.status.clone()), tip, aria)
        }
        None => match &state.error {
            Some(err) if !state.loading => (
                None,
                format!("{key} · {err}"),
                format!("{key} error: {err}"),
            ),
            _ => (None, format!("{key} · Loading…"), key.to_string()),
        },
    };

    let mut menu = DrawnMenu::default();
    if let Some(d) = detail {
        let assignee = d.issue.assignee.as_deref().unwrap_or("Unassigned");
        let info = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .px(space::MD)
            .py(space::XS)
            .max_w(ui::theme::control::modal_button_max())
            .child(
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(format!("{}: {}", d.issue.key, d.issue.summary)),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(format!("{} · {}", d.issue.status, assignee)),
            );
        menu = menu.child(info).separator();
        let url = d.issue.web_url.clone();
        menu = menu.item("Open in browser", move |_, cx| {
            open_in_browser(url.clone(), cx);
        });
    } else if let Some(err) = &state.error
        && !state.loading
    {
        menu = menu
            .child(
                div()
                    .px(space::MD)
                    .py(space::XS)
                    .max_w(ui::theme::control::modal_button_max())
                    .text_size(text::label())
                    .text_color(t.error)
                    .child(err.clone()),
            )
            .separator();
    }
    let open_key = key.to_string();
    let open_source = state.source.clone();
    menu = menu.item("Open in Issues", move |window, cx| {
        open_issue(open_key.clone(), open_source.clone(), window, cx);
    });
    if let Some(d) = detail
        && !d.transitions.is_empty()
    {
        menu = menu.separator().section("Move to");
        for tr in &d.transitions {
            let sc = scope.clone();
            let src = state.source.clone();
            let k = d.issue.key.clone();
            let to = transition_target(src.as_ref(), tr);
            let tname = tr.name.clone();
            menu = menu.item(tr.name.clone(), move |_, cx| {
                apply_transition(
                    sc.clone(),
                    src.clone(),
                    k.clone(),
                    to.clone(),
                    tname.clone(),
                    cx,
                );
            });
        }
    }

    let trigger = ui::pressable_shrink(id)
        .test_support()
        .role(Role::Button)
        .aria_label(aria)
        .aria_description(tip.clone())
        .h(ui::theme::room::chip())
        .px(space::SM)
        .gap(space::XS)
        .rounded(radius::BADGE)
        .bg(bg)
        .border_1()
        .border_color(ink.opacity(0.4))
        .text_size(text::label())
        .hover(|s| s.bg(t.hover))
        .tooltip(ui::tooltip::for_text(tip))
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(key.to_string()),
        )
        .when_some(status_label, |d, status| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .max_w(ui::theme::control::repo_chip_max())
                    .text_color(t.muted)
                    .child(status),
            )
        });

    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(menu.button(menu_id, trigger, window, cx))
}

/// Compact chip for a local/remote git branch linked to a Jira issue on a board card.
pub(crate) fn branch_link_chip(
    id: impl Into<ElementId>,
    branch: &str,
    repo_name: &str,
    cx: &App,
) -> Div {
    let t = theme(cx);
    let label = branch.to_string();
    let tip = format!("{repo_name} · {branch}");
    div().flex_none().child(
        div()
            .id(id)
            .test_support()
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(space::XS)
            .h(ui::theme::room::chip())
            .px(space::SM)
            .rounded(radius::BADGE)
            .bg(t.card_inset)
            .border_1()
            .border_color(t.line)
            .text_size(text::label())
            .text_color(t.muted)
            .tooltip(ui::tooltip::for_text(tip))
            .child(ui::Icon::Branch.size(ui::theme::control::SMALL_ICON))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .max_w(ui::theme::control::repo_chip_max())
                    .font_family(mono(cx))
                    .child(label),
            ),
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
    let t = theme(cx);
    let tip = format!("{label} {title}");
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            ui::pressable_shrink(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .h(ui::theme::room::chip())
                .px(space::SM)
                .gap(space::XS)
                .rounded(radius::BADGE)
                .bg(t.card_inset)
                .border_1()
                .border_color(t.accent.opacity(0.4))
                .text_size(text::label())
                .text_color(t.accent)
                .hover(|s| s.bg(t.hover))
                .tooltip(ui::tooltip::for_text(tip))
                .on_click(move |_, w, cx| {
                    ui::overlay::close(w, cx);
                    crate::forge::show_mr(cx, w, repo.clone(), number);
                })
                .child(ui::Icon::Mr.size(ui::theme::control::SMALL_ICON))
                .child(div().flex_none().font_family(mono(cx)).child(label)),
        )
}

#[derive(Clone, PartialEq, Eq)]
struct OwnKey {
    head: String,
    upstream: Option<String>,
    seq: u64,
}

#[derive(Default)]
struct OwnCommitEntry {
    seq: u64,
    in_flight: Option<OwnKey>,
    loaded: Option<OwnKey>,
    subjects: Vec<String>,
}

struct GlobalOwnCommits(Entity<OwnCommits>);
impl Global for GlobalOwnCommits {}

/// Shared observable cache of each local repo's own non-merge commit subjects.
pub(super) struct OwnCommits {
    repos: HashMap<String, OwnCommitEntry>,
    _workspace: Subscription,
}

impl OwnCommits {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalOwnCommits>() {
            return g.0.clone();
        }
        let entity = cx.new(|cx| {
            let w = Workspace::global(cx);
            let _workspace =
                cx.subscribe(
                    &w,
                    |this: &mut Self, _, event: &WorkspaceEvent, cx| match event {
                        WorkspaceEvent::Status(path) => {
                            this.repos.entry(path.clone()).or_default().seq += 1;
                            cx.notify();
                        }
                        WorkspaceEvent::Switched | WorkspaceEvent::SessionChanged => {
                            for entry in this.repos.values_mut() {
                                entry.seq += 1;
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
        cx.set_global(GlobalOwnCommits(entity.clone()));
        entity
    }

    fn ensure(
        &mut self,
        scope: &Scope,
        repo: &str,
        st: &RepoStatus,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        if !scope.id().is_local() || !kernel_jira::has_sources(cx, scope.id()) {
            return Vec::new();
        }
        let Some(head) = st.head.clone() else {
            return Vec::new();
        };
        let upstream = st.upstream.clone();
        let entry = self.repos.entry(repo.to_string()).or_default();
        let want = OwnKey {
            head: head.clone(),
            upstream: upstream.clone(),
            seq: entry.seq,
        };
        let same = entry
            .loaded
            .as_ref()
            .is_some_and(|k| k.head == head && k.upstream == upstream);
        let need_load =
            entry.loaded.as_ref() != Some(&want) && entry.in_flight.as_ref() != Some(&want);
        if need_load {
            if !same {
                entry.subjects.clear();
            }
            entry.in_flight = Some(want.clone());
            let core = kernel::core(cx).clone();
            let repo_path = repo.to_string();
            let task = kernel::blocking::run(cx, move || {
                let env = core.env();
                own_commit_subjects(&env, Path::new(&repo_path), &head, upstream.as_deref())
            });
            let repo_key = repo.to_string();
            kernel::spawn_entity(cx, async move |this, cx| {
                let loaded = task.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    let entry = this.repos.entry(repo_key).or_default();
                    if entry.in_flight.as_ref() == Some(&want) {
                        entry.in_flight = None;
                        entry.loaded = Some(want);
                        entry.subjects = loaded;
                        cx.notify();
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

    fn is_in_flight(&self, repo: &str, st: &RepoStatus) -> bool {
        let Some(head) = st.head.as_deref() else {
            return false;
        };
        let Some(entry) = self.repos.get(repo) else {
            return false;
        };
        entry
            .in_flight
            .as_ref()
            .is_some_and(|k| k.head == head && k.upstream == st.upstream && k.seq == entry.seq)
    }

    fn key_for(
        &self,
        scope_id: &ScopeId,
        repo: &str,
        st: &RepoStatus,
        known: &HashSet<String>,
    ) -> Option<String> {
        if !scope_id.is_local() {
            return None;
        }
        let head = st.head.as_deref()?;
        let entry = self.repos.get(repo)?;
        let loaded = entry.loaded.as_ref()?;
        if loaded.head != head || loaded.upstream != st.upstream || loaded.seq != entry.seq {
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
        if !scope.id().is_local() || !kernel_jira::has_sources(cx, scope.id()) {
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
                c.is_in_flight(&path, &st)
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
        let own = cx.try_global::<GlobalOwnCommits>().map(|g| g.0.read(cx));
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

/// Top-bar Jira chip placed right next to the current branch pill.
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
