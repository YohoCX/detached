//! In-window popup layers: one active layer at a time with Back, closing on Esc, outside click,
//! its × button and its trigger key, restoring focus to the trigger. Toasts sit in a passive stack.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::{FocusTrapElement, ObservedElement, POPUP_PRIORITY, TestSupportExt};
use gpui_kit::component::input::{Escape, InputState};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, Div, Element, ElementId,
    Entity, FocusHandle, Focusable, FontWeight, Global, GlobalElementId, InspectorElementId,
    InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Keystroke, LayoutId, MouseButton,
    ParentElement, Pixels, Point, Render, Role, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Subscription, WeakEntity, Window, WindowId, anchored, deferred, div, point,
    prelude::FluentBuilder, px,
};

thread_local! {
    static IN_OVERLAY: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn in_overlay() -> bool {
    IN_OVERLAY.with(Cell::get)
}

fn with_overlay_scope<R>(f: impl FnOnce() -> R) -> R {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            IN_OVERLAY.with(|c| c.set(self.0));
        }
    }
    let prev = IN_OVERLAY.with(|c| c.replace(true));
    let _guard = Guard(prev);
    f()
}

struct OverlayScope(AnyElement);

impl Element for OverlayScope {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = with_overlay_scope(|| self.0.request_layout(window, cx));
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.paint(window, cx);
    }
}

impl IntoElement for OverlayScope {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

gpui_kit::actions!(overlay, [Back, NextItem, PrevItem]);

struct KeyBindings;
impl Global for KeyBindings {}

#[derive(Default)]
struct Hosts(HashMap<WindowId, WeakEntity<Overlay>>);
impl Global for Hosts {}

pub fn bind_window(window: &Window, overlay: &Entity<Overlay>, cx: &mut App) {
    let hosts = &mut cx.default_global::<Hosts>().0;
    hosts.retain(|_, v| v.upgrade().is_some());
    hosts.insert(window.window_handle().window_id(), overlay.downgrade());
}

pub fn of(window: &Window, cx: &App) -> Option<Entity<Overlay>> {
    cx.try_global::<Hosts>()?
        .0
        .get(&window.window_handle().window_id())?
        .upgrade()
}

pub fn close(window: &mut Window, cx: &mut App) {
    if let Some(overlay) = of(window, cx) {
        overlay.update(cx, |o, cx| o.close(window, cx));
    }
}

pub fn back(window: &mut Window, cx: &mut App) {
    if let Some(overlay) = of(window, cx) {
        overlay.update(cx, |o, cx| o.back(window, cx));
    }
}

use super::key_hints::HintClick;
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
    pub const SCREEN_W: Pixels = px(1200.);
    pub const SCREEN_H: Pixels = px(820.);
    pub const PEEK_W: Pixels = px(790.);
    pub const PEEK_H: Pixels = px(570.);
    pub const POPOVER: Pixels = px(416.);
    pub const TOAST: Pixels = px(382.);
    pub const HUD_W: Pixels = px(392.);
    pub const HUD_H: Pixels = px(460.);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Sheet {
        width: Pixels,
        max_height: Option<Pixels>,
    },
    Screen {
        width: Pixels,
        height: Pixels,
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

    pub fn screen() -> Self {
        Self::Screen {
            width: size::SCREEN_W,
            height: size::SCREEN_H,
        }
    }

    pub fn picker() -> Self {
        Self::Screen {
            width: size::SHEET,
            height: size::SCREEN_H,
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
        matches!(self, Self::Sheet { .. } | Self::Screen { .. })
    }

    fn duration(self) -> Duration {
        match self {
            Self::Sheet { .. } | Self::Screen { .. } => motion::SHEET,
            Self::Peek { .. } => motion::PEEK,
            Self::Popover { .. } => motion::FAST,
        }
    }
}

type Body = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type FocusFn = Rc<dyn Fn(&App) -> FocusHandle>;
type KeyHandler = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App) -> bool>;
type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type Watcher = Rc<dyn Fn(&mut Context<Overlay>) -> Subscription>;

pub struct Layer {
    pub id: SharedString,
    pub title: SharedString,
    pub kind: Kind,
    pub family: Option<SharedString>,
    pub scrim: bool,
    pub trigger_key: Option<SharedString>,
    pub trigger: Option<FocusHandle>,
    focus: Option<FocusFn>,
    backdrop_right: Pixels,
    header: Option<Body>,
    footer: Option<Body>,
    primary: Option<CloseHandler>,
    fixed: bool,
    no_header: bool,
    max_height_frac: Option<f32>,
    on_key: Option<KeyHandler>,
    on_close: Option<CloseHandler>,
    filter: Option<Entity<InputState>>,
    watch: Option<Watcher>,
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
            family: None,
            scrim: kind.default_scrim(),
            trigger_key: None,
            trigger: None,
            focus: None,
            backdrop_right: px(0.),
            header: None,
            footer: None,
            primary: None,
            fixed: false,
            no_header: false,
            max_height_frac: None,
            on_key: None,
            on_close: None,
            filter: None,
            watch: None,
            body: Rc::new(body),
        }
    }

    pub fn family(mut self, family: impl Into<SharedString>) -> Self {
        self.family = Some(family.into());
        self
    }

    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(Rc::new(move |_| focus.clone()));
        self
    }

    pub fn focus_with(mut self, focus: impl Fn(&App) -> FocusHandle + 'static) -> Self {
        self.focus = Some(Rc::new(focus));
        self
    }

    pub fn scrim(mut self, on: bool) -> Self {
        self.scrim = on;
        self
    }

    pub fn backdrop_right(mut self, inset: Pixels) -> Self {
        self.backdrop_right = inset;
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

    pub fn header(mut self, f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.header = Some(Rc::new(f));
        self
    }

    pub fn footer(mut self, f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.footer = Some(Rc::new(f));
        self
    }

    /// Action triggered by Mod+Enter anywhere in this layer.
    pub fn primary(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.primary = Some(Rc::new(f));
        self
    }

    /// Opts out of default body scrolling for views that manage their own scroll containers.
    pub fn fixed(mut self) -> Self {
        self.fixed = true;
        self
    }

    pub fn no_header(mut self) -> Self {
        self.no_header = true;
        self
    }

    pub fn max_height_frac(mut self, frac: f32) -> Self {
        self.max_height_frac = Some(frac);
        self
    }

    pub fn on_key(
        mut self,
        f: impl Fn(&KeyDownEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_key = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn filter(mut self, input: Entity<InputState>) -> Self {
        self.filter = Some(input);
        self
    }

    pub fn watch<T: 'static>(mut self, entity: &Entity<T>) -> Self {
        let entity = entity.clone();
        self.watch = Some(Rc::new(move |cx| {
            cx.observe(&entity, |_, _, cx| cx.notify())
        }));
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
    active_watch: Option<Subscription>,
}

impl Overlay {
    pub fn new(cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<KeyBindings>() {
            cx.set_global(KeyBindings);
            let chord = if cx.platform_info().is_mac() {
                "cmd-["
            } else {
                "alt-left"
            };
            cx.bind_keys([
                KeyBinding::new(chord, Back, Some("Overlay")),
                KeyBinding::new(chord, Back, Some("Overlay > Input")),
                KeyBinding::new("ctrl-n", NextItem, Some("Overlay && !Input")),
                KeyBinding::new("ctrl-p", PrevItem, Some("Overlay && !Input")),
            ]);
        }
        Self {
            active: None,
            history: vec![],
            return_focus: None,
            focus: cx.focus_handle(),
            generation: 0,
            active_watch: None,
        }
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_ref().map(|l| l.id.as_ref())
    }

    pub(crate) fn matches_trigger(&self, keystroke: &Keystroke, cx: &App) -> bool {
        self.active
            .as_ref()
            .and_then(|l| l.trigger_key.as_deref())
            .is_some_and(|k| trigger_matches(k, keystroke, false, cx))
    }

    pub fn popover_anchor(&self, id: &str) -> Option<(Point<Pixels>, Pixels)> {
        let layer = self.active.as_ref().filter(|l| l.id.as_ref() == id)?;
        match layer.kind {
            Kind::Popover { at, .. } => Some((at, layer.backdrop_right)),
            _ => None,
        }
    }

    pub fn reposition(
        &mut self,
        id: &str,
        at: Point<Pixels>,
        backdrop_right: Pixels,
        cx: &mut Context<Self>,
    ) {
        if let Some(layer) = &mut self.active
            && layer.id.as_ref() == id
            && let Kind::Popover { at: cur, .. } = &mut layer.kind
            && (*cur != at || layer.backdrop_right != backdrop_right)
        {
            *cur = at;
            layer.backdrop_right = backdrop_right;
            cx.notify();
        }
    }

    pub fn can_back(&self) -> bool {
        !self.history.is_empty()
    }

    fn install_watch(&mut self, cx: &mut Context<Self>) {
        self.active_watch = self
            .active
            .as_ref()
            .and_then(|l| l.watch.as_ref())
            .map(|w| w(cx));
    }

    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        let target = self
            .active
            .as_ref()
            .and_then(|l| l.focus.as_ref().map(|f| f(cx)))
            .unwrap_or_else(|| self.focus.clone());
        window.focus(&target, cx);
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
        self.install_watch(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Replaces any active layer in place without adding to Back history.
    pub fn replace(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            self.return_focus = layer.trigger.clone().or_else(|| window.focused(cx));
        }
        self.active = Some(layer);
        self.generation += 1;
        self.install_watch(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Closes if `layer.id` is already open; replaces same-family siblings; otherwise opens it.
    pub fn toggle(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.as_ref().is_some_and(|a| a.id == layer.id) {
            self.close(window, cx);
        } else if layer.family.is_some()
            && self.active.as_ref().and_then(|a| a.family.as_ref()) == layer.family.as_ref()
        {
            self.replace(layer, window, cx);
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
                self.install_watch(cx);
                self.focus_active(window, cx);
                cx.notify();
            }
            None => self.close(window, cx),
        }
    }

    /// Closes the active layer and its history, returning focus to the trigger.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_close = self.active.take().and_then(|l| l.on_close);
        self.history.clear();
        self.active_watch = None;
        if let Some(handle) = self.return_focus.take() {
            window.focus(&handle, cx);
        }
        if let Some(cb) = on_close {
            window.defer(cx, move |w, cx| cb(w, cx));
        }
        cx.notify();
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me_entity = cx.entity();
        if of(window, cx).as_ref() != Some(&me_entity) {
            bind_window(window, &me_entity, cx);
        }
        let Some(layer) = &self.active else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let vp = window.viewport_size();
        let duration = layer.kind.duration();
        let scrim = layer.scrim;
        let backdrop_right = layer.backdrop_right;
        let trigger_key = layer.trigger_key.clone();
        let on_key = layer.on_key.clone();
        let filter = layer.filter.clone();
        let can_back = self.can_back();
        let kind = layer.kind;
        let (title_el, body, footer) = with_overlay_scope(|| {
            let title_el = match &layer.header {
                Some(h) => (h)(window, cx),
                None => div()
                    .truncate()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(layer.title.clone())
                    .into_any_element(),
            };
            let body = (layer.body)(window, cx);
            let footer = layer.footer.as_ref().map(|f| (f)(window, cx));
            (title_el, body, footer)
        });
        let primary = layer.primary.clone();
        let fixed = layer.fixed;
        let no_header = layer.no_header;
        let max_height_frac = layer.max_height_frac;

        let backdrop = div()
            .id("overlay.backdrop")
            .test_support()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right(backdrop_right)
            .occlude()
            .when(scrim, |d| d.bg(t.scrim))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx)));
        let backdrop = if scrim {
            backdrop
                .with_animation(
                    ("overlay.scrim", self.generation),
                    Animation::new(duration),
                    |s, f| s.opacity(f),
                )
                .into_any_element()
        } else {
            backdrop.into_any_element()
        };

        let back = can_back.then(|| {
            quiet_button("overlay.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.back(window, cx)),
                )
        });
        let close = titled(
            icon_button("overlay.close", Icon::Close.size(control::ICON), cx),
            "Close",
        )
        .test_support()
        .on_hint_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx)));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XL)
            .py(space::LG)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .children(back)
                    .child(div().flex_1().min_w_0().child(title_el)),
            )
            .child(close);

        let max_w = (vp.width - space::XL * 2.).max(space::PAGE * 8.);
        let max_h = (vp.height - space::XL * 2.).max(space::PAGE * 6.);
        let popover_pos = match kind {
            Kind::Popover { width, at } => {
                let w = width.min(max_w);
                let x =
                    at.x.min((vp.width - w - space::MD).max(space::MD))
                        .max(space::MD);
                let y =
                    at.y.min((vp.height - space::PAGE * 6.).max(space::MD))
                        .max(space::MD);
                let avail_h = (vp.height - y - space::XL).max(space::PAGE * 4.);
                let h = match max_height_frac {
                    Some(frac) => avail_h.min((vp.height * frac).max(space::PAGE * 4.)),
                    None => avail_h,
                };
                Some((w, x, y, h))
            }
            _ => None,
        };

        let is_screen = matches!(kind, Kind::Screen { .. });
        let panel = glass(div(), cx)
            .id("overlay.panel")
            .test_support()
            .aria_label(layer.title.clone())
            .key_context("Overlay")
            .track_focus(&self.focus)
            .tab_group()
            .capture_action(cx.listener(|this, _: &Back, window, cx| {
                this.back(window, cx);
                cx.stop_propagation();
            }))
            .when_some(on_key.clone(), |p, next_key| {
                let prev_key = next_key.clone();
                fn fire(chord: &'static str, key: &KeyHandler, window: &mut Window, cx: &mut App) {
                    if let Ok(keystroke) = Keystroke::parse(chord) {
                        key(
                            &KeyDownEvent {
                                keystroke,
                                is_held: false,
                                prefer_character_input: false,
                            },
                            window,
                            cx,
                        );
                    }
                    cx.stop_propagation();
                }
                p.on_action(move |_: &NextItem, window, cx| fire("ctrl-n", &next_key, window, cx))
                    .on_action(move |_: &PrevItem, window, cx| {
                        fire("ctrl-p", &prev_key, window, cx)
                    })
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .map(|p| match kind {
                Kind::Sheet { width, max_height } => p
                    .w(width.min(max_w))
                    .max_h(max_height.map_or(max_h, |h| h.min(max_h))),
                Kind::Screen { width, height } | Kind::Peek { width, height } => {
                    p.w(width.min(max_w)).h(height.min(max_h))
                }
                Kind::Popover { .. } => {
                    let (w, _, _, h) = popover_pos.unwrap();
                    p.w(w).max_h(h)
                }
            })
            .when(!is_screen && !no_header, |p| p.child(header))
            .child(if fixed {
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body)
                    .when_some(footer, |d, f| {
                        d.child(div().flex_none().border_t_1().border_color(t.line).child(f))
                    })
            } else {
                pinned(body, footer, cx)
            });
        let panel = appear(("overlay.in", self.generation), panel, 6., duration);
        let panel = div().child(panel).focus_trap("overlay", &self.focus);

        let positioned = match popover_pos {
            None => div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(panel),
            Some((_, x, y, _)) => div().absolute().left(x).top(y).child(panel),
        };

        let me = cx.entity();
        let cap_me = me.clone();
        let panel_focus = self.focus.clone();
        let all = div()
            .id("overlay")
            .test_support()
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.close(window, cx);
                cx.stop_propagation();
            }))
            .capture_key_down(move |e: &KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                let secondary_only = m.secondary(cx)
                    && !m.alt
                    && !m.shift
                    && !m.function
                    && (m.control ^ m.platform);
                if let Some(primary) = &primary
                    && e.keystroke.key == "enter"
                    && secondary_only
                {
                    primary(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let empty_filter_backspace = e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && filter.as_ref().is_some_and(|input| {
                        input.read(cx).focus_handle(cx).is_focused(window)
                            && input.read(cx).value().is_empty()
                    });
                if empty_filter_backspace {
                    cap_me.update(cx, |this, cx| this.back(window, cx));
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                let in_input = window.context_stack().iter().any(|c| c.contains("Input"));
                let is_trigger = trigger_key
                    .as_deref()
                    .is_some_and(|k| trigger_matches(k, &e.keystroke, in_input, cx));
                if e.keystroke.key == "escape" || is_trigger {
                    me.update(cx, |this, cx| this.close(window, cx));
                    cx.stop_propagation();
                } else if let Some(on_key) = &on_key
                    && (panel_focus.is_focused(window)
                        || !(matches!(e.keystroke.key.as_str(), "enter" | "space")
                            && !e.keystroke.modifiers.modified()))
                    && on_key(e, window, cx)
                {
                    cx.stop_propagation();
                } else if e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && !in_input
                {
                    me.update(cx, |this, cx| this.back(window, cx));
                    cx.stop_propagation();
                }
            })
            .relative()
            .w(vp.width)
            .h(vp.height)
            .child(backdrop)
            .child(positioned);
        // Above Settings (`POPUP_PRIORITY`) so confirmation and setup sheets opened from Settings draw on top.
        deferred(
            anchored()
                .position(point(px(0.), px(0.)))
                .child(OverlayScope(all.into_any_element())),
        )
        .with_priority(POPUP_PRIORITY + 1)
        .into_any_element()
    }
}

fn trigger_matches(trigger: &str, keystroke: &Keystroke, in_input: bool, cx: &App) -> bool {
    Keystroke::parse_with_os(trigger, cx.platform_info().os).is_ok_and(|target| {
        let bare = !target.modifiers.control && !target.modifiers.alt && !target.modifiers.platform;
        !(bare && in_input)
            && keystroke.key == target.key
            && keystroke.modifiers == target.modifiers
    })
}

/// Scrollable body over an optional pinned footer bar.
pub fn pinned(body: impl IntoElement, footer: impl Into<Option<AnyElement>>, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_1()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id("overlay.sheet.body")
                .test_support()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
        .when_some(footer.into(), |d, footer| {
            d.child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(t.line)
                    .child(footer),
            )
        })
}

/// Passive bottom-right toast stack; draws above Settings and overlays.
pub fn toast_stack<E: IntoElement>(
    toasts: impl IntoIterator<Item = E>,
    window: &Window,
) -> AnyElement {
    let vp = window.viewport_size();
    let max_h = (vp.height - space::XL * 2.).max(space::PAGE * 4.);
    let stack = div()
        .id("overlay.toasts")
        .test_support()
        .absolute()
        .right(space::XL)
        .bottom(space::XL)
        .w(size::TOAST)
        .max_w((vp.width - space::XL * 2.).max(space::PAGE * 4.))
        .max_h(max_h)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(space::MD)
        .children(toasts);
    let layer = div().relative().w(vp.width).h(vp.height).child(stack);
    deferred(anchored().position(point(px(0.), px(0.))).child(layer))
        .with_priority(POPUP_PRIORITY + 4)
        .into_any_element()
}

/// One toast surface for `toast_stack`, with a leading signal dot and title.
pub fn toast(
    id: impl Into<ElementId>,
    signal: Signal,
    title: impl Into<SharedString>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    toast_card(id, signal, title, None, cx)
}

/// One toast surface for `toast_stack`, with a leading signal dot, title and optional close button.
pub fn toast_card(
    id: impl Into<ElementId>,
    signal: Signal,
    title: impl Into<SharedString>,
    close: Option<AnyElement>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    glass(div(), cx)
        .shadow(
            t.shadow
                .iter()
                .filter(|shadow| shadow.blur_radius > gpui_kit::px(0.))
                .cloned()
                .collect(),
        )
        .id(id)
        .test_support()
        .relative()
        .flex_none()
        .overflow_hidden()
        .rounded(radius::PANEL)
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::SM)
        .occlude()
        .child(
            div()
                .flex()
                .flex_none()
                .items_start()
                .justify_between()
                .gap(space::MD)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(space::MD)
                        .child(signal_dot(signal, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .line_clamp(2)
                                .text_ellipsis()
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(title.into()),
                        ),
                )
                .children(close),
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
        outside: FocusHandle,
        overlay: Entity<Overlay>,
        show_toast: bool,
    }

    impl Host {
        fn new(cx: &mut Context<Self>) -> Self {
            Self {
                trigger: cx.focus_handle(),
                outside: cx.focus_handle().tab_index(0).tab_stop(true),
                overlay: cx.new(Overlay::new),
                show_toast: false,
            }
        }
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let trigger = div()
                .id("host.trigger")
                .test_support()
                .track_focus(&self.trigger)
                .size(px(40.))
                .child("Trigger");
            let outside = div()
                .id("host.outside")
                .test_support()
                .track_focus(&self.outside)
                .size(px(40.))
                .child("Outside");
            let toasts = self
                .show_toast
                .then(|| toast("host.toast", Signal::Ready, "Merged cleanly", cx));
            div()
                .relative()
                .size_full()
                .child(trigger)
                .child(outside)
                .child(self.overlay.clone())
                .when_some(toasts, |d, t| d.child(toast_stack([t], window)))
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
        let focused =
            |cx: &mut VisualTestContext| cx.update(|w, cx| host.read(cx).trigger.is_focused(w));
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
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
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
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(focused(&mut cx), "outside click restores focus to trigger");

        // 3. Close (×) button closes and restores focus.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.click("overlay.close", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(focused(&mut cx), "× button restores focus to trigger");

        // 4. Trigger key again closes and restores focus (plain key and modifier chord).
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| w.press("space", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(focused(&mut cx), "trigger key restores focus to trigger");

        open(&mut cx, sheet("ask", "Ask", "secondary-j"));
        cx.update(|w, cx| w.press("secondary-j", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(
            focused(&mut cx),
            "chord trigger key restores focus to trigger"
        );

        // Toggle closes when the same layer id is triggered again.
        open(&mut cx, sheet("a", "Sheet A", "space"));
        cx.update(|w, cx| {
            overlay.update(cx, |o, cx| o.toggle(sheet("a", "Sheet A", "space"), w, cx));
            w.render_frame(cx);
        });
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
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
            assert!(
                w.try_find("host.toast").is_some(),
                "toast coexists with sheet"
            );
            let scrim = theme(cx).scrim;
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.background == scrim.into()),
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
                !w.painted_quads()
                    .iter()
                    .any(|q| q.background == scrim.into()),
                "peek draws no scrim"
            );
        });
    }

    #[gpui_kit::test]
    fn layer_handles_custom_keys_replace_and_close_callback(cx: &mut TestAppContext) {
        use std::cell::Cell;
        let (mut cx, _host, overlay) = setup(cx);
        let hits = Rc::new(Cell::new(0u32));
        let closed = Rc::new(Cell::new(0u32));
        let h = hits.clone();
        let c = closed.clone();
        cx.update(|w, cx| {
            let layer = sheet("k", "Keyed", "space")
                .on_key(move |e, _, _| {
                    if e.keystroke.key == "down" {
                        h.set(h.get() + 1);
                        true
                    } else {
                        false
                    }
                })
                .on_close(move |_, _| c.set(c.get() + 1));
            overlay.update(cx, |o, cx| o.open(layer, w, cx));
            w.render_frame(cx);
        });
        cx.update(|w, cx| w.press("down", cx));
        cx.run_until_parked();
        assert_eq!(hits.get(), 1);

        // Replace swaps without adding Back history.
        let c2 = closed.clone();
        cx.update(|w, cx| {
            let next = sheet("k2", "Replaced", "space").on_close(move |_, _| c2.set(c2.get() + 1));
            overlay.update(cx, |o, cx| o.replace(next, w, cx));
            w.render_frame(cx);
            assert!(!overlay.read(cx).can_back());
            assert!(w.try_find("body.k2").is_some());
        });
        cx.update(|w, cx| w.press("escape", cx));
        cx.run_until_parked();
        assert_eq!(closed.get(), 1);
    }

    #[gpui_kit::test]
    fn escape_closes_sheet_even_with_a_focused_input(cx: &mut TestAppContext) {
        use gpui_kit::component::input::InputState;

        let (mut cx, host, overlay) = setup(cx);
        let field = cx.update(|w, cx| cx.new(|cx| InputState::new(w, cx)));
        let body_field = field.clone();
        cx.update(|w, cx| {
            let layer = Layer::new(
                "with_input",
                "Input",
                Kind::sheet(px(400.)),
                move |_, cx| {
                    super::super::input(&body_field, cx)
                        .id("sheet.field")
                        .into_any_element()
                },
            );
            overlay.update(cx, |o, cx| o.open(layer, w, cx));
            field.update(cx, |s, cx| s.focus(w, cx));
            w.render_frame(cx);
        });
        cx.update(|w, cx| w.press("escape", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(cx.update(|w, cx| host.read(cx).trigger.is_focused(w)));
    }

    #[gpui_kit::test]
    fn layer_scrolls_body_by_default_pins_footer_and_runs_primary_on_mod_enter(
        cx: &mut TestAppContext,
    ) {
        use std::cell::Cell;

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(600.), px(360.)), cx)),
            ..WindowOptions::default()
        });
        let (window, host) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(Host::new)))
            .unwrap();
        let overlay = cx.update(|cx| host.read(cx).overlay.clone());
        let mut cx = VisualTestContext::from_window(window, cx);
        let hits = Rc::new(Cell::new(0u32));
        let h = hits.clone();
        cx.update(|w, cx| {
            let layer = Layer::new("tall", "Tall sheet", Kind::sheet(px(500.)), |_, _| {
                div().h(px(2000.)).child("Tall content").into_any_element()
            })
            .footer(|_, _| {
                div()
                    .id("sheet.footer")
                    .test_support()
                    .h(px(40.))
                    .child("Footer")
                    .into_any_element()
            })
            .primary(move |_, _| h.set(h.get() + 1));
            overlay.update(cx, |o, cx| o.open(layer, w, cx));
            w.render_frame(cx);
            let panel = w.find("overlay.panel").bounds();
            let body = w.find("overlay.sheet.body").bounds();
            let footer = w.find("sheet.footer").bounds();
            assert!(
                panel.size.height <= px(360.),
                "sheet clamped to viewport height: {panel:?}"
            );
            assert!(
                body.size.height > px(100.),
                "scroll body retains non-zero height: {body:?}"
            );
            assert!(
                footer.bottom() <= panel.bottom() + px(1.),
                "footer pinned inside panel: {footer:?} vs {panel:?}"
            );
            assert!(
                footer.size.height >= px(39.),
                "footer keeps full height: {footer:?}"
            );
            w.press("secondary-enter", cx);
        });
        cx.run_until_parked();
        assert_eq!(hits.get(), 1, "Mod+Enter invokes Layer::primary");
    }

    #[gpui_kit::test]
    fn focus_trap_keeps_tab_inside_overlay_and_back_keys_pop_or_close(cx: &mut TestAppContext) {
        let (mut cx, host, overlay) = setup(cx);
        let filter = cx.update(|w, cx| cx.new(|cx| InputState::new(w, cx)));
        let filter_b = filter.clone();
        cx.update(|w, cx| {
            let a = Layer::new("a", "Layer A", Kind::sheet(px(400.)), |_, cx| {
                super::super::button("a.btn", "Action A", cx)
                    .test_support()
                    .into_any_element()
            });
            let b = Layer::new("b", "Layer B", Kind::sheet(px(400.)), move |_, cx| {
                div()
                    .flex()
                    .flex_col()
                    .child(super::super::input(&filter_b, cx).id("b.filter"))
                    .child(super::super::primary_button("b.ok", "OK", cx).test_support())
                    .into_any_element()
            })
            .filter(filter.clone());
            overlay.update(cx, |o, cx| {
                o.open(a, w, cx);
                o.open(b, w, cx);
            });
            w.render_frame(cx);
        });

        // Repeated Tab and Shift+Tab never escape back to host.trigger or host.outside.
        for key in ["tab", "tab", "tab", "tab", "tab", "shift-tab", "shift-tab"] {
            cx.update(|w, cx| w.press(key, cx));
            cx.run_until_parked();
            assert!(
                !cx.update(|w, cx| host.read(cx).trigger.is_focused(w)
                    || host.read(cx).outside.is_focused(w)),
                "{key} must not leave the overlay"
            );
            assert!(
                cx.update(|w, cx| overlay.read(cx).focus.contains_focused(w, cx)),
                "{key} must keep focus inside the overlay"
            );
        }

        // Backspace on non-empty filter edits the filter instead of going Back.
        cx.update(|w, cx| {
            filter.update(cx, |f, cx| {
                f.set_value("x", w, cx);
                f.focus(w, cx);
            });
            w.render_frame(cx);
            w.press("backspace", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            Some("b".into())
        );
        assert_eq!(cx.update(|_, cx| filter.read(cx).value().to_string()), "");

        // Backspace on an empty filter goes Back to A.
        cx.update(|w, cx| w.press("backspace", cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            Some("a".into())
        );

        // Re-open B2 with a focused Input; Back chord still pops B2 -> A (beating Input's binding),
        // and a second Back chord closes A and restores focus.
        let back_key = if cfg!(target_os = "macos") {
            "secondary-["
        } else {
            "alt-left"
        };
        let filter_b2 = filter.clone();
        cx.update(|w, cx| {
            let b2 = Layer::new("b2", "Layer B2", Kind::sheet(px(400.)), move |_, cx| {
                super::super::input(&filter_b2, cx)
                    .id("b2.filter")
                    .into_any_element()
            })
            .filter(filter.clone());
            overlay.update(cx, |o, cx| o.open(b2, w, cx));
            filter.update(cx, |f, cx| {
                f.set_value("hello", w, cx);
                f.focus(w, cx);
            });
            w.render_frame(cx);
            assert!(filter.read(cx).focus_handle(cx).is_focused(w));
            w.press(back_key, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            Some("a".into())
        );
        cx.update(|w, cx| w.press(back_key, cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
            None
        );
        assert!(
            cx.update(|w, cx| host.read(cx).trigger.is_focused(w)),
            "closing via Back returns focus to trigger"
        );
    }

    #[gpui_kit::test]
    fn headerless_popover_fits_short_content_and_caps_tall_content_at_fraction(
        cx: &mut TestAppContext,
    ) {
        let (mut cx, _host, overlay) = setup(cx);
        cx.update(|w, cx| {
            let short = Layer::new(
                "pop",
                "Pop",
                Kind::popover(point(px(20.), px(40.))),
                |_, _| div().h(px(80.)).into_any_element(),
            )
            .no_header()
            .max_height_frac(0.7)
            .fixed();
            overlay.update(cx, |o, cx| o.open(short, w, cx));
            w.render_frame(cx);
            assert!(w.try_find("overlay.close").is_none());
            let bounds = w.find("overlay.panel").bounds();
            assert!(
                bounds.size.height < px(120.),
                "got {:?}",
                bounds.size.height
            );
        });
        cx.update(|w, cx| {
            let vp_h = w.viewport_size().height;
            let tall = Layer::new(
                "pop2",
                "Pop",
                Kind::popover(point(px(20.), px(40.))),
                |_, _| {
                    div()
                        .id("tall.scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(div().h(px(1200.)))
                        .into_any_element()
                },
            )
            .no_header()
            .max_height_frac(0.7)
            .fixed();
            overlay.update(cx, |o, cx| o.replace(tall, w, cx));
            w.render_frame(cx);
            let bounds = w.find("overlay.panel").bounds();
            assert!(
                bounds.size.height > px(120.) && bounds.size.height <= vp_h * 0.7 + px(1.),
                "got {:?} vs 70% of {:?}",
                bounds.size.height,
                vp_h
            );
        });
    }
}
