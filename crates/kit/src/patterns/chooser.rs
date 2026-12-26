//! A palette that lists one thing: its rows, what is inside them, and the keys of every such list.

use std::rc::Rc;

use gpui_kit::base::input::{Backspace, Enter, MoveDown, MoveLeft, MoveRight, MoveUp};
use gpui_kit::base::{Button as Base, ElementExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyBinding, KeyBindingContextPredicate, MouseButton, ParentElement, Pixels, Point, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder,
};

use super::{found, found_group, found_separator, palette};
use crate::Tone;
use crate::basis::{Icon, row};
use crate::controls::{FieldEvent, FieldState, Spot, button, dot, field, tip};
use crate::theme::colors;
use crate::tokens::{CHEVRON, height};

gpui_kit::actions!(chooser, [Down, Up, NextGroup, PrevGroup, RowMenu]);

#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = chooser, no_json)]
struct Pick(usize);

const CONTEXTS: [&str; 2] = ["Chooser", "Chooser > Input"];

pub(crate) fn init(cx: &mut App) {
    for name in CONTEXTS {
        let context = Some(name);
        cx.bind_keys([
            KeyBinding::new("ctrl-n", Down, context),
            KeyBinding::new("ctrl-p", Up, context),
            KeyBinding::new("tab", NextGroup, context),
            KeyBinding::new("shift-tab", PrevGroup, context),
            KeyBinding::new("shift-f10", RowMenu, context),
            KeyBinding::new("menu", RowMenu, context),
            KeyBinding::new("alt-enter", RowMenu, context),
        ]);
        let within = KeyBindingContextPredicate::parse(name).ok().map(Rc::new);
        let digit = |n: usize| {
            let (key, pick) = (format!("secondary-{}", n + 1), Box::new(Pick(n)));
            KeyBinding::load(&key, pick, within.clone(), false, None, cx).ok()
        };
        let digits: Vec<_> = (0..9).filter_map(digit).collect();
        cx.bind_keys(digits);
    }
}

/// The next of `count` rows from `at` that `can` be picked, around the end.
pub fn walk(count: usize, at: usize, back: bool, can: impl Fn(usize) -> bool) -> usize {
    let step = if back { count.saturating_sub(1) } else { 1 };
    (1..=count)
        .map(|n| (at + n * step) % count)
        .find(|n| can(*n))
        .unwrap_or(at)
}

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Inside = Rc<dyn Fn(&mut App) -> Level>;
type Drawn = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
type OnMenu = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Row,
    Group,
    Separator,
}

#[derive(Clone)]
enum Lead {
    Icon(Icon),
    Dot(Tone, SharedString),
    Custom(Drawn),
}

/// A row, a separator, or the name over the rows after it.
#[derive(Clone)]
pub struct Line {
    label: SharedString,
    typed: Vec<usize>,
    kind: Kind,
    lead: Option<Lead>,
    place: Option<SharedString>,
    aside: Option<SharedString>,
    desc: Option<SharedString>,
    keys: SharedString,
    end: Option<Drawn>,
    hover_end: Option<(bool, Drawn)>,
    tip: Option<SharedString>,
    off: Option<SharedString>,
    here: bool,
    indent: bool,
    strong: bool,
    dim: bool,
    quiet_inside: bool,
    section_start: bool,
    stays: bool,
    act: Option<Act>,
    inside: Option<Inside>,
    on_right: Option<Act>,
    on_left: Option<Act>,
    menu: Option<OnMenu>,
}

pub fn line(label: impl Into<SharedString>) -> Line {
    Line {
        label: label.into(),
        typed: Vec::new(),
        kind: Kind::Row,
        lead: None,
        place: None,
        aside: None,
        desc: None,
        keys: "".into(),
        end: None,
        hover_end: None,
        tip: None,
        off: None,
        here: false,
        indent: false,
        strong: false,
        dim: false,
        quiet_inside: false,
        section_start: false,
        stays: false,
        act: None,
        inside: None,
        on_right: None,
        on_left: None,
        menu: None,
    }
}

pub fn group(name: impl Into<SharedString>) -> Line {
    Line {
        kind: Kind::Group,
        ..line(name)
    }
}

pub fn separator() -> Line {
    Line {
        kind: Kind::Separator,
        ..line("")
    }
}

impl Line {
    pub fn typed(mut self, letters: Vec<usize>) -> Self {
        self.typed = letters;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.lead = Some(Lead::Icon(icon));
        self
    }

    pub fn dot(mut self, tone: Tone, says: impl Into<SharedString>) -> Self {
        self.lead = Some(Lead::Dot(tone, says.into()));
        self
    }

    pub fn lead(
        mut self,
        lead: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.lead = Some(Lead::Custom(Rc::new(lead)));
        self
    }

    pub fn place(mut self, place: Option<impl Into<SharedString>>) -> Self {
        self.place = place.map(Into::into);
        self
    }

    pub fn aside(mut self, aside: Option<impl Into<SharedString>>) -> Self {
        self.aside = aside.map(Into::into);
        self
    }

    pub fn desc(mut self, desc: Option<impl Into<SharedString>>) -> Self {
        self.desc = desc.map(Into::into);
        self
    }

    /// The chord that does the same, in signs.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = keys.into();
        self
    }

    /// After its words; it gets the row's place among the rows, for an id.
    pub fn end(
        mut self,
        end: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.end = Some(Rc::new(end));
        self
    }

    /// Actions shown on hover and on the lit row; when `replace_aside`, hides resting `aside`.
    pub fn hover_end(
        mut self,
        replace_aside: bool,
        end: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.hover_end = Some((replace_aside, Rc::new(end)));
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

    pub fn dim(mut self) -> Self {
        self.dim = true;
        self
    }

    pub fn quiet_inside(mut self) -> Self {
        self.quiet_inside = true;
        self
    }

    pub fn section_start(mut self) -> Self {
        self.section_start = true;
        self
    }

    pub fn tip(mut self, tip: Option<impl Into<SharedString>>) -> Self {
        self.tip = tip.map(Into::into);
        self
    }

    pub fn off(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.off = why.map(Into::into);
        self
    }

    /// The one that is used now: the list opens at it.
    pub fn here(mut self, here: bool) -> Self {
        self.here = here;
        self
    }

    /// Enter and a click.
    pub fn on_pick(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.act = Some(Rc::new(f));
        self
    }

    /// Its act leaves the list open, at its first level.
    pub fn stays(mut self) -> Self {
        self.stays = true;
        self
    }

    /// Right goes into it.
    pub fn inside(mut self, level: impl Fn(&mut App) -> Level + 'static) -> Self {
        self.inside = Some(Rc::new(level));
        self
    }

    /// Right at the end of the field when there is no inner level.
    pub fn on_right(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_right = Some(Rc::new(f));
        self
    }

    /// Left at the start of the field on the first level.
    pub fn on_left(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_left = Some(Rc::new(f));
        self
    }

    /// A right click, Alt+Enter, or Shift+F10 when it is lit.
    pub fn on_menu(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.menu = Some(Rc::new(f));
        self
    }

    fn can(&self) -> bool {
        self.kind == Kind::Row && self.off.is_none()
    }
}

type Lines = Rc<dyn Fn(&str, &App) -> Vec<Line>>;

/// A list, and one opened from its rows.
#[derive(Clone)]
pub struct Level {
    name: SharedString,
    find: SharedString,
    none: SharedString,
    lines: Lines,
}

/// `find` stands in the empty field, `lines` are those for what is typed.
pub fn level(
    name: impl Into<SharedString>,
    find: impl Into<SharedString>,
    lines: impl Fn(&str, &App) -> Vec<Line> + 'static,
) -> Level {
    Level {
        name: name.into(),
        find: find.into(),
        none: "Nothing found".into(),
        lines: Rc::new(lines),
    }
}

impl Level {
    /// What to say when there are no rows.
    pub fn none(mut self, words: impl Into<SharedString>) -> Self {
        self.none = words.into();
        self
    }
}

/// Where the outer level was left.
struct Left {
    level: Level,
    typed: SharedString,
    lit: usize,
}

type End = Box<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;
type Typed = Rc<dyn Fn(&str, &mut App)>;

pub struct Chooser {
    id: SharedString,
    field: Entity<FieldState>,
    level: Level,
    left: Vec<Left>,
    /// The lit row; none before a key or the pointer chose one.
    lit: Option<usize>,
    scroll: UniformListScrollHandle,
    spot: Spot,
    pointer: Option<Point<Pixels>>,
    width: Option<Pixels>,
    end: Option<End>,
    typed: Option<Typed>,
    close: Act,
    _typed: Subscription,
}

impl Chooser {
    /// `close` takes it away: for Esc, a click beside it, and before what was picked is done.
    pub fn new(
        id: impl Into<SharedString>,
        level: Level,
        typed: &str,
        close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder(level.find.clone())
                .default_value(typed.to_owned())
        });
        let _typed = cx.subscribe(&field, |this, field, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                if let Some(typed) = this.typed.clone() {
                    let words = field.read(cx).value();
                    typed(&words, cx);
                }
                this.light(None, cx);
            }
        });
        Self {
            id: id.into(),
            field,
            level,
            left: Vec::new(),
            lit: None,
            scroll: UniformListScrollHandle::new(),
            spot: Spot::default(),
            pointer: Some(window.mouse_position()),
            width: None,
            end: None,
            typed: None,
            close: Rc::new(close),
            _typed,
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Beside the field on the first level.
    pub fn end(
        mut self,
        end: impl Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static,
    ) -> Self {
        self.end = Some(Box::new(end));
        self
    }

    /// Runs with the words of the field as they change, for lines that have to be looked up.
    pub fn on_typed(mut self, f: impl Fn(&str, &mut App) + 'static) -> Self {
        self.typed = Some(Rc::new(f));
        self
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        (self.level.lines)(&self.field.read(cx).value(), cx)
    }

    fn at(&self, lines: &[Line]) -> usize {
        let here = || lines.iter().position(|l| l.here && l.can());
        let first = || lines.iter().position(Line::can).unwrap_or(0);
        self.lit
            .filter(|n| lines.get(*n).is_some_and(|l| l.kind == Kind::Row))
            .or_else(here)
            .unwrap_or_else(first)
    }

    fn light(&mut self, lit: Option<usize>, cx: &mut Context<Self>) {
        self.lit = lit;
        self.scroll
            .scroll_to_item(lit.unwrap_or(0), ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let to = walk(lines.len(), self.at(&lines), back, |n| lines[n].can());
        self.light(Some(to), cx);
    }

    /// To the first row of the next group, or of this one or the one before.
    fn step_group(&mut self, back: bool, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let starts: Vec<_> = (0..lines.len())
            .filter(|n| {
                lines[*n].can()
                    && (*n == 0 || lines[*n].section_start || lines[n - 1].kind != Kind::Row)
            })
            .collect();
        if starts.is_empty() {
            return;
        }
        let at = self.at(&lines);
        let to = match back {
            true => starts.iter().rev().find(|s| **s < at).or(starts.last()),
            false => starts.iter().find(|s| **s > at).or(starts.first()),
        };
        self.light(to.copied(), cx);
    }

    fn pick(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.lines(cx).into_iter().nth(n).filter(Line::can);
        let Some(line) = line else { return };
        match (line.act, line.inside) {
            (Some(act), _) => {
                match line.stays {
                    true => while self.back(window, cx) {},
                    false => (self.close.clone())(window, cx),
                }
                // What it opens may be this chooser again.
                window.defer(cx, move |window, cx| act(window, cx));
            }
            (None, Some(inside)) => self.enter(inside(cx), window, cx),
            (None, None) => {}
        }
    }

    fn go(
        &mut self,
        level: Level,
        typed: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field.update(cx, |f, cx| {
            f.set_placeholder(level.find.clone(), window, cx);
            f.set_value(typed, window, cx);
        });
        self.level = level;
        self.scroll = UniformListScrollHandle::new();
    }

    fn enter(&mut self, level: Level, window: &mut Window, cx: &mut Context<Self>) {
        let lit = self.at(&self.lines(cx));
        let typed = self.field.read(cx).value();
        let was = std::mem::replace(&mut self.level, level.clone());
        self.left.push(Left {
            level: was,
            typed,
            lit,
        });
        self.go(level, "".into(), window, cx);
        self.light(None, cx);
    }

    fn enter_lit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let lines = self.lines(cx);
        let Some(line) = lines.get(self.at(&lines)) else {
            return false;
        };
        if let Some(inside) = line.inside.clone() {
            self.enter(inside(cx), window, cx);
            return true;
        }
        if let Some(right) = line.on_right.clone() {
            right(window, cx);
            return true;
        }
        false
    }

    fn leave_lit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.back(window, cx) {
            return true;
        }
        let lines = self.lines(cx);
        if let Some(left) = lines.get(self.at(&lines)).and_then(|l| l.on_left.clone()) {
            left(window, cx);
            return true;
        }
        false
    }

    /// To the level it came from; false on the first one.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(left) = self.left.pop() else {
            return false;
        };
        self.go(left.level, left.typed, window, cx);
        self.light(Some(left.lit), cx);
        true
    }

    fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        if let Some(menu) = lines.get(self.at(&lines)).and_then(|l| l.menu.clone()) {
            let bounds = self.spot.get();
            let at = if bounds.size.height > Pixels::ZERO {
                bounds.bottom_right()
            } else {
                window.mouse_position()
            };
            menu(at, window, cx);
        }
    }

    /// `rank` is its place among rows of the same kind.
    fn row(
        &self,
        n: usize,
        line: &Line,
        (rank, lit): (usize, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = |part: &str| (SharedString::from(format!("{}.{part}", self.id)), rank);
        match line.kind {
            Kind::Group => return found_group(id("group"), line.label.clone()).into_any_element(),
            Kind::Separator => return found_separator(id("sep"), cx).into_any_element(),
            Kind::Row => {}
        }
        let menu = line.menu.clone();
        let end = line.end.as_ref().map(|end| end(rank, window, cx));
        let hover_end = line
            .hover_end
            .as_ref()
            .map(|(rep, end)| (*rep, end(rank, window, cx)));
        let arrow = !line.quiet_inside;
        found(id("row"), line.label.clone(), &line.typed)
            .lit(lit)
            .off(line.off.clone())
            .aside(line.aside.clone().unwrap_or_default())
            .when_some(line.desc.clone(), |r, d| r.desc(d))
            .keys(line.keys.clone())
            .when(line.indent, |r| r.indent())
            .when(line.strong, |r| r.strong())
            .when(line.dim, |r| r.dim())
            .when_some(line.place.clone(), |r, p| r.place(p, &[]))
            .when_some(line.tip.clone(), |r, t| r.tip(t))
            .when_some(line.lead.clone(), |r, lead| match lead {
                Lead::Icon(icon) => r.lead(icon),
                Lead::Dot(tone, says) => r.lead(dot(tone, says)),
                Lead::Custom(draw) => r.lead(draw(rank, window, cx)),
            })
            .when_some(end, |r, end| r.end(end))
            .when_some(hover_end, |r, (rep, end)| r.hover_end(rep, end))
            .when(arrow && line.inside.is_some() && line.act.is_some(), |r| {
                let c = colors(cx);
                let name = format!("More for {}", line.label);
                let into = Base::new(id("more"))
                    .accessibility_label(name.clone())
                    .focusable(false)
                    .flex_none()
                    .size(height::tag())
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(c.t2)
                    .hover(|s| s.bg(c.hov).text_color(c.t1))
                    .tooltip(tip(name))
                    .child(Icon::Chevron.size(CHEVRON))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.lit = Some(n);
                        this.enter_lit(window, cx);
                    }));
                r.end(
                    div()
                        .flex_none()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(into),
                )
            })
            .when(arrow && line.inside.is_some() && line.act.is_none(), |r| {
                // In one column with the arrows that are buttons.
                let arrow = row().justify_center().w(height::tag());
                r.end(
                    arrow
                        .text_color(colors(cx).t2)
                        .child(Icon::Chevron.size(CHEVRON)),
                )
            })
            .when_some(menu, |r, menu| {
                r.on_menu(move |e, window, cx| menu(e.position(), window, cx))
            })
            .on_point(cx.listener(move |this, at: &Point<Pixels>, _, cx| {
                // Rows that scroll under a resting pointer are not chosen.
                if this.pointer.replace(*at) != Some(*at) && this.lit != Some(n) {
                    this.lit = Some(n);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(n, window, cx)))
            .into_any_element()
    }

    fn in_field(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = Rc::new(self.lines(cx));
        let at = self.at(&lines);
        let typed = field("chooser.find", &self.field, self.level.find.clone());
        let close = self.close.clone();
        let end = match self.left.is_empty() {
            true => self.end.as_ref().and_then(|end| end(window, cx)),
            false => {
                let back = button("chooser.back", self.level.name.clone()).quiet();
                let back = back.on_click(cx.listener(|this, _, window, cx| {
                    this.back(window, cx);
                }));
                Some(back.into_any_element())
            }
        };
        let face = palette(
            self.id.clone(),
            self.level.name.clone(),
            typed,
            move |w, cx| close(w, cx),
        )
        .when_some(self.width, |p, w| p.width(w))
        .when_some(end, |p, end| p.end(end));
        let face = match lines.len() {
            0 => face.none("chooser.none", self.level.none.clone()),
            count => {
                let me = cx.weak_entity();
                face.rows("chooser.rows", count, &self.scroll, move |n, window, cx| {
                    let out = me.update(cx, |this, cx| {
                        let line = lines.get(n)?;
                        let rank = lines[..n].iter().filter(|l| l.kind == line.kind).count();
                        let spot = (n == at).then(|| this.spot.clone());
                        Some((this.row(n, line, (rank, n == at), window, cx), spot))
                    });
                    let (row, spot) = out.ok().flatten().unzip();
                    div().children(row).when_some(spot.flatten(), |d, spot| {
                        d.on_prepaint(move |at, _, _| spot.set(at))
                    })
                })
            }
        };
        div()
            .key_context("Chooser")
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.in_field(window, cx) {
                    this.step(false, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.in_field(window, cx) {
                    this.step(true, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &NextGroup, _, cx| this.step_group(false, cx)))
            .on_action(cx.listener(|this, _: &PrevGroup, _, cx| this.step_group(true, cx)))
            .on_action(cx.listener(|this, _: &RowMenu, window, cx| this.open_menu(window, cx)))
            .on_action(cx.listener(|this, pick: &Pick, window, cx| {
                let lines = this.lines(cx);
                let mut rows = (0..lines.len()).filter(|n| lines[*n].kind == Kind::Row);
                if let Some(n) = rows.nth(pick.0) {
                    this.pick(n, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.in_field(window, cx) {
                    let at = this.at(&this.lines(cx));
                    this.pick(at, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                let f = this.field.read(cx);
                if this.in_field(window, cx)
                    && f.cursor() >= f.value().len()
                    && this.enter_lit(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                if this.in_field(window, cx)
                    && this.field.read(cx).cursor() == 0
                    && this.leave_lit(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.in_field(window, cx)
                    && this.field.read(cx).value().is_empty()
                    && this.back(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(face)
    }
}

#[cfg(test)]
mod tests;
