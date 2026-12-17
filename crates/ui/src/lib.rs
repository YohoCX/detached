//! Shared widgets and the theme. Buttons stop mouse down, so a click in the top bar does not move
//! the window.

mod agent_resources;
pub mod anchors;
mod chat_title;
pub mod chip;
pub mod disabled;
pub mod graph;
pub mod grip;
pub mod icon;
pub mod key_hints;
pub mod menu;
pub mod overlay;
pub mod page;
pub mod popup;
mod quota_meter;
pub mod repo_picker;
pub mod screen;
pub mod segmented;
pub mod step;
pub mod suggest;
pub mod theme;
pub mod tree;
pub mod util;

use std::time::Duration;

use detached_core::backend::Choice;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, BoxShadow, Div, ElementId, Entity,
    FontWeight, Global, HighlightStyle, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    StyledText, Window, div, ease_out_quint, prelude::FluentBuilder, px, relative,
    transparent_black,
};

pub use agent_resources::agent_resources_slot;
pub use anchors::anchor;
pub use chat_title::chat_title;
pub use chip::chip;
pub use disabled::disabled;
pub use grip::{Edge, pane};
pub use icon::{Icon, spinner};
pub use menu::Menu;
pub use overlay::{Layer, Overlay, pinned};
pub use popup::{DrawnMenu, popup};
pub use quota_meter::{QuotaLayout, quota_meter};
pub use repo_picker::{RepoScope, repo_chip, repo_picker};
pub use screen::{Row, Screen};
pub use segmented::{segmented, segmented_fill, segmented_tips};
pub use step::step;
pub use suggest::Suggest;
pub use theme::{GAP, TAB_TITLE, radius, space, text, theme};
pub use util::{Status, fuzzy};

use key_hints::HintClick;
use theme::control;

/// How widgets look up action chords without `ui` depending on the app's keymap.
pub trait KeyTips {
    fn chord_for(&self, id: &str, cx: &App) -> String;

    fn keystroke_for(&self, _id: &str, _cx: &App) -> Option<String> {
        None
    }

    fn chord_for_in(&self, id: &str, _window: &Window, cx: &App) -> String {
        self.chord_for(id, cx)
    }

    fn tip(&self, title: &str, id: &str, cx: &App) -> String {
        format!("{title}  {}", self.chord_for(id, cx))
            .trim_end()
            .to_string()
    }

    fn tip_in(&self, title: &str, id: &str, window: &Window, cx: &App) -> String {
        format!("{title}  {}", self.chord_for_in(id, window, cx))
            .trim_end()
            .to_string()
    }
}

struct InstalledKeyTips(Box<dyn KeyTips>);

impl Global for InstalledKeyTips {}

pub fn set_key_tips(tips: impl KeyTips + 'static, cx: &mut App) {
    cx.set_global(InstalledKeyTips(Box::new(tips)));
}

pub fn chord_for(id: &str, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(String::new, |t| t.0.chord_for(id, cx))
}

pub fn keystroke_for(id: &str, cx: &App) -> Option<String> {
    cx.try_global::<InstalledKeyTips>()
        .and_then(|t| t.0.keystroke_for(id, cx))
}

pub fn key_tip(title: &str, id: &str, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(|| title.to_owned(), |t| t.0.tip(title, id, cx))
}

pub fn key_tip_in(title: &str, id: &str, window: &Window, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(|| title.to_owned(), |t| t.0.tip_in(title, id, window, cx))
}

/// How long motion takes: popovers, peeks, sheets and slower panel fades.
pub mod motion {
    use std::time::Duration;

    pub const FAST: Duration = Duration::from_millis(120);
    pub const PEEK: Duration = Duration::from_millis(140);
    pub const SHEET: Duration = Duration::from_millis(160);
    pub const BASE: Duration = Duration::from_millis(180);
    pub const SLOW: Duration = Duration::from_millis(260);
}

/// `e` fading in and rising `rise` px into place when it first renders under `id`.
pub fn appear<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    e: E,
    rise: f32,
    duration: Duration,
) -> AnimationElement<E> {
    e.with_animation(
        id,
        Animation::new(duration).with_easing(ease_out_quint()),
        move |e, t| e.opacity(t).relative().top(px(rise * (1. - t))),
    )
}

/// Top bar, strip, sidebar, tool pane and bottom panel.
pub fn panel<E: Styled>(e: E, cx: &App) -> E {
    let t = theme(cx);
    e.bg(t.panel_bg)
        .border_1()
        .border_color(t.panel_edge)
        .shadow(t.panel_shadow.clone())
        .rounded(radius::PANEL)
}

/// Popups, notices, the palette and dialogs: lifted by tone and shadow, no outline.
pub fn glass<E: Styled>(e: E, cx: &App) -> E {
    let t = theme(cx);
    e.bg(t.popover_bg)
        .shadow(t.shadow.clone())
        .rounded(radius::GLASS)
}

/// A toolbar across the top of a pane's content.
pub fn band<E: Styled>(e: E, cx: &App) -> E {
    let t = theme(cx);
    e.bg(t.panel_bg).border_b_1().border_color(t.line)
}

/// A borderless tonal card: a step of background tone, no outline or stripe.
pub fn card<E: Styled>(e: E, cx: &App) -> E {
    e.bg(theme(cx).card).rounded(radius::PANEL)
}

/// An interactive tonal card that steps to `card_hover` on hover.
pub fn card_button(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    pressable(id)
        .bg(t.card)
        .rounded(radius::PANEL)
        .hover(|s| s.bg(t.card_hover))
}

/// An inset surface inside a tonal card.
pub fn card_inset<E: Styled>(e: E, cx: &App) -> E {
    e.bg(theme(cx).card_inset).rounded(radius::ITEM)
}

/// State signal: amber waits, green ready, red failed, or monochrome neutral/working.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Wait,
    Ready,
    Fail,
    Neutral,
    Pulse,
}

/// A 6px signal dot; `Pulse` adds a subtle monochrome halo for active work.
pub fn signal_dot(signal: Signal, cx: &App) -> Div {
    let t = theme(cx);
    let color = match signal {
        Signal::Wait => t.wait_dot,
        Signal::Ready => t.ready_dot,
        Signal::Fail => t.fail_dot,
        Signal::Neutral => t.muted,
        Signal::Pulse => t.fg,
    };
    dot(color).when(signal == Signal::Pulse, |d| {
        d.shadow(vec![
            BoxShadow::new(px(0.), px(0.), t.selected).spread_radius(px(3.)),
        ])
    })
}

/// A compact pill with a leading signal dot and label.
pub fn signal_pill(
    id: impl Into<ElementId>,
    signal: Signal,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    let label = label.into();
    let tip = label.clone();
    let (bg, fg) = match signal {
        Signal::Wait => (t.wait_bg, t.wait),
        Signal::Ready => (t.ready_bg, t.ready),
        Signal::Fail => (t.fail_bg, t.fail),
        Signal::Neutral | Signal::Pulse => (t.hover, t.muted),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .min_w_0()
        .max_w(control::signal_pill_max())
        .overflow_hidden()
        .items_center()
        .gap(space::XS)
        .h(theme::scale(px(20.)))
        .px(space::MD)
        .rounded(radius::PILL)
        .bg(bg)
        .text_color(fg)
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(signal_dot(signal, cx))
        .child(div().min_w_0().truncate().child(label))
}

/// A selected row's thin ring all round, painted inside so it takes no width.
pub fn marker(cx: &App) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), theme(cx).selected_ring)
        .spread_radius(px(1.5))
        .inset()
}

/// `body` (and optional pinned `footer`) in a bounded glass box `width` wide over a scrim that
/// tints the window: `top` down as a fraction of the height, centered. Clicking the scrim calls
/// `close`.
#[allow(clippy::too_many_arguments)]
pub fn modal(
    width: Pixels,
    top: f32,
    radius: Pixels,
    close: impl Fn(&mut Window, &mut App) + 'static,
    body: impl IntoElement,
    footer: impl Into<Option<AnyElement>>,
    window: &Window,
    cx: &App,
) -> Div {
    let vp = window.viewport_size();
    let max_h = (vp.height * (1. - top) - space::XL).max(space::PAGE * 4.);
    let scrim = div()
        .id("scrim")
        .test_support()
        .absolute()
        .inset_0()
        .bg(theme(cx).scrim)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_hint_click(move |_, window, cx| close(window, cx));
    let scrim = scrim.with_animation("scrim.in", Animation::new(motion::BASE), |s, t| {
        s.opacity(t)
    });
    let inner = match footer.into() {
        Some(footer) => pinned(body, footer, cx).into_any_element(),
        None => body.into_any_element(),
    };
    let content = glass(div(), cx)
        .id("modal.panel")
        .test_support()
        .w(width)
        .max_w(relative(0.95))
        .max_h(max_h)
        .rounded(radius)
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .child(inner);
    let content = appear("modal.in", content, 10., motion::BASE);
    div().absolute().inset_0().child(scrim).child(
        div()
            .absolute()
            .top(relative(top))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(content),
    )
}

/// A key chord in a small mono chip.
pub fn kbd(chord: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(18.))
        .h(theme::scale(px(18.)))
        .px(space::XS)
        .border_1()
        .border_color(t.line)
        .bg(t.card)
        .rounded(radius::KBD)
        .font_family(theme::mono(cx))
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.muted)
        .child(chord.into())
}

/// A clickable box whose mouse down does not reach the top bar.
pub fn pressable(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A `pressable` that can shrink and clip inside a narrow flex row.
pub fn pressable_shrink(id: impl Into<ElementId>) -> Stateful<Div> {
    pressable(id).flex_initial().min_w_0().overflow_hidden()
}

/// Fixed-size slot so swapping a 10px spinner with a 12px icon never shifts neighbors.
pub fn icon_slot(child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .size(control::SMALL_ICON)
        .items_center()
        .justify_center()
        .child(child)
}

/// A mono numeric readout with a reserved width so ticking digits never jitter neighbors.
pub fn metric(text: impl Into<SharedString>, min_w: Pixels, cx: &App) -> Div {
    div()
        .flex_none()
        .min_w(min_w)
        .font_family(theme::mono(cx))
        .whitespace_nowrap()
        .child(text.into())
}

/// A borderless icon, muted until hovered and ringed on keyboard focus.
pub fn icon_button(id: impl Into<ElementId>, icon: impl IntoElement, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring).spread_radius(px(1.));
    pressable(id)
        .tab_index(0)
        .justify_center()
        .gap(space::XS)
        .h(control::height())
        .min_w(control::height())
        .px(control::GAP)
        .rounded(radius::ICON_BUTTON)
        .text_color(t.muted)
        .hover(|s| s.bg(t.hover).text_color(t.fg))
        .active(|s| s.bg(t.selected_inactive).opacity(0.8))
        .focus_visible(|s| s.shadow(vec![ring.inset()]))
        .child(icon)
}

fn button_style(b: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    b.border_color(transparent_black())
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![marker(cx)]))
}

/// A ghost pill: a secondary action, filled only when hovered.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    button_style(pill(id, label), cx)
}

/// A `button` capped at `max_w`, truncating with a tooltip.
pub fn button_capped(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    max_w: Pixels,
    cx: &App,
) -> Stateful<Div> {
    button_style(pill_capped(id, label, max_w), cx)
}

fn primary_style(b: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    b.bg(t.primary)
        .border_color(t.primary)
        .text_color(t.primary_fg)
        .hover(|s| s.bg(t.primary.opacity(0.88)))
        .focus_visible(|s| s.shadow(vec![marker(cx)]))
}

fn quiet_style(b: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    b.px(space::MD)
        .rounded(radius::ITEM)
        .border_color(transparent_black())
        .text_color(t.muted)
        .hover(|s| s.bg(t.hover).text_color(t.fg))
        .focus_visible(|s| s.shadow(vec![marker(cx)]))
}

/// A `button` the eye goes to first.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    primary_style(pill(id, label), cx)
}

/// A `primary_button` capped at `max_w`, truncating with a tooltip.
pub fn primary_button_capped(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    max_w: Pixels,
    cx: &App,
) -> Stateful<Div> {
    primary_style(pill_capped(id, label, max_w), cx)
}

/// A `button` without a fill until hovered.
pub fn quiet_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    quiet_style(pill(id, label), cx)
}

/// A `quiet_button` capped at `max_w`, truncating with a tooltip.
pub fn quiet_button_capped(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    max_w: Pixels,
    cx: &App,
) -> Stateful<Div> {
    quiet_style(pill_capped(id, label, max_w), cx)
}

pub fn option_chip(
    id: impl Into<ElementId>,
    option: &Choice,
    selected: bool,
    multi: bool,
    key: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    pressable_shrink(id)
        .role(if multi {
            Role::CheckBox
        } else {
            Role::RadioButton
        })
        .aria_label(option.label.clone())
        .aria_selected(selected)
        .aria_toggled(selected.into())
        .max_w_full()
        .px(space::MD)
        .rounded(radius::ITEM)
        .text_size(text::small())
        // A described option is a row of a list, its description under the label.
        .map(|d| match option.description.is_empty() {
            true => d.gap(space::XS).py(space::XS),
            false => d
                .w_full()
                .flex_col()
                .items_start()
                .gap(space::XXS)
                .py(space::SM),
        })
        .bg(if selected { t.active_bg } else { t.card_inset })
        .when(selected, |d| d.shadow(vec![marker(cx)]))
        .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .min_w_0()
                .w_full()
                .font_weight(FontWeight::MEDIUM)
                .children(key.map(|k| kbd(k, cx)))
                .child(div().min_w_0().child(option.label.clone())),
        )
        .when(!option.description.is_empty(), |d| {
            d.aria_description(option.description.clone()).child(
                div()
                    .min_w_0()
                    .w_full()
                    .text_color(t.muted)
                    .child(option.description.clone()),
            )
        })
}

fn danger_style(b: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    b.border_color(t.error.opacity(0.5))
        .text_color(t.error)
        .hover(|s| s.bg(t.error.opacity(0.14)))
        .focus_visible(|s| s.shadow(vec![marker(cx)]))
}

/// A `button` that deletes or discards: an `error` outline, filled faintly on hover.
pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    danger_style(pill(id, label), cx)
}

/// A `danger_button` capped at `max_w`, truncating with a tooltip.
pub fn danger_button_capped(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    max_w: Pixels,
    cx: &App,
) -> Stateful<Div> {
    danger_style(pill_capped(id, label, max_w), cx)
}

fn pill_box(p: Stateful<Div>) -> Stateful<Div> {
    p.tab_index(0)
        .h(control::height())
        .px(control::TEXT_PAD)
        .border_1()
        .rounded(radius::PILL)
        .text_size(text::small())
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .active(|s| s.opacity(0.75))
}

// GPUI takes one hover style per element, so each button sets its own.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    pill_box(pressable(id)).child(label.clone().test_text(label))
}

/// A `pill` whose label truncates past `max_w` with a tooltip showing the full text.
pub fn pill_capped(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    max_w: Pixels,
) -> Stateful<Div> {
    let label = label.into();
    let tip = label.clone();
    pill_box(pressable_shrink(id))
        .max_w(max_w)
        .tooltip(move |window, cx| {
            let tip = tip.clone();
            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(label.clone().test_text(label)),
        )
}

/// The group a row names with `.group(HOVER)` to show its `hover_button`s.
pub const HOVER: &str = "hover";

/// Names a button in its tooltip and for screen readers.
pub fn titled(b: Stateful<Div>, title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    b.role(Role::Button)
        .aria_label(title.clone())
        .tooltip(move |window, cx| {
            let title = title.clone();
            Tooltip::element(move |_, _| title.clone().test_text(title.clone())).build(window, cx)
        })
}

pub fn titled_action(
    b: Stateful<Div>,
    title: impl Into<SharedString>,
    action: &'static str,
) -> Stateful<Div> {
    let title = title.into();
    b.role(Role::Button)
        .aria_label(title.clone())
        .tooltip(move |window, cx| {
            let tip = SharedString::from(key_tip_in(&title, action, window, cx));
            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
        })
}

/// An 18px titled icon button, shown only while its `HOVER` group is hovered; in a `hover_slot` it
/// takes no width until then.
pub fn hover_button(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    title: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    titled(icon_button(id, icon, cx), title)
        .h(px(18.))
        .min_w(px(18.))
        .px(space::XXS)
        .rounded(radius::LETTER)
        .invisible()
        .group_hover(HOVER, |s| s.visible())
}

/// A row's trailing `marks`, covered by `actions` on `ground`, the hovered row's opaque fill, while
/// its `HOVER` group is hovered.
// Visibility, not display: a group hover that changes layout can flip between prepaint and paint.
pub fn hover_slot(marks: impl IntoElement, actions: impl IntoElement, ground: Hsla) -> Div {
    hover_slot_pinned(marks, actions, ground, false)
}

pub fn hover_slot_pinned(
    marks: impl IntoElement,
    actions: impl IntoElement,
    ground: Hsla,
    action_focused: bool,
) -> Div {
    hover_slot_inner(marks, actions, ground, action_focused, false)
}

/// Like `hover_slot_pinned`, using opacity so focusable actions stay in the tab order.
pub fn hover_slot_tabbable(
    marks: impl IntoElement,
    actions: impl IntoElement,
    ground: Hsla,
    action_focused: bool,
) -> Div {
    hover_slot_inner(marks, actions, ground, action_focused, true)
}

fn hover_slot_inner(
    marks: impl IntoElement,
    actions: impl IntoElement,
    ground: Hsla,
    action_focused: bool,
    tabbable: bool,
) -> Div {
    let group = || div().flex().flex_none().items_center().gap(space::XS);
    group()
        .relative()
        .child(
            div()
                .flex()
                .flex_initial()
                .min_w_0()
                .max_w_full()
                .items_center()
                .gap(space::XS)
                .when(action_focused, |s| s.invisible())
                .group_hover(HOVER, |s| s.invisible())
                .child(marks),
        )
        .child(
            group()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .pl(space::XS)
                .bg(ground)
                .when(!action_focused, |s| {
                    if tabbable {
                        s.opacity(0.)
                    } else {
                        s.invisible()
                    }
                })
                .group_hover(
                    HOVER,
                    |s| {
                        if tabbable { s.opacity(1.) } else { s.visible() }
                    },
                )
                .child(actions),
        )
}

/// A 6px dot, such as a chat's state.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(space::SM).rounded_full().bg(color)
}

/// A small filled label, such as MERGING.
pub fn badge(label: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    let label = label.into();
    div()
        .flex_none()
        .px(space::XS)
        .rounded(radius::BADGE)
        .bg(color)
        .text_color(theme(cx).accent_fg)
        .text_size(text::letter())
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.clone().test_text(label))
}

/// A list row, tinted when hovered or selected; the list sets its height.
pub fn row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(space::MD)
        .px(space::MD)
        .rounded(radius::ITEM)
        .map(|r| match selected {
            true => r.bg(t.active_bg).shadow(vec![marker(cx)]),
            false => r
                .hover(|s| s.bg(t.hover))
                .active(|s| s.bg(t.selected_inactive)),
        })
}

/// A row of a focusable list: a selected one is filled like a Sessions row, fainter while the list
/// lacks focus.
pub fn list_row(
    id: impl Into<ElementId>,
    selected: bool,
    focused: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    row(id, selected, cx).when(selected && !focused, |r| r.bg(t.selected_inactive))
}

/// A change's status letter in a ring of its color; a fill behind it would cost the letter contrast.
pub fn status(s: Status, cx: &App) -> Div {
    let c = theme(cx).status(s);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(theme::scale(px(18.)))
        .rounded(radius::LETTER)
        .border_1()
        .border_color(c.opacity(0.4))
        .text_color(c)
        .font_family(theme::mono(cx))
        .text_size(text::letter())
        .font_weight(FontWeight::SEMIBOLD)
        .child(util::letter(s))
}

pub fn change_tip(path: &str, orig_path: Option<&str>) -> SharedString {
    match orig_path {
        Some(orig) => format!("{orig} → {path}").into(),
        None => path.to_owned().into(),
    }
}

/// A changed file's non-shrinking filename followed by its muted, truncating directory.
pub fn change_label(path: &str, orig_path: Option<&str>, status: Status, cx: &App) -> Div {
    let t = theme(cx);
    let name = util::base_name(path).to_owned();
    let dir = util::dir_name(path);
    let detail = match (dir.is_empty(), orig_path) {
        (true, None) => String::new(),
        (false, None) => dir.to_owned(),
        (true, Some(orig)) => format!("← {orig}"),
        (false, Some(orig)) => format!("{dir} ← {orig}"),
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(space::SM)
        .overflow_hidden()
        .whitespace_nowrap()
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .when(status == Status::Deleted, |d| {
                    d.line_through().text_color(t.muted)
                })
                .when(status == Status::Conflict, |d| d.text_color(t.conflict))
                .child(name),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(detail),
            )
        })
}

/// A text field on the kit's input state, as wide as its parent and 32px high.
pub fn input(state: &Entity<InputState>, cx: &App) -> Input {
    // `Input::h` sizes only multi-line inputs.
    Styled::h(Input::new(state), theme::scale(px(32.)))
        .px(space::MD)
        .rounded(radius::ITEM)
        .bg(theme(cx).input)
}

/// `text` with the chars at `indices` bold in the hit color.
pub fn highlighted(text: impl Into<SharedString>, indices: &[usize], cx: &App) -> StyledText {
    let text = text.into();
    let hit = HighlightStyle {
        color: Some(theme(cx).hit),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    let mut end = 0;
    let runs: Vec<_> = fuzzy::segments(&text, indices)
        .into_iter()
        .filter_map(|(run, h)| {
            let start = end;
            end += run.len();
            h.then_some((start..end, hit))
        })
        .collect();
    StyledText::new(text).with_highlights(runs)
}

/// A quiet spinner centered in the space it is given.
pub fn loading(cx: &App) -> Div {
    div()
        .flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .child(spinner(theme(cx).muted))
}

/// Muted text centered in the space it is given.
pub fn placeholder(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(theme(cx).muted)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, Context, Render, TestAppContext, VisualTestContext, black};

    use super::*;

    struct Row;

    impl Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let marks = div().id("marks").test_support().w(px(30.)).h(px(10.));
            let act = hover_button("act", "X", "Act", cx)
                .test_support()
                .w(px(60.));
            let row = div()
                .id("row")
                .test_support()
                .group(HOVER)
                .flex()
                .w(px(200.))
                .h(px(28.))
                .child(div().flex_1())
                .child(hover_slot(marks, act, black()));
            div().p(px(40.)).child(row)
        }
    }

    #[gpui_kit::test]
    fn hover_actions_take_no_width_and_cover_the_marks(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Row)))
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let look = |cx: &mut VisualTestContext| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                ["row", "marks", "act"].map(|id| w.find(id))
            })
        };
        let [row, marks, act] = look(cx);
        assert_eq!(marks.bounds().right(), row.bounds().right());
        assert!(!act.visible());
        cx.update(|w, cx| w.hover("row", cx));
        let [row, marks, act] = look(cx);
        assert!(act.visible() && !marks.visible());
        assert_eq!(act.bounds().right(), row.bounds().right());
    }

    #[gpui_kit::test]
    fn hover_slot_respects_relative_max_width_without_clipping_actions(cx: &mut TestAppContext) {
        struct WideRow;

        impl Render for WideRow {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let long = div()
                    .min_w_0()
                    .truncate()
                    .child("feature/a-very-long-branch-name-that-should-truncate-at-forty-percent");
                let marks = div()
                    .id("marks")
                    .test_support()
                    .flex()
                    .min_w_0()
                    .max_w_full()
                    .child(long);
                let act = hover_button("act", "X", "Act", cx)
                    .test_support()
                    .w(px(60.));
                let row = div()
                    .id("row")
                    .test_support()
                    .group(HOVER)
                    .flex()
                    .items_center()
                    .w(px(400.))
                    .h(px(24.))
                    .child(
                        div()
                            .id("name")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child("repo"),
                    )
                    .child(
                        hover_slot(marks, act, black())
                            .flex_initial()
                            .min_w_0()
                            .max_w(relative(0.4)),
                    );
                div().p(px(40.)).child(row)
            }
        }

        cx.update(gpui_kit::init);
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| WideRow)))
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let (row, name, marks) = cx.update(|w, cx| {
            w.render_frame(cx);
            (
                w.find("row").bounds(),
                w.find("name").bounds(),
                w.find("marks").bounds(),
            )
        });
        assert!(
            marks.size.width <= row.size.width * 0.4 + px(1.),
            "{marks:?} vs {row:?}"
        );
        assert!(
            name.size.width >= row.size.width * 0.55,
            "{name:?} vs {row:?}"
        );
        cx.update(|w, cx| w.hover("row", cx));
        let act = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("act")
        });
        assert!(act.visible());
        assert_eq!(act.bounds().size.width, px(60.));
    }

    #[gpui_kit::test]
    fn shared_widgets_bound_long_labels_and_hold_stable_metrics(cx: &mut TestAppContext) {
        use detached_core::adapters::CLAUDE;
        use detached_core::backend::Limit;
        use gpui_kit::{WindowBounds, WindowOptions, size as win_size};

        struct Probe {
            spinning: bool,
        }

        impl Render for Probe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let long = "a-very-long-dynamic-label-that-must-truncate-cleanly-without-breaking-the-row-layout-1234567890";
                let narrow = px(180.);
                let slot_child = if self.spinning {
                    spinner(theme(cx).muted).into_any_element()
                } else {
                    Icon::Check.size(control::SMALL_ICON).into_any_element()
                };
                let metric_text = if self.spinning {
                    "9% left"
                } else {
                    "100% left"
                };
                let choice = Choice {
                    label: format!("Long sentence option: {long}"),
                    description: String::new(),
                };
                let now = util::now();
                let limit = Limit {
                    name: "Weekly quota window".into(),
                    used: 85.,
                    resets: Some((now + 3 * 86400 + 7200) as u64 * 1000),
                    read_at: (now - 3 * 86400 - 3600) as u64 * 1000,
                };
                let inline_limit = Limit {
                    name: "5h".into(),
                    used: if self.spinning { 91. } else { 0. },
                    resets: None,
                    read_at: now as u64 * 1000,
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::MD)
                    .child(
                        div()
                            .id("chip.box")
                            .test_support()
                            .flex()
                            .w(narrow)
                            .child(chip(
                                "chip.long",
                                long,
                                Some(Icon::File),
                                Some(long.into()),
                                |_, _| {},
                                |_, _| {},
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("chip.short.box")
                            .test_support()
                            .flex()
                            .w(narrow)
                            .child(chip(
                                "chip.short",
                                "ok.rs",
                                None,
                                None,
                                |_, _| {},
                                |_, _| {},
                                cx,
                            )),
                    )
                    .child(signal_pill("pill.signal", Signal::Wait, long, cx).test_support())
                    .child(pill_capped("pill.capped", long, px(140.)).test_support())
                    .child(
                        div()
                            .id("option.box")
                            .test_support()
                            .flex()
                            .flex_wrap()
                            .w(narrow)
                            .child(
                                option_chip("option.long", &choice, false, false, None, cx)
                                    .test_support(),
                            ),
                    )
                    .child(
                        div().id("seg.box").test_support().w(narrow).child(
                            segmented_fill(
                                "seg.fill",
                                &[
                                    (0, "Very Long First Segment"),
                                    (1, "Very Long Second Segment"),
                                    (2, "Very Long Third Segment"),
                                ],
                                0,
                                |_, _, _| {},
                                cx,
                            )
                            .test_support(),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(icon_slot(slot_child).id("slot.box").test_support())
                            .child(div().id("slot.next").test_support().child("next")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(
                                metric(metric_text, theme::quota::inline_metric(), cx)
                                    .id("metric.val")
                                    .test_support()
                                    .text_size(text::small()),
                            )
                            .child(div().id("metric.next").test_support().child("after")),
                    )
                    .child(page::tag("page.tag", long, cx).test_support())
                    .child(
                        div()
                            .id("page.box")
                            .test_support()
                            .w(px(300.))
                            .child(page::layout(
                                "page.hdr",
                                "Settings",
                                "About",
                                Some(
                                    div()
                                        .id("page.act")
                                        .test_support()
                                        .w(px(500.))
                                        .h(px(24.))
                                        .into_any_element(),
                                ),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("quota.menu.box")
                            .test_support()
                            .w(px(170.))
                            .text_size(text::small())
                            .flex()
                            .flex_col()
                            .child(quota_meter(
                                &limit,
                                QuotaLayout::Menu {
                                    shown_inline: false,
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("quota.rail.box")
                            .test_support()
                            .w(px(110.))
                            .flex()
                            .flex_col()
                            .child(quota_meter(&limit, QuotaLayout::Rail(&CLAUDE), cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::XS)
                            .child(quota_meter(&inline_limit, QuotaLayout::Inline, cx))
                            .child(div().id("inline.next").test_support().child("after")),
                    )
            }
        }

        cx.update(gpui_kit::init);
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(400.), px(800.)), cx)),
            ..WindowOptions::default()
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Probe { spinning: true }))
            })
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let bounds = |cx: &mut VisualTestContext, id: &'static str| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.find(id).bounds()
            })
        };

        let chip_box = bounds(cx, "chip.box");
        let chip_long = bounds(cx, "chip.long");
        let chip_remove = bounds(cx, "chip.long.remove");
        let chip_short = bounds(cx, "chip.short");
        let sig_pill = bounds(cx, "pill.signal");
        let capped = bounds(cx, "pill.capped");
        let opt_box = bounds(cx, "option.box");
        let opt_long = bounds(cx, "option.long");
        let seg_box = bounds(cx, "seg.box");
        let seg_fill = bounds(cx, "seg.fill");
        let (seg0, seg2) = cx.update(|w, _| {
            (
                w.within("seg.fill").find(0usize).bounds(),
                w.within("seg.fill").find(2usize).bounds(),
            )
        });
        let slot_a = bounds(cx, "slot.box");
        let slot_next_a = bounds(cx, "slot.next");
        let metric_a = bounds(cx, "metric.val");
        let metric_next_a = bounds(cx, "metric.next");
        let tag_b = bounds(cx, "page.tag");
        let page_box = bounds(cx, "page.box");
        let page_act = bounds(cx, "page.act");
        let quota_menu_box = bounds(cx, "quota.menu.box");
        let quota_menu = bounds(cx, "chat.limit.Weekly quota window");
        let quota_menu_age = bounds(cx, "chat.limit.Weekly quota window.age");
        let quota_rail_box = bounds(cx, "quota.rail.box");
        let quota_rail = bounds(cx, "rail.limit.claude.Weekly quota window");
        let quota_rail_age = bounds(cx, "rail.limit.claude.Weekly quota window.age");
        let inline_a = bounds(cx, "chat.limit.5h");
        let inline_next_a = bounds(cx, "inline.next");

        assert!(
            chip_remove.right() <= chip_box.right() + px(1.),
            "remove button pushed past narrow chip box: {chip_remove:?} vs {chip_box:?}"
        );
        assert_eq!(
            chip_long.top(),
            chip_remove.top(),
            "chip label and × stay on one row"
        );
        assert!(
            chip_short.size.width > px(20.),
            "short chip must keep natural label width: {chip_short:?}"
        );
        assert!(
            sig_pill.size.width <= control::signal_pill_max() + px(1.),
            "signal_pill must cap at signal_pill_max: {sig_pill:?}"
        );
        assert!(
            capped.size.width <= px(141.),
            "pill_capped must cap at max_w: {capped:?}"
        );
        assert!(
            opt_long.right() <= opt_box.right() + px(1.),
            "option_chip must fit container: {opt_long:?} vs {opt_box:?}"
        );
        assert!(
            seg_fill.size.width <= seg_box.size.width + px(1.),
            "segmented_fill must fit container: {seg_fill:?} vs {seg_box:?}"
        );
        assert_eq!(seg0.top(), seg2.top(), "segments stay on one row");
        assert!(
            seg2.right() <= seg_box.right() + px(1.),
            "last segment inside container: {seg2:?} vs {seg_box:?}"
        );
        assert!(
            tag_b.size.width <= control::tag_max() + px(1.),
            "page::tag must cap at tag_max: {tag_b:?}"
        );
        assert!(
            page_act.left() >= page_box.left() + px(130.),
            "page::layout action must not crush title: {page_act:?} vs {page_box:?}"
        );
        assert!(
            quota_menu.right() <= quota_menu_box.right() + px(1.),
            "quota Menu fits narrow box: {quota_menu:?} vs {quota_menu_box:?}"
        );
        assert!(
            quota_menu_age.right() <= quota_menu_box.right() + px(1.),
            "quota Menu data_age truncates inside box: {quota_menu_age:?} vs {quota_menu_box:?}"
        );
        assert!(
            quota_menu.size.height <= quota_menu_age.size.height * 2.5 + space::XXS,
            "quota Menu stays 2 rows without ragged wrapping: {quota_menu:?} vs age {quota_menu_age:?}"
        );
        assert!(
            quota_rail.right() <= quota_rail_box.right() + px(1.),
            "quota Rail fits narrow box: {quota_rail:?} vs {quota_rail_box:?}"
        );
        assert!(
            quota_rail_age.right() <= quota_rail_box.right() + px(1.),
            "quota Rail data_age truncates inside box: {quota_rail_age:?} vs {quota_rail_box:?}"
        );

        // Swap spinner -> icon and "9% left" -> "100% left": neighbors must not move.
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.spinning = false;
                cx.notify();
            });
        });
        let slot_b = bounds(cx, "slot.box");
        let slot_next_b = bounds(cx, "slot.next");
        let metric_b = bounds(cx, "metric.val");
        let metric_next_b = bounds(cx, "metric.next");
        let inline_b = bounds(cx, "chat.limit.5h");
        let inline_next_b = bounds(cx, "inline.next");
        assert_eq!(slot_a.size, slot_b.size, "icon_slot keeps stable size");
        assert_eq!(
            slot_next_a.left(),
            slot_next_b.left(),
            "icon_slot prevents neighbor shift"
        );
        assert_eq!(
            metric_a.size.width, metric_b.size.width,
            "metric holds width across digit counts"
        );
        assert_eq!(
            metric_next_a.left(),
            metric_next_b.left(),
            "metric prevents neighbor shift"
        );
        assert_eq!(
            inline_a.size.width, inline_b.size.width,
            "QuotaLayout::Inline holds width across digit counts"
        );
        assert_eq!(
            inline_next_a.left(),
            inline_next_b.left(),
            "QuotaLayout::Inline prevents neighbor shift"
        );
    }

    #[gpui_kit::test]
    fn modal_clamps_width_to_narrow_viewport(cx: &mut TestAppContext) {
        use gpui_kit::{WindowBounds, WindowOptions, size as win_size};

        struct ModalProbe;
        impl Render for ModalProbe {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().relative().size_full().child(modal(
                    px(600.),
                    0.1,
                    radius::DIALOG,
                    |_, _| {},
                    div()
                        .id("modal.inner")
                        .test_support()
                        .h(px(1200.))
                        .child("Hi"),
                    div()
                        .id("modal.footer")
                        .test_support()
                        .h(px(40.))
                        .child("OK")
                        .into_any_element(),
                    window,
                    cx,
                ))
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(360.), px(400.)), cx)),
            ..WindowOptions::default()
        });
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| ModalProbe)))
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let (panel, inner, footer) = cx.update(|w, cx| {
            w.render_frame(cx);
            (
                w.find("modal.panel").bounds(),
                w.find("modal.inner").bounds(),
                w.find("modal.footer").bounds(),
            )
        });
        assert!(
            inner.size.width <= px(360. * 0.95) + px(1.),
            "modal should clamp to 95% of 360px viewport: {inner:?}"
        );
        assert!(
            panel.bottom() <= px(400.),
            "modal should cap height at viewport: {panel:?}"
        );
        assert!(
            footer.bottom() <= panel.bottom() + px(1.) && footer.size.height >= px(39.),
            "modal footer pinned inside panel: {footer:?} vs {panel:?}"
        );
    }
}
