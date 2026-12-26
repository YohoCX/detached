use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::{appearance, pages, settings};
use detached_core::sessions::{self, MAIN};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    InputEvent, PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, TestAppContext,
    TouchPhase, VisualTestContext, point, px, size,
};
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

/// The mission's page with its panel, which a new mission has hidden.
fn open_panel(app: &mut TestApp, id: &str) {
    app.click(row(id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    if app.find("mission.panel.sheet").is_none() {
        app.click("mission.panel.hide");
    }
    assert!(app.find("mission.panel.sheet").is_some());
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
    app.click("menu.hide");
    assert!(app.find("rail").is_none());
    app.click("menu.show");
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
    open_all(app);
    assert!(app.find("mission.page").is_some());
    assert!(app.find("history.page").is_none());
    act(app, "nav.back");
    on(app, "page.history");
    act(app, "nav.forward");
    assert!(app.find("mission.page").is_some());
}

#[gpui_kit::test]
fn pages_behind_more_unfold_and_stay_visible_when_open(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    assert!(app.find("page.pipelines").is_none());
    app.click("menu.more");
    assert!(app.find("page.pipelines").is_some());
    app.click("menu.more");
    assert!(app.find("page.pipelines").is_none());
    act(app, "panel.pipelines");
    assert!(
        app.find("page.pipelines").is_some(),
        "the open page is in the menu"
    );
}

#[gpui_kit::test]
fn missions_stand_newest_first_with_ready_counted_in_the_head(cx: &mut TestAppContext) {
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
    wait_until(app, |app| {
        app.find("missions.filter.ready")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Ready 1")
    });
    assert!(top(app, &ids[1]) < top(app, &ids[0]));
    let about = SharedString::from(format!("sessions.about.{}", ids[1]));
    let about = app.find(about).unwrap();
    assert_eq!(about.label(), Some("work · 1 repo · Ready for review"));
    assert!(app.find(row(MAIN)).is_none(), "no one began it");
}

/// Writes `file` in the mission's worktree and waits until the app knows.
fn change(app: &mut TestApp, file: &str) {
    let tree = app.sb.path("api-tree");
    std::fs::write(tree.join(file), "new\n").unwrap();
    let tree = tree.display().to_string();
    app.update(|_, cx| kernel::invalidate::status(cx, &tree).detach());
    let known = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let status = kernel::repo::Repo::get(cx, &tree).and_then(|r| r.status());
            status.is_some_and(|s| s.changes.iter().any(|c| c.path == file))
        })
    };
    wait_until(app, known);
    settle(app);
}

#[gpui_kit::test]
fn the_panel_of_a_new_mission_comes_once_with_its_first_change(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    let panel = |app: &mut VisualTestContext| app.find("mission.panel.sheet").is_some();
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    settle(app);
    assert!(!panel(app), "nothing is in it yet");
    app.input("half a thought");

    app.click("mission.more");
    change(app, "one.txt");
    wait_until(app, panel);
    assert!(app.find("archive").is_some(), "the open menu stays");
    app.press("escape");
    assert!(app.find("archive").is_none());
    app.input(", and the rest");
    let typed = crate::chat::try_composer(app).unwrap();
    assert_eq!(typed.value(), Some("half a thought, and the rest"));

    app.click("mission.panel.hide");
    change(app, "two.txt");
    assert!(!panel(app), "the person closed it");
    app.click("page.today");
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    settle(app);
    assert!(!panel(app), "the mission keeps it closed");
}

#[gpui_kit::test]
fn a_panel_the_person_opened_or_closed_does_not_move_by_itself(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    let panel = |app: &mut VisualTestContext| app.find("mission.panel.sheet").is_some();
    app.click(row(&id));
    wait_until(app, |app| app.find("mission.chat").is_some());
    act(app, "panel.changes");
    assert!(panel(app), "what is opened in it is seen");
    app.click("mission.panel.hide");
    change(app, "one.txt");
    assert!(!panel(app));
}

#[gpui_kit::test]
fn a_mission_opens_with_its_chat_and_the_panel_beside_it(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    open_panel(app, &id);
    assert_eq!(app.find("title.session").unwrap().label(), Some("Renewal"));
    let repos = app.find("mission.repos").unwrap();
    assert_eq!(repos.label(), Some("api · work"));
    let chat = app.find("mission.chat").unwrap().bounds();
    let panel = app.find("mission.panel.sheet").unwrap().bounds();
    assert!((panel.size.width - px(428.)).abs() <= px(1.));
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
    open_panel(app, &id);
    let edge = app.find("mission.panel.sheet").unwrap().bounds();
    let from = point(edge.left(), edge.center().y);
    app.update(|w, cx| w.drag(from, from - point(px(100.), px(0.)), cx));
    settle(app);
    let dragged = width(app, "mission.panel.sheet");
    assert!((dragged - px(528.)).abs() <= px(2.), "{dragged:?}");
    open_all(app);
    app.click(row(&id));
    assert_eq!(width(app, "mission.panel.sheet"), dragged);
}

#[gpui_kit::test]
fn the_panel_is_dragged_narrow_in_a_wide_window(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.simulate_resize(size(px(1900.), px(900.)));
    open_panel(app, &id);
    let edge = app.find("mission.panel.sheet").unwrap().bounds();
    assert!(edge.size.width > px(700.), "takes the chat's empty sides");
    let from = point(edge.left(), edge.center().y);
    app.update(|w, cx| w.drag(from, point(edge.right() - px(400.), from.y), cx));
    settle(app);
    let dragged = width(app, "mission.panel.sheet");
    assert!((dragged - px(400.)).abs() <= px(2.), "{dragged:?}");
}

#[gpui_kit::test]
fn the_panel_takes_the_page_or_the_window_and_gives_it_back(cx: &mut TestAppContext) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    open_panel(app, &id);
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
    open_panel(app, &id);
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

#[gpui_kit::test]
fn shrinking_an_enlarged_window_clamps_the_picture_offset(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    pinch(app, Point::default(), 1.);
    let event = ScrollEvent {
        position: point(px(300.), px(200.)),
        delta: ScrollDelta::Pixels(point(px(-9000.), px(-9000.))),
        ..Default::default()
    };
    sends(app, event);
    let (by, at) = picture(app);
    assert_eq!(
        at,
        point(px(1400.) * (1. - 1. / by), px(900.) * (1. - 1. / by))
    );

    app.simulate_resize(size(px(900.), px(600.)));
    settle(app);
    let (by, at) = picture(app);
    assert_eq!(
        at,
        point(px(900.) * (1. - 1. / by), px(600.) * (1. - 1. / by))
    );
}

/// The size of the text on screen and in the settings, and how often the settings were saved.
fn text_sizes(app: &mut VisualTestContext) -> (i32, i32, u64) {
    app.update(|_, cx| {
        let core = kernel::core(cx);
        let saved = core.get_settings().text_size();
        (appearance::text_size(cx), saved, core.revision())
    })
}

fn pinches(app: &mut VisualTestContext, times: usize, delta: f32) {
    for _ in 0..times {
        pinch(app, point(px(300.), px(200.)), delta);
    }
}

fn let_go(app: &mut VisualTestContext) {
    let phase = TouchPhase::Ended;
    sends(
        app,
        PinchEvent {
            phase,
            ..Default::default()
        },
    );
}

#[gpui_kit::test]
fn a_pinch_changes_the_text_size_when_chosen(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    wide(app);
    app.update(|_, cx| settings::open(cx, "appearance"));
    settle(app);
    pinch(app, Point::default(), 1.);
    assert!(picture(app).0 > 1.);
    app.update(|w, cx| w.within("settings.pinch").click(("option", 1usize), cx));
    settle(app);
    assert_eq!(picture(app), (1., Point::default()));

    let (_, _, saves) = text_sizes(app);
    let before = app.update(|w, _| w.rem_size());
    pinches(app, 9, 0.01);
    assert_eq!(text_sizes(app), (100, 100, saves));
    pinches(app, 11, 0.01);
    assert_eq!(text_sizes(app), (120, 100, saves));
    assert_eq!(app.update(|w, _| w.rem_size()), before * 1.2);
    assert_eq!(app.find("settings.textSize").unwrap().label(), Some("120%"));
    let_go(app);
    wait_until(app, |app| text_sizes(app) == (120, 120, saves + 1));
    let_go(app);
    assert_eq!(text_sizes(app), (120, 120, saves + 1));

    pinches(app, 9, 0.5);
    let_go(app);
    wait_until(app, |app| text_sizes(app) == (200, 200, saves + 2));
    pinches(app, 9, -0.5);
    let_go(app);
    wait_until(app, |app| text_sizes(app) == (80, 80, saves + 3));
    assert_eq!(picture(app), (1., Point::default()));

    app.press("secondary-0");
    wait_until(app, |app| text_sizes(app) == (100, 100, saves + 4));
}

#[gpui_kit::test]
fn a_text_size_is_saved_after_a_pinch_without_an_end(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|w, cx| appearance::set_pinch_text(true, w, cx));
    settle(app);
    let (_, _, saves) = text_sizes(app);
    pinches(app, 20, 0.01);
    assert_eq!(text_sizes(app), (120, 100, saves));
    app.executor().advance_clock(Duration::from_millis(500));
    wait_until(app, |app| text_sizes(app) == (120, 120, saves + 1));
}

fn first_text_top(app: &mut VisualTestContext, scope: &'static str) -> Pixels {
    app.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&scope.into()))
            .map(|t| t.bounds().top())
            .min()
            .unwrap_or_else(|| panic!("no visible text in {scope}"))
    })
}

fn check_y(app: &mut VisualTestContext, scope: &'static str, expected: Pixels, label: &str) {
    assert_eq!(first_text_top(app, scope), expected, "{label}");
}

#[gpui_kit::test]
fn opening_and_closing_menu_panel_and_fullscreen_moves_no_text_vertically(cx: &mut TestAppContext) {
    use detached_app::settings;
    use kit::frame::{Chrome, set_chrome};

    let (mut app, id) = with_mission(cx, true);
    let app = &mut app;
    for kind in [Chrome::Mac, Chrome::Controls, Chrome::None] {
        app.update(|_, cx| set_chrome(Some(kind), cx));
        settle(app);

        app.update(|w, cx| pages::open(pages::TODAY, w, cx));
        settle(app);
        let today_y = first_text_top(app, "shell.page");
        act(app, "panel.sessions");
        check_y(app, "shell.page", today_y, "today menu closed");
        app.update(|w, _| w.toggle_fullscreen());
        settle(app);
        check_y(app, "shell.page", today_y, "today fullscreen");
        app.update(|w, _| w.toggle_fullscreen());
        settle(app);
        app.click("menu.show");
        check_y(app, "shell.page", today_y, "today menu reopened");

        app.update(|_, cx| settings::open(cx, "appearance"));
        wait_until(app, |app| app.find("settings.appearance").is_some());
        let settings_y = first_text_top(app, "settings.body");
        app.simulate_resize(size(px(860.), px(700.)));
        settle(app);
        check_y(app, "settings.body", settings_y, "settings narrow");
        app.click("settings.menu");
        check_y(app, "settings.body", settings_y, "settings menu over");
        app.update(|_, cx| settings::close(cx));
        wide(app);

        app.click(row(&id));
        wait_until(app, |app| {
            app.find("mission.chat").is_some()
                && app.find("mission.panel.sheet").is_some()
                && app.find("mission.next").is_some()
        });
        let page_y = first_text_top(app, "mission.page");
        let chat_y = app.find("mission.chat").unwrap().bounds().top();
        let tab_y = first_text_top(app, "mission.panel.sheet");
        let body_y = first_text_top(app, "mission.panel");

        app.click("menu.hide");
        check_y(app, "mission.page", page_y, "no menu page");
        assert_eq!(app.find("mission.chat").unwrap().bounds().top(), chat_y);
        check_y(app, "mission.panel.sheet", tab_y, "no menu tab");
        check_y(app, "mission.panel", body_y, "no menu body");

        app.click("mission.panel.hide");
        check_y(app, "mission.page", page_y, "chat alone page");
        assert_eq!(app.find("mission.chat").unwrap().bounds().top(), chat_y);

        app.click("menu.show");
        check_y(app, "mission.page", page_y, "menu+chat page");
        assert_eq!(app.find("mission.chat").unwrap().bounds().top(), chat_y);
        app.click("mission.panel.hide");
        wait_until(app, |app| app.find("mission.panel.sheet").is_some());

        app.click("mission.panel.wide");
        check_y(app, "mission.panel.sheet", tab_y, "panel page tab");
        check_y(app, "mission.panel", body_y, "panel page body");
        app.click("mission.toChat");

        act(app, "pane.maximize");
        check_y(app, "mission.panel.sheet", tab_y, "panel full tab");
        check_y(app, "mission.panel", body_y, "panel full body");

        app.update(|w, _| w.toggle_fullscreen());
        settle(app);
        check_y(app, "mission.panel.sheet", tab_y, "fs full tab");
        check_y(app, "mission.panel", body_y, "fs full body");
        act(app, "pane.maximize");
        check_y(app, "mission.page", page_y, "fs beside page");
        check_y(app, "mission.panel.sheet", tab_y, "fs beside tab");
        app.click("menu.hide");
        check_y(app, "mission.page", page_y, "fs no menu page");
        check_y(app, "mission.panel.sheet", tab_y, "fs no menu tab");
        app.click("menu.show");
        app.update(|w, _| w.toggle_fullscreen());
        settle(app);
    }
    app.update(|_, cx| set_chrome(None, cx));
}

#[gpui_kit::test]
fn one_line_stands_over_the_whole_window_on_every_system(cx: &mut TestAppContext) {
    use kit::frame::{Chrome, set_chrome, top_line_center};

    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    open_panel(app, &id);
    let at = |app: &mut VisualTestContext, id: &'static str| app.find(id).unwrap().bounds();
    let line = |app: &mut VisualTestContext| {
        let controls = [
            "menu.hide",
            "workspaces",
            "title.session",
            "mission.more",
            "menu.search",
            "menu.new",
            "mission.terminal",
            "mission.panel.hide",
        ];
        controls.map(|id| at(app, id))
    };
    for kind in [Chrome::Mac, Chrome::Controls, Chrome::None] {
        app.update(|_, cx| set_chrome(Some(kind), cx));
        settle(app);
        let bar = at(app, "bar");
        let controls = line(app);
        assert!(
            controls
                .windows(2)
                .all(|two| two[0].right() <= two[1].left()),
            "{kind:?}: {controls:?}"
        );
        for control in &controls {
            let off = control.center().y - top_line_center();
            assert!(off.abs() <= px(1.), "{kind:?}: {controls:?}");
        }
        for part in ["rail", "mission.page", "mission.panel.sheet"] {
            assert!(at(app, part).top() >= bar.bottom(), "{kind:?}: {part}");
        }
        let (lights, close) = (app.find("bar.lights"), app.find("close"));
        assert_eq!(lights.is_some(), kind == Chrome::Mac);
        assert_eq!(close.is_some(), kind == Chrome::Controls);
        assert!(lights.is_none_or(|l| l.bounds().right() <= controls[0].left()));
        assert!(close.is_none_or(|c| c.bounds().left() >= controls[7].right()));

        act(app, "pane.maximize");
        assert!(app.find("rail").is_none());
        app.find("menu.show").expect("the menu can come back");
        for (id, was) in [("menu.search", 4), ("mission.panel.hide", 7)] {
            assert_eq!(at(app, id), controls[was], "{kind:?}: the panel moved {id}");
        }
        act(app, "pane.maximize");
    }

    app.update(|w, cx| {
        set_chrome(Some(Chrome::Mac), cx);
        w.toggle_fullscreen();
    });
    settle(app);
    assert!(app.find("bar.lights").is_none(), "no lights in full screen");
    app.update(|_, cx| set_chrome(None, cx));
}

#[gpui_kit::test]
fn in_a_narrow_window_the_search_and_new_are_icons_and_the_name_keeps_its_place(
    cx: &mut TestAppContext,
) {
    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.click(row(&id));
    let wide_name = width(app, "title.session");
    for wide in [1000., 800., 700.] {
        app.simulate_resize(size(px(wide), px(640.)));
        settle(app);
        assert_eq!(width(app, "title.session"), wide_name, "{wide}");
        let icon = kit::tokens::height::control();
        for id in ["menu.search", "menu.new", "mission.terminal"] {
            assert_eq!(width(app, id), icon, "{wide}: {id}");
        }
        let last = app.find("mission.panel.hide").unwrap().bounds();
        assert!(last.right() <= px(wide), "{wide}: {last:?}");
    }
}

#[gpui_kit::test]
fn panel_keeps_four_standing_tabs_and_takes_empty_chat_sides(cx: &mut TestAppContext) {
    use kit::frame::{Chrome, set_chrome};
    use kit::tokens::{space, width as tok_width};

    let (mut app, id) = with_mission(cx, false);
    let app = &mut app;
    app.update(|_, cx| set_chrome(Some(Chrome::Mac), cx));
    app.simulate_resize(size(px(1280.), px(720.)));
    settle(app);
    open_panel(app, &id);
    app.update(|w, cx| {
        detached_app::panel::open_tool("checks", w, cx);
        detached_app::panel::open_tool("mission", w, cx);
    });
    settle(app);
    settle(app);
    for tab in [
        "doc.session-overview",
        "tool.Changes",
        "tool.Project",
        "tab.checks",
    ] {
        assert!(
            app.find(tab).is_some_and(|e| e.visible()),
            "tab {tab} should stay visible"
        );
    }

    let chat_most = tok_width::input() + space::MD * 2. + px(1.);
    let panel_before = width(app, "mission.panel.sheet");
    app.click("menu.hide");
    let panel_after = width(app, "mission.panel.sheet");
    let chat_after = width(app, "mission.chat");
    assert!(panel_after > panel_before, "panel takes the empty sides");
    assert!(
        chat_after <= chat_most,
        "chat stays within {chat_most:?}: {chat_after:?}"
    );

    app.click("menu.show");
    wide(app);
    assert!(width(app, "mission.chat") <= chat_most);
    app.update(|_, cx| set_chrome(None, cx));
}
