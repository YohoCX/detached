//! Board keyboard navigation and optimistic status transitions.

use detached_core::tracker::Transition;
use gpui_kit::{Context, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{JiraEdit, JiraRead, JiraView as KernelJiraView};

use super::format::{column_for_issue, matching_transitions};
use super::state::{OptimisticStatus, PendingTransition};
use crate::jira::transition_target;
use crate::jira::view::JiraView;

impl JiraView {
    pub(in super::super) fn board_step_card(&mut self, delta: isize, cx: &mut Context<Self>) {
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

    pub(in super::super) fn board_step_column(&mut self, delta: isize, cx: &mut Context<Self>) {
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

    pub(in super::super) fn board_open_selected(&mut self, cx: &mut Context<Self>) {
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

    pub(in super::super) fn board_move_selected(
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

    pub(super) fn select_board_card(
        &mut self,
        key: String,
        open_detail: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_key = Some(key.clone());
        if open_detail {
            self.board.detail_open = true;
        }
        if self.board.detail_open {
            self.watch_detail(key, cx);
        }
        cx.notify();
    }

    pub(in super::super) fn move_card_to_column(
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
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| match result {
                Ok(transitions) => {
                    let matched = matching_transitions(&target_col, &transitions);
                    match matched.as_slice() {
                        [] => {
                            kernel::activity::notify(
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
                    kernel::activity::notify(
                        Notice {
                            level: Level::Error,
                            title: format!("Could not move {key}"),
                            body: Some(e.to_string()),
                            ..Notice::default()
                        },
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn apply_board_transition(
        &mut self,
        key: String,
        tr: Transition,
        cx: &mut Context<Self>,
    ) {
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
        kernel::spawn_entity(cx, async move |this, cx| {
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
                        kernel::activity::say(format!("Moved {key} to {tname}"), false, cx);
                        cx.notify();
                    }
                    Err(e) => {
                        if this.board.optimistic.get(&key).is_some_and(same_opt) {
                            this.board.optimistic.remove(&key);
                        }
                        kernel::activity::notify(
                            Notice {
                                level: Level::Error,
                                title: format!("Could not move {key}"),
                                body: Some(e.to_string()),
                                ..Notice::default()
                            },
                            cx,
                        );
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}
