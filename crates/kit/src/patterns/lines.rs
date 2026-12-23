//! A long list walked with the keyboard. The list keeps the focus, for a row out of view is not
//! drawn and could not hold it.

use gpui_kit::{
    App, ElementId, Entity, FocusHandle, InteractiveElement, ScrollStrategy,
    UniformListScrollHandle, Window,
};

use crate::basis::list_keys;
use crate::controls::Spot;

pub(super) struct Lines {
    focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    at: usize,
    count: usize,
    /// Of the line it is at.
    pub spot: Spot,
}

impl Lines {
    /// Those of the list `id`, at the picked line until the keyboard comes. `focus` is given by the
    /// one who moves the keyboard there himself.
    pub fn of(
        id: ElementId,
        count: usize,
        picked: Option<usize>,
        focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let lines = window.use_keyed_state((id, "lines"), cx, |_, cx| Self {
            focus: focus.unwrap_or_else(|| cx.focus_handle().tab_stop(true)),
            scroll: UniformListScrollHandle::new(),
            at: 0,
            count,
            spot: Spot::default(),
        });
        lines.update(cx, |s, _| {
            let picked = picked.filter(|_| !s.focus.is_focused(window));
            s.at = picked.unwrap_or(s.at).min(count.saturating_sub(1));
            s.count = count;
        });
        lines
    }

    pub fn go(this: &Entity<Self>, to: usize, cx: &mut App) {
        this.update(cx, |s, cx| {
            s.at = to;
            s.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            cx.notify();
        });
    }

    /// The line that shows the keyboard is in the list.
    pub fn ringed(&self, window: &Window) -> Option<usize> {
        (self.focus.is_focused(window) && window.last_input_was_keyboard()).then_some(self.at)
    }

    /// `list` with the keys that walk its lines; Enter, Space and 1–9 `act` on the row.
    pub fn keyed<E: InteractiveElement>(
        this: &Entity<Self>,
        list: E,
        act: impl Fn(usize, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> E {
        let Self {
            focus, at, count, ..
        } = this.read(cx);
        let (at, lines) = (*at, this.clone());
        list_keys(at, *count, focus, move |to, _, cx| {
            Self::go(&lines, to, cx);
        })
        .on_run(act)
        .on(list.track_focus(focus))
    }

    pub fn at(&self) -> usize {
        self.at
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gpui_kit::{AppContext, Focusable, InteractiveElement, ParentElement, TestAppContext, div};

    use crate::basis::{filter_keys, list_keys};
    use crate::controls::{FieldState, field};
    use crate::stage::{press, stage};

    #[gpui_kit::test]
    fn list_keys_walk_jump_filter_preview_and_step_sections(cx: &mut TestAppContext) {
        let at = Rc::new(Cell::new(0usize));
        let ran = Rc::new(RefCell::new(Vec::new()));
        let looked = Rc::new(RefCell::new(Vec::new()));
        let (a_r, r_r, l_r) = (at.clone(), ran.clone(), looked.clone());
        let made = Rc::new(std::cell::OnceCell::new());
        let state = made.clone();
        let mut cx = stage(cx, move |window, cx| {
            let (focus, filter) = made.get_or_init(|| {
                let focus = cx.focus_handle().tab_stop(true);
                let filter = cx.new(|cx| FieldState::new(window, cx));
                window.focus(&focus, cx);
                (focus, filter)
            });
            let (a1, r1, l1) = (a_r.clone(), r_r.clone(), l_r.clone());
            let body = list_keys(a_r.get(), 6, focus, move |to, window, _| {
                a1.set(to);
                window.refresh();
            })
            .on_run(move |ix, _, _| r1.borrow_mut().push(ix))
            .on_look(move |ix, _, _| l1.borrow_mut().push(ix))
            .sections(vec![0, 2, 4])
            .filter(filter)
            .on(div().id("list").track_focus(focus));
            filter_keys(
                div().child(field("find", filter, "Filter")).child(body),
                filter,
                focus,
            )
        });
        let (focus, filter) = state.get().unwrap().clone();

        press(&mut cx, &["j", "j", "k"]);
        assert_eq!(at.get(), 1);
        press(&mut cx, &["tab"]);
        assert_eq!(at.get(), 2);
        press(&mut cx, &["shift-tab"]);
        assert_eq!(at.get(), 0);
        press(&mut cx, &["space"]);
        assert_eq!(*looked.borrow(), [0]);
        press(&mut cx, &["3"]);
        assert_eq!(at.get(), 2);
        assert_eq!(*ran.borrow(), [2]);
        press(&mut cx, &["enter"]);
        assert_eq!(*ran.borrow(), [2, 2]);

        press(&mut cx, &["a"]);
        cx.update(|w, cx| {
            assert_eq!(filter.read(cx).value(), "a");
            assert!(filter.focus_handle(cx).is_focused(w));
        });
        press(&mut cx, &["escape"]);
        cx.update(|w, cx| {
            assert_eq!(filter.read(cx).value(), "");
            assert!(filter.focus_handle(cx).is_focused(w));
        });
        press(&mut cx, &["backspace"]);
        cx.update(|w, _| assert!(focus.is_focused(w)));
    }
}
