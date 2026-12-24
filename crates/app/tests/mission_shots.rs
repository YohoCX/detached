//! Pictures of the panel's tools over a mission in two repositories, drawn by `PAGES=mission`.

use std::fs;
use std::path::Path;

use crate::common::{self, mission};
use crate::shots::{save, shows, wait_until};

use detached_app::panel;
use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::tasks::State;
use detached_forge_fake::Status;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, ElementId, HeadlessAppContext, point, px, size};
use kernel::calls::EditSession;
use kernel::ui_state;
use kernel::workspace::Workspace;

fn open(cx: &mut HeadlessAppContext, window: AnyWindowHandle, tool: &'static str) {
    cx.update_window(window, |_, w, cx| panel::open_tool(tool, w, cx))
        .unwrap();
}

/// Drags the edge of the panel until it is `width` wide.
fn widen(cx: &mut HeadlessAppContext, window: AnyWindowHandle, width: f32) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let edge = w.find("mission.panel.sheet").bounds();
        let y = edge.center().y;
        let to = point(edge.right() - px(width), y);
        w.drag(point(edge.left(), y), to, cx);
    })
    .unwrap();
    common::tick(cx);
}

fn click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    wait_until(cx, |cx| shows(cx, window, id.clone(), ""));
    cx.update_window(window, |_, w, cx| w.click(id, cx))
        .unwrap();
    common::tick(cx);
}

pub fn seed(sb: &Sandbox) -> mission::Topic {
    api::add_folder(&sb.state, None, sb.path("repos").display().to_string()).unwrap();
    let mut topic = mission::topic(sb, &["api", "web"]);
    let jobs = [
        ("test", Status::Success),
        ("lint", Status::Failed),
        ("e2e", Status::Running),
    ];
    topic.open_mr(sb, 0, 142, &jobs);
    topic.open_mr(sb, 1, 88, &[("test", Status::Success)]);
    fs::write(topic.trees[0].join("notes.md"), "Two services retry.\n").unwrap();
    topic.add_task(sb, "Back off twice as long", State::Done);
    topic.add_task(sb, "Show the attempts to the user", State::Now);
    topic.add_task(sb, "Write the release note", State::Later);
    common::claude(sb, &detached_core::testutil::claude::fake());
    topic
}

/// A long name, many files and tasks, a deep path.
fn crowd(sb: &Sandbox, topic: &mission::Topic) {
    let name = "Retry payments that failed at the bank and tell the customer what happened";
    detached_core::sessions::rename(&sb.state, &topic.ws, &topic.set.id, name).unwrap();
    let deep = "src/payments/providers/international/settlement/reconciliation_of_failed_attempts";
    for tree in &topic.trees {
        fs::create_dir_all(tree.join(deep)).unwrap();
        for i in 0..18 {
            let line = "pub fn attempt() -> u32 { 3 }\n".repeat(i * 7 + 1);
            fs::write(tree.join(deep).join(format!("attempt_{i}.rs")), line).unwrap();
        }
    }
    topic.add_task(
        sb,
        "Ask the bank which of its answers are final and which can be tried again later",
        State::Later,
    );
}

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.path("repos")).unwrap();
    common::repo(&sb, "mobile");
    let topic = seed(&sb);
    let long = std::env::var_os("LONG").is_some();
    if long {
        crowd(&sb, &topic);
    }
    let (mut cx, window) = common::headless(&sb, |cx| {
        if let Ok(mode) = std::env::var("MODE") {
            ui_state::set("theme.mode", mode, cx);
        }
    });
    let id = topic.set.id.clone();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch_session(&id, cx)));
    let mut chat = |keys: &str| {
        cx.update_window(window, |_, w, cx| match keys {
            "" => detached_app::actions::dispatch(w, cx, "agent.chat"),
            _ => {
                w.input(keys, cx);
                w.press("enter", cx);
            }
        })
        .unwrap();
        (0..20).for_each(|_| common::tick(&mut cx));
    };
    chat("");
    chat("say The delay now doubles after each failure, in both services.");
    let widths = [(520., 1440.), (800., 1600.), (348., 1440.)];
    for (width, page) in widths.into_iter().filter(|_| long) {
        cx.update_window(window, |_, w, _| w.resize(size(px(page), px(900.))))
            .unwrap();
        common::tick(&mut cx);
        widen(&mut cx, window, width);
        for tool in ["mission", "checks", "team", "changes"] {
            open(&mut cx, window, tool);
            (0..40).for_each(|_| common::tick(&mut cx));
            save(&mut cx, window, out, &format!("{tool}-{width}"));
        }
    }
    open(&mut cx, window, "mission");
    wait_until(&mut cx, |cx| {
        shows(cx, window, "mission.next".into(), "lint failed")
    });
    save(&mut cx, window, out, "mission");
    for tool in ["checks", "team", "changes"] {
        open(&mut cx, window, tool);
        (0..40).for_each(|_| common::tick(&mut cx));
        save(&mut cx, window, out, tool);
    }
    click(&mut cx, window, "changes.file.0.1");
    (0..40).for_each(|_| common::tick(&mut cx));
    save(&mut cx, window, out, "changes-file");
    click(&mut cx, window, "mission.panel.wide");
    (0..40).for_each(|_| common::tick(&mut cx));
    save(&mut cx, window, out, "changes-wide");
    click(&mut cx, window, "mission.panel.wide");
    open(&mut cx, window, "mission");
    cx.update_window(window, |_, w, cx| {
        detached_app::actions::dispatch(w, cx, "work.finish")
    })
    .unwrap();
    wait_until(&mut cx, |cx| {
        shows(cx, window, ("work.finish.left", 0usize).into(), "")
    });
    (0..40).for_each(|_| common::tick(&mut cx));
    save(&mut cx, window, out, "finish");
    sheets(&mut cx, window, out);
    fs::remove_dir_all(&topic.trees[1]).unwrap();
    cx.update(|cx| {
        let name = "Retry payments".into();
        let edit = EditSession::Rename { id, name };
        (Workspace::get(cx).scope().clone().edit_session(cx, edit)).detach();
    });
    cx.update_window(window, |_, w, cx| w.press("escape", cx))
        .unwrap();
    click(&mut cx, window, "mission.recover");
    (0..20).for_each(|_| common::tick(&mut cx));
    save(&mut cx, window, out, "sheet-missing");
    history(&mut cx, window, out);
}

/// The sheets that add a repository, take worktrees away and make a mission of them.
fn sheets(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path) {
    let act = |cx: &mut HeadlessAppContext, act: &'static str| {
        cx.update_window(window, |_, w, cx| {
            w.press("escape", cx);
            detached_app::actions::dispatch(w, cx, act)
        })
        .unwrap();
    };
    act(cx, "session.addRepo");
    click(cx, window, ("sessions.repository", 0usize));
    click(cx, window, ("sessions.customize", 0usize));
    (0..40).for_each(|_| common::tick(cx));
    save(cx, window, out, "sheet-add");
    act(cx, "session.adopt");
    (0..40).for_each(|_| common::tick(cx));
    save(cx, window, out, "sheet-adopt");
    cx.update_window(window, |_, w, cx| w.press("escape", cx))
        .unwrap();
    for (sheet, act) in [("sheet-delete", "delete"), ("sheet-worktrees", "worktrees")] {
        click(cx, window, "mission.more");
        click(cx, window, act);
        (0..40).for_each(|_| common::tick(cx));
        save(cx, window, out, sheet);
        cx.update_window(window, |_, w, cx| w.press("escape", cx))
            .unwrap();
    }
}

/// The mission in History: what is said of it, its row, and what it was.
fn history(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path) {
    cx.update_window(window, |_, w, cx| {
        w.press("escape", cx);
        detached_app::actions::dispatch(w, cx, "session.archiveCurrent")
    })
    .unwrap();
    (0..40).for_each(|_| common::tick(cx));
    save(cx, window, out, "archived");
    click(cx, window, "page.history");
    (0..40).for_each(|_| common::tick(cx));
    save(cx, window, out, "history");
    click(cx, window, ("history.mission", 0usize));
    (0..40).for_each(|_| common::tick(cx));
    save(cx, window, out, "history-mission");
}
