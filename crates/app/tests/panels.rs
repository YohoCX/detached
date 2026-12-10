mod common;

use common::*;
use detached_app::ui::theme::{control, rail};
use detached_app::ui::{radius, space, theme};
use detached_app::{actions, dock, shell};
use gpui_kit::base::dock::{DockPlacement, PaneRef};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::ui_state;

/// The app with the explorer at a saved 288 px, which these layouts were measured at.
fn open_wide(cx: &mut TestAppContext) -> TestApp {
    open_app_with(cx, |sb| {
        write(
            &sb.state.config_dir,
            [("ui.json", r#"{"size.session.explorer":288}"#)],
        )
    })
}

fn width(app: &mut VisualTestContext, id: &'static str) -> Pixels {
    app.find(id).unwrap().bounds().size.width
}

fn drag(app: &mut VisualTestContext, id: &'static str, dx: f32) {
    let grip = app.find(id).unwrap().bounds().center();
    app.update(|w, cx| w.drag(grip, grip + point(px(dx), px(0.)), cx));
    settle(app);
}

fn split_right(app: &mut VisualTestContext) {
    app.update(|w, cx| actions::dispatch(w, cx, "pane.splitRight"));
    settle(app);
}

fn pane_count(app: &mut VisualTestContext) -> usize {
    app.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let mut count = 0;
        area.read(cx)
            .layout(DockPlacement::Center)
            .unwrap()
            .root()
            .walk(&mut |node| count += usize::from(matches!(node.kind(), PaneRef::Tabs { .. })));
        count
    })
}

#[gpui_kit::test]
fn the_live_center_card_has_a_gap_on_all_sides(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.activity(|a, cx| a.say("Ready", false, cx));
    app.update(|w, cx| {
        w.render_frame(cx);
        let center = w.find("shell.center").bounds();
        let explorer = w.find("session.explorer").bounds();
        let viewport = w.viewport_size();
        assert_eq!(center.left(), explorer.right() + space::MD);
        assert_eq!(center.top(), explorer.top());
        assert_eq!(center.right(), viewport.width - space::MD);
        assert_eq!(center.bottom(), viewport.height - space::MD);
        assert!(w.find("session.more").bounds().top() < center.top() + px(16.));
        assert_eq!(
            w.find("status.bar").bounds().bottom(),
            center.bottom() - px(1.)
        );
        let scale = w.scale_factor();
        for mode in [theme::Mode::Light, theme::Mode::Dark] {
            theme::set_mode(mode, w, cx);
            w.render_frame(cx);
            assert_eq!(theme::is_dark(cx), mode == theme::Mode::Dark);
            let t = theme(cx);
            let quads = w.painted_quads();
            assert!(
                quads.iter().any(|q| {
                    q.bounds == center.scale(scale) && q.background == t.panel_bg.into()
                })
            );
            assert!(quads.iter().any(|q| {
                q.bounds == center.scale(scale)
                    && q.corner_radii.top_left == radius::PANEL.scale(scale)
                    && q.border_widths.left == px(1.).scale(scale)
                    && q.border_color == t.panel_edge
            }));
        }
    });
}

#[gpui_kit::test]
fn the_sidebar_grips_resize_independently_and_restore_their_widths(cx: &mut TestAppContext) {
    let mut app = open_wide(cx);
    app.click("sessions.row.main");
    drag(&mut app, "grip.session.list", 60.);
    assert_eq!(width(&mut app, "sessions"), px(280.));
    assert_eq!(width(&mut app, "session.explorer"), px(288.));
    drag(&mut app, "grip.session.explorer", -12.);
    assert_eq!(width(&mut app, "sessions"), px(280.));
    assert_eq!(width(&mut app, "session.explorer"), px(276.));

    app.update(|w, cx| {
        w.render_frame(cx);
        let sessions = w.find("sessions").bounds();
        let explorer = w.find("session.explorer").bounds();
        assert_eq!(sessions.right() + space::MD, explorer.left());
        assert!(w.painted_quads().iter().any(|q| {
            q.bounds.origin.x == explorer.left().scale(w.scale_factor())
                && q.border_widths.left > Default::default()
                && q.corner_radii.top_left > Default::default()
        }));
    });

    app.click("sessions.fold");
    app.click("explorer.fold");
    assert!(app.find("grip.session.list").is_none());
    assert!(app.find("grip.session.explorer").is_none());
    app.click("explorer.fold");
    app.click("sessions.fold");

    let (saved, problem) = ui_state::load(&app.sb.state.config_dir);
    assert!(problem.is_none());
    let window = app.update(|_, cx| {
        ui_state::install(saved, cx);
        assert_eq!(ui_state::get("size.session.list", cx), Some(280.));
        assert_eq!(ui_state::get("size.session.explorer", cx), Some(276.));
        shell::open(cx).unwrap()
    });
    let mut reopened = VisualTestContext::from_window(window, cx);
    assert_eq!(width(&mut reopened, "sessions"), px(280.));
    reopened.click("sessions.row.main");
    assert_eq!(width(&mut reopened, "sessions"), px(280.));
    assert_eq!(width(&mut reopened, "session.explorer"), px(276.));
}

#[gpui_kit::test]
fn the_sessions_grip_sits_in_the_gap_and_drags_past_the_old_limit(cx: &mut TestAppContext) {
    let app = &mut open_wide(cx);
    app.click("sessions.row.main");
    let grip = app.find("grip.session.list").unwrap().bounds();
    let sessions = app.find("sessions").unwrap().bounds();
    assert_eq!(grip.center().x, sessions.right() + space::MD / 2.);
    assert_eq!(
        app.find("session.explorer").unwrap().bounds().left(),
        sessions.right() + space::MD
    );

    drag(app, "grip.session.list", 260.);
    assert_eq!(width(app, "sessions"), px(480.));
    assert_eq!(width(app, "session.explorer"), px(288.));
}

#[gpui_kit::test]
fn the_activity_rail_keeps_its_position_as_the_columns_fold(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.click("sessions.fold");
    let bounds = |app: &mut VisualTestContext, id: &'static str| app.find(id).unwrap().bounds();

    let rail_b = bounds(app, "shell.rail");
    let fold = bounds(app, "sessions.fold");
    let explorer_b = bounds(app, "session.explorer");
    let archive = bounds(app, "sessions.archive");
    let settings = bounds(app, "rail.settings");
    assert_eq!(rail_b.size.width, rail::WIDTH);
    assert_eq!(rail_b.left(), space::MD);
    assert_eq!(fold.center().x, rail_b.center().x);
    assert_eq!(rail_b.right() + space::MD, explorer_b.left());
    assert_eq!(archive.center().x, rail_b.center().x);
    assert!(archive.bottom() <= settings.top());
    assert!(settings.bottom() <= rail_b.bottom());

    app.click("explorer.fold");
    let explorer = bounds(app, "explorer.fold");
    assert_eq!(bounds(app, "shell.rail"), rail_b);
    assert_eq!(bounds(app, "sessions.fold"), fold);
    assert_eq!(explorer.size, fold.size);
    assert_eq!(explorer.center().x, fold.center().x);
    assert!(explorer.top() >= fold.bottom());
    assert_eq!(bounds(app, "sessions.archive"), archive);
    assert_eq!(
        bounds(app, "shell.center").left(),
        rail_b.right() + space::MD
    );
    assert!(app.find("session.explorer").is_none());

    app.click("sessions.fold");
    let sessions = bounds(app, "sessions");
    assert!(app.find("shell.rail").is_none());
    assert_eq!(sessions.left(), space::MD);
    assert_eq!(
        bounds(app, "shell.center").left(),
        sessions.right() + space::MD
    );

    app.click("sessions.archive");
    assert!(app.find("sessions.archive.page").is_some());

    app.click("sessions.fold");
    assert_eq!(bounds(app, "shell.rail"), rail_b);
    assert_eq!(bounds(app, "sessions.fold"), fold);

    app.press("secondary-3");
    app.click("explorer.fold");
    assert_eq!(
        app.find("explorer.fold").unwrap().label(),
        Some("Show changes")
    );
    app.click("explorer.fold");
    assert_eq!(app.find("tree.changes").unwrap().checked(), Some(true));
}

#[gpui_kit::test]
fn a_wider_explorer_folds_to_make_room_for_existing_splits(cx: &mut TestAppContext) {
    let app = &mut open_wide(cx);
    app.click("sessions.row.main");
    app.simulate_resize(size(px(1184.), px(900.)));
    split_right(app);
    assert_eq!(pane_count(app), 2);
    assert_eq!(width(app, "session.explorer"), px(288.));
    drag(app, "grip.session.explorer", 80.);
    assert!(app.find("session.explorer").is_none());
    assert_eq!(width(app, "sessions"), px(220.));

    app.simulate_resize(size(px(1284.), px(900.)));
    assert_eq!(width(app, "session.explorer"), px(368.));
    app.simulate_resize(size(px(1184.), px(900.)));
    assert!(app.find("session.explorer").is_none());
    app.update(|w, cx| actions::dispatch(w, cx, "panel.project"));
    assert_eq!(width(app, "session.explorer"), px(289.));
    assert!(app.find("grip.session.explorer").is_some());

    app.simulate_resize(size(px(1284.), px(900.)));
    assert_eq!(width(app, "session.explorer"), px(368.));
    assert_eq!(pane_count(app), 2);

    app.simulate_resize(size(px(1184.), px(900.)));
    drag(app, "grip.session.explorer", 40.);
    assert!(app.find("session.explorer").is_none());
    app.update(|w, cx| actions::dispatch(w, cx, "panel.project"));
    assert_eq!(width(app, "session.explorer"), px(289.));
    app.simulate_resize(size(px(1248.), px(900.)));
    assert_eq!(width(app, "session.explorer"), px(329.));
}

#[gpui_kit::test]
fn sessions_can_fold_during_a_drag_and_reopen_from_the_rail(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.simulate_resize(size(px(960.), px(900.)));
    app.click("sessions.fold");
    split_right(app);
    assert_eq!(pane_count(app), 2);
    assert!(app.find("sessions.rows").is_some());

    let from = app.find("grip.session.list").unwrap().bounds().center();
    let to = from + point(px(100.), px(0.));
    let modifiers = Modifiers::none();
    app.simulate_mouse_down(from, MouseButton::Left, modifiers);
    app.simulate_mouse_move(from + point(px(20.), px(0.)), MouseButton::Left, modifiers);
    app.simulate_mouse_move(to, MouseButton::Left, modifiers);
    assert!(app.find("sessions").is_none());
    assert!(app.find("sessions.rows").is_none());
    app.simulate_mouse_up(to, MouseButton::Left, modifiers);

    app.click("sessions.fold");
    assert_eq!(width(app, "sessions"), px(293.));
    assert!(app.find("sessions.rows").is_some());
    app.simulate_resize(size(px(1060.), px(900.)));
    assert_eq!(width(app, "sessions"), px(320.));
}

#[gpui_kit::test]
fn an_explorer_drag_can_continue_after_it_joins_the_rail(cx: &mut TestAppContext) {
    let app = &mut open_wide(cx);
    app.click("sessions.row.main");
    app.simulate_resize(size(px(1100.), px(900.)));
    app.click("sessions.fold");
    split_right(app);
    assert_eq!(pane_count(app), 2);

    let from = app.find("grip.session.explorer").unwrap().bounds().center();
    let to = from + point(px(152.), px(0.));
    let back = from + point(px(80.), px(0.));
    let modifiers = Modifiers::none();
    app.simulate_mouse_down(from, MouseButton::Left, modifiers);
    app.simulate_mouse_move(from + point(px(20.), px(0.)), MouseButton::Left, modifiers);
    app.simulate_mouse_move(to, MouseButton::Left, modifiers);
    assert!(app.find("session.explorer").is_none());
    assert_eq!(
        app.find("explorer.fold").unwrap().label(),
        Some("Show files")
    );
    app.simulate_mouse_move(back, MouseButton::Left, modifiers);
    app.simulate_mouse_up(back, MouseButton::Left, modifiers);
    assert_eq!(width(app, "session.explorer"), px(368.));
}

#[gpui_kit::test]
fn new_session_can_use_the_space_of_the_hidden_explorer(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.simulate_resize(size(px(1100.), px(900.)));
    split_right(app);
    assert_eq!(pane_count(app), 2);
    new_session_form(app);
    wait_until(app, |app| app.find("sessions.provisional").is_some());
    assert!(app.find("session.explorer").is_none());
    assert!(app.find("sessions").is_some());

    drag(app, "grip.session.list", 120.);
    assert_eq!(width(app, "sessions"), px(340.));
    assert!(app.find("sessions.provisional").is_some());
}

#[gpui_kit::test]
fn a_new_split_can_use_the_full_width_freed_by_folding_the_explorer(cx: &mut TestAppContext) {
    let app = &mut open_wide(cx);
    app.click("sessions.row.main");
    app.click("sessions.fold");
    app.simulate_resize(size(px(1220.), px(900.)));
    drag(app, "grip.session.explorer", 32.);
    split_right(app);
    assert_eq!(pane_count(app), 2);
    assert_eq!(width(app, "session.explorer"), px(320.));

    split_right(app);
    assert_eq!(pane_count(app), 3);
    assert!(app.find("session.explorer").is_none());
}

#[gpui_kit::test]
fn a_new_split_can_use_the_explorer_width_when_sessions_is_folded(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.simulate_resize(size(px(1034.), px(900.)));
    app.click("explorer.fold");
    split_right(app);
    assert_eq!(pane_count(app), 2);
    assert_eq!(width(app, "session.explorer"), px(212.));

    split_right(app);
    assert_eq!(pane_count(app), 3);
    assert_eq!(width(app, "shell.rail"), rail::WIDTH);
    assert!(app.find("sessions").is_none());
    assert!(app.find("session.explorer").is_none());
}

#[gpui_kit::test]
fn the_explorer_header_fits_one_row_at_its_default_width(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    app.click("sessions.fold");
    let row = |app: &mut VisualTestContext, id| app.find(id).unwrap().bounds().center().y;
    let modes = row(app, "tree.files");
    for id in ["tree.changes", "tree.find", "explorer.fold"] {
        assert_eq!(row(app, id), modes, "{id}");
    }
    for id in ["sync.fetch", "sync.pull"] {
        assert_eq!(
            app.find(id).unwrap().bounds().size.height,
            control::height(),
            "{id}"
        );
    }
    for id in [
        "sessions.fold",
        "tree.find",
        "explorer.fold",
        "rail.settings",
    ] {
        let expected = size(control::height(), control::height());
        assert_eq!(app.find(id).unwrap().bounds().size, expected, "{id}");
    }
    app.click("sessions.fold");
    assert_eq!(
        app.find("sessions.new").unwrap().bounds().size.height,
        control::height()
    );
}
