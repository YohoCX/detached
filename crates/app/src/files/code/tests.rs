use std::sync::Arc;

use detached_core::git::testutil::Sandbox;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;

#[gpui_kit::test]
fn compare_view_hiding_editor_does_not_spin_animation_frames(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        kit::init(cx);
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
    });
    let text = "line 1\nline 2\nline 3\nline 4\nline 5\n";
    let restored = ViewPosition {
        line: 3,
        column: 0,
        x: 0.,
        y: 0.,
    };
    for restore in [false, true] {
        let mut code = None;
        let window = cx.add_window(|w, cx| {
            code = Some(cx.entity());
            let mut c = Code::new(w, cx);
            c.set("notes.txt", Some(text), false, w, cx);
            c.set_editable(true, cx);
            c.open(true, cx);
            c.compare = Some(cx.new(|cx| DiffState::new(Mode::Split, cx)));
            if restore {
                c.restore(restored, cx);
            } else {
                c.reveal(3, 1, false, w, cx);
            }
            c
        });
        let Some(code) = code else {
            panic!("code view was not constructed");
        };
        let mut win = VisualTestContext::from_window(window.into(), cx);
        win.update(|w, cx| {
            w.render_frame(cx);
            let _ = w.simulate_next_frame(cx);
            w.render_frame(cx);
            assert_eq!(
                w.simulate_next_frame(cx),
                0,
                "restore={restore} kept requesting animation frames while compare hid editor"
            );
        });
        win.update(|_, cx| {
            code.update(cx, |c, cx| {
                c.compare = None;
                cx.notify();
            });
        });
        win.update(|w, cx| {
            w.render_frame(cx);
            let _ = w.simulate_next_frame(cx);
            w.render_frame(cx);
        });
        win.read(|cx| {
            let c = code.read(cx);
            assert!(c.center.is_none() && c.restored.is_none());
        });
    }
}
