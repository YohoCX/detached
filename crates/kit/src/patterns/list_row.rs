//! A row of a list: what it is, a short line under it, and what can be done with it.

use std::rc::Rc;

use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Axis, ClickEvent, DefiniteLength, Div, ElementId, FocusHandle,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    relative,
};

use crate::Tone;
use crate::basis::{
    Icon, KEYS, On, Press, Text, column, fills, ring_inside, row, small, target, tiny, unfocused,
    unselecting,
};
use crate::controls::{Button, Menu, Shared, context_menu, icon_button, tip};
use crate::theme::colors;
use crate::tokens::{CHEVRON, ICON_SMALL, height, radius, space, width};

/// The actions of a row, and what gives them its place: never in sight together.
pub const ACTS: &str = "acts";
pub const YIELDS: &str = "yields";

/// The most of a row that its aside takes.
const HALF: DefiniteLength = relative(0.5);
/// The same beside a title with a line under it, and the least of a row that its name keeps.
const THIRD: DefiniteLength = relative(1. / 3.);

pub(super) type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Fold = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Acts = Rc<dyn Fn(&mut App) -> Menu>;
/// Gives the row what can be dragged off it.
pub(super) type Take = Box<dyn FnOnce(Base) -> Base>;
type Wrap = Box<dyn FnOnce(AnyElement) -> AnyElement>;

/// How a row takes the keyboard.
pub(super) enum Hold {
    /// By itself.
    Own,
    /// With the focus of its group, when it is the row the group is at.
    Group(Option<FocusHandle>),
    /// Not at all: the group keeps the focus and rings the row it is at.
    Ringed(bool),
}

struct Branch {
    depth: usize,
    open: Option<bool>,
    fold: Option<Fold>,
}

#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    title: SharedString,
    lines: Option<usize>,
    file: bool,
    gone: bool,
    tone: Tone,
    under: Option<SharedString>,
    whole: bool,
    beside: Option<SharedString>,
    folder: Option<SharedString>,
    tip: Option<SharedString>,
    says: Option<SharedString>,
    leading: Option<AnyElement>,
    facts: Option<AnyElement>,
    wraps: bool,
    aside: Option<SharedString>,
    aside_tone: Option<Tone>,
    trailing: Option<AnyElement>,
    actions: Vec<Button>,
    picked: bool,
    unread: bool,
    on: On,
    branch: Option<Branch>,
    hold: Hold,
    menu: Option<Acts>,
    more: bool,
    /// Its menu is open: no tip comes up over it.
    open: bool,
    on_click: Option<Click>,
    beside_text: bool,
    take: Option<Take>,
    wrap: Option<Wrap>,
}

pub fn list_row(id: impl Into<ElementId>, title: impl Into<SharedString>) -> ListRow {
    ListRow {
        id: id.into(),
        title: title.into(),
        lines: None,
        file: false,
        gone: false,
        tone: Tone::Ink,
        under: None,
        whole: false,
        beside: None,
        folder: None,
        tip: None,
        says: None,
        leading: None,
        facts: None,
        wraps: false,
        aside: None,
        aside_tone: None,
        trailing: None,
        actions: Vec::new(),
        picked: false,
        unread: false,
        on: On::Sheet,
        branch: None,
        hold: Hold::Own,
        menu: None,
        more: false,
        open: false,
        on_click: None,
        beside_text: false,
        take: None,
        wrap: None,
    }
}

impl ListRow {
    /// What the title's color says, such as that a file is new.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// The title wraps up to `n` lines before cutting off.
    pub fn lines(mut self, n: usize) -> Self {
        self.lines = Some(n);
        self
    }

    /// The title is the name of a file: cut in the middle, so that its end tells it apart.
    pub fn file(mut self) -> Self {
        self.file = true;
        self
    }

    /// What the title names is no more.
    pub fn gone(mut self, gone: bool) -> Self {
        self.gone = gone;
        self
    }

    /// A short line under the title.
    pub fn under(mut self, line: impl Into<SharedString>) -> Self {
        self.under = Some(line.into());
        self
    }

    /// The line under the title is not cut, it wraps.
    pub fn whole(mut self) -> Self {
        self.whole = true;
        self
    }

    /// Dim words beside the title on the same line; gives way before the title.
    pub fn beside(mut self, words: impl Into<SharedString>) -> Self {
        self.beside = Some(words.into());
        self
    }

    /// Where a file is, dim before its name.
    pub fn folder(mut self, folder: impl Into<SharedString>) -> Self {
        self.folder = Some(folder.into());
        self
    }

    /// The whole of what the row has in short, such as a path.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// What is read out in place of the title.
    pub fn says(mut self, words: impl Into<SharedString>) -> Self {
        self.says = Some(words.into());
        self
    }

    pub fn leading(mut self, mark: impl IntoElement) -> Self {
        self.leading = Some(mark.into_any_element());
        self
    }

    /// What stays in sight when the actions take the place of the row's end.
    pub fn facts(mut self, facts: impl IntoElement) -> Self {
        self.facts = Some(facts.into_any_element());
        self
    }

    /// A button that is always in sight, under the words where the row is too narrow for both.
    pub fn offers(self, act: Button) -> Self {
        Self {
            wraps: true,
            ..self.facts(act.shrinks(width::notice()))
        }
    }

    /// A control or a mark. The title gives way to it down to a third of the row, then its words are cut.
    pub fn trailing(mut self, end: impl IntoElement) -> Self {
        self.trailing = Some(end.into_any_element());
        self
    }

    /// Comes up over the row's end under the pointer or with the keyboard.
    pub fn action(mut self, action: Button) -> Self {
        self.actions.push(action);
        self
    }

    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    pub fn unread(mut self, unread: bool) -> Self {
        self.unread = unread;
        self
    }

    /// A time or a count at the end, quieter than the row; a long one is cut at half of the row.
    pub fn aside(mut self, aside: impl Into<SharedString>) -> Self {
        self.aside = Some(aside.into());
        self
    }

    /// What the color of the aside says.
    pub fn aside_tone(mut self, tone: Tone) -> Self {
        self.aside_tone = Some(tone);
        self
    }

    pub fn on(mut self, on: On) -> Self {
        self.on = on;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Something is typed beside it: a press leaves the keyboard there.
    pub fn beside_text(mut self) -> Self {
        self.beside_text = true;
        self
    }

    /// What can be done with it: on a right click, on Shift+F10 and behind the last action.
    pub fn menu(self, make: impl Fn(&mut App) -> Menu + 'static) -> Self {
        Self {
            more: true,
            ..self.right_click(make)
        }
    }

    /// The menu without an action that opens it.
    pub fn right_click(mut self, make: impl Fn(&mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(make));
        self
    }

    pub(super) fn take(mut self, take: Option<Take>) -> Self {
        self.take = take;
        self
    }

    /// Lets the row be dragged to another's place in its list.
    pub fn movable<T: Clone + 'static>(
        mut self,
        id: impl Into<ElementId>,
        at: usize,
        what: (T, SharedString),
        on_drop: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> Self {
        let id = id.into();
        self.wrap = Some(Box::new(move |el| {
            super::movable(id, Axis::Vertical, at, what, el, on_drop).into_any_element()
        }));
        self
    }

    pub(super) fn is_picked(&self) -> bool {
        self.picked
    }

    /// For a list that keeps the keyboard itself, whether it is at this row.
    pub fn ringed(self, ringed: bool) -> Self {
        self.hold(Hold::Ringed(ringed))
    }

    pub(super) fn hold(mut self, hold: Hold) -> Self {
        self.hold = hold;
        self
    }

    pub fn branch(mut self, depth: usize, open: Option<bool>) -> Self {
        let fold = self.branch.and_then(|b| b.fold);
        self.branch = Some(Branch { depth, open, fold });
        self
    }

    pub fn on_fold(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        let fold = Some(Rc::new(f) as Fold);
        match &mut self.branch {
            Some(branch) => branch.fold = fold,
            None => {
                self.branch = Some(Branch {
                    depth: 0,
                    open: None,
                    fold,
                });
            }
        }
        self
    }
}

fn arrow(branch: Branch, in_section: bool) -> AnyElement {
    let icon = match branch.open {
        Some(true) => Some(Icon::Down),
        Some(false) => Some(Icon::Chevron),
        None => None,
    };
    let base = div()
        .flex_none()
        .size(CHEVRON)
        .ml(space::MD * branch.depth as f32)
        .children(icon.map(|i| i.size(CHEVRON)));
    let Some((open, fold)) = branch.open.zip(branch.fold) else {
        return base.into_any_element();
    };
    let id = if in_section { "branch-fold" } else { "fold" };
    let name = if open { "Collapse" } else { "Expand" };
    let click = fold.clone();
    let press: Press = Rc::new(move |_, window, cx| fold(!open, window, cx));
    unselecting(base.id(id))
        .test_support()
        .relative()
        .cursor_pointer()
        .child(target(Some(press), Some(name.into())))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            click(!open, window, cx);
        })
        .into_any_element()
}

impl RenderOnce for ListRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let wrap = self.wrap.take();
        let drawn = match self.menu.take() {
            None => self.draw(window, cx).into_any_element(),
            Some(make) => {
                let id = self.id.clone();
                let shared = Shared::of(id.clone(), make.clone(), window, cx);
                self.open = shared.is_open(cx);
                if self.more {
                    let show = shared.clone();
                    let more = icon_button("more", Icon::More, "More").expanded(self.open);
                    let more =
                        more.on_click(move |e, window, cx| show.at(e.position(), window, cx));
                    self.actions.push(more);
                }
                let row = self.draw(window, cx);
                context_menu(id, row, move |cx| make(cx))
                    .shared(&shared)
                    .w_full()
                    .into_any_element()
            }
        };
        match wrap {
            Some(wrap) => wrap(drawn),
            None => drawn,
        }
    }
}

impl ListRow {
    /// With nothing to press at the end the aside stands on the title's line and leaves the second one whole.
    fn aside_on_title(&self) -> bool {
        self.under.is_some() && self.trailing.is_none() && self.actions.is_empty()
    }

    fn note(&self) -> Option<Div> {
        let quiet = if self.picked { Tone::Dim } else { Tone::Faint };
        let note = tiny(self.aside.clone()?).tone(self.aside_tone.unwrap_or(quiet));
        Some(div().min_w_0().child(self.told(note)))
    }

    /// Words that are cut say themselves whole, but for a row with a tip of its own.
    #[track_caller]
    fn told(&self, words: Text) -> Text {
        match self.tip.is_some() || self.open {
            true => words,
            false => words.whole(),
        }
    }

    fn words(&self) -> Div {
        let quiet = self.on == On::Ground && !self.picked && !self.unread;
        let title = small(self.title.clone()).struck(self.gone);
        let title = title.tone(match self.tone {
            Tone::Ink if self.gone => Tone::Faint,
            Tone::Ink if quiet => Tone::Dim,
            tone => tone,
        });
        let title = match self.unread && self.on != On::Ground {
            true => title.strong(),
            false => title,
        };
        let title = match (self.lines, self.file) {
            (Some(_), _) => title.wraps(),
            (None, true) => self.told(title.elides_middle()),
            (None, false) => self.told(title),
        };
        // The folder gives way first, down to its dots, so that all rows begin at one edge.
        let title = match (self.folder.clone(), self.beside.clone(), self.lines) {
            (Some(folder), _, _) => div()
                .flex()
                .min_w_0()
                .child(
                    div()
                        .min_w(ICON_SMALL)
                        .flex_shrink(1e6)
                        .child(self.told(small(folder).faint().elides_middle())),
                )
                .child(div().min_w_0().child(title)),
            (None, Some(beside), _) => div()
                .flex()
                .items_center()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .gap(space::SM)
                .child(div().flex_none().max_w_full().min_w_0().child(title))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.told(small(beside).dim())),
                ),
            (None, None, Some(n)) => (div().w_full().min_w_0())
                .line_clamp(n)
                .text_ellipsis()
                .child(title),
            (None, None, None) => div().w_full().min_w_0().child(title),
        };
        column()
            .flex_1()
            .min_w(THIRD)
            .gap_0()
            .when(self.lines.is_some() && self.under.is_none(), |d| {
                d.py(space::XS)
            })
            .child(match self.note().filter(|_| self.aside_on_title()) {
                Some(note) => row()
                    .gap(space::SM)
                    .child(div().flex_1().min_w_0().child(title))
                    .child(note.flex_none().max_w(THIRD)),
                None => title,
            })
            .children(self.under.clone().map(|u| {
                let under = tiny(u).tone(match self.on {
                    On::Ground => Tone::Faint,
                    _ => Tone::Dim,
                });
                match self.whole {
                    true => under.wraps(),
                    false => self.told(under),
                }
            }))
    }

    fn draw(self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let c = colors(cx);
        let acts = self.on_click.is_some();
        let in_section = matches!(self.hold, Hold::Group(_));
        let words = self.words();
        let aside = self.note().filter(|_| !self.aside_on_title());
        let (focus, ringed) = match self.hold {
            Hold::Own if acts => {
                let own =
                    window.use_keyed_state((self.id.clone(), "own"), cx, |_, cx| cx.focus_handle());
                (Some(own.read(cx).clone()), false)
            }
            Hold::Own => (None, false),
            Hold::Group(focus) => (focus, false),
            Hold::Ringed(ringed) => (None, ringed),
        };
        let held = ringed
            || focus
                .as_ref()
                .is_some_and(|f| f.contains_focused(window, cx));
        let (fill, over) = fills(self.picked, c);
        let place = self.folder.clone().unwrap_or_default();
        let unread = if self.unread { ", unread" } else { "" };
        let name = self.says.as_ref().unwrap_or(&self.title);
        let name = format!("{place}{name}{unread}");
        let reached = acts.then(|| target(None, Some(name.clone().into())));
        let rooms = self.actions.iter().map(|a| a.room(window));
        let room = rooms.fold(Pixels::ZERO, |all, one| all + one);
        let acting = !self.actions.is_empty();
        let actions = acting.then(|| {
            row()
                .id(ACTS)
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .gap_0()
                .opacity(if held { 1. } else { 0. })
                .group_hover("row", |s| s.opacity(1.))
                // A press on an action is not one on the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(self.actions.into_iter().map(|a| a.tab_stop(held)))
        });
        let aside = aside.map(|a| a.min_w(ICON_SMALL).flex_shrink(1e6));
        // The actions take the place of what is there, of the trailing alone when there is one.
        let (kept, aside) = match acting && self.trailing.is_some() {
            true => (aside.map(|a| a.max_w(HALF)), None),
            false => (None, aside),
        };
        let bounded = aside.is_some();
        let ends = acting || bounded || self.trailing.is_some();
        let end = row()
            .id(YIELDS)
            .children(aside)
            .children(self.trailing.map(|t| row().child(t)))
            .when(acting, |d| {
                d.opacity(if held { 0. } else { 1. })
                    .group_hover("row", |s| s.opacity(0.))
            });
        let end = row()
            .relative()
            .flex_initial()
            .justify_end()
            .min_w(room)
            .when(bounded, |d| d.max_w(HALF))
            .when(acting, |d| d.min_h(height::control()))
            .child(end)
            .children(actions);
        let base = fold_keys(Base::new(self.id), self.branch.as_ref());
        base.role(match &self.branch {
            Some(_) => Role::TreeItem,
            None => Role::ListItem,
        })
        .accessibility_label(name)
        .aria_selected(self.picked)
        .when(self.under.is_some(), |b| b.py(space::XS))
        .when_some(self.tip.clone().or(self.under), |b, d| {
            b.aria_description(d)
        })
        .when_some(self.tip.filter(|_| !self.open), |b, t| b.tooltip(tip(t)))
        .when_some(self.branch.as_ref(), |b, at| {
            b.aria_level(at.depth + 1)
                .when_some(at.open, |b, open| b.aria_expanded(open))
        })
        .focusable(focus.is_some())
        .when_some(focus, |b, f| b.track_focus(&f))
        .group("row")
        .relative()
        .flex_none()
        .w_full()
        .min_w_0()
        .min_h(self.on.height())
        .px(space::SM)
        .gap(space::ROW)
        .rounded(if self.on == On::Raised {
            radius::MENU_ROW
        } else {
            radius::ROW
        })
        .text_left()
        .when(self.wraps, |b| b.flex_wrap().gap_y(space::XS))
        .when_some(fill, |b, fill| b.bg(fill))
        .when(acts, |b| b.cursor_pointer().hover(move |s| s.bg(over)))
        .focus_visible(|s| ring_inside(s, c))
        .when(ringed, |b| ring_inside(b, c).aria_active_descendant())
        .children(reached)
        .children(self.branch.map(|b| arrow(b, in_section)))
        .children(
            self.leading
                .map(|l| div().flex_none().text_color(c.t3).child(l)),
        )
        .child(words)
        .children(self.facts.map(|f| row().ml_auto().child(f)))
        .children(kept)
        .children(ends.then_some(end))
        .when(self.beside_text, unfocused)
        .when_some(self.on_click, |b, f| b.on_click(f))
        .when_some(self.take, |b, take| take(b))
    }
}

fn fold_keys(base: Base, branch: Option<&Branch>) -> Base {
    let Some((open, fold)) = branch.and_then(|b| b.open.zip(b.fold.clone())) else {
        return base;
    };
    let close = fold.clone();
    base.key_context(KEYS)
        .on_action(move |_: &SelectRight, window, cx| {
            if !open {
                cx.stop_propagation();
                fold(true, window, cx);
            }
        })
        .on_action(move |_: &SelectLeft, window, cx| {
            if open {
                cx.stop_propagation();
                close(false, window, cx);
            }
        })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::base::test_support::texts;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::controls::{button, item, menu};
    use crate::stage::{settle, stage};

    #[gpui_kit::test]
    fn lines_lets_a_long_title_wrap_up_to_two_lines(cx: &mut TestAppContext) {
        let long = "A long finding title that wraps onto a second line and stops before a third line in a narrow panel";
        let mut cx = stage(cx, move |_, _| {
            column()
                .w(px(260.))
                .child(list_row("one", long))
                .child(list_row("two", long).lines(2))
        });
        cx.update(|w, _| {
            let one = w.find("one").bounds().size.height;
            let two = w.find("two").bounds().size.height;
            assert!(two > one, "two lines ({two:?}) taller than one ({one:?})");
            assert!(
                two <= height::words() * 2. + space::XS * 2. + px(2.),
                "capped at two lines: {two:?}"
            );
        });
    }

    #[gpui_kit::test]
    fn beside_stays_one_line_and_keeps_row_height(cx: &mut TestAppContext) {
        let mut cx = stage(cx, move |_, _| {
            column()
                .w(px(240.))
                .child(list_row("plain", "Search finds words").aside("2m"))
                .child(
                    list_row("busy", "Search finds words")
                        .beside("Running a long cargo test command across the workspace")
                        .aside("2m"),
                )
        });
        cx.update(|w, _| {
            let plain = w.find("plain").bounds();
            let busy = w.find("busy").bounds();
            assert_eq!(busy.size.height, plain.size.height);
            assert!(busy.size.width <= px(240.1));
        });
    }

    #[gpui_kit::test]
    fn the_aside_leaves_the_second_line_whole(cx: &mut TestAppContext) {
        let words = "Both services answer again, all tests pass";
        let mut cx = stage(cx, move |_, _| {
            let row = list_row("two", "Fix the stand").under(words);
            column().w(px(300.)).child(row.aside("Council 1 of 2"))
        });
        cx.update(|w, _| {
            let texts = texts(w);
            let of = |s: &str| texts.iter().find(|t| t.text() == s).unwrap().bounds();
            let [line, aside] = [words, "Council 1 of 2"].map(of);
            assert!(aside.bottom() <= line.top() + px(1.), "{aside:?} {line:?}");
            assert!(line.right() > aside.left(), "{aside:?} {line:?}");
        });
    }

    #[gpui_kit::test]
    fn a_long_aside_leaves_the_name_half_of_the_row(cx: &mut TestAppContext) {
        let name = "billing-export-of-all-invoices";
        let note = "Writes every invoice of the last year to one file, then checks its sums";
        let mut cx = stage(cx, move |_, _| {
            let row = |id: &'static str| list_row(id, name).aside(note);
            let rows = [row("one"), row("two").under("All tests pass")];
            column().w(px(400.)).children(rows)
        });
        cx.update(|w, _| {
            let names = texts(w).into_iter().filter(|t| t.text() == name);
            let widths: Vec<_> = names.map(|t| t.bounds().size.width).collect();
            assert!(
                matches!(widths[..], [a, b] if a.min(b) > px(150.)),
                "{widths:?}"
            );
        });
    }

    #[gpui_kit::test]
    fn whatever_stands_at_the_end_leaves_the_name_a_third_of_the_row(cx: &mut TestAppContext) {
        let name = "billing-export-of-all-invoices";
        let note = "feature/customer-notification-preferences-and-delivery";
        let mut cx = stage(cx, move |_, _| {
            let row = |id: &'static str| list_row(id, name);
            let words = || crate::basis::row().child(small(note)).child(small(note));
            let rows = [row("one").trailing(words()), row("two").facts(words())];
            column().w(px(300.)).children(rows)
        });
        cx.update(|w, _| {
            let (names, notes): (Vec<_>, Vec<_>) =
                texts(w).into_iter().partition(|t| t.text() == name);
            for name in names {
                assert!(name.bounds().size.width > px(90.), "{name:?}");
            }
            for note in notes {
                assert!(note.bounds().right() <= px(300.), "{note:?}");
            }
        });
    }

    #[gpui_kit::test]
    fn the_actions_cover_the_trailing_and_leave_the_aside_in_sight(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let row = list_row("one", "poll.rs").aside("deleted");
            let row = row.trailing(small("-4")).menu(|_| menu());
            column().w(px(300.)).child(row)
        });
        cx.update(|w, _| {
            let texts = texts(w);
            let word = texts.iter().find(|t| t.text() == "deleted").unwrap();
            assert!(word.bounds().right() <= w.find("more").bounds().left());
        });
    }

    #[gpui_kit::test]
    fn an_action_of_words_does_not_lie_on_the_name(cx: &mut TestAppContext) {
        let name = "feature/customer-notification-preferences-and-delivery";
        let mut cx = stage(cx, move |_, _| {
            let row = list_row("one", name).action(button("go", "Checkout"));
            column().w(px(300.)).child(row.menu(|_| menu()))
        });
        cx.update(|w, _| {
            let name = texts(w).into_iter().find(|t| t.text() == name).unwrap();
            assert!(name.bounds().right() <= w.find("go").bounds().left());
        });
    }

    #[gpui_kit::test]
    fn the_second_line_takes_the_width_of_the_row(cx: &mut TestAppContext) {
        let words = "I have added the export and its tests, and all of them pass now";
        let mut cx = stage(cx, move |_, _| {
            column()
                .w(px(700.))
                .child(list_row("two", "Export").under(words))
        });
        cx.update(|w, _| {
            let line = texts(w).into_iter().find(|t| t.text() == words).unwrap();
            assert!(line.bounds().size.width > px(600.), "{line:?}");
        });
    }

    #[gpui_kit::test]
    fn no_tip_comes_up_over_the_menu_of_a_row(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let row = list_row("one", "Export").tip("All of it");
            row.menu(|_| menu().item(item("rename", "Rename")))
        });
        cx.update(|w, cx| w.hover("one", cx));
        cx.update(|w, cx| w.click("more", cx));
        settle(&mut cx);
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(&mut cx);
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("rename").is_some());
            let tips = ["All of it", "More"];
            let shown = texts(w).into_iter().filter(|t| t.visible());
            assert!(shown.into_iter().all(|t| !tips.contains(&t.text())));
        });
    }
}
