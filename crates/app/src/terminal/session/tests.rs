use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::TestAppContext;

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
