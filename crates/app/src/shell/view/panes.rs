//! Shell side panes, center body and session row focus handles.

use std::collections::HashMap;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
    Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;

use super::super::{Shell, ShellView, Side, close_overlay, data, overview, popups, rails};
use super::ShellInput;
use crate::{dock, keymap, pages};
use ui::theme::rail;
use ui::{self, space};

struct SessionRowFocus {
    row: FocusHandle,
    rename: FocusHandle,
    chat: FocusHandle,
    _subscriptions: [Subscription; 6],
}

pub(super) fn session_row_focus(
    window: &mut Window,
    cx: &mut App,
) -> HashMap<String, rails::SessionFocus> {
    let workspace = Workspace::get(cx);
    let scope = workspace.scope().id();
    let focus_keys = std::iter::once(detached_core::sessions::MAIN)
        .chain(
            workspace
                .sessions()
                .iter()
                .filter(|s| s.visible())
                .map(|s| s.id.as_str()),
        )
        .map(|id| (id.to_owned(), scope.ui_key("rail.session.focus", &[id])))
        .collect::<Vec<_>>();
    focus_keys
        .into_iter()
        .map(|(id, key)| {
            let state = window.use_keyed_state(key, cx, |window, cx| {
                let mut make = |cx: &mut Context<SessionRowFocus>| {
                    let handle = cx.focus_handle().tab_index(0).tab_stop(true);
                    let subs = [
                        cx.on_focus_in(&handle, window, |_, window, cx| {
                            window.refresh();
                            cx.notify();
                        }),
                        cx.on_focus_out(&handle, window, |_, _, window, cx| {
                            window.refresh();
                            cx.notify();
                        }),
                    ];
                    (handle, subs)
                };
                let (row, [r1, r2]) = make(cx);
                let (rename, [n1, n2]) = make(cx);
                let (chat, [c1, c2]) = make(cx);
                SessionRowFocus {
                    row,
                    rename,
                    chat,
                    _subscriptions: [r1, r2, n1, n2, c1, c2],
                }
            });
            let s = state.read(cx);
            let focus = rails::SessionFocus {
                row: s.row.clone(),
                rename: s.rename.clone(),
                chat: s.chat.clone(),
                action_focused: s.rename.is_focused(window) || s.chat.is_focused(window),
            };
            (id, focus)
        })
        .collect()
}

impl Shell {
    pub(super) fn slim_zone(
        &self,
        columns: [Option<Pixels>; 3],
        waiting_count: usize,
        creating: bool,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let [list, files, _] = columns;
        let chat_only = self.view == ShellView::ChatOnly;
        let review = self.view == ShellView::Review;
        let ready_count = self
            .cached_cards
            .as_ref()
            .map_or(0, |(_, _, _, count)| *count);
        (!chat_only && list.is_none()).then(|| {
            div()
                .flex_none()
                .h_full()
                .mr(space::MD)
                .child(rails::slim_left(
                    self.view,
                    waiting_count,
                    ready_count,
                    !creating
                        && !review
                        && files.is_none()
                        && !Workspace::get(cx).session_tab_only(),
                    cx,
                ))
        })
    }

    pub(super) fn explorer_pane(
        &self,
        files: Option<Pixels>,
        creating: bool,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let show = !self.blocked
            && !creating
            && self.view != ShellView::Review
            && self.view != ShellView::Overview;
        show.then(|| {
            Side::Explorer
                .pane(&self.side_sizes[1], files)
                .when(files.is_some(), |pane| {
                    pane.mr(space::MD).in_gap(space::MD).child(
                        div()
                            .id("session.explorer")
                            .test_support()
                            .size_full()
                            .child(
                                ui::panel(div(), cx)
                                    .size_full()
                                    .overflow_hidden()
                                    .child(self.explorer.clone()),
                            ),
                    )
                })
        })
    }

    pub(super) fn center_body(
        &self,
        blocking: Option<AnyElement>,
        input: &ShellInput<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if let Some(view) = blocking {
            return view;
        }
        if !matches!(
            pages::current(window, cx).id.as_ref(),
            pages::TODAY | pages::MISSION
        ) && let Some(view) = pages::view(window, cx)
        {
            return div().flex_1().min_h_0().child(view).into_any_element();
        }
        match self.view {
            ShellView::Review => div()
                .key_context(keymap::REVIEW)
                .track_focus(&self.review_focus)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(self.review.clone())
                .into_any_element(),
            ShellView::Overview => {
                let [list, _, right_col] = input.columns;
                let (ready_cards, working_cards) = match &self.cached_cards {
                    Some((_, ready, working, _)) => (ready.as_slice(), working.as_slice()),
                    None => (&[][..], &[][..]),
                };
                let center_w = window.viewport_size().width
                    - list.unwrap_or(rail::WIDTH)
                    - right_col.unwrap_or_default();
                overview::render(
                    input.waiting,
                    input.attention,
                    (ready_cards, working_cards),
                    input.live_turns,
                    center_w >= rail::TWO_COL,
                    &self.overview_state,
                    cx,
                )
            }
            ShellView::ChatOnly => {
                let chat_view = self.chat_only.as_ref().map(|(_, v)| v.clone());
                div()
                    .id("chat.only")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .children(chat_view)
                    .into_any_element()
            }
            ShellView::Session => {
                let dock = dock::area(window, cx);
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(dock)
                    .into_any_element()
            }
        }
    }

    pub(super) fn right_zone(
        &self,
        right_col: Option<Pixels>,
        turns: &[data::LiveTurn],
        window: &mut Window,
        cx: &mut App,
    ) -> Option<impl IntoElement + use<>> {
        if self.view == ShellView::ChatOnly || self.blocked {
            return None;
        }
        let right_open = right_col.is_some();
        let event_popover_open =
            self.overlay_layer.read(cx).active() == Some(popups::event_popover::ID);
        let empty_events = data::RailEvents {
            recent: vec![],
            older: vec![],
        };
        let events = if right_open {
            self.cached_events
                .as_ref()
                .map_or(&empty_events, |(_, e)| e)
        } else {
            &empty_events
        };
        let overview = self.overview_state.read(cx);
        let anchored = overview.anchored_event.clone();
        let show_all_events = overview.show_all_events;
        if event_popover_open
            && (!right_open
                || anchored
                    .as_deref()
                    .is_some_and(|id| !events.contains_id(id, show_all_events)))
        {
            window.defer(cx, close_overlay);
        }
        let mission = self.mission.clone();
        let activity = mission.is_none() || rails::shows_activity(cx);
        Some(
            Side::Right
                .pane(&self.side_sizes[2], right_col)
                .when_some(right_col, |pane, w| {
                    let tabs = mission
                        .is_some()
                        .then(|| rails::right_tabs(activity, turns.len(), cx));
                    let body = match mission.filter(|_| !activity) {
                        Some(mission) => mission.into_any_element(),
                        None => rails::right_rail(
                            turns,
                            events,
                            show_all_events,
                            anchored.as_deref(),
                            w,
                            window,
                            cx,
                        ),
                    };
                    pane.ml(space::MD).in_gap(space::MD).child(
                        ui::panel(div(), cx)
                            .id("shell.right")
                            .test_support()
                            .flex()
                            .flex_col()
                            .size_full()
                            .min_h_0()
                            .children(tabs)
                            .child(div().flex_1().min_h_0().child(body)),
                    )
                }),
        )
    }
}
