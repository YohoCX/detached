use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Bounds, Pixels, Point, ScrollStrategy, TestAppContext, UniformListScrollHandle,
    VisualTestContext, div, px,
};

use super::*;
use crate::basis::{column, list};
use crate::controls::button;
use crate::patterns::sheet;
use crate::stage::{click_held, press, settle, stage};
use crate::tokens::space;

type Ran = Rc<RefCell<Vec<&'static str>>>;

fn sample(ran: &Ran) -> Menu {
    let does = |id: &'static str| {
        let ran = ran.clone();
        item(id, id).on_click(move |_, _| ran.borrow_mut().push(id))
    };
    menu()
        .group("Branch")
        .item(does("rename"))
        .item(does("merge").off(Some("Checks are running")))
        .line()
        .item(item("move", "Move to").inside(menu().item(does("up")).item(does("down"))))
        .item(does("delete").danger())
}

fn opened(cx: &mut TestAppContext) -> (VisualTestContext, Ran) {
    let ran = Ran::default();
    let log = ran.clone();
    let mut cx = stage(cx, move |_, _| {
        let log = log.clone();
        div()
            .flex()
            .child(menu_button(button("more", "More"), move |_| sample(&log)))
    });
    click_held(&mut cx, "more");
    (cx, ran)
}

fn shown(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.update(|w, _| w.try_find(id).is_some())
}

fn back_at_the_button(cx: &mut VisualTestContext) -> bool {
    cx.update(|w, _| w.find("more").focused() == Some(true))
}

#[gpui_kit::test]
fn arrows_pass_what_is_off_and_enter_acts(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    assert!(shown(&mut cx, "rename"));
    assert_eq!(cx.update(|w, _| w.find("more").expanded()), Some(true));
    press(&mut cx, &["down", "down", "down", "enter"]);
    assert_eq!(*ran.borrow(), ["delete"]);
    assert!(!shown(&mut cx, "rename"));
    assert!(back_at_the_button(&mut cx));
}

#[gpui_kit::test]
fn what_an_open_menu_offers_goes_with_the_app(cx: &mut TestAppContext) {
    let (known, ran) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let (now, run) = (known.clone(), ran.clone());
    let mut cx = stage(cx, move |_, _| {
        let (now, run) = (now.clone(), run.clone());
        menu_button(button("more", "More"), move |_| {
            let run = run.clone();
            let send = item("send", "Send").disabled(!now.get());
            // What came since waits for the next time it opens.
            let new = now.get().then(|| item("new", "New"));
            let rows = new.into_iter().fold(menu(), Menu::item);
            rows.item(send.on_click(move |_, _| run.set(true)))
        })
    });
    click_held(&mut cx, "more");
    known.set(true);
    cx.update(|w, cx| {
        w.refresh();
        w.render_frame(cx);
        w.click("send", cx);
    });
    assert!(ran.get());
}

#[gpui_kit::test]
fn what_an_open_submenu_offers_goes_with_the_app(cx: &mut TestAppContext) {
    let (known, ran) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let (now, run) = (known.clone(), ran.clone());
    let mut cx = stage(cx, move |_, _| {
        let (now, run) = (now.clone(), run.clone());
        menu_button(button("more", "More"), move |_| {
            let run = run.clone();
            let send = item("send", "Send").disabled(!now.get());
            let to = menu().item(send.on_click(move |_, _| run.set(true)));
            menu().item(item("to", "To").inside(to))
        })
    });
    click_held(&mut cx, "more");
    press(&mut cx, &["down", "right"]);
    known.set(true);
    cx.update(|w, cx| {
        w.refresh();
        w.render_frame(cx);
        w.click("send", cx);
    });
    assert!(ran.get());
}

#[test]
fn a_line_parts_only_what_is_there() {
    let lines = |m: Menu| m.rows.iter().filter(|r| matches!(r, Row::Line)).count();
    assert_eq!(lines(menu().line().item(item("a", "A"))), 0);
    assert_eq!(
        lines(
            menu()
                .item(item("a", "A"))
                .line()
                .line()
                .item(item("b", "B"))
        ),
        1
    );
}

#[gpui_kit::test]
fn what_an_item_names_is_closed_from_the_menu(cx: &mut TestAppContext) {
    let ran = Ran::default();
    let log = ran.clone();
    let mut cx = stage(cx, move |_, _| {
        let log = log.clone();
        menu_button(button("more", "More"), move |_| {
            let (open, close) = (log.clone(), log.clone());
            let file = item("file", "a.rs").on_click(move |_, _| open.borrow_mut().push("open"));
            menu().item(file.on_close(move |_, _| close.borrow_mut().push("close")))
        })
    });
    click_held(&mut cx, "more");
    cx.update(|w, cx| w.click(("close", 0_usize), cx));
    settle(&mut cx);
    assert_eq!(*ran.borrow(), ["close"]);
    assert!(!shown(&mut cx, "file"));
}

#[gpui_kit::test]
fn it_opens_from_the_keyboard_and_walks_around(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    press(&mut cx, &["escape"]);
    assert!(!shown(&mut cx, "rename") && back_at_the_button(&mut cx));
    press(&mut cx, &["down", "space"]);
    press(&mut cx, &["enter", "up", "enter"]);
    press(&mut cx, &["enter", "end", "home", "enter"]);
    assert_eq!(*ran.borrow(), ["rename", "delete", "rename"]);
}

#[gpui_kit::test]
fn an_item_that_is_off_does_nothing_and_says_it_is_off(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    cx.update(|w, _| {
        let merge = w.find("merge");
        assert_eq!(merge.disabled(), Some(true));
        assert_eq!(merge.description(), Some("Checks are running"));
        let one = w.find("rename").bounds().size.height;
        assert!(merge.bounds().size.height > one, "the reason has a line");
    });
    cx.update(|w, cx| w.click("merge", cx));
    settle(&mut cx);
    assert!(ran.borrow().is_empty() && shown(&mut cx, "merge"));
}

#[gpui_kit::test]
fn a_menu_inside_opens_by_arrow_and_by_pointer(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    press(&mut cx, &["down", "down", "right"]);
    assert!(shown(&mut cx, "up"));
    press(&mut cx, &["left"]);
    assert!(!shown(&mut cx, "up") && shown(&mut cx, "rename"));
    press(&mut cx, &["right", "escape"]);
    assert!(!shown(&mut cx, "up") && shown(&mut cx, "rename"));
    cx.update(|w, cx| w.hover("rename", cx));
    cx.update(|w, cx| w.hover("move", cx));
    settle(&mut cx);
    cx.update(|w, cx| w.click("down", cx));
    settle(&mut cx);
    assert_eq!(*ran.borrow(), ["down"]);
    assert!(!shown(&mut cx, "rename"));
}

#[gpui_kit::test]
fn a_click_elsewhere_only_closes_it(cx: &mut TestAppContext) {
    let (mut cx, ran) = opened(cx);
    cx.simulate_click(gpui_kit::point(px(600.), px(500.)), Default::default());
    settle(&mut cx);
    assert!(!shown(&mut cx, "rename") && ran.borrow().is_empty());
    assert!(back_at_the_button(&mut cx));
}

#[gpui_kit::test]
fn a_long_one_is_found_by_typing(cx: &mut TestAppContext) {
    let picked = Rc::new(Cell::new(0));
    let log = picked.clone();
    let mut cx = stage(cx, move |_, _| {
        let log = log.clone();
        menu_button(button("more", "More"), move |_| {
            (1..=40).fold(menu().group("Branches"), |m, n| {
                let log = log.clone();
                m.item(
                    item(("branch", n as usize), format!("feat/{n}"))
                        .on_click(move |_, _| log.set(n)),
                )
            })
        })
    });
    click_held(&mut cx, "more");
    press(&mut cx, &["up"]);
    let (last, list) = cx.update(|w, _| (w.find(("branch", 40_usize)), w.find(("menu", 0_usize))));
    assert!(
        last.bounds().bottom() <= list.bounds().bottom(),
        "the lit one is in view"
    );
    cx.update(|w, cx| w.input("t/2", cx));
    settle(&mut cx);
    cx.update(|w, _| {
        assert!(w.try_find(("branch", 21_usize)).is_some());
        assert!(w.try_find(("branch", 31_usize)).is_none());
    });
    press(&mut cx, &["down", "enter"]);
    assert_eq!(picked.get(), 20);
    assert!(back_at_the_button(&mut cx));
}

/// Where a menu and the one inside it stand, opened in each corner and at each edge.
fn placed(cx: &mut TestAppContext, by_pointer: bool) -> Vec<(Bounds<Pixels>, Bounds<Pixels>)> {
    let spots = [
        (0., 0.),
        (1., 0.),
        (0., 1.),
        (1., 1.),
        (0.5, 0.),
        (0.5, 1.),
        (0., 0.5),
        (1., 0.5),
    ];
    let spot = Rc::new(Cell::new(spots[0]));
    let at = spot.clone();
    let mut cx = stage(cx, move |window, _| {
        let room = window.viewport_size();
        let (x, y) = at.get();
        let button = button("more", "More");
        let make = |_: &mut App| sample(&Ran::default());
        let place = div()
            .absolute()
            .left((room.width - px(80.)) * x)
            .top((room.height - px(40.)) * y);
        match by_pointer {
            true => place.child(context_menu("menu", button, make)),
            false => place.child(menu_button(button, make)),
        }
    });
    let one = |to| {
        spot.set(to);
        cx.update(|w, cx| {
            w.render_frame(cx);
            if by_pointer {
                w.right_click("more", cx)
            } else {
                w.click("more", cx)
            }
        });
        settle(&mut cx);
        press(&mut cx, &["home", "down", "right"]);
        let found = cx.update(|w, _| {
            let room = Bounds::new(Default::default(), w.viewport_size());
            let [outer, inner] = [0_usize, 1].map(|n| w.find(("menu", n)).bounds());
            for menu in [outer, inner] {
                assert!(
                    menu.is_contained_within(&room),
                    "{to:?}: {menu:?} in {room:?}"
                );
            }
            assert!(
                !w.find("more").bounds().intersects(&outer) || by_pointer,
                "{to:?} is covered"
            );
            (outer, inner)
        });
        press(&mut cx, &["escape", "escape"]);
        found
    };
    spots.map(one).into()
}

#[gpui_kit::test]
fn near_every_edge_it_stays_in_the_window_and_off_its_button(cx: &mut TestAppContext) {
    let placed = placed(cx, false);
    let (outer, inner) = placed[3];
    assert!(
        inner.left() < outer.left(),
        "no room on the right: it opens on the left"
    );
}

#[gpui_kit::test]
fn at_the_pointer_it_stays_in_the_window_too(cx: &mut TestAppContext) {
    placed(cx, true);
}

#[gpui_kit::test]
fn an_enlarged_picture_moves_until_a_menu_is_in_sight(cx: &mut TestAppContext) {
    let mut cx = stage(cx, move |window, _| {
        let room = window.viewport_size();
        let button = menu_button(button("more", "More"), |_| sample(&Ran::default()));
        let place = div().absolute().left(room.width / 2. - px(60.));
        place.top(room.height / 2. - px(40.)).child(button)
    });
    cx.update(|w, _| w.magnify(2., Point::default()));
    settle(&mut cx);
    cx.update(|w, cx| w.click("more", cx));
    settle(&mut cx);
    press(&mut cx, &["home", "down", "right"]);
    settle(&mut cx);
    cx.update(|w, _| {
        let (by, at) = w.magnification();
        let seen = Bounds::new(at, w.viewport_size().map(|v| v / by));
        let inner = w.find(("menu", 1_usize)).bounds();
        assert!(inner.is_contained_within(&seen), "{inner:?} in {seen:?}");
    });
}

#[gpui_kit::test]
fn in_a_sheet_after_its_page_it_stays_at_its_button(cx: &mut TestAppContext) {
    let mut cx = stage(cx, move |_, _| {
        let more = menu_button(button("more", "More"), |_| sample(&Ran::default()));
        div()
            .child(div().h(px(700.)))
            .child(sheet("sheet", "Sheet", |_, _| {}).child(more))
    });
    cx.update(|w, cx| w.click("more", cx));
    settle(&mut cx);
    let [button, menu] = cx.update(|w, _| {
        let menu = w.find(("menu", 0_usize)).bounds();
        [w.find("more").bounds(), menu]
    });
    assert_eq!(menu.top() - button.bottom(), space::XS);
}

#[gpui_kit::test]
fn the_keyboard_comes_back_past_a_sheet_the_menu_opened(cx: &mut TestAppContext) {
    let open = Rc::new(Cell::new(false));
    let shown = open.clone();
    let mut cx = stage(cx, move |_, _| {
        let (show, hide) = (shown.clone(), shown.clone());
        let make = move |_: &mut App| {
            let show = show.clone();
            menu().item(item("finish", "Finish").on_click(move |_, _| show.set(true)))
        };
        (div().child(menu_button(button("more", "More"), make))).children(shown.get().then(|| {
            sheet("sheet", "Finish", move |window, _| {
                hide.set(false);
                window.refresh();
            })
        }))
    });
    click_held(&mut cx, "more");
    press(&mut cx, &["down", "enter"]);
    assert!(open.get());
    press(&mut cx, &["escape"]);
    assert!(!open.get());
    assert!(back_at_the_button(&mut cx));
}

#[gpui_kit::test]
fn the_menu_key_opens_the_menu_of_a_line_under_it_after_a_scroll_too(cx: &mut TestAppContext) {
    const LINE: Pixels = px(20.);
    const NONE: usize = usize::MAX;
    let (at, picked) = (Rc::new(Cell::new(1_usize)), Rc::new(Cell::new(None)));
    let (lit, log) = (at.clone(), picked.clone());
    let handle = UniformListScrollHandle::new();
    let scroll = handle.clone();
    let focus = cx.update(|cx| cx.focus_handle());
    let held = focus.clone();
    let kept = Spot::default();
    let mut cx = stage(cx, move |window, cx| {
        let (spot, at) = (kept.clone(), lit.get());
        let set = spot.clone();
        let rows = list("rows", 200, move |n, _, _| {
            let set = (n == at).then(|| set.clone());
            div()
                .id(("line", n))
                .test_support()
                .h(LINE)
                .when_some(set, |d, set| d.on_prepaint(move |b, _, _| set.set(b)))
        });
        let place = column()
            .h(px(100.))
            .ml(px(20.))
            .track_focus(&held)
            .child(rows.track(&scroll));
        let (scroll, log) = (scroll.clone(), log.clone());
        let make = move |_: &mut App| {
            if at == NONE {
                return menu();
            }
            scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            let log = log.clone();
            menu().item(item("copy", "Copy").on_click(move |_, _| log.set(Some(at))))
        };
        line_menu("menu", place, spot, make, window, cx)
    });
    cx.update(|w, cx| focus.focus(w, cx));
    settle(&mut cx);
    for (line, key) in [(1, "menu"), (3, "shift-f10"), (150, "menu")] {
        at.set(line);
        settle(&mut cx);
        press(&mut cx, &[key]);
        cx.update(|w, _| {
            let (line, menu) = (w.find(("line", line)), w.find(("menu", 0_usize)));
            let under = menu.bounds().top() - line.bounds().bottom();
            assert!(under >= px(0.) && under <= LINE, "{under:?} from its line");
            assert_eq!(menu.bounds().left(), line.bounds().left());
        });
        press(&mut cx, &["enter"]);
        assert_eq!(picked.take(), Some(line));
        assert!(cx.update(|w, _| focus.is_focused(w)));
    }
    at.set(NONE);
    settle(&mut cx);
    press(&mut cx, &["menu"]);
    assert!(cx.update(|w, _| w.try_find(("menu", 0_usize)).is_none() && focus.is_focused(w)));
}

#[gpui_kit::test]
fn a_menu_opens_at_a_point_without_a_place(cx: &mut TestAppContext) {
    let layer = Rc::new(RefCell::new(None));
    let mut cx = stage(cx, move |window, cx| {
        let mut layer = layer.borrow_mut();
        let layer = layer.get_or_insert_with(|| menu_layer(window, cx));
        div().size_full().child(layer.clone())
    });
    let ran = Ran::default();
    let at = gpui_kit::point(px(40.), px(60.));
    cx.update(|w, cx| show_menu(sample(&ran), at, w, cx));
    settle(&mut cx);
    let corner = cx.update(|w, _| w.find(("menu", 0_usize)).bounds().origin);
    assert_eq!(corner, at);
    cx.update(|w, cx| w.click("rename", cx));
    settle(&mut cx);
    assert_eq!(*ran.borrow(), ["rename"]);
    assert!(!shown(&mut cx, "rename"));
}

#[gpui_kit::test]
fn a_four_row_menu_fits_its_words_and_its_rows_have_no_gap(cx: &mut TestAppContext) {
    use crate::tokens::{HAIR, MENU, height, width};

    let mut cx = stage(cx, move |_, _| {
        div()
            .flex()
            .child(menu_button(button("short", "Effort"), |_| {
                menu()
                    .item(item("low", "Low"))
                    .item(item("medium", "Medium"))
                    .item(item("high", "High"))
                    .item(item("extra", "Extra"))
            }))
            .child(menu_button(button("wide", "How"), |_| {
                menu()
                    .item(item("auto", "On its own").about("asks only before what is dangerous"))
                    .item(item("ask", "Step by step").about("asks before each change and command"))
            }))
    });
    for text in [11., 13., 17.] {
        cx.update(|_, cx| {
            let mut theme = crate::theme::theme(cx).clone();
            theme.text = text;
            theme.install(cx);
        });
        settle(&mut cx);
        cx.update(|w, cx| w.click("short", cx));
        settle(&mut cx);
        let short_width = cx.update(|w, _| {
            let card = w.find(("menu", 0_usize)).bounds();
            let rows: Vec<_> = ["low", "medium", "high", "extra"]
                .into_iter()
                .map(|id| w.find(id).bounds())
                .collect();
            let row = height::menu_row();
            for r in &rows {
                assert_eq!(r.size.height, row, "text {text}: {r:?}");
            }
            for pair in rows.windows(2) {
                assert_eq!(pair[1].top(), pair[0].bottom(), "no gap at text {text}");
            }
            let expected = row * 4. + MENU * 2. + HAIR * 2.;
            assert!(
                (card.size.height - expected).abs() <= px(1.),
                "text {text}: {card:?} vs {expected:?}"
            );
            assert!(
                card.size.width <= width::menu_most(),
                "text {text}: {card:?}"
            );
            if text == 13. {
                assert!(card.size.width < px(200.), "fits its words: {card:?}");
            }
            card.size.width
        });
        press(&mut cx, &["escape"]);

        cx.update(|w, cx| w.click("wide", cx));
        settle(&mut cx);
        cx.update(|w, _| {
            let card = w.find(("menu", 0_usize)).bounds();
            let row = w.find("auto").bounds();
            assert_eq!(row.size.height, height::menu_row(), "text {text}");
            assert!(
                card.size.width > short_width && card.size.width <= width::menu_most(),
                "text {text}: {card:?} vs {short_width:?}"
            );
        });
        press(&mut cx, &["escape"]);
    }
}

#[gpui_kit::test]
fn a_submenu_searches_when_it_has_more_than_its_limit(cx: &mut TestAppContext) {
    let picked = Rc::new(Cell::new(0_usize));
    let log = picked.clone();
    let mut cx = stage(cx, move |_, _| {
        let log = log.clone();
        menu_button(button("more", "Models"), move |_| {
            let older = (1..=12).fold(menu().search_over(6), |m, n| {
                let log = log.clone();
                m.item(item(("older", n), format!("model-{n}")).on_click(move |_, _| log.set(n)))
            });
            menu()
                .item(item("top", "Latest"))
                .line()
                .item(item("older", "Older models").inside(older))
        })
    });
    click_held(&mut cx, "more");
    assert!(cx.update(|w, _| w.try_find("find").is_none()));
    press(&mut cx, &["down", "down", "right"]);
    assert!(cx.update(|w, _| w.try_find(("find", 1_usize)).is_some()));
    cx.update(|w, cx| w.input("model-11", cx));
    settle(&mut cx);
    cx.update(|w, _| {
        assert!(w.try_find(("older", 11_usize)).is_some());
        assert!(w.try_find(("older", 2_usize)).is_none());
    });
    press(&mut cx, &["enter"]);
    assert_eq!(picked.get(), 11);
    assert!(back_at_the_button(&mut cx));
}

/// A long menu with a short one inside its first line, and a long one inside the second.
fn found(cx: &mut TestAppContext) -> VisualTestContext {
    fn long(of: &'static str, menu: Menu) -> Menu {
        (0..12).fold(menu.search_over(6), |m, n: usize| {
            m.item(item((of, n), format!("{of}-{n}")))
        })
    }
    let mut cx = stage(cx, |_, _| {
        menu_button(button("more", "More"), |_| {
            let few = item("few", "Few").inside(menu().item(item("one", "One")));
            let many = item("many", "Many").inside(long("inner", menu()));
            long("line", menu().item(few).item(many))
        })
    });
    click_held(&mut cx, "more");
    cx
}

fn types(cx: &mut VisualTestContext, words: &str) {
    cx.update(|w, cx| w.input(words, cx));
    settle(cx);
}

#[gpui_kit::test]
fn the_keyboard_goes_into_a_short_menu_and_back_to_the_search(cx: &mut TestAppContext) {
    let mut cx = found(cx);
    types(&mut cx, "few");
    press(&mut cx, &["enter"]);
    assert!(shown(&mut cx, "one"));
    press(&mut cx, &["x"]);
    assert!(shown(&mut cx, "one"), "the search does not hear it");
    press(&mut cx, &["left"]);
    assert!(!shown(&mut cx, "one") && shown(&mut cx, "few"));
    types(&mut cx, "x");
    assert!(!shown(&mut cx, "few"), "the search hears it again");
}

#[gpui_kit::test]
fn a_pointer_that_passes_leaves_the_keyboard_in_the_search(cx: &mut TestAppContext) {
    let mut cx = found(cx);
    let has = |cx: &mut VisualTestContext, of: &'static str, n: usize| {
        cx.update(|w, _| w.try_find((of, n)).is_some())
    };
    cx.update(|w, cx| w.hover("many", cx));
    settle(&mut cx);
    assert!(has(&mut cx, "inner", 0));
    types(&mut cx, "line-1");
    assert!(!shown(&mut cx, "many"), "the first menu is searched");
    assert!(has(&mut cx, "line", 11) && !has(&mut cx, "line", 2));
}

#[test]
fn a_search_keeps_the_groups_of_what_it_finds() {
    let menu = menu()
        .item(item("all", "All repositories"))
        .group("shop")
        .item(item("shop-api", "api").place("main"))
        .item(item("shop-web", "web"))
        .line()
        .group("billing")
        .item(item("billing-api", "api"));
    let found = |typed: &str| {
        let name = |n: usize| match &menu.rows[n] {
            Row::Item(i) => i.id.to_string(),
            Row::Group(name) => name.to_string(),
            Row::Line => "-".into(),
        };
        menu.found(typed).into_iter().map(name).collect::<Vec<_>>()
    };
    assert_eq!(found("api"), ["shop", "shop-api", "billing", "billing-api"]);
    assert_eq!(found("shop/api"), ["shop", "shop-api"]);
    assert_eq!(found("main"), ["shop", "shop-api"]);
    assert_eq!(found("all"), ["all"]);
    assert_eq!(found("api shp"), ["shop", "shop-api"]);
    assert_eq!(found("").len(), 7);
}

#[gpui_kit::test]
fn a_long_place_gives_way_to_the_name_and_says_itself_in_a_tip(cx: &mut TestAppContext) {
    let branch = "feature/".to_owned() + &"payment-provider-".repeat(6);
    let place = branch.clone();
    let mut cx = stage(cx, move |_, _| {
        let place = place.clone();
        menu_button(button("more", "More"), move |_| {
            menu().item(item("repo", "billing-gateway").place(place.clone()))
        })
    });
    click_held(&mut cx, "more");
    let drawn = |cx: &mut VisualTestContext, words: &str| {
        cx.update(|w, _| {
            let all = texts(w).into_iter();
            all.filter(|t| t.visible() && t.text() == words)
                .map(|t| t.bounds())
                .collect::<Vec<_>>()
        })
    };
    let name = drawn(&mut cx, "billing-gateway")[0].size.width;
    let whole = cx.update(|w, _| {
        let style = w.text_style();
        crate::basis::long("billing-gateway", crate::tokens::text::small(), &style, w)
    });
    assert!(name >= whole.floor(), "{name:?} of {whole:?}");

    let cut = drawn(&mut cx, &branch)[0].center();
    cx.simulate_mouse_move(cut, None, Default::default());
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut cx);
    assert_eq!(
        drawn(&mut cx, &branch).len(),
        2,
        "in the row and in the tip"
    );
}
