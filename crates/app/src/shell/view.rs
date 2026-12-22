//! The window: what is watched for it, its frame, its pages.

use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, StyleRefinement, Styled, WeakEntity, Window,
    div, prelude::FluentBuilder,
};
use kernel::council::{self as kernel_council, fixes, live};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kernel::{forge as kernel_forge, session};
use kit::basis::column;
use kit::frame::{frame, grab};
use kit::theme::within;
use kit::tokens::{height, space, window as size};

use super::{
    Shell, close_overlay, current_view, data, events, ground, menu, mission, overview, popups,
    remote_state,
};
use crate::{actions, chat, dock, keymap, pages, sessions, window};
use ui::key_hints;
use ui::theme;

/// All but the ground, so that a ground that moves draws nothing else again.
pub(super) struct Content(WeakEntity<Shell>);

impl Content {
    pub(super) fn new(shell: &Entity<Shell>, cx: &mut Context<Self>) -> Self {
        cx.observe(shell, |_, _, cx| cx.notify()).detach();
        Self(shell.downgrade())
    }
}

impl Render for Content {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.0.update(cx, |shell, cx| shell.content(window, cx));
        div().size_full().children(drawn.ok())
    }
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
    /// Takes notice of a page opened since the last frame, by the menu, back or a link.
    fn follow_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = pages::current(window, cx);
        if self.page == page {
            return;
        }
        self.page = page;
        self.synced = None;
        self.menu_over = false;
        let on = self.page.id == pages::MISSION;
        cx.defer_in(window, move |shell, window, cx| {
            if !on {
                sessions::provision::dismiss_new(cx);
                window.focus(&shell.focus, cx);
            }
            if let Some(view) = current_view(window, cx) {
                window::set_active_view(view, cx);
            }
            cx.defer(move |cx| dock::set_on_mission(on, cx));
        });
        self.path.update(cx, |_, cx| cx.notify());
    }

    fn sync_watchers(&mut self, [on_today, events]: [bool; 2], cx: &mut Context<Self>) {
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
                    |this, _| this.synced = None,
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
                        this.synced = None;
                        this.cached_cards = None;
                    },
                    cx,
                )
            });
        }
        self.review_bases.retain(|id, _| bases.contains(id));
        let mut previews = HashSet::new();
        if on_today && scope.is_connected() {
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
        if events {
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
        if self.page.id != pages::TODAY || self.overlay_layer.read(cx).active().is_some() {
            return;
        }
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let key = e.keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "enter") {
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

    fn sync_caches(&mut self, on_today: bool, events: bool, cx: &App) {
        if on_today && self.cached_cards.is_none() {
            self.cached_cards = Some(data::mission_cards(cx));
        }
        if !events {
            self.cached_events = None;
        } else if self
            .cached_events
            .as_ref()
            .is_none_or(|(key, _)| !data::event_key_matches(key, cx))
        {
            self.cached_events = Some((data::event_key(cx), data::right_rail_events(cx)));
        }
    }

    fn today(&self, room: gpui_kit::Pixels, cx: &App) -> AnyElement {
        let waiting = Waiting::get(cx).entries().cloned().collect::<Vec<_>>();
        let attention = sessions::attention::pending(cx);
        let (ready, working) = match &self.cached_cards {
            Some((ready, working)) => (ready.as_slice(), working.as_slice()),
            None => (&[][..], &[][..]),
        };
        overview::render(
            &waiting,
            &attention,
            (ready, working),
            data::live_turns(cx).len(),
            room >= theme::rail::TWO_COL,
            &self.overview_state,
            cx,
        )
        .into_any_element()
    }

    fn events(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let none = data::RailEvents {
            recent: vec![],
            older: vec![],
        };
        let shown = self.cached_events.as_ref().map_or(&none, |(_, e)| e);
        let state = self.overview_state.read(cx);
        let (anchored, all) = (state.anchored_event.clone(), state.show_all_events);
        let popover = self.overlay_layer.read(cx).active() == Some(popups::event_popover::ID);
        let gone = |id: &str| !shown.contains_id(id, all);
        if popover && anchored.as_deref().is_some_and(gone) {
            window.defer(cx, close_overlay);
        }
        let turns = data::live_turns(cx);
        events::page(&turns, shown, all, anchored.as_deref(), window, cx)
    }

    /// The open page, when it is not the mission.
    fn page(&self, beside: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.page.id.as_ref() {
            pages::TODAY => self.today(mission::room(beside, window), cx),
            pages::EVENTS => self.events(window, cx),
            _ => div()
                .size_full()
                .children(pages::view(window, cx))
                .into_any_element(),
        };
        column()
            .id("shell.page")
            .test_support()
            .size_full()
            .gap_0()
            .child(grab("page.head", window, cx).flex_none().h(space::LG))
            .child(column().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn framed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let whole = pages::spec(&self.page.id, cx).is_some_and(|page| page.whole);
        if whole && let Some(view) = pages::view(window, cx) {
            return div().size_full().child(view).into_any_element();
        }
        let host = crate::remote::active_host(cx);
        let band = host
            .as_ref()
            .and_then(|host| remote_state::link_banner(host, cx));
        let blocking = host.and_then(|host| remote_state::blocking_view(&host, cx));
        self.blocked = blocking.is_some();
        let beside = super::menu_beside(window, cx);
        let alone = |page: gpui_kit::Div| mission::Parts {
            page: page.into_any_element(),
            panel: None,
        };
        let sheet = || column().size_full().gap_0();
        let parts = if let Some(view) = blocking {
            let head = grab("page.head", window, cx).flex_none().h(height::bar());
            alone(
                sheet()
                    .child(head)
                    .child(column().flex_1().min_h_0().child(view)),
            )
        } else if self.page.id == pages::MISSION {
            mission::parts(self, beside, band, window, cx)
        } else {
            let page = self.page(beside, window, cx);
            alone(
                sheet()
                    .children(band)
                    .child(div().flex_1().min_h_0().child(page)),
            )
        };
        let menu = (beside || (kit::frame::narrow(window) && self.menu_over))
            .then(|| self.menu(window, cx));
        let has_panel = parts.panel.is_some();
        let framed = frame(parts.page)
            .corner(menu::menu_button())
            .when_some(menu, |frame, menu| {
                frame.rail(menu, |window, cx| super::set_menu(false, window, cx))
            })
            .when_some(parts.panel, |frame, (view, width)| {
                frame.panel(view, width, mission::resize)
            });
        let plain = kit::theme(cx).colors;
        let framed = ground::dim(framed, has_panel, plain, cx);
        let colors = if ground::grounded(cx) && !plain.grounded {
            plain.over_ground()
        } else {
            plain
        };
        within(colors, framed).into_any_element()
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.follow_page(window, cx);
        let (on_today, on_events) = (self.page.id == pages::TODAY, self.page.id == pages::EVENTS);
        if self.synced.is_none() {
            self.synced = Some(());
            self.sync_watchers([on_today, on_events], cx);
        }
        self.sync_caches(on_today, on_events, cx);
        if std::mem::take(&mut self.labels_after_palette) {
            // Wait for the underlying controls to paint after the palette closes.
            window.on_next_frame(|window, cx| actions::dispatch(window, cx, "hints.open"));
        }
        let label_scroll = cx.listener(|this, _, w, cx| {
            if this.labels.clear(cx) {
                w.refresh();
            }
        });
        let framed = self.framed(window, cx);
        let labels = self.labels.render(window, cx, label_scroll);
        // Without the menu there is no foot to say it in.
        let menu = super::menu_beside(window, cx) || self.menu_over;
        let status = (!menu).then(|| {
            div()
                .absolute()
                .left(space::LG)
                .bottom(space::LG)
                .max_w(size::rail())
                .child(self.status.clone())
        });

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
            .size_full()
            .text_color(ui::theme(cx).fg)
            .child(framed)
            .children(status)
            .children(self.overlays.iter().cloned())
            .child(self.overlay_layer.clone())
            .child(self.notices.clone())
            .children(labels)
            .children(key_hints::which_key(keymap::continuations(window, cx), cx))
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity();
        let content = self
            .content
            .get_or_insert_with(|| cx.new(|cx| Content::new(&shell, cx)))
            .clone();
        let menu = super::menu_beside(window, cx);
        let on_mission = pages::is_open(pages::MISSION, window, cx);
        let columns = on_mission.then(|| dock::columns(mission::room(menu, window), cx));
        let panel = columns.filter(|c| c.chat).and_then(|c| c.panel);
        let c = kit::theme(cx).colors;
        let filled = StyleRefinement::default().size_full();
        div()
            .relative()
            .size_full()
            .bg(c.bg)
            .child(div().absolute().inset_0().child(ground::behind(
                menu,
                panel.unwrap_or_default(),
                c,
                cx,
            )))
            .child(AnyView::from(content).cached(filled))
    }
}
