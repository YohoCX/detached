//! The pages in the menu on the left, and how the person arranges them.

use crate::common::*;
use detached_app::pages::{self, HISTORY, TODAY, USAGE};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Bounds, ElementId, Pixels, SharedString, TestAppContext, VisualTestContext};
use kernel::ui_state;

fn row(id: &str) -> ElementId {
    SharedString::from(format!("page.{id}")).into()
}

fn put(id: &str) -> ElementId {
    SharedString::from(format!("page.put.{id}")).into()
}

fn bounds(app: &mut VisualTestContext, id: &str) -> Bounds<Pixels> {
    app.find(row(id)).unwrap().bounds()
}

/// Those of `ids` that are on screen, from the top.
fn order(app: &mut VisualTestContext, ids: &[&'static str]) -> Vec<&'static str> {
    let mut rows: Vec<_> = ids
        .iter()
        .filter_map(|id| Some((app.find(row(id))?.bounds().top(), *id)))
        .collect();
    rows.sort_by_key(|(top, _)| *top);
    rows.into_iter().map(|(_, id)| id).collect()
}

const USUAL: [&str; 5] = [TODAY, "repositories", "machines", HISTORY, USAGE];

#[gpui_kit::test]
fn rows_stay_in_place_and_open_nothing_while_the_menu_is_arranged(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("menu.more");
    let before = USUAL.map(|id| bounds(app, id));
    let first = order(app, &["issues", "docs", "processes"]);
    app.click("menu.customize");
    assert_eq!(USUAL.map(|id| bounds(app, id)), before);
    assert_eq!(order(app, &["issues", "docs", "processes"]), first);
    assert!(app.find(put(TODAY)).is_none(), "Home stays");
    for id in [HISTORY, "docs"] {
        app.click(row(id));
        assert!(app.update(|w, cx| pages::is_open(TODAY, w, cx)));
    }
    app.press("escape");
    assert!(app.find("menu.done").is_none());
    app.click(row(HISTORY));
    assert!(app.update(|w, cx| pages::is_open(HISTORY, w, cx)));
}

#[gpui_kit::test]
fn rows_are_dragged_and_moved_by_keys(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    act(app, "menu.customize");
    let [from, to] = [HISTORY, "repositories"].map(|id| bounds(app, id).center());
    app.update(|w, cx| w.drag(from, to, cx));
    settle(app);
    let moved = [TODAY, HISTORY, "repositories", "machines", USAGE];
    assert_eq!(order(app, &USUAL), moved);

    app.click(row(HISTORY));
    app.press("alt-up");
    assert_eq!(order(app, &USUAL), moved, "Home stays first");
    app.press("alt-down");
    app.press("alt-down");
    assert_eq!(order(app, &USUAL), USUAL);
    app.press("alt-up");
    app.click("menu.done");
    let kept = [TODAY, "repositories", HISTORY, "machines", USAGE];
    assert_eq!(order(app, &USUAL), kept);

    act(app, "menu.customize");
    app.click("menu.reset");
    assert_eq!(order(app, &USUAL), USUAL);
}

#[gpui_kit::test]
fn pages_go_behind_more_and_come_back(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    act(app, "menu.customize");
    app.click(put("machines"));
    app.click(put("docs"));
    // The pressed button is gone, and Escape is still heard.
    app.press("escape");
    let all = [TODAY, "repositories", "machines", HISTORY, "docs"];
    assert_eq!(order(app, &all), [TODAY, "repositories", HISTORY, "docs"]);
    act(app, "panel.machines");
    assert!(app.update(|w, cx| pages::is_open("machines", w, cx)));
}

#[gpui_kit::test]
fn with_nothing_behind_more_the_row_goes(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    act(app, "menu.customize");
    let behind = app.update(|_, cx| {
        let pages = pages::listed(cx).into_iter();
        let behind = pages.filter(|page| matches!(page.place, pages::Place::More(_)));
        behind.map(|page| page.id).collect::<Vec<_>>()
    });
    for id in behind {
        app.click(put(&id));
    }
    app.click("menu.done");
    assert!(app.find("menu.more").is_none());
    assert!(app.find("menu.customize").is_none());

    app.update(|w, cx| w.right_click(row(TODAY), cx));
    settle(app);
    assert!(app.find("keep").is_none(), "Home stays");
    app.press("escape");

    // Hidden, a page is in neither list until the menu is arranged; its key still opens it.
    app.update(|w, cx| w.right_click(row("docs"), cx));
    settle(app);
    app.click("hide");
    assert!(app.find(row("docs")).is_none());
    assert!(app.find("menu.more").is_none());
    act(app, "menu.customize");
    app.click(put("docs"));
    app.click("menu.done");
    assert!(app.find(row("docs")).is_some());

    app.update(|w, cx| w.right_click(row(TODAY), cx));
    settle(app);
    app.click("customize");
    assert!(app.find("menu.done").is_some());
    act(app, "panel.sessions");
    act(app, "panel.sessions");
    assert!(app.find("menu.done").is_none(), "a hidden menu is done");
}

#[gpui_kit::test]
fn the_palette_arranges_a_hidden_menu(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    act(app, "panel.sessions");
    assert!(app.find(row(TODAY)).is_none());
    act(app, "action.find");
    wait_until(app, |cx| cx.find("palette.query").is_some());
    app.input("Customize menu");
    wait_until(app, |cx| {
        let row = cx.find(("palette.row", 0usize));
        row.is_some_and(|row| row.label() == Some("Customize menu"))
    });
    app.press("enter");
    wait_until(app, |cx| cx.find("menu.done").is_some());
    app.press("escape");
    assert!(app.find("menu.done").is_none());
    assert!(app.find(row(TODAY)).is_some());
}

#[gpui_kit::test]
fn an_order_with_pages_that_are_gone_still_shows_the_rest(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| {
        ui_state::set("menu.order", ["history", "plugin.gone.tab", "machines"], cx);
        cx.refresh_windows();
    });
    settle(app);
    // Repositories went behind More in 0.11.2, which had no Usage to put away.
    assert_eq!(order(app, &USUAL), [TODAY, HISTORY, "machines", USAGE]);
}

#[gpui_kit::test]
fn a_repository_lights_its_list_in_the_menu(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let lit = |app: &mut VisualTestContext| app.find(row("repositories")).unwrap().selected();
    assert_eq!(lit(app), Some(false));
    let solo = app.sb.solo().display().to_string();
    app.update(|w, cx| {
        pages::open_page(pages::Page::of(pages::REPOSITORY, solo), w, cx);
    });
    settle(app);
    assert_eq!(lit(app), Some(true));
}
