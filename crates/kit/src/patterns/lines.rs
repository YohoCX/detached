//! A long list walked with the keyboard. The list keeps the focus, for a row out of view is not
//! drawn and could not hold it.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::actions::Confirm;
use gpui_kit::{
    App, Axis, ElementId, Entity, FocusHandle, InteractiveElement, Pixels, Point, ScrollStrategy,
    UniformListScrollHandle, Window,
};

use crate::basis::walks;

pub(super) struct Lines {
    focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    at: usize,
    count: usize,
    /// Under the line it is at, when that is drawn.
    pub under: Rc<Cell<Point<Pixels>>>,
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
            under: Rc::default(),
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

    /// `list` with the keys that walk its lines; Enter and Space `act` on the one it is at.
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
        let list = walks(list, Axis::Vertical, at, *count, move |to, _, cx| {
            Self::go(&lines, to, cx);
        });
        list.track_focus(focus)
            .on_action(move |_: &Confirm, window, cx| act(at, window, cx))
    }

    pub fn at(&self) -> usize {
        self.at
    }
}
