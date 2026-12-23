use std::path::PathBuf;

use crate::common::*;
use detached_app::pages;
use detached_core::sessions::{self, MAIN};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    InputEvent, PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, TestAppContext,
    VisualTestContext, point, px, size,
};
use kernel::activity::Level;
use kernel::doc::Doc;
use kernel::ui_state;

fn row(id: &str) -> SharedString {
    format!("sessions.row.{id}").into()
}

fn wide(app: &mut VisualTestContext) {
    app.simulate_resize(size(px(1400.), px(900.)));
    settle(app);
}

fn width(app: &mut VisualTestContext, id: &'static str) -> Pixels {
    app.find(id).unwrap().bounds().size.width
}

/// The app with a mission of one worktree, whose commit is ready when `done`.
fn with_mission(cx: &mut TestAppContext, done: bool) -> (TestApp, String) {
    let mut id = String::new();
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        id = mission(sb, "api", "Renewal", done);
    });
    wide(&mut app);
    (app, id)
}

fn mission(sb: &Sandbox, name: &str, title: &str, done: bool) -> String {
    let main = repo(sb, name);
    sb.git(&main, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    let tree: PathBuf = sb.path(&format!("{name}-tree"));
    let at = tree.display().to_string();
    sb.git(&main, &["worktree", "add", "-qb", "work", &at]);
    if done {
        sb.commit(&tree, "work.txt", "done\n", "session work");
    }
    let ws = &sb.state.get_settings().workspaces[0].id;
    sessions::adopt(&sb.state, ws, title, &[at]).unwrap().id
}

#[gpui_kit::test]
fn the_menu_hides_and_comes_back_and_stays_as_left(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    assert!(app.find("rail").is_some_and(|menu| menu.visible()));
    assert!(app.find("menu.show").is_none());
    app.press("secondary-2");
    assert!(app.find("rail").is_none());
    app.click("menu.show");
    assert!(app.find("rail").is_some());
    app.click("menu.hide");
    assert!(app.find("rail").is_none());
    let hidden = app.update(|_, cx| ui_state::get::<bool>("menu.hidden", cx));
    assert_eq!(hidden, Some(true));
}

#[gpui_kit::test]
fn in_a_narrow_window_the_menu_slides_over_the_page_and_a_page_closes_it(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(860.), px(640.)));
    settle(app);
    assert!(app.find("rail").is_none());
    let page = app.find("shell.page").unwrap().bounds();
    app.click("menu.show");
    assert!(app.find("rail").is_some_and(|menu| menu.visible()));
    assert_eq!(app.find("shell.page").unwrap().bounds(), page);
    app.click("page.history");
    assert!(app.find("history.page").is_some());
    assert!(app.find("rail").is_none());
}

#[gpui_kit::test]
fn the_menu_opens_pages_and_back_returns(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    wide(app);
    let on = |app: &mut VisualTestContext, id: &'static str| {
        assert_eq!(app.find(id).unwrap().selected(), Some(true), "{id}");
    };
    on(app, "page.today");
    app.click("page.history");
    on(app, "page.history");
    app.click(row(MAIN));
    assert!(app.find("mission.page").is_some());
    assert!(app.find("history.page").is_none());
    act(app, "nav.back");
    on(app, "page.history");
    act(app, "nav.forward");
    assert!(app.find("mission.page").is_some());
}

#[gpui_kit::test]
fn pages_behind_more_unfold_and_tell_of_unread_events(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    assert!(app.find("page.events").is_none());
    app.click("menu.more");
    app.activity(|a, cx| a.record(Level::Warn, "low on space", cx));
    assert!(app.find("page.events").is_some());
    app.click("menu.more");
    assert!(app.find("page.events").is_none());
    act(app, "panel.events");
    assert!(
        app.find("page.events").is_some(),
        "the open page is in the menu"
    );
    let first = app.find(("events.row", 0usize)).unwrap();
    assert!(first.label().unwrap().contains("low on space"));
}

#[gpui_kit::test]
fn missions_stand_under_what_they_need(cx: &mut TestAppContext) {
    let mut ids = vec![];
    let app = &mut open_app_with(cx, |sb| {
        ids = vec![
            mission(sb, "api", "Quiet one", false),
            mission(sb, "web", "Ready one", true),
        ];
    });
    wide(app);
    let top = |app: &mut VisualTestContext, id: &str| {
        let row = app.find(row(id)).unwrap();
        assert!(row.visible());
        row.bounds().top()
    };
    wait_until(app, |app| top(app, &ids[1]) < top(app, &ids[0]));
    let about = SharedString::from(format!("sessions.about.{}", ids[1]));
    let about = app.find(about).unwrap();
    assert_eq!(about.label(), Some("work · 1 repo · Ready for review"));
    assert!(
        top(app, &ids[0]) < top(app, MAIN),
        "the checkouts stand last"
    );
}

#[gpui_kit::test]
fn a_mission_opens_with_its_chat_and_the_panel_beside_it(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    assert_eq!(app.find("title.session").unwrap().label(), Some("Renewal"));
    let repos = app.find("mission.repos").unwrap();
    assert_eq!(repos.label(), Some("api · work"));
    let chat = app.find("mission.chat").unwrap().bounds();
    let panel = app.find("mission.panel.sheet").unwrap().bounds();
    assert!((panel.size.width - px(348.)).abs() <= px(1.));
    assert!(chat.right() <= panel.left());

    app.click("mission.panel.hide");
    assert!(app.find("mission.panel.sheet").is_none());
    assert!(app.find("mission.chat").is_some());
    // Windows has no keys for it.
    match cfg!(windows) {
        true => act(app, "panel.rightRail"),
        false => app.press("secondary-alt-b"),
    }
    assert!(app.find("mission.panel.sheet").is_some());

    act(app, "session.chatOnly");
    assert!(app.find("mission.panel.sheet").is_none());
    assert!(app.find("rail").is_none());
    act(app, "session.chatOnly");
    assert!(app.find("mission.panel.sheet").is_some());
    assert!(app.find("rail").is_some());
}

#[gpui_kit::test]
fn the_panel_is_dragged_and_keeps_its_width(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.panel.sheet").is_some());
    let edge = app.find("mission.panel.sheet").unwrap().bounds();
    let from = point(edge.left(), edge.center().y);
    app.update(|w, cx| w.drag(from, from - point(px(100.), px(0.)), cx));
    settle(app);
    let dragged = width(app, "mission.panel.sheet");
    assert!((dragged - px(448.)).abs() <= px(2.), "{dragged:?}");
    app.click(row(MAIN));
    app.click(row(&id));
    assert_eq!(width(app, "mission.panel.sheet"), dragged);
}

#[gpui_kit::test]
fn the_panel_takes_the_page_or_the_window_and_gives_it_back(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    app.click("mission.panel.wide");
    assert!(app.find("mission.chat").is_none());
    assert!(app.find("rail").is_some());
    app.click("mission.toChat");
    assert!(app.find("mission.chat").is_some());

    act(app, "pane.maximize");
    assert!(app.find("rail").is_none());
    assert!(app.find("mission.chat").is_none());
    act(app, "pane.maximize");
    assert!(app.find("rail").is_some());
    assert!(app.find("mission.chat").is_some());
}

#[gpui_kit::test]
fn a_small_window_shows_the_chat_or_the_panel(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    app.simulate_resize(size(px(700.), px(640.)));
    settle(app);
    let shown = |app: &mut VisualTestContext| {
        ["mission.chat", "mission.panel.sheet"].map(|id| app.find(id).is_some())
    };
    assert_eq!(shown(app), [true, false]);
    app.click("mission.panel.hide");
    assert_eq!(shown(app), [false, true]);
    app.click("mission.toChat");
    assert_eq!(shown(app), [true, false]);
}

#[gpui_kit::test]
fn a_mission_is_renamed_where_its_name_stands(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("title.session").is_some());
    app.click("title.session");
    app.press("secondary-a");
    app.input("Invoices");
    app.press("enter");
    let named = |app: &mut VisualTestContext, id: SharedString| {
        app.find(id).and_then(|e| e.label().map(String::from))
    };
    wait_until(app, |app| {
        named(app, row(&id)).as_deref() == Some("Invoices")
    });
    let title = named(app, "title.session".into());
    assert_eq!(title.as_deref(), Some("Invoices"));

    app.click("title.session");
    app.input("Another");
    app.press("escape");
    let title = named(app, "title.session".into());
    assert_eq!(title.as_deref(), Some("Invoices"), "Esc keeps the name");
}

#[gpui_kit::test]
fn a_second_tool_stands_under_the_first_and_closes_before_the_panel(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.panel.sheet").is_some());
    app.workspace(|w, cx| w.show(Doc::SessionOverview, cx));
    act(app, "pane.splitDown");
    assert_eq!(pane_count(app), 2);
    act(app, "pane.close");
    assert_eq!(pane_count(app), 1);
    assert!(app.find("mission.panel.sheet").is_some());
    act(app, "pane.close");
    assert!(app.find("mission.panel.sheet").is_none());
    assert!(app.find("mission.chat").is_some());
}

#[gpui_kit::test]
fn the_background_is_chosen_at_the_foot_of_the_menu(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    app.click("menu.ground");
    assert!(app.find("background").is_some_and(|e| e.visible()));
    app.press("escape");
    assert!(app.find("background").is_none());
    assert!(app.update(|w, cx| pages::is_open(pages::TODAY, w, cx)));
}

fn sends(app: &mut VisualTestContext, event: impl InputEvent) {
    app.update(|w, cx| {
        w.dispatch_event(event.to_platform_input(), cx);
        w.render_frame(cx);
    });
    settle(app);
}

fn pinch(app: &mut VisualTestContext, position: Point<Pixels>, delta: f32) {
    let event = PinchEvent {
        position,
        delta,
        ..Default::default()
    };
    sends(app, event);
}

fn picture(app: &mut VisualTestContext) -> (f32, Point<Pixels>) {
    app.update(|w, _| w.magnification())
}

#[gpui_kit::test]
fn a_pinch_enlarges_the_picture_at_the_fingers_and_back(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    let before = app.find("menu.hide").unwrap().bounds();
    pinch(app, before.center(), 1.);
    let (by, at) = picture(app);
    assert!((1.9..2.1).contains(&by), "{by}");
    let after = app.find("menu.hide").unwrap().bounds();
    // The same size to the layout, the same place under the fingers.
    assert!((after.size.width - before.size.width).abs() < px(1.));
    let moved = after.center().map(|v| v * by) - before.center();
    assert!(
        moved.x.abs() < px(2.) && moved.y.abs() < px(2.),
        "{moved:?}"
    );
    assert!(at.x > px(0.) && at.y >= px(0.));

    app.click("menu.hide");
    assert!(
        app.find("rail").is_none(),
        "a click lands where it is drawn"
    );

    pinch(app, point(px(100.), px(100.)), -0.9);
    assert_eq!(picture(app), (1., Point::default()));
}

#[gpui_kit::test]
fn two_fingers_move_the_enlarged_picture_to_its_edge(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    let scroll = |app: &mut VisualTestContext, x: f32, y: f32| {
        let event = ScrollEvent {
            position: point(px(300.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        };
        sends(app, event);
    };
    scroll(app, 0., -50.);
    assert_eq!(picture(app), (1., Point::default()));
    pinch(app, Point::default(), 1.);
    scroll(app, -40., -10.);
    assert_eq!(picture(app).1, point(px(40.), px(10.)));
    scroll(app, -9000., 0.);
    let (by, at) = picture(app);
    assert_eq!(at.x, px(1400.) * (1. - 1. / by));

    app.press("secondary-0");
    assert_eq!(picture(app), (1., Point::default()));
}
