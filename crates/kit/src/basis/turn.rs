//! What turns while something runs.

use std::{mem, time::Duration, time::Instant};

use gpui_kit::{App, EntityId, Global, Task, Transformation, Window, percentage};

/// Twenty steps a second: enough for something so small.
const TICK: Duration = Duration::from_millis(50);

/// The views that turn something. One timer wakes them all, so many rings cost the frames of one.
struct Turning {
    since: Instant,
    views: Vec<EntityId>,
    /// Goes with the app.
    tick: Option<Task<()>>,
}

impl Global for Turning {}

/// How far something that goes round once in `period` has turned. Only a drawn view asks for the
/// next step, so a window that cannot be seen stands still.
pub(crate) fn turn(period: Duration, window: &Window, cx: &mut App) -> Transformation {
    if cx.reduce_motion() {
        return Transformation::default();
    }
    let now = cx.background_executor().now();
    if !cx.has_global::<Turning>() {
        cx.set_global(Turning {
            since: now,
            views: vec![],
            tick: None,
        });
    }
    let turning = cx.global_mut::<Turning>();
    let turned = (now - turning.since).as_millis() % period.as_millis();
    let view = window.current_view();
    if !turning.views.contains(&view) {
        turning.views.push(view);
        if turning.views.len() == 1 {
            let tick = cx.spawn(async move |cx| {
                cx.background_executor().timer(TICK).await;
                cx.update(|cx| {
                    for view in mem::take(&mut cx.global_mut::<Turning>().views) {
                        cx.notify(view);
                    }
                });
            });
            cx.global_mut::<Turning>().tick = Some(tick);
        }
    }
    Transformation::rotate(percentage(turned as f32 / period.as_millis() as f32))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui_kit::{ParentElement, TestAppContext, VisualTestContext, div};

    use super::*;
    use crate::basis::spinner;
    use crate::controls::{State, mark};
    use crate::stage::{settle, stage};
    use crate::theme::colors;

    #[gpui_kit::test]
    fn many_rings_cost_the_frames_of_one_and_stand_still_without_motion(cx: &mut TestAppContext) {
        let (rings, drawn) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let (wanted, count) = (rings.clone(), drawn.clone());
        let mut cx = stage(cx, move |_, cx| {
            count.set(count.get() + 1);
            let color = colors(cx).run;
            div()
                .children((0..wanted.get()).map(|_| spinner(color)))
                .children((0..wanted.get()).map(|_| mark(State::Running)))
        });
        let frames = |cx: &mut VisualTestContext| {
            settle(cx);
            drawn.set(0);
            for _ in 0..100 {
                cx.executor().advance_clock(Duration::from_millis(10));
                cx.run_until_parked();
            }
            drawn.get()
        };
        assert_eq!(frames(&mut cx), 0);
        for _ in 0..3 {
            rings.set(rings.get() + 1);
            cx.update(|window, _| window.refresh());
            cx.executor().advance_clock(Duration::from_millis(17));
            assert!((15..=20).contains(&frames(&mut cx)));
        }
        cx.deactivate_window();
        assert!(frames(&mut cx) >= 15, "another window has the focus");
        cx.update(|_, cx| cx.set_reduce_motion(true));
        assert!(frames(&mut cx) <= 1, "one step was on its way");
        assert_eq!(frames(&mut cx), 0);
    }
}
