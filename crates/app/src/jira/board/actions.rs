//! Board keyboard navigation and optimistic status transitions.

use detached_core::tracker::{BoardData, Transition};
use gpui_kit::{App, Context, ScrollHandle, Window, point};
use kernel::activity::{Level, Notice};
use kernel::calls::{JiraEdit, JiraRead, JiraView as KernelJiraView};
use kit::controls::{Menu, item, menu, show_menu};
use kit::tokens::space;

use super::format::{column_for_issue, matching_transitions};
use super::state::{OptimisticStatus, VisibleColumn};
use crate::jira::transition_target;
use crate::jira::view::{JiraView, ViewMode};
use detached_core::tracker::TrackerSource;
use kernel::calls::Scope;

/// A card and the board it was dropped on, which the person may have left since.
#[derive(Clone)]
struct Card {
    scope: Scope,
    source: Option<TrackerSource>,
    key: String,
}

fn card_pos(cols: &[VisibleColumn<'_>], key: &str) -> Option<(usize, usize)> {
    cols.iter().enumerate().find_map(|(ci, col)| {
        col.issues
            .iter()
            .position(|i| i.key == key)
            .map(|ri| (ci, ri))
    })
}

impl JiraView {
    fn shows(&self, card: &Card) -> bool {
        (self.scope.id(), &self.source) == (card.scope.id(), &card.source)
    }

    pub(in super::super) fn board_step_card(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let cols = self.visible_columns(&data, cx);
        let current = self
            .selected_key
            .as_deref()
            .and_then(|k| card_pos(&cols, k));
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
            self.select_board_card(key, cx);
        }
    }

    pub(in super::super) fn board_step_column(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let cols = self.visible_columns(&data, cx);
        let current = self
            .selected_key
            .as_deref()
            .and_then(|k| card_pos(&cols, k));
        let next_key = match current {
            Some((ci, ri)) => {
                let mut idx = ci as isize + delta;
                while idx >= 0 && (idx as usize) < cols.len() {
                    let col = &cols[idx as usize];
                    if !col.issues.is_empty() {
                        let card = ri.min(col.issues.len() - 1);
                        return self.select_board_card(col.issues[card].key.clone(), cx);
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
            self.select_board_card(key, cx);
        }
    }

    /// The marked card. When the filters hide it, marks the first of the others and gives none.
    pub(in super::super) fn visible_selected(
        &mut self,
        data: &BoardData,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.selected_key.clone();
        let now = self.sync_board_selection(data, cx)?;
        if marked.as_ref() == Some(&now) {
            return marked;
        }
        self.select_board_card(now, cx);
        None
    }

    pub(in super::super) fn board_open_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        if let Some(key) = self.visible_selected(&data, cx) {
            crate::jira::open_issue(key, self.source.clone(), window, cx);
        }
    }

    pub(in super::super) fn board_move_selected(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let Some(key) = self.visible_selected(&data, cx) else {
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

    pub(super) fn reveal_board_card(&mut self, key: &str, cx: &App) {
        let Some(data) = self.board_data(cx) else {
            return;
        };
        let cols = self.visible_columns(&data, cx);
        let Some((ci, ri)) = card_pos(&cols, key) else {
            return;
        };
        if self.board.col_scrolls.len() < cols.len() {
            self.board
                .col_scrolls
                .resize_with(cols.len(), ScrollHandle::new);
        }
        self.board.columns.scroll_to_item(ci);
        self.board.col_scrolls[ci].scroll_to_item(ri);
    }

    pub(super) fn select_board_card(&mut self, key: String, cx: &mut Context<Self>) {
        self.reveal_board_card(&key, cx);
        self.selected_key = Some(key);
        cx.notify();
    }

    pub(in super::super) fn move_card_to_column(
        &mut self,
        key: &str,
        target_col_ix: usize,
        window: &mut Window,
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
        if self.board.moving.contains_key(&key) {
            return;
        }
        self.board.moving.insert(key.clone(), target_col.clone());
        cx.notify();
        let card = Card {
            scope: self.scope.clone(),
            source: self.source.clone(),
            key: key.clone(),
        };
        let fetch = card.scope.jira_read(
            cx,
            JiraRead::Transitions {
                source: card.source.clone(),
                key: key.clone(),
            },
            |view| match view {
                KernelJiraView::Transitions(trs) => Some(trs),
                _ => None,
            },
        );
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = fetch.await;
            _ = this.update(cx, |this, cx| {
                if this.shows(&card) {
                    this.board.moving.remove(&key);
                    cx.notify();
                }
            });
            this.update_in(cx, |this, window, cx| match result {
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
                            this.apply_board_transition(card, (*only).clone(), cx);
                        }
                        many if this.mode == ViewMode::Board && this.shows(&card) => {
                            let name = format!("Move {key} to {}", target_col.name);
                            this.choose(card, name, target_col_ix, many, window, cx);
                        }
                        _ => {
                            let why = format!("{key} was not moved: its board was left too early");
                            kernel::activity::say(why, true, cx);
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

    /// Asks in the column the card goes to, which has several of its statuses.
    fn choose(
        &self,
        card: Card,
        name: String,
        column: usize,
        among: &[&Transition],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let columns = &self.board.columns;
        let at = columns.bounds_for_item(column).unwrap_or(columns.bounds());
        let at = at.origin + point(columns.offset().x + space::MD, space::XL);
        let view = cx.weak_entity();
        let rows = among.iter().enumerate().map(|(i, tr)| {
            let (view, card, tr) = (view.clone(), card.clone(), (*tr).clone());
            item(("jira.board.to", i), tr.name.clone()).on_click(move |_, cx| {
                let go = |this: &mut Self, cx: &mut Context<Self>| {
                    this.apply_board_transition(card.clone(), tr.clone(), cx);
                };
                _ = view.update(cx, go);
            })
        });
        show_menu(rows.fold(menu().group(name), Menu::item), at, window, cx);
    }

    fn apply_board_transition(&mut self, card: Card, tr: Transition, cx: &mut Context<Self>) {
        let key = card.key.clone();
        if self.shows(&card) {
            self.selected_key = Some(key.clone());
            self.board.optimistic.insert(
                key.clone(),
                OptimisticStatus {
                    status_id: tr.to_status_id.clone(),
                    status: tr.leads_to().to_owned(),
                    category: tr.to_category,
                    applied: false,
                },
            );
            self.reveal_board_card(&key, cx);
            cx.notify();
        }
        let to = transition_target(card.source.as_ref(), &tr);
        let done = card.scope.edit_jira(
            cx,
            JiraEdit::Transition {
                source: card.source.clone(),
                key: key.clone(),
                to,
            },
        );
        let target_status_id = tr.to_status_id.clone();
        let target_status = tr.leads_to().to_owned();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                let here = this.shows(&card);
                let same_opt = |opt: &OptimisticStatus| {
                    here && opt.status_id == target_status_id && opt.status == target_status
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
