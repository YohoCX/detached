//! Kanban board view for Issues: board and filter controls, columns and transitions.

mod actions;
mod cards;
mod format;
mod state;

pub(super) use format::{VIEW_STATE_KEY, initials, source_state_key};
pub(super) use state::BoardState;

use std::collections::BTreeSet;

use detached_core::tracker::{BoardData, BoardKind};
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::resource::Known;
use kit::basis::{column, row, scroll, small};
use kit::controls::{button, item, menu, menu_button, search, tag};
use kit::patterns::empty;
use kit::tokens::{space, width};

use crate::keymap;
use format::format_sprint_header;
use state::AssigneeFilter;

use super::view::{JiraView, framed, stale_error, tagged};

impl JiraView {
    fn board_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let boards = self.sorted_boards(cx);
        let current = self
            .board
            .selected_board_id
            .as_deref()
            .and_then(|id| boards.iter().find(|b| b.id == id))
            .or_else(|| boards.first());

        if boards.is_empty() {
            let label = if self.is_jira_source() {
                "Issues found"
            } else {
                "Board"
            };
            return tagged("jira.board.fallbackLabel")
                .child(small(label).dim())
                .into_any_element();
        }
        let label = current
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "Select board".into());
        let current_id = current.map(|b| b.id.clone());
        let view = cx.entity();
        let trigger = button("jira.board.picker", label)
            .quiet()
            .shrinks(width::tag())
            .opens();
        menu_button(trigger, move |_| {
            boards.iter().enumerate().fold(menu(), |m, (i, board)| {
                let checked = current_id.as_deref() == Some(board.id.as_str());
                let b = board.clone();
                let view = view.clone();
                let kind = match board.kind {
                    BoardKind::Scrum => "Scrum",
                    BoardKind::Kanban => "Kanban",
                };
                m.item(
                    item(("menu.item", i), board.name.clone())
                        .place(kind)
                        .checked(checked)
                        .on_click(move |w, cx| {
                            view.update(cx, |this, cx| {
                                this.select_board(b.clone(), cx);
                                this.board.focus.focus(w, cx);
                            });
                        }),
                )
            })
        })
        .into_any_element()
    }

    fn sprint_badge(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let data = self.board_data(cx)?;
        let is_scrum = data
            .board
            .as_ref()
            .is_some_and(|b| b.kind == BoardKind::Scrum)
            || data.sprint.is_some();
        if !is_scrum {
            return None;
        }
        let label = match &data.sprint {
            Some(s) => format_sprint_header(s),
            None => "No active sprint".into(),
        };
        Some(
            tagged("jira.board.sprint")
                .aria_label(label.clone())
                .flex_none()
                .child(tag(label))
                .into_any_element(),
        )
    }

    fn assignee_picker(&self, assignees: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        let label = match &self.board.assignee_filter {
            None => "Assignee".to_string(),
            Some(AssigneeFilter::Unassigned) => "Unassigned".to_string(),
            Some(AssigneeFilter::Named(name)) => name.clone(),
        };
        let current = self.board.assignee_filter.clone();
        let only_mine = self.board.only_mine;
        let view = cx.entity();
        let trigger = button("jira.board.assignee", label)
            .quiet()
            .shrinks(width::tag())
            .opens();
        menu_button(trigger, move |_| {
            let v_all = view.clone();
            let v_un = view.clone();
            let mut m = menu()
                .item(
                    item(("menu.item", 0usize), "All assignees")
                        .checked(current.is_none() && !only_mine)
                        .on_click(move |w, cx| {
                            v_all.update(cx, |this, cx| {
                                this.board.assignee_filter = None;
                                this.board.only_mine = false;
                                this.board.focus.focus(w, cx);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    item(("menu.item", 1usize), "Unassigned")
                        .checked(current == Some(AssigneeFilter::Unassigned))
                        .on_click(move |w, cx| {
                            v_un.update(cx, |this, cx| {
                                this.board.assignee_filter = Some(AssigneeFilter::Unassigned);
                                this.board.only_mine = false;
                                this.board.focus.focus(w, cx);
                                cx.notify();
                            });
                        }),
                );
            for (i, name) in assignees.iter().enumerate() {
                let checked = current == Some(AssigneeFilter::Named(name.clone()));
                let v = view.clone();
                let chosen = name.clone();
                m = m.item(
                    item(("menu.item", i + 2), name.clone())
                        .checked(checked)
                        .on_click(move |w, cx| {
                            v.update(cx, |this, cx| {
                                this.board.assignee_filter =
                                    Some(AssigneeFilter::Named(chosen.clone()));
                                this.board.only_mine = false;
                                this.board.focus.focus(w, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            m
        })
        .into_any_element()
    }

    fn type_picker(&self, types: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        let label = self
            .board
            .type_filter
            .clone()
            .unwrap_or_else(|| "Type".into());
        let current = self.board.type_filter.clone();
        let view = cx.entity();
        let trigger = button("jira.board.type", label)
            .quiet()
            .shrinks(width::tag())
            .opens();
        menu_button(trigger, move |_| {
            let v_all = view.clone();
            let mut m = menu().item(
                item(("menu.item", 0usize), "All types")
                    .checked(current.is_none())
                    .on_click(move |w, cx| {
                        v_all.update(cx, |this, cx| {
                            this.board.type_filter = None;
                            this.board.focus.focus(w, cx);
                            cx.notify();
                        });
                    }),
            );
            for (i, ty) in types.iter().enumerate() {
                let checked = current.as_deref() == Some(ty.as_str());
                let v = view.clone();
                let chosen = ty.clone();
                m = m.item(
                    item(("menu.item", i + 1), ty.clone())
                        .checked(checked)
                        .on_click(move |w, cx| {
                            v.update(cx, |this, cx| {
                                this.board.type_filter = Some(chosen.clone());
                                this.board.focus.focus(w, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            m
        })
        .into_any_element()
    }

    pub(super) fn render_board_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let data = self.board_data(cx);
        let (assignees, types) = collect_board_facets(data.as_ref());
        let no_user = self.current_user_reason(cx);
        let only_mine = self.board.only_mine && no_user.is_none();
        let mine_btn = button("jira.board.onlyMine", "Only mine")
            .quiet()
            .toggles(only_mine)
            .grey(no_user)
            .on_click(cx.listener(|this, _, w, cx| {
                if this.current_user_reason(cx).is_some() {
                    return;
                }
                this.board.only_mine = !this.board.only_mine;
                if this.board.only_mine {
                    this.board.assignee_filter = None;
                }
                this.board.focus.focus(w, cx);
                cx.notify();
            }));
        let has_filters = !self.board.filter_input.read(cx).value().trim().is_empty()
            || only_mine
            || self.board.assignee_filter.is_some()
            || self.board.type_filter.is_some();
        let filters =
            row()
                .flex_wrap()
                .gap(space::XS)
                .child(self.board_picker(cx))
                .children(self.sprint_badge(cx))
                .child(mine_btn)
                .child(self.assignee_picker(assignees, cx))
                .child(self.type_picker(types, cx))
                .when(has_filters, |d| {
                    d.child(button("jira.board.clearFilters", "Clear").quiet().on_click(
                        cx.listener(|this, _, w, cx| {
                            this.board
                                .filter_input
                                .update(cx, |s, cx| s.set_value("", w, cx));
                            this.board.only_mine = false;
                            this.board.assignee_filter = None;
                            this.board.type_filter = None;
                            this.board.focus.focus(w, cx);
                            cx.notify();
                        }),
                    ))
                });
        column()
            .w_full()
            .gap(space::SM)
            .child(search(
                "jira.board.filter",
                &self.board.filter_input,
                "Filter cards",
                cx,
            ))
            .child(filters)
            .into_any_element()
    }

    pub(super) fn render_board(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (boards_reading, boards_err) = match &self.board.boards {
            None => (true, None),
            Some((b, _)) => match b.read(cx).known() {
                Known::Reading => (true, None),
                Known::Failed(err) => (false, Some(err.to_owned())),
                Known::Is(_, why) => (false, why.map(str::to_owned)),
            },
        };
        let data_state = self
            .board
            .data
            .as_ref()
            .map(|(d, _)| match d.read(cx).known() {
                Known::Reading => Ok(None),
                Known::Failed(err) => Err(err.to_owned()),
                Known::Is(data, why) => Ok(Some((data.clone(), why.map(str::to_owned)))),
            });
        let loading_view = || {
            scroll(
                "jira.board.empty",
                framed(empty("Loading board…").id("jira.board.loading")),
            )
            .into_any_element()
        };
        let (stale, main): (Option<String>, AnyElement) = match data_state {
            Some(Ok(Some((data, why)))) => (why.or(boards_err), self.render_columns(&data, cx)),
            Some(Ok(None)) => (None, loading_view()),
            None if boards_reading => (None, loading_view()),
            Some(Err(err)) => (None, self.board_error(err, cx)),
            None => match boards_err {
                Some(err) => (None, self.board_error(err, cx)),
                None => (None, div().flex_1().into_any_element()),
            },
        };

        tagged("jira.board")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(stale.map(|e| stale_error("jira.board.stale", e)))
            .child(
                div()
                    .key_context(keymap::JIRA_BOARD)
                    .track_focus(&self.board.focus)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(main),
            )
            .into_any_element()
    }

    fn board_error(&self, err: String, cx: &mut Context<Self>) -> AnyElement {
        let retry = button("jira.board.retry", "Try again")
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        scroll(
            "jira.board.empty",
            framed(empty(err).id("jira.board.error").button(retry)),
        )
        .into_any_element()
    }
}

fn collect_board_facets(data: Option<&BoardData>) -> (Vec<String>, Vec<String>) {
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
    (assignees.into_iter().collect(), types.into_iter().collect())
}
