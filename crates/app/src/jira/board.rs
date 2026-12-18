//! Kanban board view for the Jira app: columns, drag-to-transition, filters, keyboard & context menu.

use std::collections::{BTreeSet, HashMap, HashSet};

use detached_core::tracker::{
    Board, BoardColumn, BoardData, BoardKind, Issue, Sprint, StatusCategory, TrackerSource,
    Transition, extract_keys,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{JiraBoards, JiraEdit, JiraRead, JiraView as KernelJiraView};
use kernel::forge as kernel_forge;
use kernel::jira as kernel_jira;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::{self, DrawnMenu, Icon, Menu, radius, space, text, theme, theme::mono};

use super::chip::{branch_link_chip, mr_link_chip};
use super::view::{JiraView, ViewMode};
use super::{
    ask_agent_for_issue, copy_issue_key, create_branch_for_issue, new_session_for_issue,
    open_in_browser, start_mission_for_issue, status_color, transition_target,
};
use crate::keymap;

pub(super) const VIEW_STATE_KEY: &str = "jira.view";

pub(super) fn board_state_key(source: Option<&TrackerSource>) -> String {
    let suffix = source
        .map(TrackerSource::storage_key)
        .unwrap_or_else(|| "default".into());
    format!("jira.board.{suffix}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AssigneeFilter {
    Unassigned,
    Named(String),
}

#[derive(Clone)]
pub(super) struct OptimisticStatus {
    status_id: String,
    status: String,
    category: StatusCategory,
    applied: bool,
}

#[derive(Clone)]
pub(super) struct PendingTransition {
    key: String,
    column_name: String,
    transitions: Vec<Transition>,
}

#[derive(Clone)]
struct CardDrag {
    key: String,
    summary: String,
}

struct CardDragPreview {
    key: String,
    summary: String,
}

impl Render for CardDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        ui::glass(div(), cx)
            .flex()
            .items_center()
            .gap(space::SM)
            .max_w(theme::jira::column_w())
            .px(space::MD)
            .py(space::SM)
            .child(
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
                    .child(self.key.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(self.summary.clone()),
            )
    }
}

pub(super) struct BoardState {
    pub boards: Option<(Interest<JiraBoards>, Subscription)>,
    pub selected_board_id: Option<String>,
    pub data: Option<(Interest<BoardData>, Subscription)>,
    pub filter_input: Entity<InputState>,
    pub only_mine: bool,
    pub assignee_filter: Option<AssigneeFilter>,
    pub type_filter: Option<String>,
    pub detail_open: bool,
    pub optimistic: HashMap<String, OptimisticStatus>,
    pub pending_choice: Option<PendingTransition>,
    pub focus: FocusHandle,
    _filter_sub: Subscription,
}

impl BoardState {
    pub(super) fn new(detail_open: bool, window: &mut Window, cx: &mut Context<JiraView>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter cards…"));
        let _filter_sub = cx.subscribe(&filter_input, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            boards: None,
            selected_board_id: None,
            data: None,
            filter_input,
            only_mine: false,
            assignee_filter: None,
            type_filter: None,
            detail_open,
            optimistic: HashMap::new(),
            pending_choice: None,
            focus: cx.focus_handle().tab_stop(true),
            _filter_sub,
        }
    }

    pub(super) fn reset_account(&mut self) {
        self.boards = None;
        self.selected_board_id = None;
        self.data = None;
        self.optimistic.clear();
        self.pending_choice = None;
    }
}

struct LinkedInfo {
    branch: Option<(String, String)>,
    mr: Option<(String, u64, String, String)>,
}

struct VisibleColumn<'a> {
    column: &'a BoardColumn,
    total_count: usize,
    issues: Vec<Issue>,
}

impl JiraView {
    pub(super) fn ensure_board_loaded(&mut self, cx: &mut Context<Self>) {
        if self.sources(cx).is_empty() {
            self.board.reset_account();
            return;
        }
        self.load_workspace_branches(cx);
        if self.board.boards.is_none() {
            self.watch_boards(cx);
        } else if self.board.data.is_none() {
            self.pick_and_watch_board(cx);
        } else {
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

    pub(super) fn watch_boards(&mut self, cx: &mut Context<Self>) {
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

    fn sorted_boards(&self, cx: &App) -> Vec<Board> {
        let Some(mut boards) = self
            .board
            .boards
            .as_ref()
            .and_then(|(b, _)| b.read(cx).value.as_ref())
            .map(|b| b.boards.clone())
        else {
            return Vec::new();
        };
        if let Some(proj) = self.current_project_key(&boards, cx) {
            boards.sort_by_key(|b| {
                !b.project
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(&proj))
            });
        }
        boards
    }

    fn current_project_key(&self, boards: &[Board], cx: &App) -> Option<String> {
        let known: HashSet<String> = boards.iter().filter_map(|b| b.project.clone()).collect();
        if known.is_empty() {
            return None;
        }
        let w = Workspace::get(cx);
        let scope_id = self.scope.id();
        let candidates = w
            .session_current()
            .into_iter()
            .chain(w.repos().iter().map(|r| r.path.as_str()));
        for path in candidates {
            let Some(repo) = Repo::get_in(cx, scope_id, path) else {
                continue;
            };
            if let Some(st) = repo.status() {
                if let Some(branch) = &st.branch
                    && let Some(key) = extract_keys(branch, &known).into_iter().next()
                {
                    return key.split('-').next().map(String::from);
                }
                if let Some(c) = &st.last_commit
                    && let Some(key) = extract_keys(&c.subject, &known).into_iter().next()
                {
                    return key.split('-').next().map(String::from);
                }
            }
        }
        None
    }

    fn current_user(&self, cx: &App) -> Option<String> {
        self.board
            .boards
            .as_ref()
            .and_then(|(b, _)| b.read(cx).value.as_ref())
            .and_then(|b| b.me.clone())
    }

    pub(super) fn pick_and_watch_board(&mut self, cx: &mut Context<Self>) {
        let Some((boards_res, _)) = &self.board.boards else {
            return;
        };
        let state = boards_res.read(cx);
        if state.value.is_none() && state.loading() {
            return;
        }
        let boards = self.sorted_boards(cx);
        let chosen = if let Some(id) = self.board.selected_board_id.as_deref()
            && let Some(b) = boards.iter().find(|b| b.id == id)
        {
            Some(b.clone())
        } else {
            let state_key = board_state_key(self.source.as_ref());
            let saved = ui_state::get::<String>(&state_key, cx)
                .or_else(|| ui_state::get::<u64>(&state_key, cx).map(|n| n.to_string()));
            saved
                .and_then(|id| boards.iter().find(|b| b.id == id).cloned())
                .or_else(|| boards.first().cloned())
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
        self.board.optimistic.clear();
        self.board.pending_choice = None;
        self.selected_key = None;
        self.board.detail_open = false;
        ui_state::set(&board_state_key(self.source.as_ref()), &board.id, cx);
        self.watch_board_data(Some(board), cx);
        cx.notify();
    }

    pub(super) fn watch_board_data(&mut self, board: Option<Board>, cx: &mut Context<Self>) {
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

    fn sync_board_selection(&mut self, data: &BoardData, cx: &App) -> Option<String> {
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

    pub(super) fn board_data(&self, cx: &App) -> Option<BoardData> {
        self.board
            .data
            .as_ref()
            .and_then(|(d, _)| d.read(cx).value.clone())
    }

    fn effective_issue(&self, issue: &Issue) -> Issue {
        let mut out = issue.clone();
        if let Some(opt) = self.board.optimistic.get(&issue.key) {
            out.status_id = opt.status_id.clone();
            out.status = opt.status.clone();
            out.status_category = opt.category;
        }
        out
    }

    fn matches_filters(&self, issue: &Issue, cx: &App) -> bool {
        let q = self
            .board
            .filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        if !q.is_empty()
            && !issue.key.to_lowercase().contains(&q)
            && !issue.summary.to_lowercase().contains(&q)
        {
            return false;
        }
        if self.board.only_mine {
            let Some(me) = self.current_user(cx) else {
                return false;
            };
            if !issue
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

    fn visible_columns<'a>(&self, data: &'a BoardData, cx: &App) -> Vec<VisibleColumn<'a>> {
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

    pub(super) fn board_step_card(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.board.pending_choice.is_some() {
            return;
        }
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let cols = self.visible_columns(&data, cx);
        let current = self.selected_key.as_deref().and_then(|k| {
            cols.iter().enumerate().find_map(|(ci, col)| {
                col.issues
                    .iter()
                    .position(|i| i.key == k)
                    .map(|ri| (ci, ri))
            })
        });
        let next_key = match current {
            Some((ci, ri)) => {
                let len = cols[ci].issues.len();
                let next = (ri as isize + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
                cols[ci].issues.get(next).map(|i| i.key.clone())
            }
            None => cols
                .iter()
                .flat_map(|c| c.issues.iter())
                .next()
                .map(|i| i.key.clone()),
        };
        if let Some(key) = next_key {
            self.select_board_card(key, false, cx);
        }
    }

    pub(super) fn board_step_column(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.board.pending_choice.is_some() {
            return;
        }
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let cols = self.visible_columns(&data, cx);
        let current = self.selected_key.as_deref().and_then(|k| {
            cols.iter().enumerate().find_map(|(ci, col)| {
                col.issues
                    .iter()
                    .position(|i| i.key == k)
                    .map(|ri| (ci, ri))
            })
        });
        let next_key = match current {
            Some((ci, ri)) => {
                let mut idx = ci as isize + delta;
                while idx >= 0 && (idx as usize) < cols.len() {
                    let col = &cols[idx as usize];
                    if !col.issues.is_empty() {
                        let card = ri.min(col.issues.len() - 1);
                        return self.select_board_card(col.issues[card].key.clone(), false, cx);
                    }
                    idx += delta.signum();
                }
                None
            }
            None => cols
                .iter()
                .flat_map(|c| c.issues.iter())
                .next()
                .map(|i| i.key.clone()),
        };
        if let Some(key) = next_key {
            self.select_board_card(key, false, cx);
        }
    }

    pub(super) fn board_open_selected(&mut self, cx: &mut Context<Self>) {
        if self.board.pending_choice.is_some() {
            return;
        }
        let Some(data) = self.board_data(cx) else {
            return;
        };
        if let Some(key) = self.sync_board_selection(&data, cx) {
            self.board.detail_open = true;
            self.watch_detail(key, cx);
            cx.notify();
        }
    }

    pub(super) fn board_move_selected(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.board.pending_choice.is_some() {
            return;
        }
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let Some(key) = self.sync_board_selection(&data, cx) else {
            return;
        };
        let Some(raw) = data.issues.iter().find(|i| i.key == key) else {
            return;
        };
        let issue = self.effective_issue(raw);
        let Some(col_ix) = column_for_issue(&data.columns, &issue) else {
            return;
        };
        let target = col_ix as isize + delta;
        if target < 0 || (target as usize) >= data.columns.len() {
            return;
        }
        self.move_card_to_column(&key, target as usize, window, cx);
    }

    fn select_board_card(&mut self, key: String, open_detail: bool, cx: &mut Context<Self>) {
        self.selected_key = Some(key.clone());
        if open_detail {
            self.board.detail_open = true;
        }
        if self.board.detail_open {
            self.watch_detail(key, cx);
        }
        cx.notify();
    }

    pub(super) fn move_card_to_column(
        &mut self,
        key: &str,
        target_col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let Some(target_col) = data.columns.get(target_col_ix).cloned() else {
            return;
        };
        let Some(raw) = data.issues.iter().find(|i| i.key == key) else {
            return;
        };
        let issue = self.effective_issue(raw);
        if column_for_issue(&data.columns, &issue) == Some(target_col_ix) {
            return;
        }
        let key = key.to_string();
        let scope = self.scope.clone();
        let source = self.source.clone();
        let fetch = scope.jira_read(
            cx,
            JiraRead::Transitions {
                source: source.clone(),
                key: key.clone(),
            },
            |view| match view {
                KernelJiraView::Transitions(trs) => Some(trs),
                _ => None,
            },
        );
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| match result {
                Ok(transitions) => {
                    let matched = matching_transitions(&target_col, &transitions);
                    match matched.as_slice() {
                        [] => {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.notify(
                                    Notice {
                                        level: Level::Warn,
                                        title: format!("Cannot move {key} to {}", target_col.name),
                                        body: Some(format!(
                                            "No available transition to {}.",
                                            target_col.name
                                        )),
                                        ..Notice::default()
                                    },
                                    cx,
                                );
                            });
                        }
                        [only] => {
                            this.apply_board_transition(key, (*only).clone(), cx);
                        }
                        many => {
                            this.board.pending_choice = Some(PendingTransition {
                                key,
                                column_name: target_col.name,
                                transitions: many.iter().map(|t| (*t).clone()).collect(),
                            });
                            cx.notify();
                        }
                    }
                }
                Err(e) => {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.notify(
                            Notice {
                                level: Level::Error,
                                title: format!("Could not move {key}"),
                                body: Some(e.to_string()),
                                ..Notice::default()
                            },
                            cx,
                        );
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_board_transition(&mut self, key: String, tr: Transition, cx: &mut Context<Self>) {
        self.board.pending_choice = None;
        self.selected_key = Some(key.clone());
        self.board.optimistic.insert(
            key.clone(),
            OptimisticStatus {
                status_id: tr.to_status_id.clone(),
                status: tr.to_status.clone(),
                category: tr.to_category,
                applied: false,
            },
        );
        cx.notify();
        let to = transition_target(self.source.as_ref(), &tr);
        let done = self.scope.edit_jira(
            cx,
            JiraEdit::Transition {
                source: self.source.clone(),
                key: key.clone(),
                to,
            },
        );
        let target_status_id = tr.to_status_id.clone();
        let target_status = tr.to_status.clone();
        let tname = tr.name.clone();
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                let same_opt = |opt: &OptimisticStatus| {
                    opt.status_id == target_status_id && opt.status == target_status
                };
                match result {
                    Ok(()) => {
                        let synced = this.board.data.as_ref().is_some_and(|(d, _)| {
                            let state = d.read(cx);
                            !state.loading()
                                && state.error.is_none()
                                && state.value.as_ref().is_some_and(|data| {
                                    data.issues.iter().any(|i| {
                                        i.key == key
                                            && if !target_status_id.is_empty() {
                                                i.status_id == target_status_id
                                            } else {
                                                i.status == target_status
                                            }
                                    })
                                })
                        });
                        if synced {
                            if this.board.optimistic.get(&key).is_some_and(same_opt) {
                                this.board.optimistic.remove(&key);
                            }
                        } else if let Some(opt) = this.board.optimistic.get_mut(&key)
                            && same_opt(opt)
                        {
                            opt.applied = true;
                        }
                        Activity::global(cx).update(cx, |a, cx| {
                            a.say(format!("Moved {key} to {tname}"), false, cx)
                        });
                        cx.notify();
                    }
                    Err(e) => {
                        if this.board.optimistic.get(&key).is_some_and(same_opt) {
                            this.board.optimistic.remove(&key);
                        }
                        Activity::global(cx).update(cx, |a, cx| {
                            a.notify(
                                Notice {
                                    level: Level::Error,
                                    title: format!("Could not move {key}"),
                                    body: Some(e.to_string()),
                                    ..Notice::default()
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn linked_map(&self, issues: &[Issue], cx: &App) -> HashMap<String, LinkedInfo> {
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

    pub(super) fn render_board_header_controls(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let boards = self.sorted_boards(cx);
        let current_board = self
            .board
            .selected_board_id
            .as_deref()
            .and_then(|id| boards.iter().find(|b| b.id == id))
            .or_else(|| boards.first());

        let picker: AnyElement = if boards.is_empty() {
            let fallback_text = if self.is_jira_source() {
                "Board (JQL)"
            } else {
                "Board"
            };
            div()
                .id("jira.board.fallbackLabel")
                .test_support()
                .text_size(text::small())
                .text_color(t.muted)
                .child(fallback_text)
                .into_any_element()
        } else {
            let label = current_board
                .map(|b| b.name.clone())
                .unwrap_or_else(|| "Select board".into());
            let mut menu = DrawnMenu::default();
            for board in &boards {
                let checked = current_board.is_some_and(|c| c.id == board.id);
                let b = board.clone();
                let view = cx.entity();
                let kind = match board.kind {
                    BoardKind::Scrum => "Scrum",
                    BoardKind::Kanban => "Kanban",
                };
                menu = menu
                    .item(board.name.clone(), move |w, cx| {
                        view.update(cx, |this, cx| {
                            this.select_board(b.clone(), cx);
                            this.board.focus.focus(w, cx);
                        });
                    })
                    .detail(kind)
                    .checked(checked);
            }
            let trigger = ui::quiet_button("jira.board.picker", format!("{label} ▾"), cx)
                .test_support()
                .aria_label(label);
            menu.button("jira.board.picker.menu", trigger, window, cx)
                .into_any_element()
        };

        let sprint_badge = self.board_data(cx).and_then(|data| {
            let is_scrum = data
                .board
                .as_ref()
                .is_some_and(|b| b.kind == BoardKind::Scrum)
                || data.sprint.is_some();
            if !is_scrum {
                return None;
            }
            let text_label = match &data.sprint {
                Some(s) => format_sprint_header(s),
                None => "No active sprint".into(),
            };
            Some(
                div()
                    .id("jira.board.sprint")
                    .test_support()
                    .aria_label(text_label.clone())
                    .min_w_0()
                    .truncate()
                    .px(space::SM)
                    .py(space::XXS)
                    .rounded(radius::BADGE)
                    .bg(t.card)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(text_label),
            )
        });

        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .child(picker)
            .children(sprint_badge)
            .into_any_element()
    }

    fn render_filter_row(
        &self,
        data: Option<&BoardData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let mut assignees = BTreeSet::new();
        let mut types = BTreeSet::new();
        if let Some(d) = data {
            for issue in &d.issues {
                if let Some(a) = &issue.assignee {
                    assignees.insert(a.clone());
                }
                if !issue.issue_type.is_empty() {
                    types.insert(issue.issue_type.clone());
                }
            }
        }

        let mine_on = self.board.only_mine;
        let mine_btn = ui::quiet_button("jira.board.onlyMine", "Only mine", cx)
            .test_support()
            .aria_label("Only mine")
            .aria_toggled(mine_on.into())
            .when(mine_on, |b| {
                b.bg(t.active_bg)
                    .text_color(t.fg)
                    .shadow(vec![ui::marker(cx)])
            })
            .on_hint_click(cx.listener(|this, _, w, cx| {
                this.board.only_mine = !this.board.only_mine;
                if this.board.only_mine {
                    this.board.assignee_filter = None;
                }
                this.board.focus.focus(w, cx);
                cx.notify();
            }));

        let assignee_label = match &self.board.assignee_filter {
            None => "Assignee".to_string(),
            Some(AssigneeFilter::Unassigned) => "Unassigned".to_string(),
            Some(AssigneeFilter::Named(name)) => name.clone(),
        };
        let mut assignee_menu = DrawnMenu::default();
        let view = cx.entity();
        assignee_menu = assignee_menu
            .item("All assignees", move |w, cx| {
                view.update(cx, |this, cx| {
                    this.board.assignee_filter = None;
                    this.board.only_mine = false;
                    this.board.focus.focus(w, cx);
                    cx.notify();
                });
            })
            .checked(self.board.assignee_filter.is_none() && !self.board.only_mine);
        let view = cx.entity();
        assignee_menu = assignee_menu
            .item("Unassigned", move |w, cx| {
                view.update(cx, |this, cx| {
                    this.board.assignee_filter = Some(AssigneeFilter::Unassigned);
                    this.board.only_mine = false;
                    this.board.focus.focus(w, cx);
                    cx.notify();
                });
            })
            .checked(self.board.assignee_filter == Some(AssigneeFilter::Unassigned));
        for name in assignees {
            let checked = self.board.assignee_filter == Some(AssigneeFilter::Named(name.clone()));
            let view = cx.entity();
            let chosen = name.clone();
            assignee_menu = assignee_menu
                .item(name, move |w, cx| {
                    view.update(cx, |this, cx| {
                        this.board.assignee_filter = Some(AssigneeFilter::Named(chosen.clone()));
                        this.board.only_mine = false;
                        this.board.focus.focus(w, cx);
                        cx.notify();
                    });
                })
                .checked(checked);
        }
        let assignee_trigger =
            ui::quiet_button("jira.board.assignee", format!("{assignee_label} ▾"), cx)
                .test_support()
                .aria_label(assignee_label);
        let assignee_picker =
            assignee_menu.button("jira.board.assignee.menu", assignee_trigger, window, cx);

        let type_label = self
            .board
            .type_filter
            .clone()
            .unwrap_or_else(|| "Type".into());
        let mut type_menu = DrawnMenu::default();
        let view = cx.entity();
        type_menu = type_menu
            .item("All types", move |w, cx| {
                view.update(cx, |this, cx| {
                    this.board.type_filter = None;
                    this.board.focus.focus(w, cx);
                    cx.notify();
                });
            })
            .checked(self.board.type_filter.is_none());
        for ty in types {
            let checked = self.board.type_filter.as_deref() == Some(ty.as_str());
            let view = cx.entity();
            let chosen = ty.clone();
            type_menu = type_menu
                .item(ty, move |w, cx| {
                    view.update(cx, |this, cx| {
                        this.board.type_filter = Some(chosen.clone());
                        this.board.focus.focus(w, cx);
                        cx.notify();
                    });
                })
                .checked(checked);
        }
        let type_trigger = ui::quiet_button("jira.board.type", format!("{type_label} ▾"), cx)
            .test_support()
            .aria_label(type_label);
        let type_picker = type_menu.button("jira.board.type.menu", type_trigger, window, cx);

        let has_filters = !self.board.filter_input.read(cx).value().trim().is_empty()
            || self.board.only_mine
            || self.board.assignee_filter.is_some()
            || self.board.type_filter.is_some();

        ui::band(div(), cx)
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .px(space::XL)
            .py(space::SM)
            .child(
                div().w(theme::jira::filter_w()).child(
                    Input::new(&self.board.filter_input)
                        .id("jira.board.filter")
                        .small(),
                ),
            )
            .child(mine_btn)
            .child(assignee_picker)
            .child(type_picker)
            .when(has_filters, |d| {
                d.child(
                    ui::quiet_button("jira.board.clearFilters", "Clear", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, w, cx| {
                            this.board
                                .filter_input
                                .update(cx, |s, cx| s.set_value("", w, cx));
                            this.board.only_mine = false;
                            this.board.assignee_filter = None;
                            this.board.type_filter = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                div().ml_auto().child(
                    ui::icon_button("jira.refresh", Icon::Refresh, cx)
                        .test_support()
                        .tooltip(|w, cx| Tooltip::new("Refresh").build(w, cx))
                        .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_board(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let data = self.board_data(cx);
        let filter_row = self.render_filter_row(data.as_ref(), window, cx);

        let loading = self
            .board
            .boards
            .as_ref()
            .is_some_and(|(b, _)| b.read(cx).value.is_none() && b.read(cx).loading())
            || self
                .board
                .data
                .as_ref()
                .is_some_and(|(d, _)| d.read(cx).value.is_none() && d.read(cx).loading());
        let error = self
            .board
            .data
            .as_ref()
            .and_then(|(d, _)| {
                let r = d.read(cx);
                r.value.is_none().then(|| r.error.clone()).flatten()
            })
            .or_else(|| {
                self.board.boards.as_ref().and_then(|(b, _)| {
                    let r = b.read(cx);
                    r.value.is_none().then(|| r.error.clone()).flatten()
                })
            });

        let main: AnyElement = if data.is_none() && loading {
            div()
                .id("jira.board.loading")
                .test_support()
                .p(space::XL)
                .text_color(t.muted)
                .child("Loading board…")
                .into_any_element()
        } else if let Some(err) = error {
            div()
                .id("jira.board.error")
                .test_support()
                .aria_label(err.clone())
                .p(space::XL)
                .text_color(t.error)
                .child(err)
                .into_any_element()
        } else if let Some(data) = data {
            self.render_columns(&data, cx)
        } else {
            div().into_any_element()
        };

        let detail_pane = self.board.detail_open.then(|| {
            let detail = self.render_detail(window, cx);
            div()
                .id("jira.board.detail")
                .test_support()
                .w(theme::jira::detail_w())
                .flex_none()
                .flex()
                .flex_col()
                .min_h_0()
                .border_l_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .px(space::MD)
                        .py(space::XS)
                        .border_b_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted)
                                .child("Issue detail"),
                        )
                        .child(
                            ui::icon_button("jira.board.detail.close", Icon::Close, cx)
                                .test_support()
                                .tooltip(|w, cx| Tooltip::new("Close detail").build(w, cx))
                                .on_hint_click(cx.listener(|this, _, w, cx| {
                                    this.board.detail_open = false;
                                    this.board.focus.focus(w, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(detail)
        });

        let choice_overlay = self
            .board
            .pending_choice
            .clone()
            .map(|pending| self.render_transition_picker(pending, cx));

        div()
            .id("jira.board")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(filter_row)
            .child(
                div()
                    .key_context(keymap::JIRA_BOARD)
                    .track_focus(&self.board.focus)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(main)
                    .children(detail_pane),
            )
            .children(choice_overlay)
            .into_any_element()
    }

    fn render_columns(&self, data: &BoardData, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let cols = self.visible_columns(data, cx);
        let linked = self.linked_map(&data.issues, cx);
        let col_names: Vec<String> = data.columns.iter().map(|c| c.name.clone()).collect();
        let selected = self.selected_key.as_deref();
        let ring = t.selected_ring;
        let hover_bg = t.hover;

        let col_els = cols.into_iter().enumerate().map(|(col_ix, vc)| {
            let over_wip = vc
                .column
                .max
                .is_some_and(|max| vc.total_count > max as usize);
            let count_text = format_column_count(
                vc.issues.len(),
                vc.total_count,
                vc.column.min,
                vc.column.max,
            );
            let count_aria = if over_wip {
                format!("{} {} (over WIP limit)", vc.column.name, count_text)
            } else {
                format!("{} {}", vc.column.name, count_text)
            };

            let cards = vc
                .issues
                .into_iter()
                .map(|issue| {
                    let is_selected = selected == Some(issue.key.as_str());
                    let info = linked.get(&issue.key);
                    self.render_card(&issue, col_ix, &col_names, is_selected, info, cx)
                })
                .collect::<Vec<_>>();

            div()
                .id(("jira.board.col", col_ix))
                .test_support()
                .aria_label(vc.column.name.clone())
                .w(theme::jira::column_w())
                .flex_none()
                .flex()
                .flex_col()
                .h_full()
                .min_h_0()
                .rounded(radius::PANEL)
                .bg(t.panel_bg)
                .border_1()
                .border_color(t.line)
                .drag_over::<CardDrag>(move |d, _, _, _| d.border_color(ring).bg(hover_bg))
                .on_drop(cx.listener(move |this, drag: &CardDrag, window, cx| {
                    this.move_card_to_column(&drag.key, col_ix, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .px(space::MD)
                        .py(space::SM)
                        .border_b_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(vc.column.name.clone()),
                        )
                        .child(
                            div()
                                .id(("jira.board.col.count", col_ix))
                                .test_support()
                                .aria_label(count_aria)
                                .flex_none()
                                .px(space::SM)
                                .py(space::XXS)
                                .rounded(radius::BADGE)
                                .bg(if over_wip { t.wait_bg } else { t.card })
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if over_wip { t.wait } else { t.muted })
                                .child(count_text),
                        ),
                )
                .child(
                    div()
                        .id(("jira.board.col.list", col_ix))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .gap(space::SM)
                        .p(space::SM)
                        .children(cards),
                )
        });

        div()
            .id("jira.board.columns")
            .test_support()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .gap(space::MD)
            .p(space::MD)
            .children(col_els)
            .into_any_element()
    }

    fn render_card(
        &self,
        issue: &Issue,
        col_ix: usize,
        col_names: &[String],
        is_selected: bool,
        linked: Option<&LinkedInfo>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let accent = status_color(issue.status_category, cx);
        let card_id = SharedString::from(format!("jira.board.card.{}", issue.key));
        let aria = format!("{} {} ({})", issue.key, issue.summary, issue.status);
        let key_click = issue.key.clone();
        let drag = CardDrag {
            key: issue.key.clone(),
            summary: issue.summary.clone(),
        };

        let issue_for_menu = issue.clone();
        let col_targets: Vec<(usize, String)> = col_names
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != col_ix)
            .map(|(i, n)| (i, n.clone()))
            .collect();
        let view_for_menu = cx.entity();

        let type_color = match issue.issue_type.to_ascii_lowercase().as_str() {
            "bug" => t.fail,
            "story" => t.ready,
            "task" => t.accent,
            _ => t.muted,
        };
        let priority_color =
            issue
                .priority
                .as_deref()
                .map(|p| match p.to_ascii_lowercase().as_str() {
                    "highest" | "blocker" | "critical" => t.fail,
                    "high" => t.wait,
                    _ => t.muted,
                });

        let has_links = linked.is_some_and(|l| l.branch.is_some() || l.mr.is_some());
        let branch_chip = linked.and_then(|l| {
            l.branch.as_ref().map(|(repo, branch)| {
                let id = SharedString::from(format!("jira.board.branch.{}", issue.key));
                branch_link_chip(id, branch, repo, cx)
            })
        });
        let mr_chip = linked.and_then(|l| {
            l.mr.as_ref().map(|(repo, num, label, title)| {
                let id = SharedString::from(format!("jira.board.mr.{}", issue.key));
                mr_link_chip(id, repo.clone(), *num, label.clone(), title.clone(), cx)
            })
        });

        div()
            .id(card_id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(aria)
            .aria_selected(is_selected)
            .relative()
            .flex()
            .flex_none()
            .rounded(radius::ITEM)
            .overflow_hidden()
            .bg(if is_selected { t.active_bg } else { t.card })
            .hover(|s| s.bg(t.card_hover))
            .when(is_selected, |d| d.shadow(vec![ui::marker(cx)]))
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| CardDragPreview {
                    key: drag.key.clone(),
                    summary: drag.summary.clone(),
                })
            })
            .on_hint_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, w, cx| {
                this.board.focus.focus(w, cx);
                this.select_board_card(key_click.clone(), e.click_count() >= 2, cx);
            }))
            .on_context_menu(move |_| {
                let issue = issue_for_menu.clone();
                let mut menu = Menu::default()
                    .item("Open in browser", {
                        let url = issue.web_url.clone();
                        move |_, cx| open_in_browser(url.clone(), cx)
                    })
                    .item("Copy key", {
                        let key = issue.key.clone();
                        move |_, cx| copy_issue_key(key.clone(), cx)
                    })
                    .separator()
                    .item("Create branch", {
                        let i = issue.clone();
                        move |w, cx| create_branch_for_issue(i.clone(), w, cx)
                    })
                    .item("New session", {
                        let i = issue.clone();
                        move |w, cx| new_session_for_issue(i.clone(), w, cx)
                    })
                    .item("Ask agent", {
                        let i = issue.clone();
                        move |w, cx| ask_agent_for_issue(i.clone(), w, cx)
                    })
                    .item("Start mission", {
                        let i = issue.clone();
                        move |w, cx| start_mission_for_issue(i.clone(), w, cx)
                    });
                if !col_targets.is_empty() {
                    menu = menu.separator();
                    for (target_ix, name) in &col_targets {
                        let view = view_for_menu.clone();
                        let key = issue.key.clone();
                        let target_ix = *target_ix;
                        menu = menu.item(format!("Move to › {name}"), move |w, cx| {
                            view.update(cx, |this, cx| {
                                this.move_card_to_column(&key, target_ix, w, cx);
                            });
                        });
                    }
                }
                menu
            })
            .child(div().flex_none().w(theme::jira::ACCENT_BAR).bg(accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .p(space::SM)
                    .gap(space::XS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.accent)
                                    .child(issue.key.clone()),
                            )
                            .when_some(issue.parent_key.clone(), |d, parent| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(space::XS)
                                        .rounded(radius::BADGE)
                                        .bg(t.card_inset)
                                        .font_family(mono(cx))
                                        .text_size(text::letter())
                                        .text_color(t.muted)
                                        .child(parent),
                                )
                            })
                            .when_some(issue.assignee.clone(), |d, name| {
                                let init = initials(&name);
                                let tip = name.clone();
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "jira.board.assignee.{}",
                                            issue.key
                                        )))
                                        .ml_auto()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(theme::jira::avatar())
                                        .rounded_full()
                                        .bg(t.card_inset)
                                        .text_size(text::letter())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                        .child(init),
                                )
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .line_clamp(2)
                            .text_size(text::small())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.fg)
                            .child(issue.summary.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::label())
                            .when(!issue.issue_type.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space::XS)
                                        .text_color(t.muted)
                                        .child(ui::dot(type_color))
                                        .child(issue.issue_type.clone()),
                                )
                            })
                            .when_some(issue.priority.clone().zip(priority_color), |d, (p, c)| {
                                d.child(div().text_color(c).child(p))
                            }),
                    )
                    .when(has_links, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(space::XS)
                                .children(branch_chip)
                                .children(mr_chip),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_transition_picker(
        &self,
        pending: PendingTransition,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let key = pending.key.clone();
        let items = pending
            .transitions
            .into_iter()
            .enumerate()
            .map(|(i, tr)| {
                let k = key.clone();
                let label = tr.name.clone();
                ui::row(("jira.board.transitionChoice", i), false, cx)
                    .test_support()
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .py(space::SM)
                    .on_hint_click(cx.listener(move |this, _, w, cx| {
                        this.apply_board_transition(k.clone(), tr.clone(), cx);
                        this.board.focus.focus(w, cx);
                    }))
                    .child(div().text_size(text::body()).text_color(t.fg).child(label))
            })
            .collect::<Vec<_>>();

        div()
            .id("jira.board.transitionBackdrop")
            .test_support()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.board.pending_choice = None;
                    cx.notify();
                }),
            )
            .child(
                ui::glass(div(), cx)
                    .id("jira.board.transitionMenu")
                    .test_support()
                    .role(Role::Menu)
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(space::MD)
                    .min_w(theme::jira::column_w())
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(space::SM)
                            .pb(space::XS)
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted)
                            .child(format!("Move {} to {}", pending.key, pending.column_name)),
                    )
                    .children(items),
            )
            .into_any_element()
    }

    pub(super) fn set_mode(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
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
                self.ensure_board_loaded(cx);
                self.board.focus.focus(window, cx);
            }
            ViewMode::List => {
                if self.selected_key.is_none()
                    && let Some(first) = self.issues(cx).first()
                {
                    self.watch_detail(first.key.clone(), cx);
                }
                self.focus.focus(window, cx);
            }
        }
        cx.notify();
    }
}

pub(super) fn column_for_issue(columns: &[BoardColumn], issue: &Issue) -> Option<usize> {
    if !issue.status_id.is_empty()
        && let Some(ix) = columns
            .iter()
            .position(|c| c.statuses.iter().any(|s| s == &issue.status_id))
    {
        return Some(ix);
    }
    if let Some(ix) = columns.iter().position(|c| {
        c.statuses
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&issue.status))
    }) {
        return Some(ix);
    }
    if let Some(ix) = columns.iter().position(|c| {
        c.category.is_some_and(|cat| {
            cat == issue.status_category
                || (cat == StatusCategory::Todo && issue.status_category == StatusCategory::Unknown)
        })
    }) {
        return Some(ix);
    }
    columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(&issue.status))
}

pub(super) fn matching_transitions<'a>(
    col: &BoardColumn,
    transitions: &'a [Transition],
) -> Vec<&'a Transition> {
    if !col.statuses.is_empty() {
        transitions
            .iter()
            .filter(|t| {
                (!t.to_status_id.is_empty() && col.statuses.iter().any(|id| id == &t.to_status_id))
                    || col.statuses.iter().any(|s| {
                        s.eq_ignore_ascii_case(&t.to_status) || s.eq_ignore_ascii_case(&t.name)
                    })
            })
            .collect()
    } else if let Some(cat) = col.category {
        transitions
            .iter()
            .filter(|t| t.to_category == cat)
            .collect()
    } else {
        Vec::new()
    }
}

fn format_column_count(shown: usize, total: usize, min: Option<u32>, max: Option<u32>) -> String {
    let count = if shown == total {
        total.to_string()
    } else {
        format!("{shown}/{total}")
    };
    match (min, max) {
        (None, None) => count,
        (None, Some(max)) if shown == total => format!("{total} / {max}"),
        (None, Some(max)) => format!("{count} · max {max}"),
        (Some(min), Some(max)) => format!("{count} · {min}–{max}"),
        (Some(min), None) => format!("{count} · min {min}"),
    }
}

fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let mut s = String::new();
            if let Some(c) = first.chars().next() {
                s.push(c);
            }
            if let Some(c) = last.chars().next() {
                s.push(c);
            }
            s.to_uppercase()
        }
    }
}

fn format_sprint_header(sprint: &Sprint) -> String {
    match (
        sprint.start_date.as_deref().and_then(short_date),
        sprint.end_date.as_deref().and_then(short_date),
    ) {
        (Some(start), Some(end)) => format!("{} · {start} – {end}", sprint.name),
        (Some(start), None) => format!("{} · {start}", sprint.name),
        _ => sprint.name.clone(),
    }
}

fn short_date(iso: &str) -> Option<String> {
    let date = iso.get(..10)?;
    let mut parts = date.split('-');
    let _y = parts.next()?;
    let m: usize = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS.get(m.checked_sub(1)?)?;
    Some(format!("{mon} {d}"))
}
