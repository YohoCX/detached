//! Remembers where the person was when async work began, so late answers do not steal focus or
//! pop sheets over what they moved on to.

use std::collections::HashMap;

use gpui_kit::{App, EntityId, Global, Keystroke, MouseDownEvent, Window, WindowId};
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;

use super::float;
use crate::pages::{self, Page};

#[derive(Default)]
struct Presses(HashMap<WindowId, usize>);

impl Global for Presses {}

fn is_modifier_key(key: &Keystroke) -> bool {
    matches!(
        key.key.as_str(),
        "shift"
            | "control"
            | "alt"
            | "platform"
            | "cmd"
            | "super"
            | "meta"
            | "capslock"
            | "fn"
            | "function"
    )
}

pub(crate) fn note_key(key: &Keystroke, window: &Window, cx: &mut App) {
    if is_modifier_key(key) {
        return;
    }
    let id = window.window_handle().window_id();
    *cx.default_global::<Presses>().0.entry(id).or_default() += 1;
}

pub(crate) fn note_mouse(e: &MouseDownEvent, window: &Window, cx: &mut App) {
    // The second click of a double click belongs to the act that already began.
    if e.click_count > 1 {
        return;
    }
    let id = window.window_handle().window_id();
    *cx.default_global::<Presses>().0.entry(id).or_default() += 1;
}

pub(crate) fn window_closed(id: WindowId, cx: &mut App) {
    if cx.has_global::<Presses>() {
        cx.global_mut::<Presses>().0.remove(&id);
    }
}

fn presses(window: WindowId, cx: &App) -> usize {
    cx.try_global::<Presses>()
        .and_then(|p| p.0.get(&window))
        .copied()
        .unwrap_or(0)
}

fn place_in(window: Option<WindowId>, cx: &App) -> (ScopeId, String, Option<Page>) {
    let w = Workspace::get(cx);
    let page = window.map(|id| pages::current_in(id, cx));
    (w.scope().id().clone(), w.session_id().into(), page)
}

/// The window, place, input count and hold generation when async work began.
#[derive(Clone, Debug)]
pub(crate) struct Since {
    window: Option<WindowId>,
    place: (ScopeId, String, Option<Page>),
    peek: Option<EntityId>,
    presses: usize,
    holds: u64,
}

impl Since {
    pub(crate) fn now(window: &Window, cx: &App) -> Self {
        Self::of(Some(window.window_handle().window_id()), cx)
    }

    pub(crate) fn in_app(cx: &App) -> Self {
        Self::of(super::main_window(cx).map(|w| w.window_id()), cx)
    }

    fn of(window: Option<WindowId>, cx: &App) -> Self {
        Self {
            window,
            place: place_in(window, cx),
            peek: window.and_then(|id| float::peeked(id, cx)),
            presses: window.map_or(0, |id| presses(id, cx)),
            holds: kit::basis::last_hold(cx),
        }
    }

    pub(crate) fn window(&self) -> Option<WindowId> {
        self.window
    }

    pub(crate) fn scope(&self) -> &ScopeId {
        &self.place.0
    }

    pub(crate) fn session(&self) -> &str {
        &self.place.1
    }

    pub(crate) fn page(&self) -> Option<&Page> {
        self.place.2.as_ref()
    }

    fn clear(&self, id: WindowId, cx: &App) -> bool {
        self.window == Some(id)
            && !super::covered_in(id, cx)
            && !kit::basis::held(id, self.holds, cx)
            && float::peeked(id, cx) == self.peek
            && match self.peek {
                None => !float::blocked(cx),
                Some(_) => float::sheets(id, cx).is_empty(),
            }
    }

    /// Still at the same place, with nothing blocking or opened since.
    pub(crate) fn here(&self, window: &Window, cx: &App) -> bool {
        let id = window.window_handle().window_id();
        self.clear(id, cx) && place_in(Some(id), cx) == self.place
    }

    /// [`Self::here`], and nothing pressed since.
    pub(crate) fn quiet(&self, window: &Window, cx: &App) -> bool {
        let id = window.window_handle().window_id();
        self.here(window, cx) && presses(id, cx) == self.presses
    }

    /// Like [`Self::here`], when only `cx` is at hand.
    pub(crate) fn here_in(&self, cx: &App) -> bool {
        let Some(id) = super::main_window(cx).map(|w| w.window_id()) else {
            return false;
        };
        self.clear(id, cx) && place_in(Some(id), cx) == self.place
    }

    /// Like [`Self::quiet`], when only `cx` is at hand.
    pub(crate) fn quiet_in(&self, cx: &App) -> bool {
        let Some(id) = super::main_window(cx).map(|w| w.window_id()) else {
            return false;
        };
        self.clear(id, cx)
            && place_in(Some(id), cx) == self.place
            && presses(id, cx) == self.presses
    }

    /// Like [`Self::quiet_in`], after an act that itself entered a mission.
    pub(crate) fn quiet_entered(&self, scope: &ScopeId, session: &str, cx: &App) -> bool {
        let Some(id) = super::main_window(cx).map(|w| w.window_id()) else {
            return false;
        };
        if !self.clear(id, cx) || presses(id, cx) != self.presses {
            return false;
        }
        let now = place_in(Some(id), cx);
        let entered = scope == &now.0
            && session == now.1
            && now.2.as_ref().is_some_and(|p| p.id == pages::MISSION);
        now == self.place || (now.0 == self.place.0 && entered)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, TestAppContext,
        VisualTestContext, div,
    };

    use super::*;

    struct HoldView {
        menu: bool,
        later: bool,
    }

    impl Render for HoldView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut root = div();
            if self.menu {
                let focus = kit::basis::hold("since.menu", None, window, cx);
                root = root.child(div().track_focus(&focus));
            }
            if self.later {
                let focus = kit::basis::hold("since.later", None, window, cx);
                root = root.child(div().track_focus(&focus));
            }
            root
        }
    }

    fn key(name: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: name.into(),
            key_char: None,
        }
    }

    #[gpui_kit::test]
    fn double_click_and_lone_modifier_do_not_break_quiet(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            crate::window::register(cx);
        });
        let window = cx.add_empty_window();
        window.update(|w, cx| {
            kernel::workspace::attach(w.window_handle().window_id(), cx);
            let since = Since::now(w, cx);
            assert!(since.here(w, cx));
            assert!(since.quiet(w, cx));

            note_mouse(
                &MouseDownEvent {
                    click_count: 2,
                    ..Default::default()
                },
                w,
                cx,
            );
            assert!(since.quiet(w, cx));

            for m in ["shift", "control", "alt", "platform"] {
                note_key(&key(m), w, cx);
                assert!(since.quiet(w, cx), "modifier {m} should not break quiet");
            }

            note_key(&key("a"), w, cx);
            assert!(since.here(w, cx));
            assert!(!since.quiet(w, cx));

            let since = Since::now(w, cx);
            note_mouse(
                &MouseDownEvent {
                    click_count: 1,
                    ..Default::default()
                },
                w,
                cx,
            );
            assert!(since.here(w, cx));
            assert!(!since.quiet(w, cx));
        });
        cx.update(kernel::end);
    }

    #[gpui_kit::test]
    fn closed_menu_hold_does_not_block_but_newer_hold_and_settings_do(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            crate::window::register(cx);
        });
        let handle = cx.add_window(|_, _| HoldView {
            menu: true,
            later: false,
        });
        let Ok(view) = handle.root(cx) else {
            panic!("missing HoldView root");
        };
        let mut window = VisualTestContext::from_window(handle.into(), cx);
        let since = window.update(|w, cx| {
            kernel::workspace::attach(w.window_handle().window_id(), cx);
            w.render_frame(cx);
            let since = Since::now(w, cx);
            assert!(since.here(w, cx));
            assert!(since.quiet(w, cx));
            since
        });

        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.menu = false;
                cx.notify();
            });
        });
        window.update(|w, cx| w.render_frame(cx));
        window.update(|w, cx| {
            assert!(since.here(w, cx));
            assert!(since.quiet(w, cx));
        });

        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.later = true;
                cx.notify();
            });
        });
        window.update(|w, cx| w.render_frame(cx));
        window.update(|w, cx| {
            assert!(!since.here(w, cx));
            assert!(!since.quiet(w, cx));
        });

        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.later = false;
                cx.notify();
            });
        });
        window.update(|w, cx| w.render_frame(cx));
        window.update(|w, cx| {
            assert!(since.here(w, cx));
            let id = w.window_handle().window_id();
            crate::window::cover(id, Some(view.entity_id()), cx);
            assert!(super::float::blocked(cx));
            assert!(!since.here(w, cx));
            assert!(!since.quiet(w, cx));
            crate::window::cover(id, None, cx);
            assert!(!super::float::blocked(cx));
            assert!(since.here(w, cx));
        });
        cx.update(kernel::end);
    }

    #[gpui_kit::test]
    fn quiet_entered_rejects_other_mission_on_mission_page(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            crate::window::register(cx);
        });
        let window = cx.add_empty_window();
        window.update(|w, cx| {
            kernel::workspace::attach(w.window_handle().window_id(), cx);
            let scope = Workspace::get(cx).scope().id().clone();
            let since = Since::now(w, cx);
            assert!(since.quiet_entered(&scope, "new-mission", cx));

            pages::open_page(pages::Page::new(pages::MISSION), w, cx);
            assert!(!since.quiet_entered(&scope, "new-mission", cx));
            assert!(since.quiet_entered(&scope, since.session(), cx));
        });
        cx.update(kernel::end);
    }
}
