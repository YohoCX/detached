//! The window: what is watched for it, its frame, its pages.

use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement,
    ParentElement, Render, StyleRefinement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::council::{self as kernel_council, fixes, live};
use kernel::resource::Interest;
use kernel::session;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::frame::{Over, frame, next_keys, top_bar};
use kit::tokens::{space, width, window as size};

use super::{Shell, current_view, data, ground, menu, mission, remote_state};
use crate::{actions, appearance, chat, dock, keymap, pages, settings, window};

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
        let on = self.page.id == pages::MISSION;
        cx.defer_in(window, move |shell, window, cx| {
            // The page may have put the keyboard in a field of its own.
            if !on && !shell.focus.contains_focused(window, cx) {
                window.focus(&shell.focus, cx);
            }
            if let Some(view) = current_view(window, cx) {
                window::set_active_view(view, cx);
            }
            cx.defer(move |cx| dock::set_on_mission(on, cx));
        });
    }

    fn menu_is_over(&self, window: &Window) -> bool {
        kit::frame::narrow(window) && self.menu_over.as_ref() == Some(&self.page)
    }

    fn sync_watchers(&mut self, cx: &mut Context<Self>) {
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
                    },
                    cx,
                )
            });
        }
        self.review_bases.retain(|id, _| bases.contains(id));
        let repos = data::workspace_repos(cx);
        self.remote_rounds.retain(|(id, path), _| {
            id == scope.id() && repos.iter().any(|(repo, ..)| repo == path)
        });
        if !scope.id().is_local() {
            for (path, ..) in &repos {
                self.remote_rounds
                    .entry((scope.id().clone(), path.clone()))
                    .or_insert_with(|| {
                        Interest::observe_view(
                            kernel_council::rounds(cx, path),
                            true,
                            |_, _| {},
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
                cx.observe(&s, move |_, s, cx| {
                    let next = session_summary(s.read(cx));
                    if next != last {
                        last = next;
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

    /// The open page, when it is not the mission.
    fn page(
        &self,
        top_left: bool,
        band: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = div().size_full().children(pages::view(window, cx));
        let head = top_bar(
            "page.head",
            Some(menu::menu_button().into_any_element()),
            top_left,
            true,
            window,
            cx,
        );
        column()
            .id("shell.page")
            .test_support()
            .size_full()
            .gap_0()
            .child(head)
            .children(band)
            .child(column().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn framed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let whole = pages::spec(&self.page.id, cx).is_some_and(|page| page.whole);
        if whole && let Some(view) = pages::view(window, cx) {
            return div().size_full().child(view).into_any_element();
        }
        let host = crate::remote::active_host(cx);
        let band = host.as_ref().and_then(remote_state::link_banner);
        let blocking = host.and_then(|host| remote_state::blocking_view(&host, cx));
        self.blocked = blocking.is_some();
        let beside = super::menu_beside(window, cx);
        let alone = |page: gpui_kit::Div| mission::Parts {
            page: page.into_any_element(),
            over: Over::Panel,
            panel: None,
        };
        let sheet = || column().size_full().gap_0();
        let parts = if let Some(view) = blocking {
            let head = top_bar(
                "page.head",
                Some(menu::menu_button().into_any_element()),
                !beside,
                true,
                window,
                cx,
            );
            alone(
                sheet()
                    .child(head)
                    .child(column().flex_1().min_h_0().child(view)),
            )
        } else if self.page.id == pages::MISSION {
            mission::parts(self, beside, band, window, cx)
        } else {
            mission::Parts {
                page: self.page(!beside, band, window, cx),
                over: Over::Panel,
                panel: None,
            }
        };
        let menu = (beside || self.menu_is_over(window)).then(|| self.menu(window, cx));
        let has_panel = parts.panel.is_some();
        let framed = frame(parts.page)
            .page_most(width::input() + space::MD * 2.)
            .when_some(menu, |frame, menu| {
                frame.rail(menu, |window, cx| super::set_menu(false, window, cx))
            })
            .when_some(parts.panel, |frame, (view, width)| {
                frame.panel(view, width, mission::resize)
            });
        settings::on_ground(framed, parts.over, has_panel, cx)
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.follow_page(window, cx);
        if self.synced.is_none() {
            self.synced = Some(());
            self.sync_watchers(cx);
            self.meet_plugins(cx);
        }
        if std::mem::take(&mut self.labels_after_palette) {
            // Wait for the underlying controls to paint after the palette closes.
            window.on_next_frame(|window, cx| actions::dispatch(window, cx, "hints.open"));
        }
        let label_scroll = cx.listener(|this, _, w, _| {
            if this.labels.clear() {
                w.refresh();
            }
        });
        // Settings take its place on the same ground.
        let framed = match settings::shown(window, cx) {
            true => gpui_kit::Empty.into_any_element(),
            false => self.framed(window, cx),
        };
        let labels = self.labels.render(window, cx, label_scroll);
        let hinting = labels.is_some();
        Activity::global(cx).update(cx, |a, cx| a.set_notice_hint_mode(hinting, cx));
        // Without the menu there is no foot for what runs.
        let menu = super::menu_beside(window, cx)
            || self.menu_is_over(window)
            || settings::shown(window, cx);
        let jobs = (!menu).then(|| {
            div()
                .absolute()
                .left(space::LG)
                .bottom(space::LG)
                .max_w(size::rail())
                .child(self.jobs.clone())
        });

        div()
            .key_context(keymap::CONTEXT)
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|this, _, w, cx| {
                keymap::DoubleShift::reset(cx);
                if this.labels.clear() {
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
            .text_color(kit::colors(cx).t1)
            .child(framed)
            .children(jobs)
            .children(self.overlays.iter().cloned())
            .child(self.notices.clone())
            .children(labels)
            .children(next_keys(keymap::continuations(window, cx), cx))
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
        let settings = settings::shown(window, cx);
        let menu = match settings {
            true => !kit::frame::narrow(window),
            false => super::menu_beside(window, cx),
        };
        let on_mission = !settings && pages::is_open(pages::MISSION, window, cx);
        let columns = on_mission.then(|| dock::columns(mission::room(menu, window), cx));
        let panel = columns.filter(|c| c.chat).and_then(|c| c.panel);
        let c = kit::theme(cx).colors;
        let filled = StyleRefinement::default().size_full();
        let text = appearance::pinch_text(cx).then_some(appearance::pinched as _);
        div()
            .relative()
            .size_full()
            .bg(c.bg)
            .child(kit::frame::closer(text, window, cx))
            .child(div().absolute().inset_0().child(ground::behind(
                menu,
                panel.unwrap_or_default(),
                c,
                cx,
            )))
            .child(AnyView::from(content).cached(filled))
    }
}
