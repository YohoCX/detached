//! Rows under a heading, walked with the arrows.

use std::rc::Rc;

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Axis, Context, ElementId, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use super::ListRow;
use super::list_row::Hold;
use crate::basis::{Icon, column, ring_inside, row, small, target, tiny, walks};
use crate::theme::colors;
use crate::tokens::{CHEVRON, ICON_SMALL, height, radius, space};

type Fold = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Section {
    id: ElementId,
    title: SharedString,
    icon: Option<Icon>,
    count: Option<usize>,
    action: Option<AnyElement>,
    rows: Vec<ListRow>,
    folded: bool,
    on_fold: Option<Fold>,
}

pub fn section(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Section {
    Section {
        id: id.into(),
        title: title.into(),
        icon: None,
        count: None,
        action: None,
        rows: Vec::new(),
        folded: false,
        on_fold: None,
    }
}

impl Section {
    /// A thing of its own, such as a repository, and not a name over rows.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// How many there are, which can be more than are shown.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = ListRow>) -> Self {
        self.rows.extend(rows);
        self
    }

    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = folded;
        self
    }

    /// Lets it fold; gets whether it should be folded.
    pub fn on_fold(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_fold = Some(Rc::new(f));
        self
    }
}

/// The row that has the section's one focus.
struct Walk {
    focus: FocusHandle,
    at: usize,
}

impl Walk {
    fn go(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.at = to;
        self.focus.focus(window, cx);
        cx.notify();
    }
}

impl RenderOnce for Section {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let n = self.rows.len();
        let picked = self.rows.iter().position(ListRow::is_picked);
        let walk = window.use_keyed_state((self.id.clone(), "walk"), cx, |_, cx| Walk {
            focus: cx.focus_handle().tab_stop(true),
            at: 0,
        });
        let focus = walk.read(cx).focus.clone();
        let at = match picked {
            Some(picked) if !focus.contains_focused(window, cx) => picked,
            _ => walk.read(cx).at.min(n.saturating_sub(1)),
        };
        walk.update(cx, |w, _| w.at = at);

        let name = match self.icon {
            Some(icon) => row()
                .gap(space::ROW)
                .child(
                    div()
                        .flex_none()
                        .text_color(c.t3)
                        .child(icon.size(ICON_SMALL)),
                )
                .child(small(self.title.clone()).strong().dim()),
            None => row().child(tiny(self.title.clone()).faint()),
        };
        let words = name.children(self.count.map(|n| tiny(n.to_string()).faint()));
        let words = match self.on_fold {
            Some(fold) => {
                let folded = self.folded;
                let mark = if folded { Icon::Chevron } else { Icon::Down };
                Base::new("fold")
                    .accessibility_label(self.title.clone())
                    .aria_expanded(!folded)
                    .min_w_0()
                    .px(space::SM)
                    .gap(space::XS)
                    .rounded(radius::ROW)
                    .cursor_pointer()
                    .text_color(c.t3)
                    .hover(|s| s.text_color(c.t1))
                    .focus_visible(|s| ring_inside(s, c))
                    .child(target(None, Some(self.title.clone())))
                    .child(words)
                    .child(mark.size(CHEVRON))
                    .on_click(move |_, window, cx| fold(!folded, window, cx))
                    .into_any_element()
            }
            None => words.px(space::SM).into_any_element(),
        };
        let tall = self.icon.is_some() || self.action.is_some();
        let head = row()
            .flex_none()
            .justify_between()
            .when(tall, |d| d.h(height::control()))
            .when(!tall, |d| d.h(height::words()).mb(space::XS))
            .child(words)
            .children(self.action);
        let rows = self.rows.into_iter().enumerate().map(|(ix, r)| {
            let walk = walk.clone();
            div()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    walk.update(cx, |w, cx| w.go(ix, window, cx));
                    window.prevent_default();
                })
                .child(r.hold(Hold::Group((ix == at).then(|| focus.clone()))))
        });
        let rows = (!self.folded).then(|| {
            let rows = column().gap_0().children(rows);
            let walk = walk.clone();
            walks(rows, Axis::Vertical, at, n, move |to, window, cx| {
                walk.update(cx, |w, cx| w.go(to, window, cx));
            })
        });
        column()
            .id(self.id)
            .test_support()
            .role(Role::List)
            .aria_label(self.title)
            .w_full()
            .gap_0()
            .child(head)
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::controls::{icon_button, item, menu};
    use crate::patterns::list_row;
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn arrows_walk_the_rows_and_enter_opens_one(cx: &mut TestAppContext) {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let log = ran.clone();
        let mut cx = stage(cx, move |_, _| {
            let rows = (0..3_usize).map(|n| {
                let (open, archive) = (log.clone(), log.clone());
                list_row(("chat", n), format!("Chat {n}"))
                    .picked(n == 1)
                    .on_click(move |_, _, _| open.borrow_mut().push(("open", n)))
                    .action(
                        icon_button(("archive", n), Icon::Archive, "Archive")
                            .on_click(move |_, _, _| archive.borrow_mut().push(("archive", n))),
                    )
            });
            section("chats", "Chats").rows(rows)
        });
        cx.update(|w, cx| w.focus_next(cx));
        settle(&mut cx);
        cx.update(|w, _| assert_eq!(w.find(("chat", 1_usize)).focused(), Some(true)));
        press(&mut cx, &["down", "enter", "home", "space", "tab", "enter"]);
        cx.update(|w, cx| {
            w.click(("archive", 2_usize), cx);
            w.click(("chat", 2_usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find(("chat", 2_usize)).focused(), Some(true));
        });
        assert_eq!(
            *ran.borrow(),
            [
                ("open", 2),
                ("open", 0),
                ("archive", 0),
                ("archive", 2),
                ("open", 2)
            ]
        );
    }

    #[gpui_kit::test]
    fn it_folds_by_its_heading(cx: &mut TestAppContext) {
        let folded = Rc::new(Cell::new(false));
        let now = folded.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = now.clone();
            section("done", "Done")
                .folded(now.get())
                .on_fold(move |folded, window, _| {
                    set.set(folded);
                    window.refresh();
                })
                .rows([list_row("one", "One")])
        });
        cx.update(|w, cx| w.focus_next(cx));
        settle(&mut cx);
        cx.update(|w, _| assert_eq!(w.find("fold").expanded(), Some(true)));
        press(&mut cx, &["space"]);
        cx.update(|w, _| {
            assert!(w.try_find("one").is_none());
            assert_eq!(w.find("fold").expanded(), Some(false));
        });
    }

    #[gpui_kit::test]
    fn a_row_opens_its_menu_by_its_last_action_and_a_right_click(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(0));
        let count = ran.clone();
        let mut cx = stage(cx, move |_, _| {
            let count = count.clone();
            let row = list_row("repo", "shop").menu(move |_| {
                let count = count.clone();
                menu().item(item("fetch", "Fetch").on_click(move |_, _| count.set(count.get() + 1)))
            });
            section("repos", "Repositories").rows([row])
        });
        cx.update(|w, cx| w.click("more", cx));
        settle(&mut cx);
        cx.update(|w, cx| w.click("fetch", cx));
        settle(&mut cx);
        assert_eq!(ran.get(), 1);
        cx.update(|w, cx| {
            assert!(w.try_find("fetch").is_none());
            w.right_click("repo", cx);
        });
        settle(&mut cx);
        cx.update(|w, cx| w.click("fetch", cx));
        assert_eq!(ran.get(), 2);
    }

    #[gpui_kit::test]
    fn a_tree_row_in_a_section_opens_by_arrow_and_right_left(cx: &mut TestAppContext) {
        let open = Rc::new(Cell::new(false));
        let now = open.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = now.clone();
            let row = list_row("repo", "web")
                .branch(1, Some(now.get()))
                .on_fold(move |to, window, _| {
                    set.set(to);
                    window.refresh();
                })
                .on_click(|_, _, _| {});
            section("acme", "acme").rows([row])
        });
        cx.update(|w, cx| w.within("repo").click("branch-fold", cx));
        assert!(open.get());
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["left"]);
        assert!(!open.get());
        press(&mut cx, &["right"]);
        assert!(open.get());
    }
}
