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
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use kernel::ui_state;
use kernel::workspace::Workspace;

fn open(cx: &mut HeadlessAppContext, window: AnyWindowHandle, tool: &'static str) {
    cx.update_window(window, |_, w, cx| panel::open_tool(tool, w, cx))
        .unwrap();
}

fn click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &'static str) {
    wait_until(cx, |cx| shows(cx, window, id.into(), ""));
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

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.path("repos")).unwrap();
    let topic = seed(&sb);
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
}
