//! Keyboard actions and keys of `JiraView`.

use gpui_kit::{App, Context, Focusable, KeyDownEvent, Window};

use super::{JiraView, ViewMode};
use crate::actions::{self, Group, Registration};
use crate::jira::open_in_browser;

impl JiraView {
    pub(super) fn register_board_actions(cx: &mut Context<Self>) -> Vec<Registration> {
        let on_board = |view: gpui_kit::WeakEntity<Self>| {
            move |window: Option<&Window>, cx: &App| {
                view.upgrade().is_some_and(|v| {
                    let this = v.read(cx);
                    if this.mode != ViewMode::Board || this.board.pending_choice.is_some() {
                        return false;
                    }
                    window.is_none_or(|w| this.board.focus.contains_focused(w, cx))
                })
            }
        };
        let reg = |id: &'static str,
                   title: &'static str,
                   group: Group,
                   f: fn(&mut Self, &mut Window, &mut Context<Self>),
                   cx: &mut Context<Self>| {
            let weak = cx.weak_entity();
            let avail = on_board(weak.clone());
            actions::register_with_context(cx, id, title, group, avail, move |w, cx| {
                weak.update(cx, |this, cx| {
                    if this.mode == ViewMode::Board
                        && this.board.pending_choice.is_none()
                        && this.board.focus.contains_focused(w, cx)
                    {
                        f(this, w, cx);
                    }
                })
                .ok();
            })
        };
        vec![
            reg(
                "jira.board.up",
                "Previous Card on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_card(-1, cx),
                cx,
            ),
            reg(
                "jira.board.down",
                "Next Card on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_card(1, cx),
                cx,
            ),
            reg(
                "jira.board.left",
                "Previous Column on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_column(-1, cx),
                cx,
            ),
            reg(
                "jira.board.right",
                "Next Column on Jira Board",
                Group::Navigate,
                |this, _, cx| this.board_step_column(1, cx),
                cx,
            ),
            reg(
                "jira.board.open",
                "Open Selected Jira Card",
                Group::Navigate,
                |this, w, cx| this.board_open_selected(w, cx),
                cx,
            ),
            reg(
                "jira.board.moveLeft",
                "Move Jira Card Left",
                Group::Vcs,
                |this, w, cx| this.board_move_selected(-1, w, cx),
                cx,
            ),
            reg(
                "jira.board.moveRight",
                "Move Jira Card Right",
                Group::Vcs,
                |this, w, cx| this.board_move_selected(1, w, cx),
                cx,
            ),
        ]
    }

    pub(super) fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.pending_choice.is_some() {
            if e.keystroke.key == "escape" {
                self.board.pending_choice = None;
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.jql_input.focus_handle(cx).contains_focused(window, cx)
            || self
                .board
                .filter_input
                .focus_handle(cx)
                .contains_focused(window, cx)
        {
            return;
        }
        if e.keystroke.modifiers.modified() {
            return;
        }
        if self.mode == ViewMode::Board {
            match e.keystroke.key.as_str() {
                "r" => {
                    self.refresh(cx);
                    cx.stop_propagation();
                }
                "/" => {
                    self.board
                        .filter_input
                        .update(cx, |s, cx| s.focus(window, cx));
                    cx.stop_propagation();
                }
                "o" => {
                    let url = self.selected_key.as_deref().and_then(|key| {
                        self.board_data(cx)
                            .and_then(|d| d.issues.into_iter().find(|i| i.key == key))
                            .map(|i| i.web_url)
                    });
                    if let Some(url) = url {
                        open_in_browser(url, cx);
                        cx.stop_propagation();
                    }
                }
                _ => {}
            }
            return;
        }
        match e.keystroke.key.as_str() {
            "r" => {
                self.refresh(cx);
                cx.stop_propagation();
            }
            "o" => {
                if let Some(url) = self.detail.as_ref().and_then(|d| d.read(cx).web_url(cx)) {
                    open_in_browser(url, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }
}
