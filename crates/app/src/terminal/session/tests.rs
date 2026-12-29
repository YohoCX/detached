use std::cell::Cell;
use std::rc::Rc;

use detached_core::git::testutil::Sandbox;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Entity, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, WindowOptions, div, point,
};
use tempfile::TempDir;

use super::*;

#[gpui_kit::test]
fn set_memory_skips_notify_when_rounded_mb_is_unchanged(cx: &mut TestAppContext) {
    let hits = Rc::new(Cell::new(0usize));
    let count = hits.clone();
    let (session, _obs) = cx.update(|cx| {
        let s = cx.new(|cx| {
            Session::with_screen(
                Screen::new(None).unwrap(),
                PathBuf::new(),
                None,
                None,
                Task::ready(()),
                cx,
            )
        });
        let obs = cx.observe(&s, move |_, _| count.set(count.get() + 1));
        (s, obs)
    });
    for (bytes, want_mb, want_hits) in [
        (Some(3 << 20), Some(3), 1),
        (Some((3 << 20) + (100 << 10)), Some(3), 1),
        (Some(4 << 20), Some(4), 2),
        (None, None, 3),
        (Some(0), None, 3),
    ] {
        session.update(cx, |s, cx| s.set_memory(bytes, cx));
        assert_eq!(session.read_with(cx, |s, _| s.memory), want_mb);
        assert_eq!(hits.get(), want_hits);
    }
}

#[gpui_kit::test]
fn fail_hosted_stops_and_clears_memory(cx: &mut TestAppContext) {
    let hits = Rc::new(Cell::new(0usize));
    let count = hits.clone();
    let (session, _obs) = cx.update(|cx| {
        let s = cx.new(|cx| {
            let mut s = Session::with_screen(
                Screen::new(None).unwrap(),
                PathBuf::new(),
                None,
                None,
                Task::ready(()),
                cx,
            );
            s.hosted = Some(Hosted::default());
            s.memory = Some(14);
            s._memory = Some(Task::ready(()));
            s
        });
        let obs = cx.observe(&s, move |_, _| count.set(count.get() + 1));
        (s, obs)
    });
    session.update(cx, |s, cx| s.fail_hosted("broker gone".into(), cx));
    session.read_with(cx, |s, _| {
        assert!(s.ended);
        assert!(!s.polling_memory());
        assert_eq!(s.memory, None);
        assert_eq!(s.host_status(), Some("broker gone"));
    });
    assert_eq!(hits.get(), 1);
}

#[gpui_kit::test]
fn what_waits_for_the_shell_has_a_bound_and_goes_when_it_never_comes(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
        let screen = Screen::new(None).unwrap();
        let session = cx.new(|cx| {
            let mut s =
                Session::with_screen(screen, PathBuf::new(), None, None, Task::ready(()), cx);
            s.hosted = Some(Hosted {
                held: Some(vec![]),
                ..Hosted::default()
            });
            s
        });
        session.update(cx, |s, cx| {
            assert!(s.write(vec![b'a'; pty::INPUT_BYTES], cx));
            assert!(!s.write(vec![b'b'], cx));
            assert!(s.takes_input());
            s.fail_hosted("The shell is gone".into(), cx);
            assert!(!s.takes_input() && !s.write(vec![b'c'], cx));
        });
    });
}

#[gpui_kit::test]
fn large_paste_chunks_queues_later_input_and_stops_on_close(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
        let (screen, _io) = Screen::local().unwrap();
        let session = cx.new(|cx| {
            let s = Session::with_screen(screen, PathBuf::new(), None, None, Task::ready(()), cx);
            super::super::lock(&s.term).advance(b"\x1b[?2004h");
            s
        });
        let body = "a".repeat(pty::INPUT_BYTES + 40 * 1024);
        cx.write_to_clipboard(ClipboardItem::new_string(body));
        session.update(cx, |s, cx| {
            s.paste(cx);
            s.input(b"after".to_vec(), cx);
            assert!(s._drain_input.is_some());
            assert_eq!(s.pending_input.len(), 2);
            assert!(s.pending_input[0].ends_with(b"\x1b[201~"));
            assert_eq!(s.pending_input[1], b"after");
        });
        assert!(
            kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .is_empty()
        );
        session.update(cx, |s, cx| {
            s.close(cx);
            assert!(s.pending_input.is_empty());
            assert!(s._drain_input.is_none());
        });
    });
}

#[gpui_kit::test]
fn a_console_named_by_its_program_keeps_our_name(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
        let screen = Screen::new(None).unwrap();
        let session = cx.new(|cx| {
            let program = Some("claude".into());
            Session::with_screen(screen, PathBuf::new(), program, None, Task::ready(()), cx)
        });
        session.update(cx, |s, cx| {
            s.on(Event::Title(Some(r"C:\bin\claude.EXE".into())), cx);
            assert_eq!(s.tab_title(cx), "claude");
            s.on(Event::Title(Some("Retry payments".into())), cx);
            assert_eq!(s.tab_title(cx), "Retry payments");
        });
    });
}

struct Frame(Entity<Session>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(kit::tokens::height::head()).w_full())
            .child(div().flex_1().min_h_0().child(self.0.clone()))
    }
}

fn mount_session(cx: &mut TestAppContext) -> (TempDir, Entity<Session>, VisualTestContext) {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    let (session, window) = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.set_global(kit::Theme::default());
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
        let session = cx.new(|cx| {
            let mut s = Session::with_screen(
                Screen::new(None).unwrap(),
                PathBuf::new(),
                None,
                None,
                Task::ready(()),
                cx,
            );
            s.docked = true;
            s
        });
        let window = cx
            .open_window(WindowOptions::default(), |_, cx| {
                cx.new(|_| Frame(session.clone()))
            })
            .unwrap();
        (session, window)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.update(|w, cx| {
        w.refresh();
        w.render_frame(cx);
    });
    (dir, session, vcx)
}

#[gpui_kit::test]
fn links_after_grapheme_clusters_align_with_screen_columns(cx: &mut TestAppContext) {
    let (_dir, session, mut vcx) = mount_session(cx);
    let cases = [
        ("👍🏽", "https://example.invalid/skin", "h"),
        ("👨‍👩‍👧‍👦", "https://example.invalid/zwj", "h"),
        ("🏳️‍🌈", "https://example.invalid/flag", "h"),
        ("🇺🇸", "https://example.invalid/us", "h"),
        ("⚠️", "/tmp/warn.rs:7", "/"),
    ];
    let text: String = cases
        .iter()
        .map(|(emoji, link, _)| format!("{emoji} {link}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    session.update(&mut vcx, |s, _| {
        super::super::lock(&s.term).advance(text.as_bytes());
    });
    vcx.update(|w, cx| {
        w.refresh();
        w.render_frame(cx);
    });
    let mut screen_cols = vec![None; cases.len()];
    session.read_with(&vcx, |s, _| {
        super::super::lock(&s.term).screen(|c| {
            if let Some((_, _, first)) = cases.get(c.row)
                && screen_cols[c.row].is_none()
                && c.text == *first
            {
                screen_cols[c.row] = Some(c.col);
            }
        });
        assert_eq!(s.links.len(), cases.len(), "{:?}", s.links);
        for (row, ((_, link, _), found)) in cases.iter().zip(&s.links).enumerate() {
            let expected = screen_cols[row].expect("link start on screen");
            assert_eq!(found.display, *link);
            assert_eq!(
                found.spans,
                vec![super::super::links::LinkSpan {
                    row: row as u16,
                    col: expected as u16,
                    len: link.len() as u16,
                }],
                "row {row} ({link})"
            );
        }
    });
}

#[gpui_kit::test]
fn mouse_release_outside_finishes_drag_for_every_button(cx: &mut TestAppContext) {
    let (_dir, session, mut vcx) = mount_session(cx);
    session.update(&mut vcx, |s, _| {
        super::super::lock(&s.term).advance(b"alpha beta\r\ngamma delta");
    });
    vcx.update(|w, cx| {
        let focus = session.read(cx).focus.clone();
        w.focus(&focus, cx);
        w.refresh();
        w.render_frame(cx);
    });
    let (bounds, cell) = session.read_with(&vcx, |s, _| s.layout.unwrap());
    let at =
        |row: f32, col: f32| bounds.origin + point(cell.width * col, cell.height * (row + 0.5));
    let outside = point(at(0., 5.5).x, kit::tokens::space::SM);
    assert!(!bounds.contains(&outside));

    vcx.simulate_mouse_move(at(0., 0.1), None, Modifiers::none());
    vcx.simulate_mouse_down(at(0., 0.1), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(at(0., 5.5), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
    assert!(!session.read_with(&vcx, |s, _| s.pressed));
    let selected = session.read_with(&vcx, |s, _| {
        super::super::lock(&s.term).selection_to_string()
    });
    assert!(
        selected.as_deref().is_some_and(|t| t.contains("alpha")),
        "{selected:?}"
    );

    vcx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(at(1., 3.5), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(at(1., 3.5), MouseButton::Left, Modifiers::none());
    assert_eq!(
        session.read_with(&vcx, |s, _| {
            super::super::lock(&s.term).selection_to_string()
        }),
        selected
    );

    session.update(&mut vcx, |s, _| {
        super::super::lock(&s.term).advance(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    });
    for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
        vcx.update(|w, cx| {
            let focus = session.read(cx).focus.clone();
            w.focus(&focus, cx);
            w.refresh();
            w.render_frame(cx);
        });
        vcx.simulate_mouse_move(at(0., 1.5), None, Modifiers::none());
        vcx.simulate_mouse_down(at(0., 1.5), button, Modifiers::none());
        assert_eq!(session.read_with(&vcx, |s, _| s.reported), Some(button));
        vcx.simulate_mouse_move(outside, button, Modifiers::none());
        vcx.simulate_mouse_up(outside, button, Modifiers::none());
        assert_eq!(session.read_with(&vcx, |s, _| s.reported), None);
        vcx.simulate_mouse_down(outside, button, Modifiers::none());
        vcx.simulate_mouse_move(at(0., 1.5), button, Modifiers::none());
        vcx.simulate_mouse_up(at(0., 1.5), button, Modifiers::none());
        assert_eq!(session.read_with(&vcx, |s, _| s.reported), None);

        vcx.update(|w, cx| {
            w.blur(cx);
            w.refresh();
            w.render_frame(cx);
        });
        vcx.simulate_mouse_move(at(0., 1.5), None, Modifiers::none());
        vcx.simulate_mouse_down(at(0., 1.5), button, Modifiers::none());
        assert_eq!(session.read_with(&vcx, |s, _| s.focus_click), Some(button));
        vcx.simulate_mouse_move(outside, button, Modifiers::none());
        vcx.simulate_mouse_up(outside, button, Modifiers::none());
        assert_eq!(
            session.read_with(&vcx, |s, _| s.focus_click),
            None,
            "{button:?}"
        );
    }
}

#[gpui_kit::test]
fn a_tab_names_the_program_in_front_and_not_the_title_of_the_prompt(cx: &mut TestAppContext) {
    let session = cx.new(|cx| {
        let screen = Screen::new(None).unwrap();
        let mut s = Session::with_screen(screen, PathBuf::new(), None, None, Task::ready(()), cx);
        s.set_title(Some("me@computer".into()));
        s.work = Some(Work::Front(Some("npm".into())));
        s
    });
    let named = |cx: &TestAppContext| session.read_with(cx, |s, _| s.running_command());
    assert_eq!(named(cx).as_deref(), Some("npm"));
    session.update(cx, |s, _| s.work = Some(Work::Front(None)));
    assert_eq!(named(cx).as_deref(), Some("me@computer"));
}
