//! What is long or many stays readable in a small window.

use std::fs;

use detached_core::error::Error;
use detached_core::secrets;
use detached_core::sessions::{self, tasks::State};
use detached_core::testutil::claude::fake;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Bounds, ElementId, Pixels, ScrollDelta, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::activity::{Level, Notice};
use kernel::doc::Doc;
use kernel::remote::Remote;

use crate::archive;
use crate::common::mission::{Topic, topic};
use crate::common::*;

pub const LONG: &str = "Retry payments that failed at the bank and tell the customer what happened, in \
                    every service that sends money";

fn resize(cx: &mut VisualTestContext, wide: f32, high: f32) {
    cx.simulate_resize(size(px(wide), px(high)));
    settle(cx);
}

fn place(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Bounds<Pixels> {
    let id = id.into();
    let found = cx.find(id.clone());
    found
        .unwrap_or_else(|| panic!("{id} is not there"))
        .bounds()
}

/// Where the words `text` are drawn in `id`.
pub fn words(cx: &mut VisualTestContext, id: impl Into<ElementId>, text: &str) -> Bounds<Pixels> {
    let id = id.into();
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut all = texts(w).into_iter();
        let found = all.find(|t| t.text() == text && t.path().contains(&id));
        let found = found.unwrap_or_else(|| panic!("{text} is not drawn"));
        found.bounds()
    })
}

/// Machines that do not answer.
fn away(app: &mut TestApp, count: usize) {
    app.update(|_, cx| {
        for n in 0..count {
            let off = || std::future::ready(Err(Error::Other("No answer".into())));
            let host = Remote::connect(format!("machine-{n}"), "ws".into(), off, cx);
            detached_app::remote::register_host(format!("Machine {n}"), host, cx);
        }
    });
}

/// A mission with `more` in it.
fn open(cx: &mut TestAppContext, more: impl FnOnce(&Sandbox, &mut Topic)) -> (TestApp, Topic) {
    let mut of = None;
    let app = open_app_with(cx, |sb| {
        claude(sb, &fake());
        of = Some(topic(sb, &["api"]));
        more(sb, of.as_mut().unwrap());
    });
    (app, of.unwrap())
}

/// Commits `src/part_<n>.rs` for each `n` up to twenty.
fn many_files(sb: &Sandbox, topic: &Topic) {
    let tree = &topic.trees[0];
    for n in 0..20 {
        fs::write(tree.join(format!("src/part_{n}.rs")), "// new\n").unwrap();
    }
    sb.git(tree, &["add", "."]);
    sb.git(tree, &["commit", "-qm", "Split it"]);
}

fn type_in(cx: &mut VisualTestContext, id: &'static str, text: &str) {
    cx.click(id);
    cx.input(text);
    settle(cx);
}

#[gpui_kit::test]
fn the_field_of_a_new_task_opens_under_its_button_in_sight(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |sb, topic| {
        for n in 0..8 {
            topic.add_task(sb, &format!("Task {n}"), State::Later);
        }
    });
    let app = &mut app;
    app.workspace(|w, cx| w.switch_session(&topic.set.id, cx));
    resize(app, 1000., 500.);
    app.update(|w, cx| detached_app::panel::open_tool("mission", w, cx));
    wait_until(app, |cx| cx.find(("mission.task", 1usize)).is_some());
    // The button is the last thing in sight.
    let add = "mission.tasks.add";
    let down = place(app, "mission.foot").top() - place(app, add).bottom();
    app.update(|w, cx| {
        let by = ScrollDelta::Pixels(point(px(0.), down));
        w.scroll("mission.facts", by, cx);
    });
    settle(app);
    app.click(add);
    settle(app);
    let (button, field) = (place(app, add), place(app, "mission.tasks.field"));
    let view = place(app, "mission.facts");
    assert!(view.top() <= field.top() && field.bottom() <= view.bottom());
    let first = place(app, ("mission.task", 1usize));
    assert!(button.bottom() <= field.top() && field.bottom() <= first.top());
}

#[gpui_kit::test]
fn many_notices_are_three_and_a_line_that_dismisses_all(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let tell = |cx: &mut VisualTestContext, n: usize| {
        let title = format!("Fetch {n} failed");
        let notice = Notice {
            title,
            level: Level::Error,
            ..Notice::default()
        };
        cx.activity(|a, cx| a.notify(notice, cx))
    };
    let ids: Vec<_> = (0..3).map(|n| tell(cx, n)).collect();
    settle(cx);
    assert!(cx.find("notices.dismiss").is_none(), "three need no line");
    let more: Vec<_> = (3..10).map(|n| tell(cx, n)).collect();
    settle(cx);
    let shown = |cx: &mut VisualTestContext| -> Vec<u64> {
        let all = ids.iter().chain(&more).copied();
        all.filter(|id| cx.find(("notice", *id as usize)).is_some())
            .collect()
    };
    assert_eq!(shown(cx), more[4..]);
    assert!(row_texts(cx, "notices").contains(&"7 more".to_owned()));
    cx.click("notices.dismiss");
    settle(cx);
    assert!(shown(cx).is_empty() && cx.find("notices.dismiss").is_none());
    assert!(cx.activity(|a, _| a.notices.is_empty()));
}

#[gpui_kit::test]
fn a_long_name_of_a_mission_ends_at_the_edge_of_home(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx, |sb, topic| {
        sessions::rename(&sb.state, &topic.ws, &topic.set.id, LONG).unwrap();
        topic.add_task(sb, "Pick the currency", State::Waiting);
    });
    let app = &mut app;
    wait_until(app, |cx| cx.find("today.mission.0").is_some());
    for (wide, high) in [(1000., 700.), (800., 600.)] {
        resize(app, wide, high);
        let name = place(app, "today.mission.0");
        assert!(name.right() <= px(wide), "{name:?} at {wide}");
        let words = words(app, "today.mission.0", LONG);
        assert!(words.right() <= name.right(), "{words:?} in {name:?}");
    }
}

#[gpui_kit::test]
fn history_shows_its_missions_in_a_small_window_with_machines_away(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |sb, topic| {
        sessions::archive(&sb.state, &topic.ws, &topic.set.id).unwrap();
    });
    let app = &mut app;
    archive::history(app);
    away(app, 10);
    wait_until(app, |cx| {
        label(cx, "history.error").is_some_and(|l| l.contains("Machine 9"))
    });
    for (wide, high) in [(1440., 900.), (800., 600.)] {
        resize(app, wide, high);
        let away = place(app, "history.error");
        assert!(away.size.height < px(30.), "one line at {wide}: {away:?}");
        let at = archive::row(app, &topic.set.name).unwrap();
        let row = place(app, ("history.mission", at));
        assert!(row.bottom() <= px(high), "{row:?} at {wide}");
    }
    resize(app, 1440., 900.);
    let [tokens, cost] = ["Tokens", "Cost"].map(|name| words(app, "history.page", name));
    assert!(tokens.right() + px(8.) < cost.left());
}

#[gpui_kit::test]
fn large_text_in_a_small_window_keeps_missions_in_the_menu_and_buttons_apart(
    cx: &mut TestAppContext,
) {
    let (mut app, topic) = open(cx, |sb, _| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    let app = &mut app;
    away(app, 1);
    app.click("page.usage");
    wait_until(app, |cx| cx.find("usage.machine").is_some());
    resize(app, 800., 600.);
    let [machine, prices] = ["usage.machine", "usage.pricing"].map(|id| place(app, id));
    assert!(!machine.intersects(&prices), "{machine:?} {prices:?}");

    app.click("menu.show");
    settle(app);
    app.click("menu.more");
    settle(app);
    let mission = place(app, format!("sessions.row.{}", topic.set.id));
    let foot = place(app, "menu.machine");
    assert!(mission.bottom() <= foot.top() && foot.bottom() <= px(600.));
}

#[gpui_kit::test]
fn a_repository_keeps_the_count_of_its_worktrees_in_sight_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let repo = repo(sb, "legacy-storefront-monolith-being-split");
        let tree = sb.path("tree").display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &tree]);
        sb.state.add_folder(None, tree).unwrap();
    });
    app.click("page.repositories");
    resize(app, 800., 600.);
    let at =
        |cx: &mut VisualTestContext| (0..4usize).find(|n| cx.find(("worktrees", *n)).is_some());
    wait_until(app, |cx| at(cx).is_some());
    let at = at(app).unwrap();
    let count = words(app, ("worktrees", at), "1 worktree");
    let row = place(app, ("repository", at));
    assert!(count.right() <= row.right(), "{count:?} {row:?}");
}

#[gpui_kit::test]
fn a_repository_says_its_branch_whole_in_a_small_window(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "international-settlement-reconciliation");
    });
    let path = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    resize(app, 1440., 900.);
    app.update(|w, cx| detached_app::repos::open_tab(&path, "branches", w, cx));
    wait_until_or(
        app,
        |cx| label(cx, "repository.branch").as_deref() == Some("main"),
        |cx| format!("{:?}", row_texts(cx, "root")),
    );
    let wide = place(app, "repository.branch").size.width;
    resize(app, 800., 600.);
    assert_eq!(place(app, "repository.branch").size.width, wide);
    let more = place(app, "repository.more");
    assert!(place(app, "repository.name").right() < more.left());
}

#[gpui_kit::test]
fn long_lists_of_files_are_narrowed_by_typed_words(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |sb, topic| {
        many_files(sb, topic);
        topic.open_mr(sb, 0, 7, &[]);
    });
    let app = &mut app;
    let best = |cx: &mut VisualTestContext, first: ElementId, away: ElementId| {
        label(cx, first).is_some_and(|l| l.contains("part_7.rs")) && cx.find(away).is_none()
    };
    let repo = topic.trees[0].display().to_string();
    app.workspace(|w, cx| w.show(Doc::Mr { repo, number: 7 }, cx));
    wait_until(app, |cx| cx.find("mr.title").is_some());
    app.update(|w, cx| w.within("mr.tabs").click(("option", 2usize), cx));
    wait_until(app, |cx| cx.find("mr.find").is_some());
    type_in(app, "mr.find", "part 7");
    assert!(best(app, ("file", 0usize).into(), ("file", 5usize).into()));

    app.workspace(|w, cx| w.switch_session(&topic.set.id, cx));
    resize(app, 1440., 500.);
    open_tab(app, "tool.Changes");
    wait_until(app, |cx| cx.find("changes.file.0.20").is_some());
    let scrolls = place(app, "changes.files").bottom() <= px(500.);
    assert!(scrolls, "the list ends in the window and scrolls");
    resize(app, 1440., 900.);
    type_in(app, "changes.find", "PART 7");
    let ids = ["changes.file.0.0", "changes.file.0.5"].map(ElementId::from);
    let [first, away] = ids.clone();
    assert!(best(app, first, away));
    app.press("enter");
    let picked = |cx: &mut VisualTestContext| cx.find(ids[0].clone())?.selected();
    wait_until(app, |cx| picked(cx) == Some(true));
    app.click("changes.find");
    app.press("secondary-a");
    app.input("nothing like it");
    settle(app);
    assert!(app.find(ids[0].clone()).is_none() && app.find("changes.find").is_some());

    // What is asked for in the mission is not hidden by the words typed before.
    app.click("doc.session-overview");
    settle(app);
    app.click("mission.changes.all");
    wait_until(app, |cx| cx.find("changes.file.0.20").is_some());
}

#[gpui_kit::test]
fn a_merge_request_keeps_its_bar_under_its_text_in_a_small_window(cx: &mut TestAppContext) {
    let (mut app, topic) = open(cx, |sb, topic| {
        topic.open_mr(sb, 0, 7, &[]);
        let text = "Waits twice as long after each failure.\n\n".repeat(30);
        topic.seed.projects[0].mrs[0].description = text;
        topic.forge.reset(topic.seed.clone());
    });
    let app = &mut app;
    let repo = topic.trees[0].display().to_string();
    app.workspace(|w, cx| w.show(Doc::Mr { repo, number: 7 }, cx));
    wait_until(app, |cx| cx.find("mr.bar").is_some());
    resize(app, 800., 600.);
    let bar = place(app, "mr.bar");
    assert!(place(app, "mr.scroll").bottom() <= bar.top());
    assert!(bar.bottom() <= px(600.));
}

#[gpui_kit::test]
fn many_found_repositories_are_narrowed_and_keep_their_ticks(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let folder = sb.path("more");
        for n in 0..14 {
            let repo = folder.join(format!("service-{n}"));
            fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
        }
    });
    open_repositories(app);
    app.click("add");
    wait_until(app, |cx| cx.find("add.folder").is_some());
    let folder = app.sb.path("more").display().to_string();
    type_in(app, "add.folder", &folder);
    app.press("enter");
    wait_until(app, |cx| cx.find(("found", 13usize)).is_some());
    type_in(app, "add.find", "ice-13");
    let found = |cx: &mut VisualTestContext| -> Vec<_> {
        (0usize..14)
            .filter_map(|n| label(cx, ("found", n)))
            .collect()
    };
    assert_eq!(found(app), ["service-13"]);
    let found_at = |cx: &mut VisualTestContext| {
        (0usize..14)
            .find(|n| cx.find(("found", *n)).is_some())
            .unwrap()
    };
    let go = |cx: &mut VisualTestContext| label(cx, "add.go").unwrap();
    assert_eq!(go(app), "Add 14, 13 not in sight");
    let n = found_at(app);
    app.click(("found", n));
    assert_eq!(go(app), "Add 13, 13 not in sight");
    app.click("add.find");
    app.input("0");
    let none = "No repository has this in its name.".to_owned();
    assert!(row_texts(app, "add.sheet").contains(&none));
    app.press("secondary-a");
    app.press("backspace");
    assert_eq!(go(app), "Add 13");
}

#[gpui_kit::test]
fn many_variables_of_an_environment_are_three_and_a_number(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let vars: Vec<_> = (0..10)
            .map(|n| (format!("KEY_{n}"), n.to_string()))
            .collect();
        secrets::save(&sb.state, "staging", &vars).unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "env"));
    let words = |cx: &mut VisualTestContext| label(cx, "env.vars.staging");
    wait_until(app, |cx| words(cx).is_some());
    assert_eq!(words(app).unwrap(), "KEY_0, KEY_1, KEY_2 and 7 more");
}
