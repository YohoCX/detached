//! A row of what was found: its sign, its name with the letters that were typed, where it is.

use gpui_kit::base::{Button as Base, ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, MouseButton, MouseMoveEvent, ParentElement, Pixels, Point, RenderOnce, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText, Window, div,
    prelude::FluentBuilder,
};

use crate::basis::{Icon, divider, row, tiny, unfocused, whole};
use crate::controls::{Button, tip};
use crate::theme::{colors, theme};
use crate::tokens::{ICON_SMALL, MARK, height, radius, space, text, width};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Moved = Box<dyn Fn(&Point<Pixels>, &mut Window, &mut App)>;

struct Words {
    text: SharedString,
    typed: Vec<usize>,
}

impl Words {
    fn new(text: impl Into<SharedString>, typed: &[usize]) -> Self {
        Self {
            text: text.into(),
            typed: typed.to_vec(),
        }
    }

    fn drawn(self, cx: &App) -> StyledText {
        let typed = HighlightStyle {
            color: Some(colors(cx).t1),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let runs: Vec<_> = (self.text.char_indices().enumerate())
            .filter(|(n, _)| self.typed.contains(n))
            .map(|(_, (at, c))| (at..at + c.len_utf8(), typed))
            .collect();
        StyledText::new(self.text).with_highlights(runs)
    }
}

#[derive(IntoElement)]
pub struct Found {
    id: ElementId,
    label: Words,
    says: Option<SharedString>,
    lead: Option<AnyElement>,
    place: Option<Words>,
    aside: Option<SharedString>,
    desc: Option<SharedString>,
    keys: Option<SharedString>,
    tip: Option<SharedString>,
    ends: Vec<AnyElement>,
    hover_end: Option<(bool, AnyElement)>,
    lit: bool,
    indent: bool,
    strong: bool,
    dim: bool,
    off: Option<SharedString>,
    on_click: Option<Click>,
    on_menu: Option<Click>,
    on_point: Option<Moved>,
}

/// `typed` are the letters of `label` that were asked for, by their places among its chars.
pub fn found(id: impl Into<ElementId>, label: impl Into<SharedString>, typed: &[usize]) -> Found {
    Found {
        id: id.into(),
        label: Words::new(label, typed),
        says: None,
        lead: None,
        place: None,
        aside: None,
        desc: None,
        keys: None,
        tip: None,
        ends: Vec::new(),
        hover_end: None,
        lit: false,
        indent: false,
        strong: false,
        dim: false,
        off: None,
        on_click: None,
        on_menu: None,
        on_point: None,
    }
}

impl Found {
    /// What is read out in the place of the name.
    pub fn says(mut self, words: impl Into<SharedString>) -> Self {
        self.says = Some(words.into());
        self
    }

    /// An icon or a mark.
    pub fn lead(mut self, sign: impl IntoElement) -> Self {
        self.lead = Some(sign.into_any_element());
        self
    }

    /// Where it is, dim after its name; it gives way first.
    pub fn place(mut self, place: impl Into<SharedString>, typed: &[usize]) -> Self {
        self.place = Some(Words::new(place, typed));
        self
    }

    /// What it is or whose, dim at the end.
    pub fn aside(mut self, aside: impl Into<SharedString>) -> Self {
        self.aside = Some(aside.into()).filter(|a: &SharedString| !a.is_empty());
        self
    }

    /// What is read out as the row's description.
    pub fn desc(mut self, desc: impl Into<SharedString>) -> Self {
        self.desc = Some(desc.into()).filter(|d: &SharedString| !d.is_empty());
        self
    }

    /// Actions at the right, shown on hover and on the lit row.
    pub fn hover_end(mut self, replace_aside: bool, end: impl IntoElement) -> Self {
        self.hover_end = Some((replace_aside, end.into_any_element()));
        self
    }

    pub fn indent(mut self) -> Self {
        self.indent = true;
        self
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }

    /// Visually dimmed without disabling clicks.
    pub fn dim(mut self) -> Self {
        self.dim = true;
        self
    }

    /// The chord that does the same, in signs.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into()).filter(|k: &SharedString| !k.is_empty());
        self
    }

    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.ends.push(end.into_any_element());
        self
    }

    /// Something else that can be done with it.
    pub fn act(self, act: Button) -> Self {
        // A press on it is not one on the row.
        self.end(
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(act),
        )
    }

    /// The one Enter picks.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// It cannot be picked now, and why.
    pub fn off(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.off = why.map(Into::into);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// A right click.
    pub fn on_menu(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Box::new(f));
        self
    }

    /// The pointer moved over it, to where.
    pub fn on_point(mut self, f: impl Fn(&Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_point = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Found {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let place = self.place.as_ref().map(|p| p.text.clone());
        let reads = [&self.off, &self.desc, &self.aside, &self.keys, &place]
            .into_iter()
            .flatten()
            .next()
            .cloned();
        let off = self.off.is_some();
        let dim = self.dim || off;
        // Without a click it tells about the rows after it.
        let picked = self.on_click.is_some();
        let name = self.says.unwrap_or_else(|| self.label.text.clone());
        let told = self.off.is_none() && self.tip.is_none();
        let weight = match self.strong {
            true => FontWeight::MEDIUM,
            false => FontWeight::NORMAL,
        };
        let words = self.label.text.clone();
        let label = div()
            .flex_initial()
            .min_w_0()
            .truncate()
            .font_weight(weight)
            .child(self.label.drawn(cx));
        let label = match told {
            true => {
                let look = (text::small(), weight, false);
                whole(label, "label".into(), words, look, window, cx).into_any_element()
            }
            false => label.into_any_element(),
        };
        let place = self.place.map(|p| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_ellipsis_start()
                .text_size(text::tiny())
                .text_color(c.t3)
                .child(p.drawn(cx))
        });
        let (aside, hover_box) = hover_slot(self.aside, self.hover_end, self.lit);
        unfocused(Base::new(self.id))
            .group("found")
            .accessibility_label(name)
            .map(|b| match picked {
                true => b.role(Role::ListBoxOption).aria_selected(self.lit),
                false => b.role(Role::Heading),
            })
            .when_some(reads, |b, r| b.aria_description(r))
            .disabled(off)
            .focusable(false)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .justify_start()
            .h(height::menu_row())
            .px(space::SM)
            .gap(space::ROW)
            .rounded(radius::MENU_ROW)
            .text_size(text::small())
            .line_height(height::words())
            .text_color(c.t1)
            .when(self.lit, |b| b.bg(c.sel).aria_active_descendant())
            .when(picked && !off, |b| b.cursor_pointer())
            .when(self.indent, |b| b.child(div().flex_none().w(MARK)))
            .child(
                row()
                    .flex_none()
                    .justify_center()
                    .min_w(MARK)
                    .text_color(c.t3)
                    .when(dim, |d| d.opacity(if off { 0.45 } else { 0.55 }))
                    .children(self.lead),
            )
            .child(
                row()
                    .flex_1()
                    .overflow_hidden()
                    .when(dim, |d| d.opacity(if off { 0.45 } else { 0.55 }))
                    .child(label)
                    .children(place),
            )
            .children(aside)
            .children(self.ends)
            .children(hover_box)
            .children(self.keys.map(|k| part("keys", k)))
            .when_some(self.off.or(self.tip), |b, t| b.tooltip(tip(t)))
            .when_some(self.on_point, |b, f| {
                b.on_mouse_move(move |e: &MouseMoveEvent, window, cx| f(&e.position, window, cx))
            })
            .when_some(self.on_menu, |b, f| {
                b.on_aux_click(move |e, window, cx| {
                    if e.is_secondary() {
                        f(e, window, cx);
                    }
                })
            })
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}

fn hover_slot(
    aside: Option<SharedString>,
    hover_end: Option<(bool, AnyElement)>,
    lit: bool,
) -> (Option<ObservedElement<Stateful<Div>>>, Option<AnyElement>) {
    let reveal = |el: AnyElement| {
        row()
            .flex_none()
            .gap(space::XS)
            .opacity(if lit { 1. } else { 0. })
            .group_hover("found", |s| s.opacity(1.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(el)
    };
    match hover_end {
        // Both stand in one cell, so the row keeps room for the wider of them.
        Some((true, el)) => {
            let resting = aside.map(|a| {
                row()
                    .justify_end()
                    .col_start(1)
                    .row_start(1)
                    .opacity(if lit { 0. } else { 1. })
                    .group_hover("found", |s| s.opacity(0.))
                    .child(part("aside", a).flex_shrink_1().min_w_0())
            });
            let slot = div()
                .grid()
                .grid_cols(1)
                .flex_none()
                .max_w_1_2()
                .children(resting)
                .child(reveal(el).justify_end().col_start(1).row_start(1));
            (None, Some(slot.into_any_element()))
        }
        Some((false, el)) => (
            aside.map(|a| part("aside", a).max_w_1_2()),
            Some(reveal(el).into_any_element()),
        ),
        None => (aside.map(|a| part("aside", a).max_w_1_2()), None),
    }
}

fn part(id: &'static str, words: SharedString) -> ObservedElement<Stateful<Div>> {
    let part = div().id(id).test_support().flex_none();
    part.child(tiny(words).faint().whole())
}

/// A line of a file with what was looked for in it: `runs` of its text, each marked whether it is one.
pub fn found_line(
    id: impl Into<ElementId>,
    number: u64,
    runs: impl IntoIterator<Item = (SharedString, bool)>,
    lit: bool,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let c = colors(cx);
    let runs: Vec<_> = runs.into_iter().collect();
    let line: String = runs.iter().map(|(text, _)| text.as_ref()).collect();
    let last = runs.len().saturating_sub(1);
    let runs = runs.into_iter().enumerate().map(|(n, (text, hit))| {
        let run = div().id(n).map(|d| match n == last {
            true => d.flex_1().min_w_0().truncate(),
            false => d.flex_none(),
        });
        match hit {
            false => run.child(text).into_any_element(),
            true => run
                .test_support()
                .role(Role::Mark)
                .aria_label(text.clone())
                .text_color(c.t1)
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
                .into_any_element(),
        }
    });
    row()
        .id(id)
        .test_support()
        .role(Role::ListBoxOption)
        .aria_label(line)
        .aria_selected(lit)
        .w_full()
        .h(height::menu_row())
        .px(space::SM)
        .gap(space::ROW)
        .rounded(radius::MENU_ROW)
        .cursor_pointer()
        .whitespace_nowrap()
        .overflow_hidden()
        .font_family(theme(cx).mono.clone())
        .text_size(text::code())
        .text_color(c.t2)
        .when(lit, |d| d.bg(c.sel))
        .child(
            div()
                .flex_none()
                .w(width::count())
                .text_right()
                .text_color(c.t3)
                .child(number.to_string()),
        )
        .child(row().flex_1().gap_0().overflow_hidden().children(runs))
}

/// A thin horizontal line between rows, as high as they are.
pub fn found_separator(id: impl Into<ElementId>, cx: &App) -> impl IntoElement {
    row()
        .id(id)
        .w_full()
        .h(height::menu_row())
        .px(space::SM)
        .child(divider(cx))
}

/// A compact action button inside a chooser row.
pub fn row_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let label = label.into();
    let c = colors(cx);
    unfocused(Base::new(id))
        .accessibility_label(label.clone())
        .focusable(false)
        .flex_none()
        .h(height::tag())
        .px(space::SM)
        .rounded(radius::LETTER)
        .cursor_pointer()
        .text_color(c.t2)
        .hover(move |s| s.bg(c.hov).text_color(c.t1))
        .active(move |s| s.bg(c.sel))
        .child(tiny(label).strong())
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// A compact overflow button inside a chooser row.
pub fn row_more(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on_click: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    row_icon(id, Icon::More, name, on_click, cx)
}

pub fn row_icon(
    id: impl Into<ElementId>,
    icon: Icon,
    name: impl Into<SharedString>,
    on_click: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let c = colors(cx);
    let name = name.into();
    unfocused(Base::new(id))
        .accessibility_label(name.clone())
        .tooltip(tip(name))
        .focusable(false)
        .flex_none()
        .size(height::tag())
        .rounded(radius::LETTER)
        .cursor_pointer()
        .text_color(c.t2)
        .hover(move |s| s.bg(c.hov).text_color(c.t1))
        .active(move |s| s.bg(c.sel))
        .child(icon.size(ICON_SMALL))
        .on_click(move |e, window, cx| on_click(e.position(), window, cx))
}

/// A small trailing icon inside a chooser row, exposed by `id` and `name`.
pub fn row_mark(
    id: impl Into<ElementId>,
    icon: Icon,
    name: impl Into<SharedString>,
    cx: &App,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Image)
        .aria_label(name.into())
        .flex_none()
        .text_color(colors(cx).t2)
        .child(icon.size(ICON_SMALL))
}

/// The name over the rows after it, as high as they are.
pub fn found_group(id: impl Into<ElementId>, name: impl Into<SharedString>) -> impl IntoElement {
    let name = name.into();
    row()
        .id(id)
        .test_support()
        .role(Role::Heading)
        .aria_label(name.clone())
        .w_full()
        .h(height::menu_row())
        .items_end()
        .pb(space::XS)
        .px(space::SM)
        .child(tiny(name).faint())
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::controls::button;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn a_long_aside_leaves_the_name_half_of_the_row(cx: &mut TestAppContext) {
        let aside = "feature/customer-notification-preferences-and-delivery";
        let mut cx = stage(cx, move |_, _| {
            let row = |id| found(id, "customer-notifications", &[]).aside(aside);
            let acted = row("acted").hover_end(true, button("go", "Go"));
            let rows = [row("plain"), acted];
            div().w(px(260.)).children(rows)
        });
        cx.update(|w, _| {
            for id in ["plain", "acted"] {
                let (row, aside) = (w.find(id).bounds(), w.within(id).find("aside").bounds());
                assert!(aside.size.width <= row.size.width / 2., "{id}: {aside:?}");
                assert!(aside.right() <= row.right(), "{id}: {aside:?}");
            }
        });
    }
}
