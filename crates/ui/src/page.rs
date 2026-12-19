//! The parts a Settings page is made of.

use std::time::{Duration, Instant};

use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::Theme as Kit;
use gpui_kit::component::select::{Select, SelectItem, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, ClickEvent, ClipboardItem, Context, Div,
    ElementId, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText,
    TextRun, Window, div, ease_out_quint, font, prelude::FluentBuilder, px, relative,
};

use super::key_hints::HintClick;
use super::theme::{control, space};
use super::{Icon, motion, radius, text, theme};

/// A select option: its value and its text.
#[derive(Clone)]
pub struct Opt<V>(pub V, pub SharedString);

impl<V: Clone + PartialEq + 'static> SelectItem for Opt<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.1.clone()
    }

    fn value(&self) -> &V {
        &self.0
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("option:{}", self.1));
        div().id(id).test_support().child(self.1.clone())
    }
}

pub type Pick<V = String> = Entity<SelectState<Vec<Opt<V>>>>;

pub fn select<V: Clone + PartialEq + 'static>(
    pick: &Pick<V>,
    id: impl Into<ElementId>,
    cx: &App,
) -> Stateful<Div> {
    // As high as `ui::input`.
    let select = Select::new(pick)
        .id(id)
        .h(super::theme::scale(px(32.)))
        .px(space::MD)
        .bg(theme(cx).input)
        .rounded(radius::ITEM);
    super::key_hints::hint_select(select, pick)
}

/// A `ui::button` that runs `click`, or is dimmed and does nothing.
pub fn button<T: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    enabled: bool,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    act(super::button(id, label, cx), label, enabled, cx, click)
}

/// A `button` for the page's main action.
pub fn primary<T: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    enabled: bool,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    act(
        super::primary_button(id, label, cx),
        label,
        enabled,
        cx,
        click,
    )
}

/// A `button` that deletes, as a confirm's last step.
pub fn danger<T: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    danger_when(id, label, true, cx, click)
}

/// A `danger` button that announces disabled and drops clicks while `enabled` is false.
pub fn danger_when<T: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    enabled: bool,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    act(
        super::danger_button(id, label, cx),
        label,
        enabled,
        cx,
        click,
    )
}

fn act<T: 'static>(
    b: Stateful<Div>,
    label: &'static str,
    enabled: bool,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    let b = b
        .role(Role::Button)
        .aria_label(label)
        .map(|b| match enabled {
            true => b.on_hint_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| click(this, window, cx)),
            ),
            false => b.opacity(0.5),
        });
    super::disabled(b, !enabled).test_support()
}

/// Text that tests read by `id`.
pub fn labeled(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
) -> ObservedElement<Stateful<Div>> {
    let text = text.into();
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .child(text)
}

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(theme(cx).muted).child(text.into())
}

/// An empty section collapsed to one line, with an optional tooltip for its explanation.
pub fn empty_section(
    id: &'static str,
    title: &str,
    note: &str,
    tip: Option<&'static str>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {note}"))
        .when_some(tip, |d, tip| {
            let tip = SharedString::from(tip);
            d.aria_description(tip.clone()).tooltip(move |window, cx| {
                let tip = tip.clone();
                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
            })
        })
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap(space::SM)
        .px(space::XXS)
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(text::small())
                .text_color(t.muted)
                .child(note.to_string()),
        )
}

/// `text` in `color`, its `backticked` spans in mono.
pub fn prose(text: &str, color: Hsla, cx: &App) -> StyledText {
    let k = Kit::global(cx);
    let fonts = [
        font(k.font_family.clone()),
        font(k.mono_font_family.clone()),
    ];
    let parts = text.split('`').enumerate().filter(|(_, p)| !p.is_empty());
    let runs = parts.clone().map(|(i, p)| TextRun {
        len: p.len(),
        font: fonts[i % 2].clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    });
    let runs = runs.collect();
    StyledText::new(parts.map(|(_, p)| p).collect::<String>()).with_runs(runs)
}

/// An error under the field or at the foot of the card it belongs to.
pub fn error(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    labeled(id, text)
        .role(Role::Alert)
        .w_full()
        .min_w_0()
        .px(space::LG)
        .py(space::MD)
        .text_size(text::small())
        .text_color(theme(cx).error)
        .into_any_element()
}

/// A Settings page: its title and one muted line over its cards, `action` at the title's right.
pub fn layout(
    id: &'static str,
    title: &str,
    about: impl Into<SharedString>,
    action: Option<AnyElement>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let about: SharedString = about.into();
    let head = div()
        .flex()
        .min_w_0()
        .items_start()
        .gap(space::LG)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(text::page())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .mt(space::XXS)
                        .child(prose(&about, theme(cx).muted, cx)),
                ),
        )
        .when_some(action, |d, action| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .flex_initial()
                    .min_w_0()
                    .max_w(relative(0.5))
                    .items_center()
                    .justify_end()
                    .gap(space::SM)
                    .child(action),
            )
        });
    div()
        .id(id)
        .test_support()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(head)
}

/// A page's Refresh: an icon button for its header.
pub fn refresh<T: 'static>(
    id: &'static str,
    enabled: bool,
    cx: &Context<T>,
    click: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> AnyElement {
    let b =
        super::titled(super::icon_button(id, Icon::Refresh, cx), "Refresh").map(
            |b| match enabled {
                true => {
                    b.on_hint_click(cx.listener(move |this, _: &ClickEvent, _, cx| click(this, cx)))
                }
                false => b.opacity(0.5),
            },
        );
    super::disabled(b, !enabled)
        .test_support()
        .into_any_element()
}

/// Rows in a rounded box with hairlines between them, under an optional title and muted line.
pub fn card<E: IntoElement>(
    title: Option<&str>,
    about: Option<SharedString>,
    rows: impl IntoIterator<Item = E>,
    cx: &App,
) -> Div {
    let t = theme(cx);
    let rows = rows.into_iter().enumerate().map(|(i, r)| {
        div()
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .child(r)
    });
    let has_head = title.is_some() || about.is_some();
    div()
        .flex()
        .flex_col()
        .children(title.map(|title| {
            div()
                .px(space::XXS)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string())
        }))
        .children(about.map(|a| {
            let about = prose(&a, t.muted, cx);
            div()
                .px(space::XXS)
                .mt(space::XXS)
                .text_size(text::small())
                .child(about)
        }))
        .child(
            div()
                .when(has_head, |d| d.mt(space::SM))
                .flex()
                .flex_col()
                .rounded(radius::FIELD)
                .bg(t.header_bg)
                .children(rows),
        )
}

/// A card's row: `label` over an optional muted line on the left; what `.child` adds goes right.
pub fn item(label: impl IntoElement, detail: Option<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(space::LG)
        .min_h(super::theme::settings::ROW_MIN_H)
        .px(space::LG)
        .py(space::SM)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(label)
                .children(detail.map(|d| {
                    let d = prose(&d, theme(cx).muted, cx);
                    div()
                        .text_size(text::small())
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(d)
                })),
        )
}

/// A card row with a wrapped action or confirmation sub-row underneath.
pub fn item_actions<E: IntoElement>(
    row: impl IntoElement,
    actions: impl IntoIterator<Item = E>,
) -> Div {
    div().flex().flex_col().min_w_0().child(row).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .px(space::LG)
            .pb(space::MD)
            .children(actions),
    )
}

/// What a `state` says by its color.
#[derive(Clone, Copy)]
pub enum Tone {
    Muted,
    Good,
    Warn,
    Bad,
}

/// A state: a dot and a word in its tone's ink.
pub fn state(label: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let t = theme(cx);
    let c = match tone {
        Tone::Muted => t.muted,
        Tone::Good => t.success,
        Tone::Warn => t.warning,
        Tone::Bad => t.error,
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
        .child(super::dot(c))
        .child(label.into())
}

/// A scope or a name, such as `shared` or a branch, in an outlined tag.
pub fn tag(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    let label = label.into();
    let tip = label.clone();
    div()
        .id(id)
        .flex_none()
        .min_w_0()
        .max_w(control::tag_max())
        .truncate()
        .px(space::SM)
        .border_1()
        .border_color(t.line)
        .rounded(radius::BADGE)
        .text_size(text::label())
        .text_color(t.muted)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(label)
}

/// A path with its full text in the tooltip and a separate copy control.
pub fn path(id: impl Into<ElementId>, path: impl Into<SharedString>, _: &App) -> Path {
    Path {
        id: id.into(),
        full: path.into(),
    }
}

#[derive(IntoElement)]
pub struct Path {
    id: ElementId,
    full: SharedString,
}

impl RenderOnce for Path {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const MAX: usize = 40;
        let Self { id, full } = self;
        let chars: Vec<char> = full.chars().collect();
        let shown = if chars.len() > MAX {
            let tail = MAX * 2 / 3;
            let head = MAX - tail - 1;
            let (a, b) = (&chars[..head], &chars[chars.len() - tail..]);
            a.iter().chain(&['…']).chain(b).collect::<String>()
        } else {
            full.to_string()
        };
        let tip = full.clone();
        let copied_path = full.clone();
        let status = window.use_keyed_state(
            SharedString::from(format!("settings.copy-path.{full}")),
            cx,
            |_, cx| (None::<Instant>, cx.focus_handle().tab_stop(true)),
        );
        let (stamp, focus) = status.read(cx);
        let (copied, focus) = (stamp.is_some(), focus.clone());
        let label = if copied { "Copied" } else { "Copy path" };
        let t = theme(cx);
        div()
            .id(id)
            .test_support()
            .aria_label(full)
            .flex()
            .items_center()
            .min_w_0()
            .child(
                div()
                    .id("full")
                    .min_w_0()
                    .max_w(px(300.))
                    .truncate()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(shown),
            )
            .child(
                super::titled(
                    super::icon_button("copy", if copied { Icon::Check } else { Icon::Copy }, cx),
                    label,
                )
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .track_focus(&focus)
                .on_hint_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied_path.to_string()));
                    let now = cx.background_executor().now();
                    status.update(cx, |(stamp, _), _| *stamp = Some(now));
                    window.refresh();
                    let status = status.downgrade();
                    let timer = cx.background_executor().timer(Duration::from_secs(2));
                    window
                        .spawn(cx, async move |cx| {
                            timer.await;
                            let _ = cx.update(|window, cx| {
                                if let Some(status) = status.upgrade()
                                    && status.read(cx).0 == Some(now)
                                {
                                    status.update(cx, |(stamp, _), _| *stamp = None);
                                    window.refresh();
                                }
                            });
                        })
                        .detach();
                }),
            )
    }
}

fn toggle_el(
    id: impl Into<ElementId>,
    on: bool,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    // How often it flipped while shown: none on first show, so it does not slide in.
    let flips = window.use_keyed_state(id.clone(), cx, |_, _| (on, 0usize));
    let (was, n) = *flips.read(cx);
    let n = if was == on { n } else { n + 1 };
    flips.update(cx, |f, _| *f = (on, n));
    let t = theme(cx);
    let place = move |k: Div, at: f32| k.left(px(2. + 14. * at));
    let knob = div()
        .absolute()
        .top(space::XXS)
        .size(control::ICON)
        .rounded_full()
        .bg(if on { t.accent_fg } else { t.muted })
        .shadow(vec![
            BoxShadow::new(px(0.), px(1.), t.scrim).blur_radius(space::XXS),
        ]);
    let knob = match n {
        0 => place(knob, on as u8 as f32).into_any_element(),
        n => knob
            .with_animation(
                ("knob", n),
                Animation::new(motion::FAST).with_easing(ease_out_quint()),
                move |k, f| place(k, if on { f } else { 1. - f }),
            )
            .into_any_element(),
    };
    super::pressable(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(on.into())
        .relative()
        .w(px(32.))
        .h(px(18.))
        .rounded(radius::PILL)
        .bg(if on { t.accent } else { t.line })
        .active(|s| s.opacity(0.8))
        .child(knob)
}

/// An on/off switch whose knob slides when it flips; the caller adds its `on_click`.
pub fn toggle(
    id: impl Into<ElementId>,
    on: bool,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> ObservedElement<Stateful<Div>> {
    toggle_el(id, on, label, window, cx).test_support()
}

/// A `toggle` that announces disabled and drops clicks while `enabled` is false.
pub fn toggle_when<T: 'static>(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<T>,
    click: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> ObservedElement<super::disabled::Disabled<Stateful<Div>>> {
    let el = toggle_el(id, on, label, window, cx).when(enabled, |t| {
        t.on_hint_click(
            cx.listener(move |this, _: &ClickEvent, window, cx| click(this, window, cx)),
        )
    });
    super::disabled(el, !enabled).test_support()
}

pub fn heading(title: &str, cx: &App) -> Div {
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(title.to_string())
}

pub fn row() -> Div {
    div().flex().items_center().gap(space::MD).mb(space::SM)
}
