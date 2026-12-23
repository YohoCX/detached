use std::cell::RefCell;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyView, TestAppContext, VisualTestContext};

use super::*;
use crate::stage::{click_held, press, settle, stage};

type Ran = Rc<RefCell<Vec<String>>>;

/// Branches in two groups, `old` off; Right goes into a branch.
fn branches(ran: &Ran) -> Level {
    let ran = ran.clone();
    level("Branches", "Find a branch", move |typed, _| {
        let mut lines = Vec::new();
        for (name, all) in [
            ("Local", ["main", "old"]),
            ("Remote", ["origin/main", "origin/x"]),
        ] {
            let found: Vec<_> = all.into_iter().filter(|b| b.contains(typed)).collect();
            if !found.is_empty() {
                lines.push(group(name));
            }
            lines.extend(found.into_iter().map(|b| {
                let (ran, inner) = (ran.clone(), ran.clone());
                line(b)
                    .off((b == "old").then_some("Gone"))
                    .on_pick(move |_, _| ran.borrow_mut().push(b.into()))
                    .inside(move |_| {
                        let ran = inner.clone();
                        level(b, "Do", move |_, _| {
                            let ran = ran.clone();
                            let act = move |_: &mut Window, _: &mut App| {
                                ran.borrow_mut().push(format!("delete {b}"))
                            };
                            vec![line("Delete").on_pick(act)]
                        })
                    })
            }));
        }
        lines
    })
}

fn opened(cx: &mut TestAppContext) -> (VisualTestContext, Ran) {
    let (ran, open) = (Ran::default(), Rc::new(RefCell::new(None::<AnyView>)));
    let (log, shown) = (ran.clone(), open.clone());
    let mut cx = stage(cx, move |_, _| {
        let (log, open) = (log.clone(), shown.clone());
        div()
            .child(button("open", "Open").on_click(move |_, window, cx| {
                let close = open.clone();
                let chooser = cx.new(|cx| {
                    let close = move |window: &mut Window, _: &mut App| {
                        close.take();
                        window.refresh();
                    };
                    Chooser::new("chooser", branches(&log), "", close, window, cx)
                });
                *open.borrow_mut() = Some(chooser.into());
                window.refresh();
            }))
            .children(shown.borrow().clone())
    });
    click_held(&mut cx, "open");
    (cx, ran)
}

fn lit(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|w, _| {
        let all = w.elements();
        let lit = all.iter().find(|e| e.selected() == Some(true));
        lit.and_then(|e| e.label().map(String::from))
    })
}

#[gpui_kit::test]
fn the_first_is_lit_and_the_arrows_pass_names_and_what_is_off(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    assert_eq!(lit(&mut cx).as_deref(), Some("main"));
    press(&mut cx, &["down"]);
    assert_eq!(lit(&mut cx).as_deref(), Some("origin/main"));
    press(&mut cx, &["down", "ctrl-n", "ctrl-p", "tab"]);
    assert_eq!(lit(&mut cx).as_deref(), Some("main"));
    press(&mut cx, &["shift-tab", "enter"]);
    assert_eq!(*ran.borrow(), ["origin/main"]);
    cx.update(|w, _| {
        assert!(w.try_find("chooser").is_none());
        assert_eq!(w.find("open").focused(), Some(true));
    });
}

#[gpui_kit::test]
fn right_goes_in_and_left_comes_back_to_the_same_row_and_words(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    cx.update(|w, cx| w.input("orig", cx));
    press(&mut cx, &["down", "right"]);
    assert_eq!(lit(&mut cx).as_deref(), Some("Delete"));
    press(&mut cx, &["left"]);
    assert_eq!(lit(&mut cx).as_deref(), Some("origin/x"));
    press(&mut cx, &["right", "backspace", "right", "enter"]);
    assert_eq!(*ran.borrow(), ["delete origin/x"]);
}

#[gpui_kit::test]
fn a_digit_picks_and_nothing_found_does_nothing(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    cx.update(|w, cx| w.input("zzz", cx));
    press(&mut cx, &["down", "enter"]);
    cx.update(|w, _| assert!(w.try_find("chooser.none").is_some()));
    press(&mut cx, &["escape"]);
    cx.update(|w, cx| {
        assert!(w.try_find("chooser").is_none());
        w.click("open", cx);
    });
    settle(&mut cx);
    press(&mut cx, &["secondary-1"]);
    assert_eq!(*ran.borrow(), ["main"]);
}

#[gpui_kit::test]
fn separator_is_skipped_and_right_left_and_alt_enter_run_row_hooks(cx: &mut TestAppContext) {
    let ran = Ran::default();
    let log = ran.clone();
    let open = Rc::new(RefCell::new(None::<AnyView>));
    let shown = open.clone();
    let mut cx = stage(cx, move |_, _| {
        let (log, open) = (log.clone(), shown.clone());
        div()
            .child(button("open", "Open").on_click(move |_, window, cx| {
                let close = open.clone();
                let log = log.clone();
                let first = level("Items", "Find", move |_, _| {
                    let (r, l, m) = (log.clone(), log.clone(), log.clone());
                    vec![
                        line("Host")
                            .section_start()
                            .on_right(move |_, _| r.borrow_mut().push("right".into()))
                            .on_left(move |_, _| l.borrow_mut().push("left".into()))
                            .on_menu(move |_, _, _| m.borrow_mut().push("menu".into())),
                        separator(),
                        line("Connect").section_start(),
                    ]
                });
                let chooser = cx.new(|cx| {
                    let close = move |window: &mut Window, _: &mut App| {
                        close.take();
                        window.refresh();
                    };
                    Chooser::new("chooser", first, "", close, window, cx)
                });
                *open.borrow_mut() = Some(chooser.into());
                window.refresh();
            }))
            .children(shown.borrow().clone())
    });
    click_held(&mut cx, "open");
    assert_eq!(lit(&mut cx).as_deref(), Some("Host"));
    press(&mut cx, &["right", "left", "alt-enter", "down"]);
    assert_eq!(lit(&mut cx).as_deref(), Some("Connect"));
    assert_eq!(*ran.borrow(), ["right", "left", "menu"]);
}
