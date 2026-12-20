//! Holds terminal grid resizes while a divider drag or live window resize is in progress.

use std::time::Duration;

use gpui_kit::{Context, Pixels, Size, Task, Window};

use super::session::{Grid, Session};

const LIVE_RESIZE_SETTLE: Duration = Duration::from_millis(120);

#[derive(Default)]
pub(super) struct ResizeHold {
    window_size: Option<Size<Pixels>>,
    last_cell: Option<Size<Pixels>>,
    pending: Option<(Grid, Size<Pixels>)>,
    settle: Option<Task<()>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    ApplyNow,
    HoldDrag,
    HoldWindow,
    KeepHolding,
}

impl ResizeHold {
    fn decide(
        &mut self,
        grid: Grid,
        cell: Size<Pixels>,
        window_size: Size<Pixels>,
        dragging: bool,
    ) -> Decision {
        let first = self.window_size.is_none();
        let window_changed = self.window_size.replace(window_size) != Some(window_size);
        let cell_changed = self.last_cell.replace(cell) != Some(cell);
        if first || cell_changed {
            self.pending = None;
            self.settle = None;
            return Decision::ApplyNow;
        }
        if dragging {
            self.pending = Some((grid, cell));
            return Decision::HoldDrag;
        }
        if window_changed {
            self.pending = Some((grid, cell));
            return Decision::HoldWindow;
        }
        if self.settle.is_some() {
            self.pending = Some((grid, cell));
            return Decision::KeepHolding;
        }
        self.pending = None;
        Decision::ApplyNow
    }
}

impl Session {
    pub(super) fn measure_resize(
        &mut self,
        grid: Grid,
        cell: Size<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let win_size = window.viewport_size();
        let dragging = cx.has_active_drag();
        match self.resize_hold.decide(grid, cell, win_size, dragging) {
            Decision::ApplyNow => {
                if self.resize(grid, cell) {
                    cx.notify();
                }
            }
            Decision::HoldDrag => {
                self.resize_hold.settle = None;
            }
            Decision::KeepHolding => {}
            Decision::HoldWindow => {
                self.resize_hold.settle = Some(kernel::spawn_entity(cx, async move |this, cx| {
                    cx.background_executor().timer(LIVE_RESIZE_SETTLE).await;
                    let _ = this.update(cx, |s, cx| {
                        s.resize_hold.settle = None;
                        if cx.has_active_drag() {
                            return;
                        }
                        if let Some((grid, cell)) = s.resize_hold.pending.take()
                            && s.resize(grid, cell)
                        {
                            cx.notify();
                        }
                    });
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{px, size};

    use super::*;

    fn grid(cols: usize, rows: usize) -> Grid {
        Grid { cols, rows }
    }

    #[test]
    fn holds_during_drag_and_applies_once_drag_ends() {
        let mut hold = ResizeHold::default();
        let cell = size(px(8.), px(16.));
        let win = size(px(1200.), px(800.));

        assert_eq!(
            hold.decide(grid(80, 24), cell, win, false),
            Decision::ApplyNow
        );
        assert_eq!(
            hold.decide(grid(70, 24), cell, win, true),
            Decision::HoldDrag
        );
        assert_eq!(
            hold.decide(grid(60, 24), cell, win, true),
            Decision::HoldDrag
        );
        assert_eq!(hold.pending, Some((grid(60, 24), cell)));
        assert_eq!(
            hold.decide(grid(60, 24), cell, win, false),
            Decision::ApplyNow
        );
        assert_eq!(hold.pending, None);
    }

    #[test]
    fn holds_during_live_window_resize_and_keeps_timer_on_redraws() {
        let mut hold = ResizeHold::default();
        let cell = size(px(8.), px(16.));
        let w1 = size(px(1200.), px(800.));
        let w2 = size(px(1100.), px(800.));
        let w3 = size(px(1000.), px(800.));

        assert_eq!(
            hold.decide(grid(80, 24), cell, w1, false),
            Decision::ApplyNow
        );
        assert_eq!(
            hold.decide(grid(75, 24), cell, w2, false),
            Decision::HoldWindow
        );
        hold.settle = Some(Task::ready(()));
        assert_eq!(
            hold.decide(grid(70, 24), cell, w3, false),
            Decision::HoldWindow
        );
        // A redraw at the same window size must not reset the settle timer.
        assert_eq!(
            hold.decide(grid(70, 24), cell, w3, false),
            Decision::KeepHolding
        );
        // Changing font size (cell size) applies immediately.
        let bigger = size(px(10.), px(20.));
        assert_eq!(
            hold.decide(grid(56, 20), bigger, w3, false),
            Decision::ApplyNow
        );
        assert!(hold.settle.is_none());
    }
}
