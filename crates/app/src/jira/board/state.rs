//! Board state, loading, filtering, keyboard navigation, optimistic transitions and linked repos.

use std::collections::{HashMap, HashSet};

use detached_core::tracker::{Board, BoardColumn, BoardData, Issue, StatusCategory, extract_keys};
use gpui_kit::{App, AppContext, Context, Entity, FocusHandle, ScrollHandle, Subscription, Window};
use kernel::calls::JiraBoards;
use kernel::forge as kernel_forge;
use kernel::jira as kernel_jira;
use kernel::repo::Repo;
use kernel::resource::{Interest, Known};
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::controls::{FieldEvent, FieldState};
use kit::fuzzy;

use super::format::{VIEW_STATE_KEY, board_state_keys, column_for_issue};
use crate::jira::chip::OwnCommits;
use crate::jira::view::{JiraView, ViewMode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum AssigneeFilter {
    Unassigned,
    Named(String),
}

#[derive(Clone)]
pub(super) struct OptimisticStatus {
    pub status_id: String,
    pub status: String,
    pub category: StatusCategory,
    pub applied: bool,
}

pub(in super::super) struct BoardState {
    pub boards: Option<(Interest<JiraBoards>, Subscription)>,
    pub selected_board_id: Option<String>,
    pub user_picked: bool,
    pub data: Option<(Interest<BoardData>, Subscription)>,
    pub filter_input: Entity<FieldState>,
    pub only_mine: bool,
    pub assignee_filter: Option<AssigneeFilter>,
    pub type_filter: Option<String>,
    pub(super) optimistic: HashMap<String, OptimisticStatus>,
    /// The cards whose move is on its way, and where to.
    pub(super) moving: HashMap<String, BoardColumn>,
    pub focus: FocusHandle,
    pub(super) columns: ScrollHandle,
    pub(super) col_scrolls: Vec<ScrollHandle>,
    _filter_sub: Subscription,
}

impl BoardState {
    pub(in super::super) fn new(window: &mut Window, cx: &mut Context<JiraView>) -> Self {
        let filter_input = cx.new(|cx| FieldState::new(window, cx).placeholder("Filter cards"));
        let own = OwnCommits::global(cx);
        let _filter_sub = Subscription::join(
            cx.subscribe(&filter_input, |_, _, e: &FieldEvent, cx| {
                if matches!(e, FieldEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&own, |this, _, cx| {
                if this.mode == ViewMode::Board && this.board.boards.is_some() {
                    this.pick_and_watch_board(cx);
                }
            }),
        );
        Self {
            boards: None,
            selected_board_id: None,
            user_picked: false,
            data: None,
            filter_input,
            only_mine: false,
            assignee_filter: None,
            type_filter: None,
            optimistic: HashMap::new(),
            moving: HashMap::new(),
            columns: ScrollHandle::new(),
            col_scrolls: Vec::new(),
            focus: cx.focus_handle().tab_stop(true),
            _filter_sub,
        }
    }

    pub(in super::super) fn reset_account(&mut self) {
        self.boards = None;
        self.selected_board_id = None;
        self.user_picked = false;
        self.data = None;
        self.optimistic.clear();
        self.moving.clear();
        self.only_mine = false;
        self.assignee_filter = None;
        self.type_filter = None;
    }
}

pub(super) struct LinkedInfo {
    pub branch: Option<(String, String)>,
    pub mr: Option<(String, u64, String, String)>,
}

pub(super) struct VisibleColumn<'a> {
    pub column: &'a BoardColumn,
    pub total_count: usize,
    pub issues: Vec<Issue>,
}

impl JiraView {
    pub(in super::super) fn ensure_board_loaded(&mut self, cx: &mut Context<Self>) {
        if self.sources(cx).is_empty() {
            self.board.reset_account();
            return;
        }
        self.load_workspace_branches(cx);
        if self.board.boards.is_none() {
            self.watch_boards(cx);
        } else {
            self.pick_and_watch_board(cx);
            self.ensure_board_selection(cx);
        }
    }

    fn load_workspace_branches(&self, cx: &mut App) {
        let scope_id = self.scope.id().clone();
        let repos: Vec<String> = Workspace::get(cx)
            .repos()
            .iter()
            .map(|r| r.path.clone())
            .collect();
        for path in repos {
            let needs =
                Repo::get_in(cx, &scope_id, &path).is_some_and(|r| r.branch_names.is_none());
            if needs {
                Repo::update_in(cx, &scope_id, &path, |r, cx| r.load_branch_names(cx));
            }
        }
    }

    pub(in super::super) fn watch_boards(&mut self, cx: &mut Context<Self>) {
        if self.sources(cx).is_empty() {
            self.board.reset_account();
            return;
        }
        let res = kernel_jira::boards(cx, self.scope.clone(), self.source.clone());
        let watch = cx.observe(&res, |this, _, cx| {
            this.pick_and_watch_board(cx);
        });
        let ready = res.read(cx).value.is_some();
        self.board.boards = Some((Interest::view(res, cx), watch));
        if ready {
            self.pick_and_watch_board(cx);
        }
    }

    pub(super) fn sorted_boards(&self, cx: &App) -> Vec<Board> {
        let Some(mut boards) = self
            .board
            .boards
            .as_ref()
            .and_then(|(b, _)| b.read(cx).value.as_ref())
            .map(|b| b.boards.clone())
        else {
            return Vec::new();
        };
        if let Some(proj) = OwnCommits::workspace_project_key(self.scope.id(), &boards, cx) {
            boards.sort_by_key(|b| {
                !b.project
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(&proj))
            });
        }
        boards
    }

    fn current_user(&self, cx: &App) -> Option<String> {
        self.board
            .boards
            .as_ref()
            .and_then(|(b, _)| b.read(cx).value.as_ref())
            .and_then(|b| b.me.clone())
    }

    pub(super) fn current_user_reason(&self, cx: &App) -> Option<String> {
        let Some((boards, _)) = &self.board.boards else {
            return Some("Reading who you are…".into());
        };
        match boards.read(cx).known() {
            Known::Reading => Some("Reading who you are…".into()),
            Known::Failed(why) => Some(why.to_owned()),
            Known::Is(b, _) if b.me.is_some() => None,
            Known::Is(b, _) => Some(
                b.me_error
                    .clone()
                    .unwrap_or_else(|| "It is not known who you are here".into()),
            ),
        }
    }

    pub(super) fn pick_and_watch_board(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let Some((boards_res, _)) = &self.board.boards else {
            return;
        };
        let state = boards_res.read(cx);
        if state.value.is_none() {
            cx.notify();
            return;
        }
        let raw_boards = state
            .value
            .as_ref()
            .map(|b| b.boards.clone())
            .unwrap_or_default();
        let pending = OwnCommits::ensure_for_projects(&self.scope, &raw_boards, cx);
        let boards = self.sorted_boards(cx);
        let [key, old] = board_state_keys(self.scope.id(), self.source.as_ref());
        let saved = ui_state::get::<String>(&key, cx)
            .or_else(|| ui_state::get(&old, cx))
            .or_else(|| ui_state::get::<u64>(&old, cx).map(|n| n.to_string()));
        let keep_selected = |id: &str| boards.iter().find(|b| b.id == id).cloned();
        let chosen = if self.board.user_picked
            && let Some(b) = self
                .board
                .selected_board_id
                .as_deref()
                .and_then(keep_selected)
        {
            Some(b)
        } else if let Some(b) = saved.as_deref().and_then(keep_selected) {
            Some(b)
        } else if pending
            && let Some(b) = self
                .board
                .selected_board_id
                .as_deref()
                .and_then(keep_selected)
        {
            Some(b)
        } else {
            boards.first().cloned()
        };
        let next_id = chosen.as_ref().map(|b| b.id.clone());
        let changed = self.board.selected_board_id != next_id || self.board.data.is_none();
        self.board.selected_board_id = next_id;
        if changed {
            self.watch_board_data(chosen, cx);
        }
        cx.notify();
    }

    pub(super) fn select_board(&mut self, board: Board, cx: &mut Context<Self>) {
        self.board.selected_board_id = Some(board.id.clone());
        self.board.user_picked = true;
        self.board.optimistic.clear();
        self.board.moving.clear();
        self.selected_key = None;
        let [key, _] = board_state_keys(self.scope.id(), self.source.as_ref());
        ui_state::set(&key, &board.id, cx);
        self.watch_board_data(Some(board), cx);
        cx.notify();
    }

    pub(in super::super) fn watch_board_data(
        &mut self,
        board: Option<Board>,
        cx: &mut Context<Self>,
    ) {
        let res = kernel_jira::board_data(
            cx,
            self.scope.clone(),
            self.source.clone(),
            board,
            self.active_jql.clone(),
        );
        let watch = cx.observe(&res, |this, res, cx| {
            let state = res.read(cx);
            if !state.loading() && state.value.is_some() {
                if state.error.is_none() {
                    this.board.optimistic.retain(|_, opt| !opt.applied);
                }
                this.ensure_board_selection(cx);
            }
            cx.notify();
        });
        let ready = {
            let state = res.read(cx);
            !state.loading() && state.value.is_some()
        };
        self.board.data = Some((Interest::view(res, cx), watch));
        if ready {
            self.ensure_board_selection(cx);
        }
    }

    pub(super) fn sync_board_selection(&mut self, data: &BoardData, cx: &App) -> Option<String> {
        let cols = self.visible_columns(data, cx);
        if let Some(key) = self.selected_key.as_deref()
            && cols.iter().any(|c| c.issues.iter().any(|i| i.key == key))
        {
            return Some(key.to_string());
        }
        self.selected_key = cols
            .iter()
            .flat_map(|c| c.issues.iter())
            .next()
            .map(|i| i.key.clone());
        self.selected_key.clone()
    }

    fn ensure_board_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = self.board_data(cx) {
            self.sync_board_selection(&data, cx);
        }
    }

    pub(in super::super) fn board_data(&self, cx: &App) -> Option<BoardData> {
        self.board
            .data
            .as_ref()
            .and_then(|(d, _)| d.read(cx).value.clone())
    }

    pub(super) fn effective_issue(&self, issue: &Issue) -> Issue {
        let mut out = issue.clone();
        if let Some(opt) = self.board.optimistic.get(&issue.key) {
            out.status_id = opt.status_id.clone();
            out.status = opt.status.clone();
            out.status_category = opt.category;
        }
        if let Some(to) = self.board.moving.get(&issue.key) {
            out.status_id = to.statuses.first().cloned().unwrap_or_default();
            out.status = to.name.clone();
            out.status_category = to.category.unwrap_or(out.status_category);
        }
        out
    }

    fn matches_filters(&self, issue: &Issue, cx: &App) -> bool {
        let typed = self.board.filter_input.read(cx).value();
        if !fuzzy::among(&typed, &[&issue.key, &issue.summary]) {
            return false;
        }
        if self.board.only_mine {
            if let Some(me) = self.current_user(cx)
                && !issue
                    .assignee
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&me))
            {
                return false;
            }
        } else if let Some(filter) = &self.board.assignee_filter {
            match filter {
                AssigneeFilter::Unassigned if issue.assignee.is_some() => return false,
                AssigneeFilter::Named(name) if issue.assignee.as_deref() != Some(name.as_str()) => {
                    return false;
                }
                _ => {}
            }
        }
        if let Some(ty) = &self.board.type_filter
            && issue.issue_type != *ty
        {
            return false;
        }
        true
    }

    pub(super) fn visible_columns<'a>(
        &self,
        data: &'a BoardData,
        cx: &App,
    ) -> Vec<VisibleColumn<'a>> {
        let mut cols: Vec<VisibleColumn<'a>> = data
            .columns
            .iter()
            .map(|column| VisibleColumn {
                column,
                total_count: 0,
                issues: Vec::new(),
            })
            .collect();
        for raw in &data.issues {
            let issue = self.effective_issue(raw);
            let Some(ix) = column_for_issue(&data.columns, &issue) else {
                continue;
            };
            cols[ix].total_count += 1;
            if self.matches_filters(&issue, cx) {
                cols[ix].issues.push(issue);
            }
        }
        cols
    }

    pub(super) fn linked_map(&self, issues: &[Issue], cx: &App) -> HashMap<String, LinkedInfo> {
        let known: HashSet<String> = issues
            .iter()
            .filter_map(|i| {
                if !i.project.is_empty() {
                    Some(i.project.clone())
                } else {
                    i.key.split('-').next().map(String::from)
                }
            })
            .collect();
        if known.is_empty() {
            return HashMap::new();
        }
        let mut map: HashMap<String, LinkedInfo> = HashMap::new();
        let w = Workspace::get(cx);
        let scope_id = self.scope.id();
        for repo in w.repos() {
            let repo_name = w.name_of(&repo.path).to_string();
            if let Some(r) = Repo::get_in(cx, scope_id, &repo.path) {
                let current = r.status().and_then(|s| s.branch.as_deref());
                let listed = r.branch_names.as_deref().unwrap_or(&[]);
                for branch in current.into_iter().chain(listed.iter().map(String::as_str)) {
                    for key in extract_keys(branch, &known) {
                        let entry = map.entry(key).or_insert(LinkedInfo {
                            branch: None,
                            mr: None,
                        });
                        if entry.branch.is_none() {
                            entry.branch = Some((repo_name.clone(), branch.to_string()));
                        }
                    }
                }
            }
            for mr in kernel_forge::loaded_mrs(cx, scope_id, &repo.path) {
                let mut keys = extract_keys(&mr.source_branch, &known);
                keys.extend(extract_keys(&mr.title, &known));
                for key in keys {
                    let entry = map.entry(key).or_insert(LinkedInfo {
                        branch: None,
                        mr: None,
                    });
                    if entry.mr.is_none() {
                        entry.mr = Some((
                            repo.path.clone(),
                            mr.number,
                            crate::forge::number(&mr),
                            mr.title.clone(),
                        ));
                    }
                }
            }
        }
        map
    }

    pub(in super::super) fn set_mode(
        &mut self,
        mode: ViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        let val = match mode {
            ViewMode::List => "list",
            ViewMode::Board => "board",
        };
        ui_state::set(VIEW_STATE_KEY, val, cx);
        match mode {
            ViewMode::Board => {
                self.detail_wait = None;
                if let Some(detail) = &self.detail {
                    detail.update(cx, |d, cx| d.set_seen(false, cx));
                }
                self.ensure_board_loaded(cx);
                if let Some(key) = self.selected_key.clone() {
                    self.reveal_board_card(&key, cx);
                }
                self.board.focus.focus(window, cx);
            }
            ViewMode::List => {
                // The board marks a card without its details, and may mark one the list has not.
                let rows = self.issues(cx);
                let here = |key: &String| rows.is_empty() || rows.iter().any(|i| i.key == *key);
                let marked = self.selected_key.clone().filter(here);
                if let Some(key) = marked.or_else(|| Some(rows.first()?.key.clone())) {
                    self.watch_detail(key, cx);
                }
                let marked = |i: &Issue| Some(&i.key) == self.selected_key.as_ref();
                if let Some(at) = self.issues(cx).iter().position(marked) {
                    self.list_scroll.scroll_to_item(at);
                }
                self.focus.focus(window, cx);
            }
        }
        cx.notify();
    }
}
