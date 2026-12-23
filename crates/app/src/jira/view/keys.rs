//! Keyboard actions, key dispatch and markdown caching for `JiraView`.

use detached_core::tracker::Issue;
use gpui_kit::{App, AppContext, Context, Focusable, KeyDownEvent, Window};
use kit::markdown::{Markdown, Options};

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
                |this, _, cx| this.board_open_selected(cx),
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

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let issues = self.issues(cx);
        if issues.is_empty() {
            return;
        }
        let cur = self
            .selected_key
            .as_deref()
            .and_then(|k| issues.iter().position(|i| i.key == k));
        let next = match cur {
            Some(i) => (i as isize + delta).clamp(0, issues.len() as isize - 1) as usize,
            None => 0,
        };
        self.watch_detail(issues[next].key.clone(), cx);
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
                    let url = self
                        .selected_key
                        .as_deref()
                        .and_then(|key| {
                            self.board_data(cx)
                                .and_then(|d| d.issues.into_iter().find(|i| i.key == key))
                                .map(|i| i.web_url)
                        })
                        .or_else(|| self.current_detail(cx).map(|d| d.issue.web_url));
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
            "down" | "j" => {
                self.step(1, cx);
                cx.stop_propagation();
            }
            "up" | "k" => {
                self.step(-1, cx);
                cx.stop_propagation();
            }
            "r" => {
                self.refresh(cx);
                cx.stop_propagation();
            }
            "/" => {
                self.jql_input.update(cx, |s, cx| s.focus(window, cx));
                cx.stop_propagation();
            }
            "o" => {
                if let Some(detail) = self.current_detail(cx) {
                    open_in_browser(detail.issue.web_url, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    pub(super) fn sync_markdown(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        if issue.description.trim().is_empty() {
            self.description_md = None;
        } else {
            let desc_key = format!("{}\0{}", issue.key, issue.description);
            if self
                .description_md
                .as_ref()
                .is_none_or(|(k, _)| k != &desc_key)
            {
                let body = issue.description.clone();
                let opts = Options {
                    breaks: true,
                    escape_html: true,
                    ..Options::default()
                };
                let md = cx.new(|cx| Markdown::new(body, opts, cx));
                self.description_md = Some((desc_key, md));
            }
        }
        let wanted: Vec<(String, String)> = issue
            .comments
            .iter()
            .map(|c| {
                (
                    format!("{}\0{}\0{}", issue.key, c.id, c.body),
                    c.body.clone(),
                )
            })
            .collect();
        let same = self.comment_mds.len() == wanted.len()
            && self
                .comment_mds
                .iter()
                .zip(&wanted)
                .all(|((a, _), (b, _))| a == b);
        if !same {
            self.comment_mds = wanted
                .into_iter()
                .map(|(k, body)| {
                    let opts = Options {
                        breaks: true,
                        escape_html: true,
                        ..Options::default()
                    };
                    let md = cx.new(|cx| Markdown::new(body, opts, cx));
                    (k, md)
                })
                .collect();
        }
    }
}
