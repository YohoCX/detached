//! Rows of the same facts under one head, which stays while they scroll.

use std::rc::Rc;

use gpui_kit::base::{
    Button as Base, Table as BaseTable, TableBody, TableCell, TableHead, TableHeader, TableRow,
};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};

use super::lines::Lines;
use crate::basis::{Icon, On, list, tiny};
use crate::controls::ring_inside;
use crate::theme::colors;
use crate::tokens::{HAIR, height, radius, space, width};

#[derive(Clone)]
pub struct Column {
    name: SharedString,
    letters: Option<usize>,
    right: bool,
}

/// Takes the room that is left, together with others like it.
pub fn col(name: impl Into<SharedString>) -> Column {
    Column {
        name: name.into(),
        letters: None,
        right: false,
    }
}

impl Column {
    /// As wide as so many letters.
    pub fn letters(mut self, n: usize) -> Self {
        self.letters = Some(n);
        self
    }

    /// Numbers stand at the right, digit under digit.
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    fn cell<S: Styled>(&self, cell: S) -> S {
        let cell = cell.flex().items_center().min_w_0().px(space::SM);
        let cell = match self.letters {
            Some(n) => cell.flex_none().w(width::letters(n)),
            None => cell.flex_1(),
        };
        if self.right { cell.justify_end() } else { cell }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// The least first.
    Up,
    Down,
}

type Cells = Rc<dyn Fn(usize, &mut Window, &mut App) -> Vec<AnyElement>>;
type Press = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Table {
    id: ElementId,
    label: SharedString,
    columns: Vec<Column>,
    count: usize,
    cells: Cells,
    sorted: Option<(usize, Sort)>,
    on_sort: Option<Press>,
    picked: Option<usize>,
    on_pick: Option<Press>,
}

/// `cells` gives those of a row, one for each column. The label is read out. Its rows are
/// `("line", n)`, the heads that sort are `("sort", n)`.
pub fn table(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    columns: impl IntoIterator<Item = Column>,
    count: usize,
    cells: impl Fn(usize, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> Table {
    Table {
        id: id.into(),
        label: label.into(),
        columns: columns.into_iter().collect(),
        count,
        cells: Rc::new(cells),
        sorted: None,
        on_sort: None,
        picked: None,
        on_pick: None,
    }
}

impl Table {
    pub fn sorted(mut self, column: usize, sort: Sort) -> Self {
        self.sorted = Some((column, sort));
        self
    }

    /// Lets the heads be pressed; gets the column.
    pub fn on_sort(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_sort = Some(Rc::new(f));
        self
    }

    pub fn picked(mut self, row: Option<usize>) -> Self {
        self.picked = row;
        self
    }

    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

/// A column's name, which sorts by it.
fn head(
    ix: usize,
    column: &Column,
    sorted: Option<Sort>,
    sort: Option<Press>,
    cx: &App,
) -> TableHead {
    let c = colors(cx);
    let place = column.cell(TableHead::new(("head", ix), ix + 1));
    let name = tiny(column.name.clone()).dim();
    let Some(sort) = sort else {
        return place.child(name);
    };
    let (mark, how) = match sorted {
        Some(Sort::Up) => (Some(Icon::Up), ", the least first"),
        Some(Sort::Down) => (Some(Icon::Down), ", the most first"),
        None => (None, ""),
    };
    let button = Base::new(("sort", ix))
        .accessibility_label(format!("Sort by {}{how}", column.name))
        .relative()
        .min_w_0()
        .h(height::tag())
        .px(space::XS)
        .mx(-space::XS)
        .gap(space::XS)
        .rounded(radius::XS)
        .cursor_pointer()
        .text_color(c.dim)
        .hover(|s| s.bg(c.fill))
        .focus_visible(|s| ring_inside(s, c))
        .on_click(move |_, window, cx| sort(ix, window, cx));
    // On the right the mark goes first, so that names stand over their numbers.
    place.child(match column.right {
        true => button.children(mark).child(name),
        false => button.child(name).children(mark),
    })
}

impl RenderOnce for Table {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let lines = Lines::of(self.id.clone(), self.count, self.picked, window, cx);
        let heads = self.columns.iter().enumerate().map(|(ix, column)| {
            let sorted = self.sorted.filter(|(by, _)| *by == ix).map(|(_, how)| how);
            head(ix, column, sorted, self.on_sort.clone(), cx)
        });
        let heads = TableRow::new("heads", 1)
            .flex()
            .h(height::row())
            .children(heads);
        let heads = TableHeader::new("head")
            .flex_none()
            .border_b(HAIR)
            .border_color(c.line())
            .child(heads);

        let width = self.columns.len();
        let rows = {
            let (lines, columns, cells) = (lines.clone(), self.columns, self.cells);
            let on_pick = self.on_pick.clone();
            move |ix, window: &mut Window, cx: &mut App| {
                let cells = cells(ix, window, cx).into_iter().zip(&columns).enumerate();
                let cells = cells.map(|(n, (cell, column))| {
                    column.cell(TableCell::new(("cell", n), n + 1)).child(cell)
                });
                let lines = lines.clone();
                TableRow::new(("line", ix), ix + 2)
                    .flex()
                    .w_full()
                    .items_center()
                    .h(height::row())
                    .rounded(radius::SM)
                    .aria_selected(self.picked == Some(ix))
                    .when(self.picked == Some(ix), |r| r.bg(On::Sheet.picked(c)))
                    .when(lines.read(cx).ringed(window) == Some(ix), |r| {
                        ring_inside(r, c).aria_active_descendant()
                    })
                    .when_some(on_pick.clone(), |r, pick| {
                        let hover = match self.picked == Some(ix) {
                            true => On::Sheet.picked(c),
                            false => On::Sheet.pointed(c),
                        };
                        (r.cursor_pointer().hover(move |s| s.bg(hover))).on_click(
                            move |_, window, cx| {
                                Lines::go(&lines, ix, cx);
                                pick(ix, window, cx);
                            },
                        )
                    })
                    .children(cells)
            }
        };
        let rows = list("lines", self.count, rows).track(&lines.read(cx).scroll);
        let body = TableBody::new("body")
            .flex()
            .flex_col()
            .flex_auto()
            .min_h_0()
            .child(rows);
        let body = match self.on_pick {
            Some(pick) => Lines::keyed(&lines, body, move |ix, w, cx| pick(ix, w, cx), cx),
            None => body,
        };
        BaseTable::new(self.id)
            .accessibility_label(self.label)
            .row_count(self.count + 1)
            .column_count(width)
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(space::XS)
            .child(heads)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, div, px};

    use super::*;
    use crate::basis::small;
    use crate::stage::{press, stage};

    #[gpui_kit::test]
    fn heads_stay_and_sort_and_rows_are_walked(cx: &mut TestAppContext) {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let log = ran.clone();
        let mut cx = stage(cx, move |_, _| {
            let (sort, pick) = (log.clone(), log.clone());
            let columns = [col("Model"), col("Tokens").letters(8).right()];
            let rows = table("models", "Models", columns, 1_000, |ix, _, _| {
                vec![
                    small(format!("m{ix}")).into_any_element(),
                    small("1").into_any_element(),
                ]
            });
            div().h(px(200.)).child(
                rows.sorted(1, Sort::Down)
                    .on_sort(move |n, _, _| sort.borrow_mut().push(("sort", n)))
                    .on_pick(move |n, _, _| pick.borrow_mut().push(("pick", n))),
            )
        });
        let head = cx.update(|w, cx| {
            assert!(w.try_find(("line", 100_usize)).is_none());
            w.focus_next(cx);
            w.find(("sort", 1_usize)).bounds()
        });
        press(&mut cx, &["enter", "tab", "tab"]);
        press(&mut cx, &["down", "enter", "end", "space"]);
        cx.update(|w, cx| {
            assert_eq!(w.find(("sort", 1_usize)).bounds(), head);
            assert!(w.try_find(("line", 0_usize)).is_none());
            w.click(("sort", 1_usize), cx);
        });
        assert_eq!(
            *ran.borrow(),
            [("sort", 0), ("pick", 1), ("pick", 999), ("sort", 1)]
        );
    }
}
