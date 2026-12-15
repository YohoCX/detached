use std::rc::Rc;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationExt, App, BoxShadow, Div, ElementId, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use super::key_hints::HintClick;
use super::theme::segment;
use super::{Icon, motion, pressable, radius, text, theme};

pub fn group(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .p(segment::INSET)
        .rounded(radius::ITEM)
        .bg(theme(cx).hover)
}

fn item(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    pressable(id)
        .tab_index(0)
        .h(segment::height())
        .px(segment::PAD)
        .gap(segment::GAP)
        .rounded(radius::SEGMENT)
        .text_size(text::small())
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(if on { t.fg } else { t.muted })
        .aria_toggled(on.into())
        .focus_visible(|s| s.shadow(vec![super::marker(cx)]))
        .when(on, |b| {
            b.bg(t.segment_bg).shadow(vec![
                BoxShadow::new(px(0.), px(1.), t.scrim).blur_radius(px(2.)),
            ])
        })
        .when(!on, |b| b.hover(|s| s.text_color(t.fg)))
}

/// The tooltip opens above the segment: below it, it would cover the row under the group.
fn tipped(
    b: Stateful<Div>,
    title: &'static str,
    tip: impl Fn(&Window, &App) -> SharedString + 'static,
) -> Stateful<Div> {
    b.role(Role::Button)
        .aria_label(title)
        .tooltip(move |window, cx| {
            let tip = tip(window, cx);
            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                .mt(segment::TIP_RISE)
                .build(window, cx)
        })
}

/// Moves focus and notifies `on_select` on unmodified Left/Right inside a `group`.
pub fn on_arrows<E: InteractiveElement>(
    item: E,
    index: usize,
    count: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> E {
    item.on_key_down(move |e: &KeyDownEvent, window, cx| {
        if e.keystroke.modifiers.modified() || count < 2 {
            return;
        }
        let next = match e.keystroke.key.as_str() {
            "right" => {
                if index + 1 < count {
                    window.focus_next(cx);
                    index + 1
                } else {
                    for _ in 0..count - 1 {
                        window.focus_prev(cx);
                    }
                    0
                }
            }
            "left" => {
                if index > 0 {
                    window.focus_prev(cx);
                    index - 1
                } else {
                    for _ in 0..count - 1 {
                        window.focus_next(cx);
                    }
                    count - 1
                }
            }
            _ => return,
        };
        on_select(next, window, cx);
        cx.stop_propagation();
    })
}

pub fn label(id: impl Into<ElementId>, label: &'static str, on: bool, cx: &App) -> Stateful<Div> {
    tipped(item(id, on, cx), label, move |_, _| label.into()).child(label)
}

pub fn icon(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: Icon,
    count: Option<usize>,
    action: Option<&'static str>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let b = item(id, on, cx)
        .px(super::space::XS)
        .gap(super::space::XXS)
        .child(icon.size(segment::ICON))
        .when_some(count, |b, count| {
            let shown = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            b.aria_description(shown.clone())
                .child(shown.clone().test_text(shown))
        });
    tipped(b, label, move |window, cx| match action {
        Some(action) => super::key_tip_in(label, action, window, cx).into(),
        None => label.into(),
    })
}

pub fn segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str)],
    value: T,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let options: Vec<_> = options.iter().map(|&(v, label)| (v, label, None)).collect();
    segmented_tips(id, &options, value, on_change, cx)
}

pub fn segmented_tips<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str, Option<&'static str>)],
    value: T,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    build(id, options, value, on_change, false, cx)
}

pub fn segmented_fill<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str)],
    value: T,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let options: Vec<_> = options.iter().map(|&(v, label)| (v, label, None)).collect();
    build(id, &options, value, on_change, true, cx)
}

fn build<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str, Option<&'static str>)],
    value: T,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    fill: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    let on_change = Rc::new(on_change);
    let values: Rc<Vec<T>> = Rc::new(options.iter().map(|&(v, ..)| v).collect());
    group(id, cx)
        .when(fill, |g| g.w_full())
        .children(options.iter().enumerate().map(|(i, &(v, title, tip))| {
            let on = v == value;
            let on_click = on_change.clone();
            let on_key = on_change.clone();
            let values = values.clone();
            // Animate inside the focusable item so toggling `on` does not recreate its focus handle.
            let inner = div()
                .flex()
                .size_full()
                .min_w_0()
                .items_center()
                .justify_center()
                .rounded(radius::SEGMENT)
                .px(if fill { super::space::SM } else { segment::PAD })
                .gap(segment::GAP)
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .text_color(if on { t.fg } else { t.muted })
                .when(on, |d| {
                    d.bg(t.segment_bg).shadow(vec![
                        BoxShadow::new(px(0.), px(1.), t.scrim).blur_radius(px(2.)),
                    ])
                })
                .when(!on, |d| d.hover(|s| s.text_color(t.fg)))
                .child(if fill {
                    div().min_w_0().truncate().child(title).into_any_element()
                } else {
                    title.into_any_element()
                })
                .with_animation(
                    ("segment", i * 2 + on as usize),
                    Animation::new(motion::FAST),
                    move |b, f| if on { b.opacity(0.4 + 0.6 * f) } else { b },
                );
            on_arrows(
                tipped(
                    pressable(i)
                        .tab_index(0)
                        .h(segment::height())
                        .rounded(radius::SEGMENT)
                        .aria_toggled(on.into())
                        .focus_visible(|s| s.shadow(vec![super::marker(cx)]))
                        .when(fill, |b| b.flex_1().min_w_0().overflow_hidden()),
                    title,
                    move |_, _| tip.unwrap_or(title).into(),
                )
                .test_support()
                .on_hint_click(move |_, window, cx| on_click(v, window, cx)),
                i,
                values.len(),
                move |next, window, cx| on_key(values[next], window, cx),
            )
            .child(inner)
        }))
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext, Context, IntoElement, Render, TestAppContext, VisualTestContext, WindowBounds,
        WindowOptions, px, size,
    };

    use super::*;

    struct SegHost {
        focus: gpui_kit::FocusHandle,
        value: usize,
        grouped: usize,
    }

    impl Render for SegHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let me = cx.entity();
            let grouped = cx.entity();
            div()
                .track_focus(&self.focus)
                .size_full()
                .flex()
                .flex_col()
                .child(segmented(
                    "seg.test",
                    &[(0, "First"), (1, "Second"), (2, "Third")],
                    self.value,
                    move |next, _, cx| {
                        me.update(cx, |h, cx| {
                            h.value = next;
                            cx.notify();
                        });
                    },
                    cx,
                ))
                .child(
                    group("seg.group", cx).children(
                        ["Files", "Changes"]
                            .into_iter()
                            .enumerate()
                            .map(|(i, title)| {
                                let grouped = grouped.clone();
                                on_arrows(
                                    label(("seg.g", i), title, self.grouped == i, cx),
                                    i,
                                    2,
                                    move |next, _, cx| {
                                        grouped.update(cx, |h, cx| {
                                            h.grouped = next;
                                            cx.notify();
                                        });
                                    },
                                )
                            }),
                    ),
                )
        }
    }

    #[gpui_kit::test]
    fn tab_reaches_segmented_and_arrows_move_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(400.), px(200.)), cx)),
            ..WindowOptions::default()
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |_, cx| {
                    cx.new(|cx| SegHost {
                        focus: cx.focus_handle(),
                        value: 0,
                        grouped: 0,
                    })
                })
            })
            .unwrap();
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|w, cx| {
            let f = view.read(cx).focus.clone();
            w.focus(&f, cx);
            w.render_frame(cx);
        });

        cx.update(|w, cx| w.press("tab", cx));
        cx.run_until_parked();

        cx.update(|w, cx| w.press("right", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).value), 1);

        cx.update(|w, cx| w.press("right", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).value), 2);

        cx.update(|w, cx| w.press("right", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).value), 0);

        cx.update(|w, cx| w.press("left", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).value), 2);

        // Tab past the first group into the `group` + `label` + `on_arrows` control.
        cx.update(|w, cx| w.press("tab", cx));
        cx.run_until_parked();
        cx.update(|w, cx| w.press("right", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).grouped), 1);
        cx.update(|w, cx| w.press("left", cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).grouped), 0);
    }
}
