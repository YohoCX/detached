use std::cell::Cell;
use std::rc::Rc;

use detached_core::git::testutil::Sandbox;
use gpui_kit::{AppContext, TestAppContext};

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
            s.on(Event::Title(Some(r"C:\bin\claude.exe".into())), cx);
            assert_eq!(s.tab_title(cx), "claude");
            s.on(Event::Title(Some("Retry payments".into())), cx);
            assert_eq!(s.tab_title(cx), "Retry payments");
        });
    });
}

#[gpui_kit::test]
fn a_console_named_by_its_program_keeps_the_shell_s_name(cx: &mut TestAppContext) {
    let session = cx.new(|cx| {
        let screen = Screen::new(None).unwrap();
        Session::with_screen(screen, PathBuf::new(), None, None, Task::ready(()), cx)
    });
    for (told, kept) in [
        ("C:\\WINDOWS\\System32\\cmd.EXE", None),
        ("vim", Some("vim")),
    ] {
        session.update(cx, |s, _| s.set_title(Some(told.into())));
        assert_eq!(
            session.read_with(cx, |s, _| s.title.clone()).as_deref(),
            kept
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
