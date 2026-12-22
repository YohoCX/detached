use crate::common::*;
use detached_app::{actions, dock, shell};
use gpui_kit::base::dock::{DockPlacement, PaneRef};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::ui_state;
use ui::theme::{control, rail};
use ui::{radius, space, theme};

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
        theme::set_over_ground(false, cx);
        w.render_frame(cx);
        let center = w.find("shell.center").bounds();
        let explorer = w.find("session.explorer").bounds();
        let viewport = w.viewport_size();
        assert_eq!(center.left(), explorer.right() + space::MD);
        assert_eq!(center.top(), explorer.top());
        assert_eq!(center.right(), viewport.width - space::MD);
        assert_eq!(center.bottom(), viewport.height - space::MD);
        assert!(w.find("session.more").bounds().top() < center.top() + px(16.));
        assert!(w.find("status.bar").bounds().bottom() < center.top());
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
    app.click("sessions.fold");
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

    app.update(|_, cx| ui_state::flush(cx));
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
fn the_side_grips_sit_in_the_gaps_and_the_sessions_one_drags_past_the_old_limit(
    cx: &mut TestAppContext,
) {
    let app = &mut open_wide(cx);
    app.click("sessions.row.main");
    app.click("sessions.fold");
    let grip = app.find("grip.session.list").unwrap().bounds();
    let sessions = app.find("sessions").unwrap().bounds();
    assert_eq!(grip.center().x, sessions.right() + space::MD / 2.);
    assert_eq!(
        app.find("session.explorer").unwrap().bounds().left(),
        sessions.right() + space::MD
    );
    app.click("title.rightRail");
    let explorer = app.find("session.explorer").unwrap().bounds();
    let grip = app.find("grip.session.explorer").unwrap().bounds();
    assert_eq!(grip.center().x, explorer.right() + space::MD / 2.);
    let center = app.find("shell.center").unwrap().bounds();
    let grip = app.find("grip.shell.right").unwrap().bounds();
    assert_eq!(grip.center().x, center.right() + space::MD / 2.);
    app.click("title.rightRail");

    drag(app, "grip.session.list", 260.);
    assert_eq!(width(app, "sessions"), px(480.));
    assert_eq!(width(app, "session.explorer"), px(288.));
}

#[gpui_kit::test]
fn the_activity_rail_keeps_its_position_as_the_columns_fold(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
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

    app.click("explorer.fold");
    app.click("tree.changes");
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
    app.click("sessions.fold");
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
    app.click("sessions.fold");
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
    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "app")));
    app.click("sessions.row.main");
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

#[gpui_kit::test]
fn repo_picker_follows_current_until_pinned_and_reports_active_repo(cx: &mut TestAppContext) {
    use detached_app::panel::{self, Shelf, ToolSpec};
    use detached_app::repos::{self, RepoScope};
    use gpui_kit::base::TestSupportExt;
    use gpui_kit::{
        AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render,
        StatefulInteractiveElement, Window, div,
    };
    use kernel::doc::Doc;
    use kernel::workspace::Workspace;

    struct Probe {
        scope: RepoScope,
    }

    impl Render for Probe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let w = Workspace::get(cx);
            let shown = match &self.scope {
                RepoScope::All => "All".to_string(),
                _ => self
                    .scope
                    .resolve(w)
                    .map(|p| w.name_of(p).to_string())
                    .unwrap_or_default(),
            };
            let chips: Vec<_> = if self.scope.is_all() {
                self.scope
                    .repos(w)
                    .into_iter()
                    .map(|p| ui::repo_chip(w.name_of(p).to_string(), cx))
                    .collect()
            } else {
                Vec::new()
            };
            let entity = cx.entity();
            let picker = repos::repo_picker(
                "probe.repo",
                &self.scope,
                true,
                move |next, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.scope = next;
                        cx.notify();
                    });
                },
                window,
                cx,
            );
            div()
                .children(picker)
                .child(div().id("probe.shown").test_support().aria_label(shown))
                .child(div().id("probe.chips").test_support().children(chips))
        }
    }

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let (api, web) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.update(|w, cx| {
        panel::register_tool(
            cx,
            ToolSpec {
                name: "repo-probe",
                id: "tab.repoProbe",
                title: "Repo Probe",
                icon: kit::basis::Icon::Repo,
                shelf: Shelf::Hidden,
                action: None,
                badge: None,
                view: |_, cx| {
                    cx.new(|_| Probe {
                        scope: RepoScope::Follow,
                    })
                    .into()
                },
                shown: None,
                repo: Some(|view, cx| {
                    let probe = view.clone().downcast::<Probe>().ok()?;
                    probe
                        .read(cx)
                        .scope
                        .resolve(Workspace::get(cx))
                        .map(String::from)
                }),
            },
        );
        dock::open("repo-probe", w, cx);
    });
    settle(app);

    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("api"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));

    // Follow tracks Workspace::session_current().
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));

    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));

    // Picking `web` pins the view, leaves Workspace::current() at `api`, and reports `web` to active_repo.
    let pick_item = |app: &mut VisualTestContext, label: &str| {
        app.click("probe.repo");
        let item = (0usize..6)
            .find(|&i| {
                app.find(("menu.item", i))
                    .is_some_and(|e| e.label() == Some(label))
            })
            .expect("repo menu item");
        app.click(("menu.item", item));
    };
    pick_item(app, "web");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Once pinned, changing Workspace::current() does not move the view off `web`.
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    settle(app);
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("web"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("web"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Leaving the session for Overview hides the pinned dock tab from dock::active_repo.
    app.update(|w, cx| actions::dispatch(w, cx, "panel.overview"));
    settle(app);
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));
    app.update(|w, cx| dock::open("repo-probe", w, cx));
    settle(app);
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));

    // Doc::Plugin beats a mismatched pinned dock tab.
    pick_item(app, "api");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("api"));
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(api.clone()));
    let probe_doc = app.workspace(|w, _| w.shown().cloned());
    app.workspace(|w, cx| {
        w.set_shown(
            Some(Doc::Plugin {
                workspace: w.id().unwrap_or_default().into(),
                plugin: "p".into(),
                tab: "t".into(),
                cwd: web.clone(),
            }),
            cx,
        );
    });
    assert_eq!(app.update(|_, cx| dock::active_repo(cx)), Some(web.clone()));
    app.workspace(|w, cx| w.set_shown(probe_doc, cx));

    // Picking "All repos" renders chips for every session repo and keeps Workspace::current() at `api`.
    pick_item(app, "All repos");
    assert_eq!(app.find("probe.repo").unwrap().label(), Some("All repos"));
    assert_eq!(app.find("probe.shown").unwrap().label(), Some("All"));
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    let chip_texts: Vec<String> = app.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&"probe.chips".into()))
            .map(|t| t.text().to_string())
            .collect()
    });
    assert!(chip_texts.iter().any(|t| t == "api"), "{chip_texts:?}");
    assert!(chip_texts.iter().any(|t| t == "web"), "{chip_texts:?}");
}

#[gpui_kit::test]
fn settings_open_repo_targets_other_repo_without_changing_current(cx: &mut TestAppContext) {
    use detached_app::settings;
    use detached_core::secrets;
    use detached_core::store::RepoStore;

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let w = repo(sb, "web");
        std::fs::create_dir_all(w.join(".detached/recipes")).unwrap();
        sb.commit(
            &w,
            ".detached/recipes/worktree.toml",
            "copies = [\".env\"]\n",
            "recipe",
        );
    });
    let (api, web) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("api"), find("web"))
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let web_local = RepoStore::open(&app.sb.state, std::path::Path::new(&web))
        .unwrap()
        .local
        .display()
        .to_string();

    // Open Worktrees on `web`, follow the internal link to Sharing, and accept `web`'s recipe.
    app.update(|_, cx| settings::open_repo(cx, "worktrees", web.clone()));
    wait_until(app, |cx| cx.find("worktrees.sharing").is_some());
    app.click("worktrees.sharing");
    wait_until(app, |cx| {
        cx.find("sharing.local")
            .and_then(|e| e.label().map(String::from))
            .is_some_and(|l| l == web_local)
            && cx
                .find("sharing.recipes.worktree.toml.Shared.accept")
                .is_some()
    });
    app.click("sharing.recipes.worktree.toml.Shared.accept");
    reveal_setting(app, "sharing.recipes.worktree.toml.Shared.confirm");
    app.click("sharing.recipes.worktree.toml.Shared.confirm");
    wait_until(app, |cx| {
        cx.find("sharing.recipes.worktree.toml.Shared.accept")
            .is_none()
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Unsaved Env draft on `web` survives close, opening `api`, and swapping back to `web`.
    app.update(|_, cx| settings::open_repo(cx, "env", web.clone()));
    wait_until(app, |cx| cx.find("env.scope.repository").is_some());
    app.click("env.scope.repository");
    wait_until(app, |cx| cx.find("env.new").is_some());
    app.click("env.new");
    app.click("env.name");
    app.input("web-dev");
    app.click("env.var.0.name");
    app.input("WEB_PORT");
    app.click("env.var.0.value");
    app.input("4000");

    app.update(|_, cx| settings::close(cx));
    wait_until(app, |cx| cx.find("settings").is_none());

    app.update(|_, cx| settings::open(cx, "env"));
    wait_until(app, |cx| cx.find("env.new").is_some());
    assert!(app.find("env.name").is_none());
    assert!(app.find("env.saveBeforeSwitch").is_none());

    app.update(|_, cx| settings::open_repo(cx, "env", web.clone()));
    wait_until(app, |cx| cx.find("env.save").is_some());
    assert!(app.find("env.saveBeforeSwitch").is_none());
    app.click("env.save");
    wait_until(app, |cx| cx.find("env.profile.web-dev").is_some());
    assert_eq!(
        secrets::overrides(&app.sb.state, std::path::Path::new(&web)).unwrap()[0]
            .get("web-dev")
            .cloned(),
        Some(vec!["WEB_PORT".to_string()])
    );
    assert!(
        !secrets::overrides(&app.sb.state, std::path::Path::new(&api)).unwrap()[0]
            .contains_key("web-dev")
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn right_rail_loads_ci_failure_for_non_current_repo_without_session_room(cx: &mut TestAppContext) {
    use detached_forge_fake::Status;

    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Failed;
    });
    // `github` is current on boot; `gitlab` (project 0) is non-current.
    let (github, gitlab) = app.workspace(|w, _| {
        let find = |name| {
            w.repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        };
        (find("github"), find("gitlab"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(github.clone())
    );

    // Stay in Overview (no Session Room mounted) with `github` still current.
    app.click("title.rightRail");
    wait_until(&mut app, |cx| {
        (0..8usize).any(|i| {
            cx.find(("right.event", i))
                .and_then(|e| e.label().map(String::from))
                .is_some_and(|l| l.contains("CI failed"))
        })
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(github)
    );
    assert!(app.update(|_, cx| kernel::forge::loaded_pipelines(cx, &gitlab).is_some()));
}

#[gpui_kit::test]
fn left_sidebar_persists_independently_for_overview_and_session(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.rail").is_none());

    // Entering a session defaults to the 44px slim rail while keeping Explorer open.
    app.click("sessions.row.main");
    assert!(app.find("sessions").is_none());
    assert_eq!(width(app, "shell.rail"), rail::WIDTH);
    assert!(app.find("session.explorer").is_some());

    // Expanding sessions in Session persists separately from Overview.
    app.click("sessions.fold");
    assert!(app.find("sessions").is_some());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.left.session", cx)),
        Some(true)
    );
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.left", cx)),
        None
    );

    // Folding in Overview leaves Session's expanded preference intact.
    app.click("rail.overview");
    assert!(app.find("sessions").is_some());
    app.click("sessions.fold");
    assert!(app.find("shell.rail").is_some());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.left", cx)),
        Some(false)
    );

    app.click("rail.session.main");
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.rail").is_none());
}
