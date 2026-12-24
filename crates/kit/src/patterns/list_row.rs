//! A row of a list: what it is, a short line under it, and what can be done with it.

use std::rc::Rc;

use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::Tone;
use crate::basis::{
    Icon, KEYS, On, column, fills, ring_inside, row, small, target, tiny, unfocused, unselecting,
};
use crate::controls::{Button, Menu, Shared, context_menu, icon_button, tip};
use crate::theme::colors;
use crate::tokens::{CHEVRON, ICON_SMALL, height, radius, space};

pub(super) type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Fold = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Acts = Rc<dyn Fn(&mut App) -> Menu>;
/// Gives the row what can be dragged off it.
pub(super) type Take = Box<dyn FnOnce(Base) -> Base>;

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
    tone: Tone,
    under: Option<SharedString>,
    beside: Option<SharedString>,
    folder: Option<SharedString>,
    tip: Option<SharedString>,
    says: Option<SharedString>,
    leading: Option<AnyElement>,
    facts: Option<AnyElement>,
    aside: Option<SharedString>,
    trailing: Option<AnyElement>,
    actions: Vec<Button>,
    picked: bool,
    unread: bool,
    on: On,
    branch: Option<Branch>,
    hold: Hold,
    menu: Option<Acts>,
    more: bool,
    on_click: Option<Click>,
    beside_text: bool,
    take: Option<Take>,
}

pub fn list_row(id: impl Into<ElementId>, title: impl Into<SharedString>) -> ListRow {
    ListRow {
        id: id.into(),
        title: title.into(),
        lines: None,
        tone: Tone::Ink,
        under: None,
        beside: None,
        folder: None,
        tip: None,
        says: None,
        leading: None,
        facts: None,
        aside: None,
        trailing: None,
        actions: Vec::new(),
        picked: false,
        unread: false,
        on: On::Sheet,
        branch: None,
        hold: Hold::Own,
        menu: None,
        more: false,
        on_click: None,
        beside_text: false,
        take: None,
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

    /// A short line under the title.
    pub fn under(mut self, line: impl Into<SharedString>) -> Self {
        self.under = Some(line.into());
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

    /// A time or a short state: it keeps its width, and the title gives way.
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

    /// A time or a count at the end, quieter than the row.
    pub fn aside(mut self, aside: impl Into<SharedString>) -> Self {
        self.aside = Some(aside.into());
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
    pub(super) fn right_click(mut self, make: impl Fn(&mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(make));
        self
    }

    pub(super) fn take(mut self, take: Option<Take>) -> Self {
        self.take = take;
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
    unselecting(base.id(id))
        .test_support()
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            fold(!open, window, cx);
        })
        .into_any_element()
}

impl RenderOnce for ListRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(make) = self.menu.take() else {
            return self.draw(window, cx).into_any_element();
        };
        let id = self.id.clone();
        let shared = Shared::of(id.clone(), make.clone(), window, cx);
        if self.more {
            let show = shared.clone();
            let more = icon_button("more", Icon::More, "More");
            let more = more.on_click(move |e, window, cx| show.at(e.position(), window, cx));
            self.actions.push(more);
        }
        let row = self.draw(window, cx);
        context_menu(id, row, move |cx| make(cx))
            .shared(&shared)
            .w_full()
            .into_any_element()
    }
}

impl ListRow {
    fn words(&self) -> Div {
        let quiet = self.on == On::Ground && !self.picked && !self.unread;
        let title = small(self.title.clone()).tone(match self.tone {
            Tone::Ink if quiet => Tone::Dim,
            tone => tone,
        });
        let title = match self.unread && self.on != On::Ground {
            true => title.strong(),
            false => title,
        };
        let title = match self.lines {
            Some(_) => title.wraps(),
            None => title,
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
                        .child(small(folder).faint().elides_middle()),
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
                .child(div().flex_1().min_w_0().child(small(beside).dim())),
            (None, None, Some(n)) => (div().w_full().min_w_0())
                .line_clamp(n)
                .text_ellipsis()
                .child(title),
            (None, None, None) => div().w_full().min_w_0().child(title),
        };
        column()
            .flex_1()
            .gap_0()
            .when(self.lines.is_some() && self.under.is_none(), |d| {
                d.py(space::XS)
            })
            .child(title)
            .children(self.under.clone().map(|u| tiny(u).dim()))
    }

    fn draw(self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let c = colors(cx);
        let acts = self.on_click.is_some();
        let in_section = matches!(self.hold, Hold::Group(_));
        let words = self.words();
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
        let room = height::control() * self.actions.len() as f32;
        let acting = !self.actions.is_empty();
        let actions = acting.then(|| {
            row()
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
        let aside = self.aside.map(|a| {
            let quiet = if self.picked { Tone::Dim } else { Tone::Faint };
            tiny(a).tone(quiet)
        });
        // The actions take the place of what is there.
        let end = row()
            .flex_none()
            .children(aside)
            .children(self.trailing)
            .when(acting, |d| {
                d.opacity(if held { 0. } else { 1. })
                    .group_hover("row", |s| s.opacity(0.))
            });
        let end = row()
            .relative()
            .flex_none()
            .justify_end()
            .min_w(room)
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
        .when_some(self.tip, |b, t| b.tooltip(tip(t)))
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
        .children(self.facts)
        .child(end)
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
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::stage::stage;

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
}
