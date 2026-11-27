//! In-window popup layers: one active layer at a time with Back, closing on Esc, outside click,
//! its × button and its trigger key, restoring focus to the trigger. Toasts sit in a passive stack.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, MouseButton,
    ParentElement, Pixels, Point, Render, Role, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder,
};

use super::theme::{control, space};
use super::{
    Icon, Signal, appear, glass, icon_button, motion, quiet_button, radius, signal_dot, text,
    theme, titled,
};

pub mod size {
    use gpui_kit::{Pixels, px};

    pub const SHEET_WIDE: Pixels = px(820.);
    pub const SHEET_MAX_H: Pixels = px(780.);
    pub const SHEET: Pixels = px(590.);
    pub const PEEK_W: Pixels = px(790.);
    pub const PEEK_H: Pixels = px(570.);
    pub const POPOVER: Pixels = px(416.);
    pub const TOAST: Pixels = px(382.);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Sheet {
        width: Pixels,
        max_height: Option<Pixels>,
    },
    Peek {
        width: Pixels,
        height: Pixels,
    },
    Popover {
        width: Pixels,
        at: Point<Pixels>,
    },
}

impl Kind {
    pub fn sheet(width: Pixels) -> Self {
        Self::Sheet {
            width,
            max_height: Some(size::SHEET_MAX_H),
        }
    }

    pub fn peek() -> Self {
        Self::Peek {
            width: size::PEEK_W,
            height: size::PEEK_H,
        }
    }

    pub fn popover(at: Point<Pixels>) -> Self {
        Self::Popover {
            width: size::POPOVER,
            at,
        }
    }

    fn default_scrim(self) -> bool {
        matches!(self, Self::Sheet { .. })
    }

    fn duration(self) -> Duration {
        match self {
            Self::Sheet { .. } => motion::SHEET,
            Self::Peek { .. } => motion::PEEK,
            Self::Popover { .. } => motion::FAST,
        }
    }
}

type Body = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub struct Layer {
    pub id: SharedString,
    pub title: SharedString,
    pub kind: Kind,
    pub scrim: bool,
    pub trigger_key: Option<SharedString>,
    pub trigger: Option<FocusHandle>,
    body: Body,
}

impl Layer {
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        kind: Kind,
        body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            kind,
            scrim: kind.default_scrim(),
            trigger_key: None,
            trigger: None,
            body: Rc::new(body),
        }
    }

    pub fn scrim(mut self, on: bool) -> Self {
        self.scrim = on;
        self
    }

    pub fn trigger_key(mut self, key: impl Into<SharedString>) -> Self {
        self.trigger_key = Some(key.into());
        self
    }

    pub fn trigger(mut self, focus: FocusHandle) -> Self {
        self.trigger = Some(focus);
        self
    }
}

/// Hosts one active overlay layer over the window, with a Back history and focus return.
pub struct Overlay {
    active: Option<Layer>,
    history: Vec<Layer>,
    return_focus: Option<FocusHandle>,
    focus: FocusHandle,
    generation: usize,
}

impl Overlay {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            active: None,
            history: vec![],
            return_focus: None,
            focus: cx.focus_handle(),
            generation: 0,
        }
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_ref().map(|l| l.id.as_ref())
    }

    pub fn can_back(&self) -> bool {
        !self.history.is_empty()
    }

    /// Replaces any active layer (pushing it onto Back history) and focuses the overlay.
    pub fn open(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            self.return_focus = layer.trigger.clone().or_else(|| window.focused(cx));
        } else if let Some(prev) = self.active.take() {
            self.history.push(prev);
        }
        self.active = Some(layer);
        self.generation += 1;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes if `layer.id` is already open; otherwise opens it.
    pub fn toggle(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.as_ref().is_some_and(|a| a.id == layer.id) {
            self.close(window, cx);
        } else {
            self.open(layer, window, cx);
        }
    }

    /// Returns to the replaced layer, or closes when there is none.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.history.pop() {
            Some(prev) => {
                self.active = Some(prev);
                self.generation += 1;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            None => self.close(window, cx),
        }
    }

    /// Closes the active layer and its history, returning focus to the trigger.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        self.history.clear();
        if let Some(handle) = self.return_focus.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(layer) = &self.active else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let duration = layer.kind.duration();
        let scrim = layer.scrim;
        let trigger_key = layer.trigger_key.clone();
        let can_back = self.can_back();

        let backdrop = div()
            .id("overlay.backdrop")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .when(scrim, |d| d.bg(t.scrim))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx)));
        let backdrop = if scrim {
            backdrop
                .with_animation(("overlay.scrim", self.generation), Animation::new(duration), |s, f| {
                    s.opacity(f)
                })
                .into_any_element()
        } else {
            backdrop.into_any_element()
        };

        let back = can_back.then(|| {
            quiet_button("overlay.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.back(window, cx)))
        });
        let close = titled(
            icon_button("overlay.close", Icon::Close.size(control::ICON), cx),
            "Close",
        )
        .test_support()
        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx)));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::LG)
            .px(space::XL)
            .py(space::LG)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .children(back)
                    .child(
                        div()
                            .truncate()
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(layer.title.clone()),
                    ),
            )
            .child(close);

        let body = (layer.body)(window, cx);
        let panel = glass(div(), cx)
            .id("overlay.panel")
            .test_support()
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .map(|p| match layer.kind {
                Kind::Sheet { width, max_height } => {
                    p.w(width).when_some(max_height, |p, h| p.max_h(h))
                }
                Kind::Peek { width, height } => p.w(width).h(height),
                Kind::Popover { width, .. } => p.w(width),
            })
            .child(header)
            .child(div().flex_1().min_h_0().child(body));
        let panel = appear(("overlay.in", self.generation), panel, 6., duration);

        let positioned = match layer.kind {
            Kind::Sheet { .. } | Kind::Peek { .. } => div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(panel),
            Kind::Popover { at, .. } => div().absolute().left(at.x).top(at.y).child(panel),
        };

        div()
            .id("overlay")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                let is_trigger = trigger_key.as_deref().is_some_and(|k| {
                    Keystroke::parse_with_os(k, cx.platform_info().os).is_ok_and(|target| {
                        e.keystroke.key == target.key && e.keystroke.modifiers == target.modifiers
                    })
                });
                if e.keystroke.key == "escape" || is_trigger {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .absolute()
            .inset_0()
            .child(backdrop)
            .child(positioned)
            .into_any_element()
    }
}

/// Passive bottom-right toast stack; never displaces an active overlay layer.
pub fn toast_stack<E: IntoElement>(
    toasts: impl IntoIterator<Item = E>,
) -> ObservedElement<Stateful<Div>> {
    div()
        .id("overlay.toasts")
        .test_support()
        .absolute()
        .right(space::XL)
        .bottom(space::XL)
        .w(size::TOAST)
        .flex()
        .flex_col()
        .gap(space::MD)
        .children(toasts)
}

/// One toast surface for `toast_stack`, with a leading signal dot and title.
pub fn toast(
    id: impl Into<ElementId>,
    signal: Signal,
    title: impl Into<SharedString>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    glass(div(), cx)
        .id(id)
        .test_support()
        .rounded(radius::PANEL)
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::MD)
        .occlude()
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::MD)
                .child(signal_dot(signal, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::BODY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(title.into()),
                ),
        )
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext, Entity, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point,
        px, size as win_size,
    };

    use super::*;

    struct Host {
        trigger: FocusHandle,
        overlay: Entity<Overlay>,
        show_toast: bool,
    }

    impl Host {
        fn new(cx: &mut Context<Self>) -> Self {
            Self {
                trigger: cx.focus_handle(),
                overlay: cx.new(Overlay::new),
                show_toast: false,
            }
        }
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let trigger = div()
                .id("host.trigger")
                .test_support()
                .track_focus(&self.trigger)
                .size(px(40.))
                .child("Trigger");
            let toasts = self
                .show_toast
                .then(|| toast("host.toast", Signal::Ready, "Merged cleanly", cx));
            div()
                .relative()
                .size_full()
                .child(trigger)
                .child(self.overlay.clone())
                .when_some(toasts, |d, t| d.child(toast_stack([t])))
        }
    }

    fn sheet(id: &'static str, title: &'static str, key: &'static str) -> Layer {
        Layer::new(id, title, Kind::sheet(px(400.)), move |_, _| {
            div()
                .id(SharedString::from(format!("body.{id}")))
                .test_support()
                .h(px(120.))
                .child(title)
                .into_any_element()
        })
        .trigger_key(key)
    }

    fn setup(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Host>, Entity<Overlay>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(1200.), px(900.)), cx)),
            ..WindowOptions::default()
        });
        let (window, host) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(Host::new)))
            .unwrap();
        let overlay = cx.update(|cx| host.read(cx).overlay.clone());
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.update(|w, cx| {
            let f = host.read(cx).trigger.clone();
            w.focus(&f, cx);
            w.render_frame(cx);
        });
        (vcx, host, overlay)
    }

    #[gpui_kit::test]
    fn closes_by_esc_outside_click_close_button_and_trigger_key_returning_focus(
        cx: &mut TestAppContext,
    ) {
        let (mut cx, host, overlay) = setup(cx);
        let focused = |cx: &mut VisualTestContext| {
            cx.update(|w, cx| host.read(cx).trigger.is_focused(w))
        };
        let open = |cx: &mut VisualTestContext, layer: Layer| {
            cx.update(|w, cx| {
                overlay.update(cx, |o, cx| o.open(layer, w, cx));
                w.render_frame(cx);
            });
            assert!(!focused(cx), "overlay took focus from trigger");
        };

        // 1. Esc closes and restores focus.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.press("escape", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "Esc restores focus to trigger");

        // 2. Click inside does not close; click outside on backdrop closes and restores focus.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.click("body.a", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            Some("a".into())
        );
        cx.update(|w, cx| w.click_at("overlay.backdrop", point(px(8.), px(8.)), cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "outside click restores focus to trigger");

        // 3. Close (×) button closes and restores focus.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.click("overlay.close", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "× button restores focus to trigger");

        // 4. Trigger key again closes and restores focus (plain key and modifier chord).
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.press("space", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "trigger key restores focus to trigger");

        open(&mut cx, sheet("ask", "Ask", "secondary-j"));
        cx.update(|w, cx| w.press("secondary-j", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "chord trigger key restores focus to trigger");

        // Toggle closes when the same layer id is triggered again.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| {
            overlay.update(cx, |o, cx| o.toggle(sheet("a", "Sheet A", "space"), w, cx));
            w.render_frame(cx);
        });
        assert_eq!(cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)), None);
        assert!(focused(&mut cx), "toggle closes and restores focus");
    }

    #[gpui_kit::test]
    fn one_layer_at_a_time_with_back_optional_scrim_and_passive_toasts(cx: &mut TestAppContext) {
        let (mut cx, host, overlay) = setup(cx);
        cx.update(|w, cx| {
            host.update(cx, |h, cx| {
                h.show_toast = true;
                cx.notify();
            });
            overlay.update(cx, |o, cx| o.open(sheet("a", "Layer A", "space"), w, cx));
            w.render_frame(cx);
            assert!(w.try_find("body.a").is_some());
            assert!(w.try_find("overlay.back").is_none());
            assert!(w.try_find("host.toast").is_some(), "toast coexists with sheet");
            let scrim = theme(cx).scrim;
            assert!(
                w.painted_quads().iter().any(|q| q.background == scrim.into()),
                "sheet draws a scrim"
            );
        });

        // Opening B replaces A on screen and exposes Back.
        cx.update(|w, cx| {
            overlay.update(cx, |o, cx| o.open(sheet("b", "Layer B", "space"), w, cx));
            w.render_frame(cx);
            assert!(w.try_find("body.a").is_none(), "only one layer rendered");
            assert!(w.try_find("body.b").is_some());
            assert!(w.try_find("overlay.back").is_some());
        });

        // Back returns to A.
        cx.update(|w, cx| w.click("overlay.back", cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("body.a").is_some());
            assert!(w.try_find("body.b").is_none());
            assert!(w.try_find("overlay.back").is_none());
        });

        // Peek and Popover draw no scrim.
        cx.update(|w, cx| {
            overlay.update(cx, |o, cx| {
                o.close(w, cx);
                let peek = Layer::new("ql", "Quick Look", Kind::peek(), |_, _| {
                    div().id("body.ql").test_support().into_any_element()
                });
                o.open(peek, w, cx);
            });
            w.render_frame(cx);
            let scrim = theme(cx).scrim;
            assert!(
                !w.painted_quads().iter().any(|q| q.background == scrim.into()),
                "peek draws no scrim"
            );
        });
    }
}
