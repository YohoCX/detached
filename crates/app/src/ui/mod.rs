//! Shared widgets and the theme. Buttons stop mouse down, so a click in the top bar does not move
//! the window.

mod agent_resources;
pub mod appearance;
mod chat_title;
pub mod chip;
pub mod disabled;
pub mod graph;
pub mod grip;
pub mod icon;
pub(crate) mod key_hints;
pub mod menu;
pub mod overlay;
pub mod page;
pub mod popup;
mod quota_meter;
pub mod segmented;
pub mod step;
pub mod suggest;
pub mod theme;
pub mod tree;
pub use quota_meter::{QuotaLayout, quota_meter};

use std::time::Duration;

use detached_core::backend::Choice;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationElement, AnimationExt, App, BoxShadow, Div, ElementId, Entity, FontWeight,
    HighlightStyle, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText, Window, div,
    ease_out_quint, prelude::FluentBuilder, px, relative, transparent_black,
};

pub(crate) use agent_resources::agent_resources;
pub(crate) use chat_title::chat_title;
pub use chip::chip;
pub use disabled::disabled;
pub use grip::{Edge, pane};
pub use icon::{Icon, spinner};
pub use menu::Menu;
pub use overlay::{Layer, Overlay};
pub use popup::{DrawnMenu, popup};
pub use segmented::{segmented, segmented_tips};
pub use step::step;
pub use suggest::Suggest;
pub use theme::{GAP, TAB_TITLE, radius, space, text, theme};

use crate::util::{self, Status, fuzzy};
use key_hints::HintClick;
use theme::control;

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
pub fn signal_pill(signal: Signal, label: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    let (bg, fg) = match signal {
        Signal::Wait => (t.wait_bg, t.wait),
        Signal::Ready => (t.ready_bg, t.ready),
        Signal::Fail => (t.fail_bg, t.fail),
        Signal::Neutral | Signal::Pulse => (t.hover, t.muted),
    };
    div()
        .flex()
        .flex_none()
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
        .child(signal_dot(signal, cx))
        .child(label.into())
}

/// A selected row's thin ring all round, painted inside so it takes no width.
pub fn marker(cx: &App) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), theme(cx).selected_ring)
        .spread_radius(px(1.5))
        .inset()
}

/// `content` in a glass box `width` wide over a scrim that tints the window: `top` down as a
/// fraction of the height, centered. Clicking the scrim calls `close`.
pub fn modal(
    width: Pixels,
    top: f32,
    radius: Pixels,
    close: impl Fn(&mut Window, &mut App) + 'static,
    content: impl IntoElement,
    cx: &App,
) -> Div {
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
    let content = glass(div(), cx)
        .w(width)
        .rounded(radius)
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .child(content);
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

/// A borderless icon, muted until hovered and ringed on keyboard focus.
pub fn icon_button(id: impl Into<ElementId>, icon: impl IntoElement, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring).spread_radius(px(1.));
    pressable(id)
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

/// A ghost pill: a secondary action, filled only when hovered.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    pill(id, label)
        .border_color(transparent_black())
        .hover(|s| s.bg(t.hover))
}

/// A `button` the eye goes to first.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    pill(id, label)
        .bg(t.primary)
        .border_color(t.primary)
        .text_color(t.primary_fg)
        .hover(|s| s.bg(t.primary.opacity(0.88)))
}

/// A `button` without a fill until hovered.
pub fn quiet_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    pill(id, label)
        .px(space::MD)
        .rounded(radius::ITEM)
        .border_color(transparent_black())
        .text_color(t.muted)
        .hover(|s| s.bg(t.hover).text_color(t.fg))
}

pub(crate) fn option_chip(
    id: impl Into<ElementId>,
    option: &Choice,
    selected: bool,
    multi: bool,
    key: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    pressable(id)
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
        .text_size(text::small())
        // A described option is a row of a list, its description under the label.
        .map(|d| match option.description.is_empty() {
            true => d.gap(space::XS).py(space::XS).rounded(radius::PILL),
            false => d
                .w_full()
                .flex_col()
                .items_start()
                .gap(space::XXS)
                .py(space::SM)
                .rounded(radius::ITEM),
        })
        .bg(if selected { t.active_bg } else { t.card_inset })
        .when(selected, |d| d.shadow(vec![marker(cx)]))
        .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .font_weight(FontWeight::MEDIUM)
                .children(key.map(|k| kbd(k, cx)))
                .child(option.label.clone()),
        )
        .when(!option.description.is_empty(), |d| {
            d.aria_description(option.description.clone()).child(
                div()
                    .min_w_0()
                    .text_color(t.muted)
                    .child(option.description.clone()),
            )
        })
}

/// A `button` that deletes or discards: an `error` outline, filled faintly on hover.
pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    pill(id, label)
        .border_color(t.error.opacity(0.5))
        .text_color(t.error)
        .hover(|s| s.bg(t.error.opacity(0.14)))
}

// GPUI takes one hover style per element, so each button sets its own.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    pressable(id)
        .h(control::height())
        .px(control::TEXT_PAD)
        .border_1()
        .rounded(radius::PILL)
        .text_size(text::small())
        .font_weight(FontWeight::SEMIBOLD)
        .active(|s| s.opacity(0.75))
        .child(label.clone().test_text(label))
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
            let tip = SharedString::from(crate::keymap::tip(&title, action, cx));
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

pub(crate) fn hover_slot_pinned(
    marks: impl IntoElement,
    actions: impl IntoElement,
    ground: Hsla,
    action_focused: bool,
) -> Div {
    hover_slot_inner(marks, actions, ground, action_focused, false)
}

/// Like `hover_slot_pinned`, using opacity so focusable actions stay in the tab order.
pub(crate) fn hover_slot_tabbable(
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
            group()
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
    div()
        .flex_none()
        .px(space::XS)
        .rounded(radius::BADGE)
        .bg(color)
        .text_color(theme(cx).accent_fg)
        .text_size(text::letter())
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

/// A list row, tinted when hovered or selected; the list sets its height.
pub fn row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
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
}
