//! A palette that lists one thing: its rows, what is inside them, and the keys of every such list.

use std::rc::Rc;

use gpui_kit::base::input::{Backspace, Enter, MoveDown, MoveLeft, MoveRight, MoveUp};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyBinding,
    KeyBindingContextPredicate, ParentElement, Pixels, Point, Render, ScrollStrategy, SharedString,
    Styled, Subscription, UniformListScrollHandle, Window, div, prelude::FluentBuilder,
};

use super::{found, found_group, palette};
use crate::Tone;
use crate::basis::{Icon, row};
use crate::controls::{FieldEvent, FieldState, button, dot, field, icon_button};
use crate::theme::colors;
use crate::tokens::{ICON, height};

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

#[derive(Clone)]
enum Lead {
    Icon(Icon),
    Dot(Tone, SharedString),
}

/// A row, or the name over the rows after it.
#[derive(Clone)]
pub struct Line {
    label: SharedString,
    typed: Vec<usize>,
    group: bool,
    lead: Option<Lead>,
    place: Option<SharedString>,
    aside: Option<SharedString>,
    keys: SharedString,
    end: Option<Drawn>,
    tip: Option<SharedString>,
    off: Option<SharedString>,
    here: bool,
    stays: bool,
    act: Option<Act>,
    inside: Option<Inside>,
    menu: Option<OnMenu>,
}

pub fn line(label: impl Into<SharedString>) -> Line {
    Line {
        label: label.into(),
        typed: Vec::new(),
        group: false,
        lead: None,
        place: None,
        aside: None,
        keys: "".into(),
        end: None,
        tip: None,
        off: None,
        here: false,
        stays: false,
        act: None,
        inside: None,
        menu: None,
    }
}

pub fn group(name: impl Into<SharedString>) -> Line {
    Line {
        group: true,
        ..line(name)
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

    pub fn place(mut self, place: Option<impl Into<SharedString>>) -> Self {
        self.place = place.map(Into::into);
        self
    }

    pub fn aside(mut self, aside: Option<impl Into<SharedString>>) -> Self {
        self.aside = aside.map(Into::into);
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

    /// A right click, or Shift+F10 when it is lit.
    pub fn on_menu(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.menu = Some(Rc::new(f));
        self
    }

    fn can(&self) -> bool {
        !self.group && self.off.is_none()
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

pub struct Chooser {
    id: SharedString,
    field: Entity<FieldState>,
    level: Level,
    left: Vec<Left>,
    /// The lit row; none before a key or the pointer chose one.
    lit: Option<usize>,
    scroll: UniformListScrollHandle,
    pointer: Option<Point<Pixels>>,
    end: Option<End>,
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
        let _typed = cx.subscribe(&field, |this, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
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
            pointer: Some(window.mouse_position()),
            end: None,
            close: Rc::new(close),
            _typed,
        }
    }

    /// Beside the field on the first level.
    pub fn end(
        mut self,
        end: impl Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static,
    ) -> Self {
        self.end = Some(Box::new(end));
        self
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        (self.level.lines)(&self.field.read(cx).value(), cx)
    }

    fn at(&self, lines: &[Line]) -> usize {
        let here = || lines.iter().position(|l| l.here && l.can());
        let first = || lines.iter().position(Line::can).unwrap_or(0);
        self.lit
            .filter(|n| lines.get(*n).is_some_and(|l| !l.group))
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
            .filter(|n| lines[*n].can() && (*n == 0 || lines[n - 1].group))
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
        let inside = lines.get(self.at(&lines)).and_then(|l| l.inside.clone());
        let inside = inside.map(|i| i(cx));
        let goes = inside.is_some();
        if let Some(level) = inside {
            self.enter(level, window, cx);
        }
        goes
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
            menu(window.mouse_position(), window, cx);
        }
    }

    /// `rank` is its place among the rows, or among the names over them.
    fn row(
        &self,
        n: usize,
        line: &Line,
        (rank, lit): (usize, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = |part: &str| (SharedString::from(format!("{}.{part}", self.id)), rank);
        if line.group {
            let aside = line.aside.clone();
            return found_group(id("group"), line.label.clone(), aside).into_any_element();
        }
        let menu = line.menu.clone();
        let end = line.end.as_ref().map(|end| end(rank, window, cx));
        found(id("row"), line.label.clone(), &line.typed)
            .lit(lit)
            .off(line.off.clone())
            .aside(line.aside.clone().unwrap_or_default())
            .keys(line.keys.clone())
            .when_some(line.place.clone(), |r, p| r.place(p, &[]))
            .when_some(line.tip.clone(), |r, t| r.tip(t))
            .when_some(line.lead.clone(), |r, lead| match lead {
                Lead::Icon(icon) => r.lead(icon),
                Lead::Dot(tone, says) => r.lead(dot(tone, says)),
            })
            .when_some(end, |r, end| r.end(end))
            .when(line.inside.is_some() && line.act.is_some(), |r| {
                let name = format!("More for {}", line.label);
                let into = icon_button(id("more"), Icon::Chevron, name);
                r.act(into.on_click(cx.listener(move |this, _, window, cx| {
                    this.lit = Some(n);
                    this.enter_lit(window, cx);
                })))
            })
            .when(line.inside.is_some() && line.act.is_none(), |r| {
                // In one column with the arrows that are buttons.
                let arrow = row().justify_center().w(height::control());
                r.end(
                    arrow
                        .text_color(colors(cx).t2)
                        .child(Icon::Chevron.size(ICON)),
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
        .when_some(end, |p, end| p.end(end));
        let face = match lines.len() {
            0 => face.none("chooser.none", self.level.none.clone()),
            count => {
                let me = cx.weak_entity();
                face.rows("chooser.rows", count, &self.scroll, move |n, window, cx| {
                    let row = me.update(cx, |this, cx| {
                        let line = lines.get(n)?;
                        let rank = lines[..n].iter().filter(|l| l.group == line.group).count();
                        Some(this.row(n, line, (rank, n == at), window, cx))
                    });
                    div().children(row.ok().flatten())
                })
            }
        };
        div()
            .key_context("Chooser")
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step(true, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &NextGroup, _, cx| this.step_group(false, cx)))
            .on_action(cx.listener(|this, _: &PrevGroup, _, cx| this.step_group(true, cx)))
            .on_action(cx.listener(|this, _: &RowMenu, window, cx| this.open_menu(window, cx)))
            .on_action(cx.listener(|this, pick: &Pick, window, cx| {
                let lines = this.lines(cx);
                let mut rows = (0..lines.len()).filter(|n| !lines[*n].group);
                if let Some(n) = rows.nth(pick.0) {
                    this.pick(n, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                let at = this.at(&this.lines(cx));
                this.pick(at, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                let f = this.field.read(cx);
                if f.cursor() >= f.value().len() && this.enter_lit(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                if this.field.read(cx).cursor() == 0 && this.back(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.field.read(cx).value().is_empty() && this.back(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(face)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::{AnyView, TestAppContext, VisualTestContext};

    use super::*;
    use crate::stage::{click_held, press, settle, stage};

    type Ran = Rc<RefCell<Vec<String>>>;

    /// Branches in two groups, `old` off; Right goes into a branch.
    fn branches(ran: &Ran) -> Level {
        let ran = ran.clone();
        level("Branches", "Find a branch", move |typed, _| {
            let mut lines = Vec::new();
            for (name, all) in [
                ("Local", ["main", "old"]),
                ("Remote", ["origin/main", "origin/x"]),
            ] {
                let found: Vec<_> = all.into_iter().filter(|b| b.contains(typed)).collect();
                if !found.is_empty() {
                    lines.push(group(name));
                }
                lines.extend(found.into_iter().map(|b| {
                    let (ran, inner) = (ran.clone(), ran.clone());
                    line(b)
                        .off((b == "old").then_some("Gone"))
                        .on_pick(move |_, _| ran.borrow_mut().push(b.into()))
                        .inside(move |_| {
                            let ran = inner.clone();
                            level(b, "Do", move |_, _| {
                                let ran = ran.clone();
                                let act = move |_: &mut Window, _: &mut App| {
                                    ran.borrow_mut().push(format!("delete {b}"))
                                };
                                vec![line("Delete").on_pick(act)]
                            })
                        })
                }));
            }
            lines
        })
    }

    fn opened(cx: &mut TestAppContext) -> (VisualTestContext, Ran) {
        let (ran, open) = (Ran::default(), Rc::new(RefCell::new(None::<AnyView>)));
        let (log, shown) = (ran.clone(), open.clone());
        let mut cx = stage(cx, move |_, _| {
            let (log, open) = (log.clone(), shown.clone());
            div()
                .child(button("open", "Open").on_click(move |_, window, cx| {
                    let close = open.clone();
                    let chooser = cx.new(|cx| {
                        let close = move |window: &mut Window, _: &mut App| {
                            close.take();
                            window.refresh();
                        };
                        Chooser::new("chooser", branches(&log), "", close, window, cx)
                    });
                    *open.borrow_mut() = Some(chooser.into());
                    window.refresh();
                }))
                .children(shown.borrow().clone())
        });
        click_held(&mut cx, "open");
        (cx, ran)
    }

    fn lit(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|w, _| {
            let all = w.elements();
            let lit = all.iter().find(|e| e.selected() == Some(true));
            lit.and_then(|e| e.label().map(String::from))
        })
    }

    #[gpui_kit::test]
    fn the_first_is_lit_and_the_arrows_pass_names_and_what_is_off(cx: &mut TestAppContext) {
        let (mut cx, ran) = opened(cx);
        assert_eq!(lit(&mut cx).as_deref(), Some("main"));
        press(&mut cx, &["down"]);
        assert_eq!(lit(&mut cx).as_deref(), Some("origin/main"));
        press(&mut cx, &["down", "ctrl-n", "ctrl-p", "tab"]);
        assert_eq!(lit(&mut cx).as_deref(), Some("main"));
        press(&mut cx, &["shift-tab", "enter"]);
        assert_eq!(*ran.borrow(), ["origin/main"]);
        cx.update(|w, _| {
            assert!(w.try_find("chooser").is_none());
            assert_eq!(w.find("open").focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn right_goes_in_and_left_comes_back_to_the_same_row_and_words(cx: &mut TestAppContext) {
        let (mut cx, ran) = opened(cx);
        cx.update(|w, cx| w.input("orig", cx));
        press(&mut cx, &["down", "right"]);
        assert_eq!(lit(&mut cx).as_deref(), Some("Delete"));
        press(&mut cx, &["left"]);
        assert_eq!(lit(&mut cx).as_deref(), Some("origin/x"));
        press(&mut cx, &["right", "backspace", "right", "enter"]);
        assert_eq!(*ran.borrow(), ["delete origin/x"]);
    }

    #[gpui_kit::test]
    fn a_digit_picks_and_nothing_found_does_nothing(cx: &mut TestAppContext) {
        let (mut cx, ran) = opened(cx);
        cx.update(|w, cx| w.input("zzz", cx));
        press(&mut cx, &["down", "enter"]);
        cx.update(|w, _| assert!(w.try_find("chooser.none").is_some()));
        press(&mut cx, &["escape"]);
        cx.update(|w, cx| {
            assert!(w.try_find("chooser").is_none());
            w.click("open", cx);
        });
        settle(&mut cx);
        press(&mut cx, &["secondary-1"]);
        assert_eq!(*ran.borrow(), ["main"]);
    }
}
