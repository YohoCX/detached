//! Files or settings one under another. The caller gives the lines that are open, from top to
//! bottom; those in view are drawn.

use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};

use super::lines::Lines;
use super::list_row;
use super::list_row::Hold;
use crate::Tone;
use crate::basis::{Icon, column, list};
use crate::controls::Menu;

/// One line of a tree.
pub struct Node {
    name: SharedString,
    depth: usize,
    icon: Option<Icon>,
    tone: Tone,
    open: Option<bool>,
    trailing: Option<AnyElement>,
}

pub fn node(name: impl Into<SharedString>) -> Node {
    Node {
        name: name.into(),
        depth: 0,
        icon: None,
        tone: Tone::Ink,
        open: None,
        trailing: None,
    }
}

impl Node {
    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// What the name's color says, such as that a file is new.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// It has lines under it, which are shown or not.
    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub fn trailing(mut self, end: impl IntoElement) -> Self {
        self.trailing = Some(end.into_any_element());
        self
    }
}

type Draw = Rc<dyn Fn(usize, &mut App) -> Node>;
type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Fold = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
type Acts = Rc<dyn Fn(usize, &mut App) -> Menu>;

#[derive(IntoElement)]
pub struct Tree {
    id: ElementId,
    label: SharedString,
    count: usize,
    node: Draw,
    picked: Option<usize>,
    on_pick: Pick,
    on_fold: Fold,
    menu: Option<Acts>,
}

/// The label is read out. Its lines are `("line", n)`.
pub fn tree(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: usize,
    node: impl Fn(usize, &mut App) -> Node + 'static,
) -> Tree {
    Tree {
        id: id.into(),
        label: label.into(),
        count,
        node: Rc::new(node),
        picked: None,
        on_pick: Rc::new(|_, _, _| {}),
        on_fold: Rc::new(|_, _, _, _| {}),
        menu: None,
    }
}

impl Tree {
    pub fn picked(mut self, line: Option<usize>) -> Self {
        self.picked = line;
        self
    }

    /// For a line with nothing under it.
    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Rc::new(f);
        self
    }

    /// Gets the line and whether it should be open.
    pub fn on_fold(mut self, f: impl Fn(usize, bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_fold = Rc::new(f);
        self
    }

    /// What can be done with a line, on a right click.
    pub fn menu(mut self, make: impl Fn(usize, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(make));
        self
    }
}

impl RenderOnce for Tree {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (count, node, fold) = (self.count, self.node, self.on_fold);
        let lines = Lines::of(self.id.clone(), count, self.picked, window, cx);
        let act = {
            let (node, fold, pick) = (node.clone(), fold.clone(), self.on_pick);
            Rc::new(
                move |ix, window: &mut Window, cx: &mut App| match node(ix, cx).open {
                    Some(open) => fold(ix, !open, window, cx),
                    None => pick(ix, window, cx),
                },
            )
        };
        let rows = {
            let (lines, node, act) = (lines.clone(), node.clone(), act.clone());
            let menu = self.menu;
            move |ix, window: &mut Window, cx: &mut App| {
                let line = node(ix, cx);
                let ringed = lines.read(cx).ringed(window) == Some(ix);
                let (lines, act) = (lines.clone(), act.clone());
                list_row(("line", ix), line.name)
                    .branch(line.depth, line.open)
                    .tone(line.tone)
                    .picked(self.picked == Some(ix))
                    .hold(Hold::Ringed(ringed))
                    .when_some(line.icon, |r, icon| r.leading(icon))
                    .when_some(line.trailing, |r, end| r.trailing(end))
                    .when_some(menu.clone(), |r, menu| {
                        r.right_click(move |cx| menu(ix, cx))
                    })
                    .on_click(move |_, window, cx| {
                        Lines::go(&lines, ix, cx);
                        act(ix, window, cx);
                    })
            }
        };
        let rows = list("lines", count, rows).track(&lines.read(cx).scroll);
        let body = column()
            .id(self.id)
            .test_support()
            .role(Role::Tree)
            .aria_label(self.label)
            .size_full()
            .min_h_0()
            .child(rows);
        let at = lines.read(cx).at();
        let body = Lines::keyed(&lines, body, move |ix, w, cx| act(ix, w, cx), cx);
        let (out, folds, out_of) = (node.clone(), fold.clone(), lines.clone());
        body.when(count > 0, |d| {
            // Left closes or goes to the line this one is under, Right opens or goes into it.
            d.on_action(move |_: &SelectLeft, window, cx| {
                let line = out(at, cx);
                if line.open == Some(true) {
                    folds(at, false, window, cx);
                } else if let Some(over) = (0..at).rev().find(|n| out(*n, cx).depth < line.depth) {
                    Lines::go(&out_of, over, cx);
                }
            })
            .on_action(move |_: &SelectRight, window, cx| match node(at, cx).open {
                Some(false) => fold(at, true, window, cx),
                Some(true) if at + 1 < count => Lines::go(&lines, at + 1, cx),
                _ => {}
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, div, px};

    use super::*;
    use crate::controls::{item, menu};
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn left_and_right_fold_and_go_in_and_out(cx: &mut TestAppContext) {
        let open = Rc::new(Cell::new(true));
        let picked = Rc::new(RefCell::new(Vec::new()));
        let (now, log) = (open.clone(), picked.clone());
        let mut cx = stage(cx, move |_, _| {
            let (is, set, log) = (now.clone(), now.clone(), log.clone());
            let count = if now.get() { 4 } else { 2 };
            let files = tree("files", "Files", count, move |ix, _| match (ix, is.get()) {
                (0, open) => node("src").open(open),
                (1 | 2, true) => node(format!("{ix}.rs")).depth(1),
                _ => node("README.md"),
            });
            files
                .on_pick(move |ix, _, _| log.borrow_mut().push(ix))
                .on_fold(move |_, open, window, _| {
                    set.set(open);
                    window.refresh();
                })
        });
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["right", "down", "enter"]);
        assert_eq!(*picked.borrow(), [2]);
        press(&mut cx, &["left", "left"]);
        assert!(!open.get());
        press(&mut cx, &["down", "space", "home", "enter"]);
        assert_eq!(*picked.borrow(), [2, 1]);
        assert!(open.get());
        cx.update(|w, cx| w.click(("line", 0_usize), cx));
        assert!(!open.get());
    }

    #[gpui_kit::test]
    fn a_long_one_draws_what_is_in_view_and_follows_the_keyboard(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let files = tree("files", "Files", 10_000, |ix, _| node(format!("{ix}.rs")));
            div().h(px(200.)).child(files)
        });
        cx.update(|w, _| assert!(w.try_find(("line", 100_usize)).is_none()));
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["end"]);
        cx.update(|w, _| {
            let (last, list) = (w.find(("line", 9_999_usize)), w.find("files"));
            assert!(last.bounds().bottom() <= list.bounds().bottom());
            assert!(w.try_find(("line", 0_usize)).is_none());
        });
    }

    #[gpui_kit::test]
    fn a_right_click_on_a_line_opens_the_menu_of_that_line(cx: &mut TestAppContext) {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let log = ran.clone();
        let mut cx = stage(cx, move |_, _| {
            let log = log.clone();
            let files = tree("files", "Files", 3, |ix, _| node(format!("{ix}.rs")));
            files.menu(move |ix, _| {
                let log = log.clone();
                menu().item(item("copy", "Copy").on_click(move |_, _| log.borrow_mut().push(ix)))
            })
        });
        cx.update(|w, cx| w.right_click(("line", 1_usize), cx));
        settle(&mut cx);
        cx.update(|w, cx| w.click("copy", cx));
        assert_eq!(*ran.borrow(), [1]);
    }
}
