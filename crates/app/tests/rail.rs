//! The menu's mission list: its order, drag-and-drop, state filters, and Alt+Up/Down.

use std::path::PathBuf;

use crate::common::*;
use detached_app::chat;
use detached_core::adapters::CLAUDE;
use detached_core::chat_settings::Preset;
use detached_core::sessions;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::ui_state;
use kit::tokens::height;

fn row(id: &str) -> SharedString {
    format!("sessions.row.{id}").into()
}

fn label(app: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    app.find(id).and_then(|e| e.label().map(String::from))
}

fn wide(app: &mut VisualTestContext) {
    app.simulate_resize(size(px(1400.), px(900.)));
    settle(app);
}

fn mission(sb: &Sandbox, name: &str, title: &str, ready: bool) -> (String, String) {
    let main = repo(sb, name);
    sb.git(&main, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    let tree: PathBuf = sb.path(&format!("{name}-tree"));
    let at = tree.display().to_string();
    sb.git(&main, &["worktree", "add", "-qb", "work", &at]);
    if ready {
        sb.commit(&tree, "work.txt", "done\n", "session work");
    }
    let ws = &sb.state.get_settings().workspaces[0].id;
    let set = sessions::adopt(&sb.state, ws, title, &[at]).unwrap();
    (set.id, set.members[0].path.clone())
}

fn drag_row(app: &mut VisualTestContext, from_id: &str, onto_id: &str) {
    let [from, to] = [from_id, onto_id].map(|id| app.find(row(id)).unwrap().bounds().center());
    app.update(|w, cx| w.drag(from, to, cx));
    settle(app);
}

fn order_of(app: &mut VisualTestContext, ids: &[&str]) -> Vec<String> {
    let mut rows: Vec<_> = ids
        .iter()
        .filter_map(|id| Some((app.find(row(id))?.bounds().top(), (*id).to_owned())))
        .collect();
    rows.sort_by_key(|(top, _)| *top);
    rows.into_iter().map(|(_, id)| id).collect()
}

#[gpui_kit::test]
fn a_state_change_keeps_heights_and_marks(cx: &mut TestAppContext) {
    let mut first = (String::new(), String::new());
    let mut second = (String::new(), String::new());
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        first = mission(sb, "api", "Older mission", false);
        second = mission(sb, "web", "Newer mission", false);
    });
    wide(app);

    let head = app.find("missions.head").unwrap().bounds();
    let row_second = app.find(row(&second.0)).unwrap().bounds();
    let row_first = app.find(row(&first.0)).unwrap().bounds();
    assert_eq!(head.size.height, height::tag());
    assert!(row_second.top() < row_first.top());
    assert_eq!(row_second.size.height, row_first.size.height);
    let mark_ids = [
        "missions.filter.waiting",
        "missions.filter.running",
        "missions.filter.ready",
    ];
    for (id, want) in mark_ids
        .into_iter()
        .zip(["Needs you 0", "Working 0", "Ready 0"])
    {
        assert_eq!(label(app, id).as_deref(), Some(want));
        assert_eq!(app.find(id).unwrap().disabled(), Some(true));
    }
    let marks = mark_ids.map(|id| app.find(id).unwrap().bounds());
    app.click("missions.filter.waiting");
    assert_eq!(
        app.find("missions.filter.waiting").unwrap().checked(),
        Some(false)
    );

    // The older (lower) mission starts working: it changes places with the sleeping one.
    let tree = first.1.clone();
    app.update(|_, cx| chat::ask(tree, "wait rail-gate; ask".into(), cx));
    wait_until(app, |app| {
        label(app, "missions.filter.running").as_deref() == Some("Working 1")
    });
    assert_eq!(app.find("missions.head").unwrap().bounds(), head);
    assert_eq!(mark_ids.map(|id| app.find(id).unwrap().bounds()), marks);
    assert_eq!(app.find(row(&second.0)).unwrap().bounds(), row_first);
    assert_eq!(app.find(row(&first.0)).unwrap().bounds(), row_second);
    assert!(
        row_texts(app, row(&first.0))
            .iter()
            .any(|t| t.starts_with("1 agent"))
    );

    // It pauses for an ask: still in that place and at the same height.
    std::fs::write(app.sb.path("claude/rail-gate"), "").unwrap();
    wait_until(app, |app| {
        label(app, "missions.filter.waiting").as_deref() == Some("Needs you 1")
            && label(app, "missions.filter.running").as_deref() == Some("Working 0")
    });
    assert_eq!(app.find("missions.head").unwrap().bounds(), head);
    assert_eq!(mark_ids.map(|id| app.find(id).unwrap().bounds()), marks);
    assert_eq!(app.find(row(&second.0)).unwrap().bounds(), row_first);
    assert_eq!(app.find(row(&first.0)).unwrap().bounds(), row_second);
    assert!(
        row_texts(app, row(&first.0))
            .iter()
            .any(|t| t.starts_with("1 ask"))
    );

    app.click("page.today");
    wait_until(app, |app| app.find("today.deny.0").is_some());
    app.click("today.deny.0");
    wait_until(app, |app| {
        label(app, "missions.filter.waiting").as_deref() == Some("Needs you 0")
    });
    assert_eq!(mark_ids.map(|id| app.find(id).unwrap().bounds()), marks);
}

#[gpui_kit::test]
fn dragging_reorders_missions_and_survives_restart(cx: &mut TestAppContext) {
    let mut a = String::new();
    let mut b = String::new();
    let mut c = String::new();
    let mut app = open_app_with(cx, |sb| {
        a = mission(sb, "api", "Alpha", false).0;
        b = mission(sb, "web", "Beta", false).0;
        c = mission(sb, "docs", "Gamma", false).0;
    });
    wide(&mut app);

    let all = [a.as_str(), b.as_str(), c.as_str()];
    assert_eq!(order_of(&mut app, &all), [c.clone(), b.clone(), a.clone()]);

    drag_row(&mut app, &c, &a);
    assert_eq!(order_of(&mut app, &all), [b.clone(), a.clone(), c.clone()]);

    drag_row(&mut app, &a, &b);
    assert_eq!(order_of(&mut app, &all), [a.clone(), b.clone(), c.clone()]);

    app.update(|_, cx| ui_state::flush(cx));
    app.update(|w, _| w.remove_window());
    settle(&app);
    let TestApp { cx: old_window, sb } = app;
    drop(old_window);

    let mut restarted = cx.new_app();
    let mut again = boot_app(&mut restarted, &sb);
    wide(&mut again);
    assert_eq!(
        order_of(&mut again, &all),
        [a.clone(), b.clone(), c.clone()]
    );

    // A new mission goes to the top while the dragged ones keep their order.
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let extra = repo(&sb, "ops");
    let tree = sb.path("ops-tree");
    let at = tree.display().to_string();
    sb.git(&extra, &["worktree", "add", "-qb", "work", &at]);
    let d = sessions::adopt(&sb.state, &ws, "Delta", &[at]).unwrap().id;
    again.update(|_, cx| kernel::invalidate::rescan(cx));
    wait_until(&mut again, |app| app.find(row(&d)).is_some());
    let with_new = [a.as_str(), b.as_str(), c.as_str(), d.as_str()];
    assert_eq!(order_of(&mut again, &with_new), [d, a, b, c]);
}

#[gpui_kit::test]
fn filter_counts_keep_changed_and_open_rows_persist_and_show_empty_state(cx: &mut TestAppContext) {
    let mut quiet = (String::new(), String::new());
    let mut ready = (String::new(), String::new());
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        quiet = mission(sb, "api", "Quiet one", false);
        ready = mission(sb, "web", "Ready one", true);
    });
    wide(&mut app);

    wait_until(&mut app, |app| {
        label(app, "missions.filter.ready").as_deref() == Some("Ready 1")
    });
    assert_eq!(
        label(&mut app, "missions.filter.waiting").as_deref(),
        Some("Needs you 0")
    );
    assert_eq!(
        label(&mut app, "missions.filter.running").as_deref(),
        Some("Working 0")
    );
    assert_eq!(
        app.find("missions.filter.waiting").unwrap().disabled(),
        Some(true)
    );
    app.click("missions.filter.waiting");
    assert_eq!(
        app.find("missions.filter.waiting").unwrap().checked(),
        Some(false)
    );

    // Start a working turn on `quiet`, return to Home, filter by Working, then let it finish.
    let tree = quiet.1.clone();
    app.update(|_, cx| chat::ask(tree, "wait filter-gate; say Done".into(), cx));
    wait_until(&mut app, |app| {
        label(app, "missions.filter.running").as_deref() == Some("Working 1")
    });
    app.click("page.today");
    app.click("missions.filter.running");
    assert_eq!(
        app.find("missions.filter.running").unwrap().checked(),
        Some(true)
    );
    assert!(app.find(row(&quiet.0)).is_some());
    assert!(app.find(row(&ready.0)).is_none());

    std::fs::write(app.sb.path("claude/filter-gate"), "").unwrap();
    wait_until(&mut app, |app| {
        label(app, "missions.filter.running").as_deref() == Some("Working 0")
    });
    assert!(app.find(row(&quiet.0)).is_none(), "only what fits is shown");
    assert_eq!(
        app.find("missions.filter.running").unwrap().disabled(),
        None,
        "an active zero filter stays clickable"
    );

    // Clicking Ready again shows all.
    app.click("missions.filter.ready");
    assert_eq!(
        label(&mut app, "missions.filter.running").as_deref(),
        Some("Working 0")
    );
    assert_eq!(
        app.find("missions.filter.running").unwrap().disabled(),
        Some(true)
    );
    assert_eq!(
        app.find("missions.filter.ready").unwrap().checked(),
        Some(true)
    );
    assert!(app.find(row(&ready.0)).is_some());
    assert!(app.find(row(&quiet.0)).is_none());

    app.click("missions.filter.ready");
    assert_eq!(
        app.find("missions.filter.ready").unwrap().checked(),
        Some(false)
    );
    assert!(app.find(row(&quiet.0)).is_some());
    assert!(app.find(row(&ready.0)).is_some());

    app.click(row(&quiet.0));
    app.click("missions.filter.ready");
    assert!(app.find(row(&ready.0)).is_some());
    assert!(
        app.find(row(&quiet.0)).is_none(),
        "not even the open mission stays when it does not fit"
    );

    // Save the Waiting filter in ui_state, answer the ask, and restart to check the empty filter state.
    let tree = quiet.1.clone();
    app.update(|_, cx| chat::ask(tree, "ask".into(), cx));
    wait_until(&mut app, |app| {
        label(app, "missions.filter.waiting").as_deref() == Some("Needs you 1")
    });
    app.click("missions.filter.waiting");
    app.click("page.today");
    wait_until(&mut app, |app| app.find("today.deny.0").is_some());
    app.click("today.deny.0");
    wait_until(&mut app, |app| {
        label(app, "missions.filter.waiting").as_deref() == Some("Needs you 0")
    });

    app.update(|_, cx| ui_state::flush(cx));
    app.update(|w, _| w.remove_window());
    settle(&app);
    let TestApp { cx: old_window, sb } = app;
    drop(old_window);

    let mut restarted = cx.new_app();
    let mut again = boot_app(&mut restarted, &sb);
    wide(&mut again);
    assert_eq!(
        label(&mut again, "missions.empty").as_deref(),
        Some("Nothing waits for you")
    );
    assert_eq!(
        label(&mut again, "missions.show-all").as_deref(),
        Some("Show all")
    );
    again.click("missions.show-all");
    assert!(again.find("missions.empty").is_none());
    assert!(again.find(row(&quiet.0)).is_some());
    assert!(again.find(row(&ready.0)).is_some());
}

#[gpui_kit::test]
fn alt_up_and_alt_down_follow_visible_rows_and_filter(cx: &mut TestAppContext) {
    let mut a = String::new();
    let mut b = String::new();
    let mut c = String::new();
    let app = &mut open_app_with(cx, |sb| {
        a = mission(sb, "api", "Alpha", false).0;
        b = mission(sb, "web", "Beta", true).0;
        c = mission(sb, "docs", "Gamma", true).0;
    });
    wide(app);

    wait_until(app, |app| {
        label(app, "missions.filter.ready").as_deref() == Some("Ready 2")
    });
    // The ready ones stand first; reorder them, [c, b, a] -> [b, c, a].
    drag_row(app, &b, &c);
    let all = [a.as_str(), b.as_str(), c.as_str()];
    assert_eq!(order_of(app, &all), [b.clone(), c.clone(), a.clone()]);

    app.click(row(&a));
    let current =
        |app: &mut VisualTestContext| app.workspace(|w, cx| w.view(cx).session_id().to_owned());
    assert_eq!(current(app), a);
    app.press("alt-down");
    assert_eq!(current(app), b);
    app.press("alt-down");
    assert_eq!(current(app), c);
    app.press("alt-down");
    assert_eq!(current(app), a);
    app.press("alt-up");
    assert_eq!(current(app), c);

    // Filter to Ready: only [b, c] are shown, so Alt+Up/Down walk only those two in order.
    app.click(row(&a));
    app.click("page.today");
    app.click("missions.filter.ready");
    assert_eq!(order_of(app, &all), [b.clone(), c.clone()]);
    app.press("alt-down");
    assert_eq!(current(app), b);
    app.press("alt-down");
    assert_eq!(current(app), c);
    app.press("alt-down");
    assert_eq!(current(app), b);
    app.press("alt-up");
    assert_eq!(current(app), c);
}

#[gpui_kit::test]
fn what_wants_the_person_stands_first_and_the_open_one_falls_once_left(cx: &mut TestAppContext) {
    let (mut a, mut b, mut c) = Default::default();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        a = mission(sb, "api", "Alpha", false);
        b = mission(sb, "web", "Beta", false);
        c = mission(sb, "docs", "Gamma", true);
    });
    wide(app);
    let ids = [&a, &b, &c].map(|(id, _): &(String, String)| id.clone());
    let all = ids.each_ref().map(String::as_str);
    let in_order = |app: &mut TestApp, order: [usize; 3]| {
        let want = order.map(|ix| ids[ix].clone());
        wait_until(app, |app| order_of(app, &all) == want);
    };
    in_order(app, [2, 1, 0]);

    let tree = a.1.clone();
    app.update(|_, cx| chat::ask(tree, "wait place-gate; say **Merged** both".into(), cx));
    in_order(app, [2, 0, 1]);
    let about = SharedString::from(format!("sessions.about.{}", ids[0]));
    let says = |app: &mut VisualTestContext, words: &str| {
        label(app, about.clone()).is_some_and(|label| label.contains(words))
    };
    wait_until(app, |app| says(app, "Thinking") || says(app, "Running"));

    app.click(row(&ids[0]));
    std::fs::write(app.sb.path("claude/place-gate"), "").unwrap();
    wait_until(app, |app| says(app, "Merged both"));
    in_order(app, [2, 0, 1]);
    app.click("page.today");
    in_order(app, [2, 1, 0]);

    let tree = b.1.clone();
    app.update(|_, cx| chat::ask(tree, "ask".into(), cx));
    in_order(app, [1, 2, 0]);
}

#[gpui_kit::test]
fn a_chat_without_a_mission_has_a_row_of_its_own(cx: &mut TestAppContext) {
    let mut a = String::new();
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        a = mission(sb, "api", "Alpha", false).0;
        repo(sb, "web");
    });
    wide(&mut app);
    let main = |app: &mut VisualTestContext, name: &str| {
        app.workspace(|w, cx| {
            w.view(cx)
                .repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        })
    };
    let chats = [main(&mut app, "api"), main(&mut app, "web")].map(|repo| format!("{repo}#0"));
    let of = |i: usize| row(&chats[i]);
    assert!(app.find(of(0)).is_none());
    for (name, words) in [("api", "ask"), ("web", "say Tidy up")] {
        let repo = main(&mut app, name);
        app.update(|_, cx| chat::ask(repo, words.into(), cx));
    }
    wait_until(&mut app, |app| {
        label(app, "missions.filter.waiting").as_deref() == Some("Needs you 1")
    });
    assert_eq!(label(&mut app, of(1)).as_deref(), Some("say Tidy up"));
    let all = [chats[0].as_str(), &a, &chats[1]];

    let picked = |app: &mut VisualTestContext| {
        let is = |id: &&str| {
            app.find(row(id))
                .is_some_and(|r| r.selected() == Some(true))
        };
        all.into_iter().filter(is).collect::<Vec<_>>()
    };
    app.click(row(&a));
    wait_until(&mut app, |app| order_of(app, &all) == all);
    app.press("alt-down");
    assert_eq!(picked(&mut app), [&chats[1]]);
    app.press("alt-down");
    assert_eq!(picked(&mut app), [&chats[0]]);
    app.press("alt-down");
    assert_eq!(picked(&mut app), [&a]);
    app.click(of(1));
    assert_eq!(picked(&mut app), [&chats[1]]);

    app.click("page.today");
    app.click("missions.filter.waiting");
    assert_eq!(order_of(&mut app, &all), [chats[0].as_str()]);
    app.click("missions.filter.waiting");

    app.update(|_, cx| ui_state::flush(cx));
    app.update(|w, _| w.remove_window());
    settle(&app);
    let TestApp { cx: old_window, sb } = app;
    drop(old_window);
    let mut restarted = cx.new_app();
    let mut again = boot_app(&mut restarted, &sb);
    wide(&mut again);
    wait_until(&mut again, |app| {
        label(app, of(1)).as_deref() == Some("say Tidy up")
    });
    again.update(|w, cx| w.right_click(of(1), cx));
    wait_until(&mut again, |app| app.find("chat.rename").is_some());
    again.click("chat.archive");
    wait_until(&mut again, |app| app.find(of(1)).is_none());
    assert_eq!(order_of(&mut again, &all), [a, chats[0].clone()]);
}
