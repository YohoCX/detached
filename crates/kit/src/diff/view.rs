// Moved from gpui-component 0.9.0, `diff/mod.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The rows of a diff as they are drawn.

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, Axis, Context, Div, ElementId, Entity, Focusable, HighlightStyle,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window,
    accesskit::Role,
    base::{
        ScrollBounce, ScrollableMask, Scrollbar, TestSupportExt, TextSelectionHandle,
        input::HighlightStyleResolver,
    },
    canvas, div, list,
    prelude::FluentBuilder,
};

use super::{
    File, Line, Mode, Side, State,
    file::Pair,
    find::Place,
    keys,
    marks::Marks,
    rows::Row,
    selection::{LineText, Selectable, selected_bytes},
};
use crate::find::{Find, findable, mark};
use crate::fmt;
use crate::highlight::{self, Styles};
use crate::theme::{Colors, colors, theme};
use crate::tokens::{height, space, text};

type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type Marker = Rc<dyn Fn(Line, &mut Window, &mut App) -> Option<AnyElement>>;
/// The places of the words looked for, and which is the present one.
type Found = (Rc<Vec<Place>>, usize);
type Hover = Rc<dyn Fn(Option<Line>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Diff {
    name: SharedString,
    state: Entity<State>,
    notes: Vec<(Line, Draw)>,
    marker: Option<Marker>,
    on_hover: Option<Hover>,
}

/// The diff of `state`, as large as its place. `name` is what a screen reader calls it.
pub fn diff(name: impl Into<SharedString>, state: &Entity<State>) -> Diff {
    Diff {
        name: name.into(),
        state: state.clone(),
        notes: Vec::new(),
        marker: None,
        on_hover: None,
    }
}

impl Diff {
    /// Draws something under a line, as wide as what is in view of its side.
    pub fn note<E: IntoElement>(
        mut self,
        line: Line,
        draw: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        let draw = move |window: &mut Window, cx: &mut App| draw(window, cx).into_any_element();
        self.notes.push((line, Rc::new(draw)));
        self
    }

    /// Leaves a square between a line's number and its text for what `draw` gives, if anything.
    pub fn marker(
        mut self,
        draw: impl Fn(Line, &mut Window, &mut App) -> Option<AnyElement> + 'static,
    ) -> Self {
        self.marker = Some(Rc::new(draw));
        self
    }

    /// Tells which line the pointer came to, and None when it left the diff.
    pub fn on_hover(
        mut self,
        tell: impl Fn(Option<Line>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_hover = Some(Rc::new(tell));
        self
    }
}

impl RenderOnce for Diff {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.clone();
        let find = window.use_keyed_state(("finder", state.entity_id()), cx, |window, cx| {
            Find::new(&state, window, cx)
        });
        let found = find
            .read(cx)
            .fresh(cx)
            .map(|(places, at)| (places.clone(), at));
        let body = state.update(cx, |state, cx| self.body(state, found, window, cx));
        findable(&find, body, None, None, window, cx)
    }
}

impl Diff {
    fn body(
        self,
        state: &mut State,
        found: Option<Found>,
        window: &mut Window,
        cx: &mut Context<State>,
    ) -> impl IntoElement + use<> {
        let lines = self.notes.iter().map(|(line, _)| *line).collect();
        state.prepare(theme(cx).mono.clone(), lines, window);
        let leave = self.on_hover.clone();
        let (name, c) = (self.name.clone(), colors(cx));
        let frame = Frame::new(self, state, found, cx);
        let (rows, wraps) = (state.rows.clone(), frame.wraps());
        let (scroll, along) = (state.list.clone(), state.along.clone());
        let numbers = if frame.is_single() { 1 } else { 2 };
        let width = state.widest + frame.before_text(numbers) + space::SM;
        let list = list(scroll.clone(), move |ix, window, cx| {
            frame.row(ix, rows[ix], window, cx)
        });
        let rows = div()
            .id("along")
            .size_full()
            // Hidden and not scrolled: the mask below takes the wheel for this direction alone.
            .when(!wraps, |this| this.overflow_x_hidden())
            .track_scroll(&along)
            .child(ScrollBounce::new(
                "bounce",
                &scroll,
                list.h_full().min_w_full().map(|this| match wraps {
                    true => this.w_full(),
                    false => this.w(width),
                }),
            ));
        let selectable = Selectable {
            child: rows.into_any_element(),
            list: scroll.clone(),
            along: along.clone(),
            text: state.text.clone(),
            runs: state.runs.clone(),
        };
        let entity = cx.entity();
        let settle = canvas(
            // A notify while the window draws is lost.
            move |_, _, cx| cx.defer(move |cx| entity.update(cx, |state, cx| state.settle(cx))),
            |_, (), _, _| {},
        );
        let end =
            |state: &mut State, _: &_, _: &mut Window, _: &mut Context<State>| state.end_lines();
        let bar = Scrollbar::vertical(&scroll).viewport_from_layout();
        let body = div()
            .id(("diff", cx.entity_id()))
            .test_support()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&state.focus_handle(cx))
            .key_context(keys::CONTEXT)
            .role(Role::Document)
            .aria_label(name)
            .text_color(c.plain())
            .font_family(theme(cx).mono.clone())
            .text_size(text::code())
            .line_height(height::line())
            .on_mouse_up(MouseButton::Left, cx.listener(end))
            .on_mouse_up_out(MouseButton::Left, cx.listener(end))
            .when_some(leave, |this, tell| {
                this.on_hover(move |on, window, cx| {
                    if !on {
                        tell(None, window, cx);
                    }
                })
            })
            .child(selectable)
            .when(!wraps, |this| {
                this.child(ScrollableMask::new(Axis::Horizontal, &along).id("wheel"))
                    .child(Scrollbar::horizontal(&along))
            })
            .child(div().absolute().inset_0().child(bar))
            .child(settle.absolute().size_full());
        keys::answer(body, cx)
    }
}

/// What the rows of one frame are drawn from.
struct Frame {
    file: File,
    marks: Option<Arc<Marks>>,
    mode: Mode,
    diff: Diff,
    colors: Colors,
    found: Option<Found>,
    text: TextSelectionHandle,
    runs: Rc<std::cell::RefCell<super::selection::Runs>>,
    selected: Option<(Side, Range<usize>)>,
    /// The side of the selected text.
    text_side: Option<Side>,
    along: ScrollHandle,
    number: Pixels,
}

/// One line of a row, with the numbers that stand before it.
struct Cell {
    row: usize,
    side: Side,
    ix: usize,
    /// The line it is compared with.
    other: Option<usize>,
    changed: bool,
    numbers: Vec<(Side, Option<usize>)>,
}

impl Frame {
    fn new(diff: Diff, state: &State, found: Option<Found>, cx: &App) -> Self {
        let digits = state.file.digits() as f32;
        Self {
            file: state.file.clone(),
            marks: state.marks.clone(),
            mode: state.mode,
            text: state.text.clone(),
            runs: state.runs.clone(),
            selected: state.selected_rows(),
            text_side: selected_bytes(&state.text, cx).map(|(side, _)| side),
            along: state.along.clone(),
            number: text::code() * 0.7 * digits + space::SM * 2.,
            colors: colors(cx),
            found,
            diff,
        }
    }

    fn wraps(&self) -> bool {
        self.mode == Mode::Split
    }

    /// Old and new text are the same, so one column shows both.
    fn is_single(&self) -> bool {
        !self.file.0.has_changes
    }

    /// Where the text starts after so many line numbers.
    fn before_text(&self, numbers: usize) -> Pixels {
        let marker = if self.diff.marker.is_some() { 1. } else { 0. };
        self.number * numbers as f32 + height::line() * marker + text::code() + space::SM
    }

    fn row(&self, row: usize, content: Row, window: &mut Window, cx: &mut App) -> AnyElement {
        let base = div().id(("row", row)).w_full().flex();
        let (pair, apart) = match content {
            Row::Hidden(count) => {
                let lines = fmt::count(count, "line", "lines");
                return base
                    .px(space::SM)
                    .bg(self.colors.sel.opacity(0.45))
                    .text_color(self.colors.t2)
                    .child(format!("{lines} not in the patch"))
                    .into_any_element();
            }
            Row::Code(pair, apart) => (pair, apart),
        };
        if self.mode == Mode::Split && !self.is_single() {
            return base
                .child(self.half(row, pair, Side::Old, window, cx))
                .child(self.half(row, pair, Side::New, window, cx))
                .into_any_element();
        }
        base.children(
            self.whole(row, pair, apart)
                .map(|cell| self.cell(cell, window, cx)),
        )
        .into_any_element()
    }

    fn half(&self, row: usize, pair: Pair, side: Side, window: &mut Window, cx: &mut App) -> Div {
        let edge = |this: Div| this.border_r_1().border_color(self.colors.line);
        let Some(ix) = pair.on(side) else {
            let absent = div().w_1_2().flex_none().bg(self.colors.hov);
            return absent.when(side == Side::Old, edge);
        };
        let cell = Cell {
            row,
            side,
            ix,
            other: pair.on(side.other()),
            changed: pair.changed,
            numbers: vec![(side, Some(ix))],
        };
        let cell = self.cell(cell, window, cx).w_1_2().flex_none();
        cell.when(side == Side::Old, edge)
    }

    fn whole(&self, row: usize, pair: Pair, apart: Option<usize>) -> Option<Cell> {
        // A line both sides have goes by the side whose text is selected.
        let first = self.text_side.filter(|_| !self.is_single());
        let first = first.unwrap_or(Side::New);
        let on = |side: Side| pair.on(side).map(|ix| (side, ix));
        let (side, ix) = on(first).or(on(first.other()))?;
        let numbers = match self.is_single() {
            true => vec![(Side::New, pair.new)],
            false => vec![(Side::Old, pair.old), (Side::New, pair.new)],
        };
        Some(Cell {
            row,
            side,
            ix,
            other: pair.on(side.other()).or(apart),
            changed: pair.changed,
            numbers,
        })
    }

    /// A line, what there is to say about its end, and the notes under it.
    fn cell(&self, cell: Cell, window: &mut Window, cx: &mut App) -> Div {
        let other = cell.other.filter(|_| cell.changed);
        let ending = self.file.ending(cell.side, cell.ix, other);
        let ending = ending.map(|text| {
            let left = self.before_text(cell.numbers.len());
            div()
                .id(id("ending", self.file.at(cell.side, cell.ix)))
                .test_support()
                .aria_label(text)
                .pl(left)
                .text_color(self.colors.t2)
                .child(text)
        });
        let lines: Vec<_> = self.lines(&cell).collect();
        let notes = self
            .diff
            .notes
            .iter()
            .filter(|(line, _)| lines.contains(line));
        let notes = notes.map(|(_, draw)| {
            // As wide as the view and in it, however far the lines are scrolled.
            let note = div()
                .border_y_1()
                .border_color(self.colors.line)
                .map(|this| match self.wraps() {
                    true => this.w_full(),
                    false => this
                        .w(self.along.bounds().size.width)
                        .ml(-self.along.offset().x),
                });
            note.whitespace_normal()
                .font_family(theme(cx).font.clone())
                .child(draw(window, cx))
        });
        let notes: Vec<_> = notes.collect();
        div()
            .w_full()
            .min_w_0()
            .child(self.line(cell, window, cx))
            .children(ending)
            .children(notes)
    }

    fn lines<'a>(&'a self, cell: &'a Cell) -> impl Iterator<Item = Line> + 'a {
        let numbers = cell.numbers.iter();
        numbers.filter_map(|(side, ix)| Some(self.file.at(*side, (*ix)?)))
    }

    fn line(&self, cell: Cell, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let Diff {
            marker, on_hover, ..
        } = &self.diff;
        let c = self.colors;
        let (background, sign, kind) = match (cell.changed, cell.side) {
            (false, _) => (None, div(), "Line"),
            (true, Side::Old) => (
                Some(c.removed()),
                div().text_color(c.bad).child("−"),
                "Removed line",
            ),
            (true, Side::New) => (
                Some(c.added()),
                div().text_color(c.good).child("+"),
                "Added line",
            ),
        };
        let selected = self.selected.as_ref().is_some_and(|(side, rows)| {
            rows.contains(&cell.row) && (self.mode == Mode::Unified || *side == cell.side)
        });
        let at = self.file.at(cell.side, cell.ix);
        let marker = marker.as_ref().map(|draw| {
            let drawn = self.lines(&cell).find_map(|line| draw(line, window, cx));
            div()
                .flex_none()
                .size(height::line())
                .flex()
                .items_center()
                .justify_center()
                // A press on a marker selects no text.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(drawn)
        });
        let source = self.file.line(cell.side, cell.ix);
        let text = LineText {
            file: self.file.clone(),
            side: cell.side,
            ix: cell.ix,
            styles: self.styles(&cell),
            selected: c.selection(),
            text: self.text.clone(),
            runs: self.runs.clone(),
        };
        let text = div()
            .id(id("text", at))
            .test_support()
            .role(Role::Label)
            .aria_label(source.drawn().0.clone())
            .aria_description(format!("{kind} {}", at.number))
            .map(|this| match self.wraps() {
                true => this.flex_1().min_w_0().whitespace_normal(),
                false => this.flex_none().whitespace_nowrap(),
            })
            .child(text);
        div()
            .id(id("line", at))
            .test_support()
            .w_full()
            .min_h(height::line())
            .flex()
            .items_start()
            .pr(space::SM)
            .when_some(background, |this, color| this.bg(color))
            .when(selected, |this| this.bg(c.selection()))
            .when_some(on_hover.clone(), |this, tell| {
                this.on_hover(move |on, window, cx| {
                    if *on {
                        tell(Some(at), window, cx);
                    }
                })
            })
            .children(
                cell.numbers
                    .iter()
                    .map(|(side, ix)| self.number(*side, *ix)),
            )
            .children(marker)
            .child(sign.flex_none().w(text::code() + space::SM))
            .child(text)
    }

    fn number(&self, side: Side, ix: Option<usize>) -> AnyElement {
        let place = div().flex_none().w(self.number).h(height::line());
        let Some(ix) = ix else {
            return place.into_any_element();
        };
        let line = self.file.at(side, ix);
        let (from, to) = (self.diff.state.clone(), self.diff.state.clone());
        let c = self.colors;
        let name = match side {
            Side::Old => "old",
            Side::New => "new",
        };
        place
            .id((name, line.number))
            .test_support()
            .px(space::SM)
            .text_right()
            .text_color(c.t3)
            .hover(move |this| this.text_color(c.t1))
            .role(Role::Button)
            .aria_label(format!("Select {name} line {}", line.number))
            .child(line.number.to_string())
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                from.update(cx, |state, cx| {
                    state.start_lines(line, event.modifiers.shift, window, cx);
                });
            })
            .on_mouse_move(move |event, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    to.update(cx, |state, cx| state.drag_lines(line, cx));
                }
            })
            .into_any_element()
    }

    /// The colors of the code, and the changed words over them.
    fn styles(&self, cell: &Cell) -> Styles {
        let (Some(marks), side) = (&self.marks, cell.side as usize) else {
            return self.marks(cell).collect();
        };
        let code = highlight::Colors {
            // The faint one is lost over the tint of a changed line.
            comment: self.colors.t2,
            ..highlight::Colors::of(self.colors)
        };
        let words = [self.colors.bad, self.colors.good][side].opacity(0.3);
        let words = HighlightStyle {
            background_color: Some(words),
            ..Default::default()
        };
        let parts = marks.parts[side][cell.ix].iter();
        let mut styles: Styles = parts
            .filter_map(|(run, name)| Some((run.clone(), code.style(name)?)))
            .collect();
        styles.extend(
            marks.words[side][cell.ix]
                .iter()
                .map(|run| (run.clone(), words)),
        );
        styles.extend(self.marks(cell));
        styles
    }

    /// The places found in a line; those of an unchanged one are on both sides.
    fn marks(&self, cell: &Cell) -> impl Iterator<Item = (Range<usize>, HighlightStyle)> {
        let (places, at) = self
            .found
            .as_ref()
            .map_or((&[][..], 0), |f| (&f.0[..], f.1));
        let first = places.partition_point(|place| place.row < cell.row);
        let here = places.iter().enumerate().skip(first);
        here.take_while(|(_, place)| place.row == cell.row)
            .filter(|(_, place)| !cell.changed || place.side == cell.side)
            .map(move |(ix, place)| {
                let mark = HighlightStyle {
                    background_color: Some(mark(self.colors.wait, ix == at)),
                    ..Default::default()
                };
                (place.start..place.end, mark)
            })
    }
}

pub(super) fn id(name: &'static str, line: Line) -> ElementId {
    let side = match line.side {
        Side::Old => "old",
        Side::New => "new",
    };
    (ElementId::from((name, line.number)), side).into()
}
