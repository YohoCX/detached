//! Shell watchers, column layout, overview keyboard handling and window rendering.

use std::collections::{HashMap, HashSet};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Entity, EntityId, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Render, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::council::{self as kernel_council, fixes, live};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kernel::{forge as kernel_forge, session, ui_state};

use super::{
    Shell, ShellView, Side, close_overlay, data, overview, popups, rails, remote_state,
    right_rail_allowed,
};
use crate::actions;
use crate::{chat, dock, keymap, sessions};
use ui::key_hints;
use ui::theme::rail;
use ui::{self, space, text, theme};

struct SessionRowFocus {
    row: FocusHandle,
    rename: FocusHandle,
    chat: FocusHandle,
    _subscriptions: [Subscription; 6],
}

fn session_summary(s: &session::Session) -> (bool, bool, bool, bool) {
    (
        s.state == session::State::Running,
        s.is_working(),
        s.is_waiting(),
        s.tasks.is_empty(),
    )
}

impl Shell {
    fn sync_watchers(&mut self, right_open: bool, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let places = chat::history_places(scope.id(), cx);
        if self.chat_history.is_empty() || &self.plugins.0 != scope.id() {
            self.chat_history = chat::session_history(scope.clone(), cx)
                .into_iter()
                .map(|r| Interest::shared_view(r, cx))
                .collect();
        } else if self.history_places != places {
            for history in &self.chat_history {
                history.refresh(cx);
            }
        }
        self.history_places = places;
        if &self.plugins.0 != scope.id() {
            self.quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
            self.tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope.clone()), cx);
            self.plugins = (
                scope.id().clone(),
                Interest::observe_view(
                    kernel::plugins::list(cx, scope.clone()),
                    true,
                    |this, _| this.synced_right_open = None,
                    cx,
                ),
            );
        }
        let plugins = self.plugins.1.read(cx).value.as_deref().unwrap_or_default();
        let keys: Vec<_> = plugins
            .iter()
            .filter(|p| p.state == detached_core::plugins::State::On && !p.shadowed)
            .map(|p| (p.manifest.id.clone(), p.hash.clone()))
            .collect();
        if keys != self.plugin_keys {
            let plugins = plugins.to_vec();
            self.plugin_keys = keys;
            self.plugin_tabs = crate::plugins::register_tabs(&plugins, cx);
        }
        let mut seen = HashSet::new();
        let members = Workspace::get(cx)
            .sessions()
            .iter()
            .filter(|set| set.listed())
            .flat_map(|set| &set.members)
            .filter(|m| m.state.usable())
            .cloned()
            .collect::<Vec<_>>();
        let mut bases = HashSet::new();
        for member in members {
            let base = kernel::workset::compare_base(cx, &member);
            let id = base.entity_id();
            bases.insert(id);
            self.review_bases.entry(id).or_insert_with(|| {
                Interest::observe_view(
                    base,
                    false,
                    |this, _| {
                        this.synced_right_open = None;
                        this.cached_cards = None;
                    },
                    cx,
                )
            });
        }
        self.review_bases.retain(|id, _| bases.contains(id));
        let mut previews = HashSet::new();
        if matches!(self.view, ShellView::Overview | ShellView::Review) && scope.is_connected() {
            let sets: Vec<_> = Workspace::get(cx)
                .sessions()
                .iter()
                .filter(|set| set.listed() && data::has_commits_ahead(set, cx))
                .cloned()
                .collect();
            for set in sets {
                let preview = kernel::workset::acceptance::preview(cx, scope.clone(), &set);
                let id = preview.entity_id();
                previews.insert(id);
                self.review_previews.entry(id).or_insert_with(|| {
                    Interest::observe_view(preview, false, |this, _| this.cached_cards = None, cx)
                });
            }
        }
        self.review_previews.retain(|id, _| previews.contains(id));
        let repos = data::workspace_repos(cx);
        self.remote_rounds.retain(|(id, path), _| {
            id == scope.id() && repos.iter().any(|(repo, ..)| repo == path)
        });
        if right_open {
            let with_upstream: HashSet<&str> = repos
                .iter()
                .map(|(path, ..)| path.as_str())
                .filter(|path| {
                    Repo::get(cx, path)
                        .and_then(Repo::status)
                        .is_some_and(|st| st.upstream.is_some())
                })
                .collect();
            self.pipelines
                .retain(|(id, path), _| id == scope.id() && with_upstream.contains(path.as_str()));
            for (path, ..) in &repos {
                if with_upstream.contains(path.as_str()) {
                    self.pipelines
                        .entry((scope.id().clone(), path.clone()))
                        .or_insert_with(|| {
                            Interest::observe_view(
                                kernel_forge::pipelines(cx, scope.clone(), path, None, false),
                                false,
                                |this, _| this.cached_events = None,
                                cx,
                            )
                        });
                } else if let Some(res) = kernel_forge::loaded_pipelines(cx, path) {
                    self.watch_on(&res, &mut seen, |this| this.cached_events = None, cx);
                }
            }
        } else {
            self.pipelines.clear();
        }
        if !scope.id().is_local() {
            for (path, ..) in &repos {
                self.remote_rounds
                    .entry((scope.id().clone(), path.clone()))
                    .or_insert_with(|| {
                        Interest::observe_view(
                            kernel_council::rounds(cx, path),
                            true,
                            |this, _| this.cached_events = None,
                            cx,
                        )
                    });
            }
        }

        if self.view == ShellView::ChatOnly
            && let Some((_, view)) = &self.chat_only
        {
            let id = view.entity_id();
            seen.insert(id);
            self.observed.entry(id).or_insert_with(|| {
                let mut last = view.read(cx).heading(cx);
                cx.observe(view, move |_, view, cx| {
                    let next = view.read(cx).heading(cx);
                    if next != last {
                        last = next;
                        cx.notify();
                    }
                })
            });
        }
        let chat_sessions: HashSet<EntityId> = chat::open(cx)
            .into_iter()
            .flat_map(|(.., c)| {
                c.read(cx)
                    .sessions
                    .iter()
                    .map(Entity::entity_id)
                    .collect::<Vec<_>>()
            })
            .collect();
        for s in session::all(cx).collect::<Vec<_>>() {
            let id = s.entity_id();
            if chat_sessions.contains(&id) {
                continue;
            }
            seen.insert(id);
            self.observed.entry(id).or_insert_with(|| {
                let mut last = session_summary(s.read(cx));
                cx.observe(&s, move |this, s, cx| {
                    let next = session_summary(s.read(cx));
                    if next != last {
                        last = next;
                        this.cached_cards = None;
                        cx.notify();
                    }
                })
            });
        }
        for c in live::all(cx) {
            self.watch_on(&c, &mut seen, |_| {}, cx);
        }
        for f in fixes::all(cx).collect::<Vec<_>>() {
            self.watch_on(&f, &mut seen, |_| {}, cx);
        }
        for r in kernel::remote::Remote::all(cx) {
            self.watch_on(&r, &mut seen, Self::invalidate_all, cx);
        }
        self.observed.retain(|id, _| seen.contains(id));
    }

    fn watch_on<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        seen: &mut HashSet<EntityId>,
        mut mark: impl FnMut(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = entity.entity_id();
        seen.insert(id);
        self.observed.entry(id).or_insert_with(|| {
            cx.observe(entity, move |this, _, cx| {
                mark(this);
                cx.notify();
            })
        });
    }

    fn overview_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != ShellView::Overview || self.overlay_layer.read(cx).active().is_some() {
            return;
        }
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let key = e.keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "space" | "enter") {
            return;
        }
        let (mut cards, working) = data::mission_cards(cx);
        cards.extend(working);
        if cards.is_empty() {
            return;
        }
        let current = self.overview_state.read(cx).focused_card.clone();
        let idx = current
            .as_deref()
            .and_then(|id| cards.iter().position(|c| c.session_id == id));
        match key {
            "up" | "down" => {
                let len = cards.len() as isize;
                let next = match (idx, key) {
                    (Some(i), "down") => (i as isize + 1).rem_euclid(len) as usize,
                    (Some(i), "up") => (i as isize - 1).rem_euclid(len) as usize,
                    (None, "up") => cards.len() - 1,
                    (None, _) => 0,
                    _ => 0,
                };
                let sid = cards[next].session_id.clone();
                self.overview_state.update(cx, |st, cx| {
                    st.focused_card = Some(sid);
                    cx.notify();
                });
                cx.stop_propagation();
            }
            "space" => {
                let sid = idx
                    .map(|i| cards[i].session_id.clone())
                    .unwrap_or_else(|| cards[0].session_id.clone());
                window.defer(cx, move |w, cx| popups::open_mission_peek(sid, w, cx));
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(i) = idx {
                    let sid = cards[i].session_id.clone();
                    window.defer(cx, move |w, cx| sessions::resume(&sid, w, cx));
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    pub(super) fn columns(
        &self,
        window: &Window,
        cx: &App,
        minimum: Pixels,
    ) -> [Option<Pixels>; 3] {
        let [list_size, files_size, right_size] = &self.side_sizes;
        let width = window.viewport_size().width;
        let empty = Workspace::get(cx).session_tab_only();
        let provision = sessions::provision::page(cx).is_some();
        let overview = self.view == ShellView::Overview;
        let review = self.view == ShellView::Review;
        let chat_only = self.view == ShellView::ChatOnly;
        let wide = width >= rail::NARROW;

        let open_side = |side: Side, default: bool| {
            self.side_overrides[side as usize]
                .or_else(|| ui_state::get(side.key_for(width, self.view), cx))
                .unwrap_or(default)
        };
        let prefers_left =
            !chat_only && open_side(Side::Sessions, wide && self.view != ShellView::Session);
        let prefers_explorer = !overview
            && !review
            && !provision
            && !empty
            && open_side(Side::Explorer, !chat_only && wide);
        let prefers_right = right_rail_allowed(self.view, cx) && open_side(Side::Right, false);

        // Reserve outer padding, left gap and the center panel's 1px left+right border.
        let left_room = width - minimum - space::MD * 3. - px(2.);
        let fit = |side: Side| self.side_overrides[side as usize] == Some(true);
        let list = prefers_left.then_some(left_room).and_then(|room| {
            Side::Sessions.open_width(list_size.read(cx), room, fit(Side::Sessions))
        });
        let left_used = if chat_only {
            px(0.)
        } else {
            list.unwrap_or(rail::WIDTH)
        };
        let files_room = if chat_only {
            left_room
        } else {
            left_room - left_used - space::MD
        };
        let files = prefers_explorer.then_some(files_room).and_then(|room| {
            Side::Explorer.open_width(files_size.read(cx), room, fit(Side::Explorer))
        });
        let files_used = files.map_or(px(0.), |w| w + space::MD);
        let right = prefers_right
            .then_some(left_room - left_used - files_used - space::MD)
            .and_then(|room| Side::Right.open_width(right_size.read(cx), room, fit(Side::Right)));
        [list, files, right]
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self.view == ShellView::Review;
        if !review && self.review.read(cx).active() {
            self.review.update(cx, |r, cx| r.release(cx));
        }
        let creating = sessions::provision::page(cx).is_some();
        let [list, files, right_col] = self.columns(window, cx, dock::minimum_width(cx));
        let right_open = right_col.is_some();
        if self.synced_right_open != Some(right_open) {
            self.synced_right_open = Some(right_open);
            self.sync_watchers(right_open, cx);
        }
        let chat_only = self.view == ShellView::ChatOnly;
        let need_cards = self.view == ShellView::Overview || list.is_some();
        if self
            .cached_cards
            .as_ref()
            .is_none_or(|(full, ..)| need_cards && !*full)
        {
            let (ready, working, ready_count) = if need_cards {
                let (r, w) = data::mission_cards(cx);
                let n = r.len();
                (r, w, n)
            } else {
                (vec![], vec![], data::ready_count(cx))
            };
            self.cached_cards = Some((need_cards, ready, working, ready_count));
        }
        let active_host = crate::remote::active_host(cx);
        let link_banner = active_host
            .as_ref()
            .and_then(|h| remote_state::link_banner(h, cx));
        let blocking = active_host
            .as_ref()
            .and_then(|h| remote_state::blocking_view(h, cx));
        let blocked = blocking.is_some();
        self.blocked = blocked;
        if !chat_only && !blocked && right_open {
            if self
                .cached_events
                .as_ref()
                .is_none_or(|(key, _)| !data::event_key_matches(key, cx))
            {
                self.cached_events = Some((data::event_key(cx), data::right_rail_events(cx)));
            }
        } else {
            self.cached_events = None;
        }
        let turns = if !chat_only && !review {
            data::live_turns(cx)
        } else {
            vec![]
        };

        let [list_size, files_size, right_size] = &self.side_sizes;
        let t = theme(cx);
        let waiting = Waiting::get(cx).entries().cloned().collect::<Vec<_>>();
        let attention = sessions::attention::pending(cx);
        let waiting_count = waiting.len() + attention.len();
        let (ready_cards, working_cards, ready_count) = match &self.cached_cards {
            Some((_, ready, working, count)) => (ready.as_slice(), working.as_slice(), *count),
            None => (&[][..], &[][..], 0),
        };
        let live_turns_count = turns.len();
        let slim_zone = (!chat_only && list.is_none()).then(|| {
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
        });

        let left_pane = (!chat_only).then(|| {
            Side::Sessions
                .pane(list_size, list)
                .when(list.is_some(), |pane| {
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
                    let row_focus = focus_keys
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
                                action_focused: s.rename.is_focused(window)
                                    || s.chat.is_focused(window),
                            };
                            (id, focus)
                        })
                        .collect::<HashMap<_, _>>();
                    let keyboard_row = window
                        .last_input_was_keyboard()
                        .then(|| {
                            row_focus
                                .iter()
                                .find(|(_, focus)| focus.row.is_focused(window))
                        })
                        .flatten()
                        .map(|(id, _)| id.as_str());
                    let plugins = self
                        .plugins
                        .1
                        .loaded(cx)
                        .and_then(|r| r.value.as_deref())
                        .unwrap_or_default();
                    pane.mr(space::MD).in_gap(space::MD).child(rails::full_left(
                        rails::LeftData {
                            view: self.view,
                            explorer_open: files.is_some(),
                            narrow: list.is_some_and(|width| width < theme::scale(px(245.))),
                            waiting_count,
                            waiting: &waiting,
                            attention: &attention,
                            overview: &self.overview_state,
                            row_focus: &row_focus,
                            keyboard_row,
                            ready_count,
                            plugins,
                            quota: self.quota.read(cx).value.as_ref(),
                        },
                        cx,
                    ))
                })
        });

        if review && !blocked && self.focus.is_focused(window) {
            let focus = self.review_focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }

        let explorer =
            (!blocked && !creating && !review && self.view != ShellView::Overview).then(|| {
                Side::Explorer
                    .pane(files_size, files)
                    .when(files.is_some(), |pane| {
                        pane.mr(space::MD).child(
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
            });

        let center_body: gpui_kit::AnyElement = match blocking {
            Some(view) => view,
            None => match self.view {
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
                    let center_w = window.viewport_size().width
                        - list.unwrap_or(rail::WIDTH)
                        - right_col.unwrap_or_default();
                    overview::render(
                        &waiting,
                        &attention,
                        (ready_cards, working_cards),
                        live_turns_count,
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
            },
        };

        let event_popover_open =
            self.overlay_layer.read(cx).active() == Some(popups::event_popover::ID);
        let empty_events = data::RailEvents {
            recent: vec![],
            older: vec![],
        };
        let right_zone = (!chat_only && !blocked).then(|| {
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
            Side::Right
                .pane(right_size, right_col)
                .when_some(right_col, |pane, w| {
                    pane.ml(space::MD).child(rails::right_rail(
                        &turns,
                        events,
                        show_all_events,
                        anchored.as_deref(),
                        w,
                        window,
                        cx,
                    ))
                })
        });

        if std::mem::take(&mut self.labels_after_palette) {
            // Wait for the underlying controls to paint after the palette closes.
            window.on_next_frame(|window, cx| actions::dispatch(window, cx, "hints.open"));
        }
        let label_scroll = cx.listener(|this, _, w, cx| {
            if this.labels.clear(cx) {
                w.refresh();
            }
        });
        let labels = self.labels.render(window, cx, label_scroll);

        div()
            .key_context(keymap::CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::overview_key))
            .capture_any_mouse_down(cx.listener(|this, _, w, cx| {
                keymap::DoubleShift::reset(cx);
                if this.labels.clear(cx) {
                    w.refresh();
                }
            }))
            .capture_key_down(|e, w, cx| {
                if e.keystroke.key == "escape" && cx.stop_active_drag(w) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window_bg)
            .text_color(t.fg)
            .text_size(text::body())
            .line_height(relative(1.4))
            .font_weight(FontWeight::NORMAL)
            .child(self.title_bar(
                waiting_count,
                [files.is_some(), right_open],
                live_turns_count,
                window,
                cx,
            ))
            .children(link_banner)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .p(space::MD)
                    .children(slim_zone)
                    .children(left_pane)
                    .children(explorer)
                    .child(
                        div()
                            .id("shell.center")
                            .test_support()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .map(|d| ui::panel(d, cx).overflow_hidden())
                            .child(center_body)
                            .child(self.status.clone()),
                    )
                    .children(right_zone),
            )
            .children(self.overlays.iter().cloned())
            .child(self.overlay_layer.clone())
            .child(self.notices.clone())
            .children(labels)
            .children(key_hints::which_key(keymap::continuations(window, cx), cx))
    }
}
