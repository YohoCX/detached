//! The small window over other apps where an agent's ask is answered.

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds, WindowKind,
    WindowOptions, div, point, size,
};
use kernel::waiting::{Kind, Waiting};
use kernel::workspace::Workspace;
use kit::basis::{Icon, row, small, tiny};
use kit::controls::{State, button, icon_button, mark, tip};
use kit::tokens::{height, space, width};

use super::alerts;
use crate::chat::{self, AskPicks};
use crate::remote::Hosts;
use crate::today::{self, Need, What};
use crate::util::Chosen;

pub(super) struct AskWindow {
    picks: AskPicks,
    /// The one on screen: one that comes later does not take its place under the pointer.
    shown: Chosen<String>,
    focus: FocusHandle,
    _subs: [Subscription; 4],
}

pub(super) fn is_ask(need: &Need) -> bool {
    matches!(&need.what, What::Entry(entry) if matches!(entry.kind, Kind::Ask { .. }))
}

/// Opens it with the ask `key`, in the corner where the system's notifications come.
pub(super) fn open(key: String, cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let display = cx.primary_display();
    let bounds = display.as_ref().map(|display| {
        let screen = display.visible_bounds();
        let corner = screen.top_right();
        // Its first frame gives it the height of what it shows.
        let size = size(width::notice() + space::XL, height::line() * 10.);
        let at = point(corner.x - size.width - space::MD, corner.y + space::MD);
        WindowBounds::Windowed(Bounds::new(at, size))
    });
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        focus: false,
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        is_movable: false,
        window_bounds: bounds,
        display_id: display.map(|d| d.id()),
        ..WindowOptions::default()
    };
    let (window, _) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let waiting = Waiting::global(cx);
            let hosts = Hosts::global(cx);
            let subs = [
                cx.observe(&waiting, |this: &mut AskWindow, _, cx| {
                    this.picks.retain_waiting(cx);
                    cx.notify();
                }),
                cx.observe(&hosts, |_, _, cx| cx.notify()),
                Workspace::observe(cx, |_, cx| cx.notify()),
                cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx)),
            ];
            AskWindow {
                picks: AskPicks::new(focus.clone(), true),
                shown: Chosen { id: key, at: 0 },
                focus,
                _subs: subs,
            }
        })
    })?;
    Ok(window)
}

impl AskWindow {
    /// The asks that wait, and the place of the one on screen.
    fn asks(&self, cx: &App) -> (Vec<Need>, usize) {
        let asks: Vec<_> = today::needs(cx).into_iter().filter(is_ask).collect();
        let at = self.shown.find_or_next(asks.iter().map(|need| &need.key));
        (asks, at)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.picks.leave_field(window, cx) {
                    return cx.notify();
                }
                return window.remove_window();
            }
            "tab" if event.keystroke.modifiers.shift => return window.focus_prev(cx),
            "tab" => return window.focus_next(cx),
            _ => {}
        }
        let (asks, at) = self.asks(cx);
        if let Some(What::Entry(entry)) = asks.get(at).map(|need| &need.what)
            && self.picks.digit(entry, event, cx)
        {
            cx.notify();
        }
    }

    fn head(
        &self,
        need: &Need,
        (at, count): (usize, usize),
        next: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = need.mission(cx);
        let key = need.key.clone();
        row()
            .gap(space::XS)
            .child(mark(State::Waiting))
            .child(
                div()
                    .id("ask.window.mission")
                    .flex_1()
                    .min_w_0()
                    .tooltip(tip(name.clone()))
                    .child(small(name).strong()),
            )
            .children(next.map(|next| {
                let count = tiny(format!("{} of {count}", at + 1)).faint();
                let next = button("ask.window.next", "Next")
                    .quiet()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shown.id.clone_from(&next);
                        cx.notify();
                    }));
                row().flex_none().gap(space::XS).child(count).child(next)
            }))
            .child(
                button("ask.window.open", "Open")
                    .quiet()
                    .tip("Show it in Detached")
                    .on_click(move |_, _, cx| alerts::open_need(key.clone(), cx)),
            )
            .child(
                icon_button("ask.window.close", Icon::Close, "Close, it goes on waiting")
                    .on_click(|_, window, _| window.remove_window()),
            )
            .into_any_element()
    }
}

impl Render for AskWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (asks, at) = self.asks(cx);
        let body = asks.get(at).and_then(|need| {
            let What::Entry(entry) = &need.what else {
                return None;
            };
            self.shown = Chosen {
                id: need.key.clone(),
                at,
            };
            let next = (asks.len() > 1).then(|| asks[(at + 1) % asks.len()].key.clone());
            let head = self.head(need, (at, asks.len()), next, cx);
            let id = SharedString::from(need.key.clone());
            let picks = &self.picks;
            let card = chat::ask_card(("ask.window", 0), id, entry, picks, |v| &mut v.picks, cx)?;
            Some((head, card))
        });
        let shown = body.map(|(head, card)| {
            kit::basis::column()
                .flex_none()
                .gap(space::SM)
                .p(space::MD)
                .child(head)
                .child(card)
        });
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .bg(kit::colors(cx).pane)
            .text_color(kit::colors(cx).t1)
            .on_children_prepainted(|bounds, window, cx| {
                if let Some(shown) = bounds.first() {
                    fit(shown.size.height.ceil(), window, cx);
                }
            })
            .children(shown)
    }
}

/// Makes the window as high as what it shows; its top edge stays.
fn fit(height: Pixels, window: &mut Window, cx: &mut App) {
    let now = window.viewport_size();
    if now.height == height {
        return;
    }
    #[cfg(target_os = "macos")]
    if mac::fit(height, window, cx) {
        return;
    }
    window.defer(cx, move |window, cx| {
        let now = window.viewport_size();
        if now.height != height {
            window.resize(size(now.width, height));
            if window.bounds().size.height == height && window.viewport_size().height != height {
                window.bounds_changed(cx);
            }
        }
    });
}

#[cfg(target_os = "macos")]
mod mac {
    use gpui_kit::{App, Pixels, Window};
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// False when it is no window of AppKit, as in tests.
    pub(super) fn fit(height: Pixels, window: &Window, cx: &App) -> bool {
        let handle = HasWindowHandle::window_handle(window).map(|h| h.as_raw());
        let (Ok(RawWindowHandle::AppKit(handle)), Some(_)) = (handle, MainThreadMarker::new())
        else {
            return false;
        };
        // The handle is of a living window, and this is the main thread.
        let view: Option<Retained<NSView>> =
            unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) };
        let Some(native) = view.and_then(|view| view.window()) else {
            return false;
        };
        // AppKit answers a new frame with calls into GPUI, which is drawing now.
        cx.spawn(async move |_| {
            let mut frame = native.frame();
            let height = f64::from(height);
            // `setContentSize` would keep the bottom edge, and AppKit counts from below.
            frame.origin.y += frame.size.height - height;
            frame.size.height = height;
            native.setFrame_display(frame, true);
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::TestAppContext;
    use kernel::ui_state;

    use super::*;

    #[gpui_kit::test]
    fn ask_window_notifies_when_remote_hosts_or_workspace_change(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
            crate::appearance::init(cx);
        });
        let Ok(window) = cx.update(|cx| open("k".into(), cx)) else {
            panic!("AskWindow did not open");
        };
        let Ok(Some(entity)) = cx.update(|cx| {
            window.update(cx, |_, window, cx| {
                let root = window.root::<gpui_kit::base::Root>()??;
                root.read(cx).view().clone().downcast::<AskWindow>().ok()
            })
        }) else {
            panic!("AskWindow entity missing");
        };
        let notified = Rc::new(Cell::new(false));
        let hit = notified.clone();
        let _sub = cx.update(|cx| cx.observe(&entity, move |_, _| hit.set(true)));
        cx.update(|cx| {
            Hosts::global(cx).update(cx, |_, cx| cx.notify());
        });
        assert!(notified.get(), "AskWindow did not observe Hosts changes");
        notified.set(false);
        cx.update(|cx| {
            Workspace::global(cx).update(cx, |_, cx| cx.notify());
        });
        assert!(
            notified.get(),
            "AskWindow did not observe Workspace changes"
        );
    }
}
