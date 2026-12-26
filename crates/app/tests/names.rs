//! Repositories of one name are told apart by their folder wherever one is named.

use std::fs;

use detached_app::terminal::Terminals;
use detached_core::api;
use detached_core::os::now_ms;
use detached_core::run_record::Store;
use detached_core::sessions;
use detached_core::testutil::claude::fake;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext};
use kernel::doc::Doc;
use serde_json::Value;

use crate::archive;
use crate::common::mission::{Topic, topic};
use crate::common::*;
use crate::room::{LONG, words};
use crate::sessions::session_menu;
use crate::usage::{open_usage, seed_turn};

const NAMES: [&str; 2] = ["billing/api", "shop/api"];

fn open(cx: &mut TestAppContext, more: impl FnOnce(&Sandbox, &Topic)) -> (TestApp, Topic) {
    let mut of = None;
    let app = open_app_with(cx, |sb| {
        claude(sb, &fake());
        of = Some(topic(sb, &NAMES));
        of.as_mut().unwrap().open_mr(sb, 1, 7, &[]);
        more(sb, of.as_ref().unwrap());
    });
    (app, of.unwrap())
}

/// What the sheet says goes with each repository.
fn lines(app: &mut VisualTestContext) -> Vec<String> {
    let line = |n| ("sessions.delete.line", n);
    wait_until(app, |cx| cx.find(line(0usize)).is_some());
    let all = (0usize..).map_while(|n| label(app, line(n)));
    let all = all.filter_map(|l| Some(l.split_once(": ")?.0.to_owned()));
    all.collect()
}

#[gpui_kit::test]
fn the_places_of_a_mission_tell_its_repositories_apart(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |_, _| {});
    let app = &mut app;
    app.workspace(|w, cx| w.switch_session(&topic.set.id, cx));
    let head = Some("billing/api, shop/api · retry");
    wait_until(app, |cx| label(cx, "mission.repos").as_deref() == head);

    act(app, "agent.chat");
    wait_until(app, |cx| cx.find("chat.input").is_some());
    app.click("chat.input");
    app.input("@api");
    let offer = |cx: &mut VisualTestContext, n: usize| label(cx, ("chat.suggest", n));
    wait_until(app, |cx| offer(cx, 0).is_some());
    let offers = [offer(app, 0).unwrap(), offer(app, 1).unwrap()];
    assert_eq!(offers, [NAMES[1], NAMES[0]], "the closest first");
    app.press("escape");

    open_tab(app, "bottom.Processes");
    wait_until(app, |cx| cx.find("processes.repo").is_some());
    assert!(NAMES.contains(&label(app, "processes.repo").unwrap().as_str()));

    for (id, tree) in (0..).zip(&topic.trees) {
        let shell = Doc::Terminal {
            id,
            cwd: tree.display().to_string(),
            title: None,
            hosted: None,
        };
        app.workspace(|w, cx| w.show(shell, cx));
        settle(app);
    }
    let tabs = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let shells = Terminals::global(cx).read(cx).docked.iter();
            shells.map(|s| s.read(cx).tab_title(cx)).collect::<Vec<_>>()
        })
    };
    wait_until_or(app, |cx| tabs(cx) == NAMES, |cx| format!("{:?}", tabs(cx)));

    session_menu(app, "delete");
    assert_eq!(lines(app)[..2], NAMES);
    app.press("escape");

    let repo = topic.trees[1].display().to_string();
    app.workspace(|w, cx| w.show(Doc::Mr { repo, number: 7 }, cx));
    wait_until(app, |cx| label(cx, "mr.meta").is_some());
    let meta = label(app, "mr.meta").unwrap();
    assert!(meta.starts_with("shop/api · tester · "), "{meta}");
}

#[gpui_kit::test]
fn the_sheets_that_remove_tell_them_apart_in_a_workspace_that_is_not_open(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx, |sb, topic| {
        sessions::archive(&sb.state, &topic.ws, &topic.set.id).unwrap();
        api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let file = sb.state.config_dir.join("settings.json");
        let mut all: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        all["workspaces"][0]["active"] = false.into();
        fs::write(file, all.to_string()).unwrap();
    });
    let app = &mut app;
    archive::history(app);
    archive::act(app, "Retry payments", "history.removeTrees");
    let tree = |cx: &mut VisualTestContext, n: usize| label(cx, ("trees.row", n));
    wait_until(app, |cx| tree(cx, 1).is_some());
    for (n, name) in NAMES.into_iter().enumerate() {
        let says = tree(app, n).unwrap();
        assert!(says.starts_with(name), "{says}");
    }
    app.press("escape");
    archive::act(app, "Retry payments", "history.delete");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    assert_eq!(lines(app)[..2], NAMES);
}

#[gpui_kit::test]
fn what_stands_beside_them_gives_way_to_them(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |sb, topic| {
        for (n, tree) in topic.trees.iter().enumerate() {
            let turn = seed_turn(&n.to_string(), "claude", now_ms() as i64, 9, 9, None);
            let store = Store::open(&sb.state, tree).unwrap();
            store.save_turn(&turn).unwrap();
        }
    });
    let app = &mut app;
    app.workspace(|w, cx| w.switch_session(&topic.set.id, cx));
    let sheet = |app: &mut VisualTestContext| {
        session_menu(app, "worktrees");
        wait_until(app, |cx| cx.find(("trees.pick", 1usize)).is_some());
        let name = words(app, ("trees.row", 1usize), NAMES[1]);
        app.press("escape");
        name.size.width
    };
    let whole = sheet(app);
    session_menu(app, "rename");
    app.press("secondary-a");
    app.input(LONG);
    app.press("enter");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == LONG)
    });
    assert_eq!(sheet(app), whole, "a long name of a mission");

    open_usage(app);
    wait_until(app, |cx| cx.find(("usage.row", 0usize)).is_some());
    app.update(|w, cx| w.within("usage.group").click(("option", 2usize), cx));
    let row = |cx: &mut VisualTestContext| {
        (0usize..2).find(|n| label(cx, ("usage.row", *n)).is_some_and(|l| l.starts_with(NAMES[1])))
    };
    wait_until(app, |cx| row(cx).is_some());
    let row = ("usage.row", row(app).unwrap());
    assert_eq!(words(app, row, NAMES[1]).size.width, whole, "a path");
}
