//! Pictures of a merge request's page, drawn by `PAGES=mr`.

use std::fs;
use std::path::Path;

use crate::common;
use crate::mission_shots;
use crate::shots::{save, shows, wait_until};

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::types::MrAction;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, ElementId, HeadlessAppContext, px, size};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;

const MANY: [&str; 12] = [
    "Say which of the bank's answers are final",
    "Reconciliation of the failed attempts with the settlement reports of international providers",
    "Fix a typo",
    "Move the providers to one interface",
    "Drop the old queue",
    "Show the customer what happened to the payment and when it is tried again, in every language we have",
    "Bump the client",
    "Count the attempts",
    "Log the answers without card numbers",
    "Refunds take the same path",
    "Tests for the limits",
    "Tell support when an attempt is the last",
];
const TABS: [&str; 4] = ["overview", "commits", "changes", "pipelines"];

fn settle(cx: &mut HeadlessAppContext) {
    (0..40).for_each(|_| common::tick(cx));
}

fn click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: impl Into<ElementId> + Clone) {
    wait_until(cx, |cx| shows(cx, window, id.clone().into(), ""));
    cx.update_window(window, |_, w, cx| w.click(id, cx))
        .unwrap();
    settle(cx);
}

fn pictures(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path, name: &str) {
    for width in [1440, 900] {
        cx.update_window(window, |_, w, cx| {
            w.resize(size(px(width as f32), px(900.)));
            w.bounds_changed(cx);
            w.refresh();
        })
        .unwrap();
        settle(cx);
        save(cx, window, out, &format!("mr-{name}-{width}"));
    }
}

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.path("repos")).unwrap();
    let mut topic = mission_shots::seed(&sb);
    topic.more_mrs(0, &MANY);
    let repo = topic.trees[0].display().to_string();
    let say = |body: &str| MrAction::Comment { body: body.into() };
    let words = "Should the delay have an upper bound?\n\nTen failures wait `1024 s` now.";
    api::mr_action(&sb.state, &repo, 142, &say(words)).unwrap();
    api::mr_action(&sb.state, &repo, 142, &say("Looks right otherwise.")).unwrap();

    let (mut cx, window) = common::headless(&sb, |cx| {
        if let Ok(mode) = std::env::var("MODE") {
            ui_state::set("theme.mode", mode, cx);
        }
    });
    let cx = &mut cx;
    let id = topic.set.id.clone();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch_session(&id, cx)));
    settle(cx);
    let doc = Doc::Mr { repo, number: 142 };
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx)));
    wait_until(cx, |cx| {
        shows(cx, window, "mr.title".into(), "Retry payments")
    });
    settle(cx);
    for (n, tab) in TABS.into_iter().enumerate() {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.within("mr.tabs").click(("option", n), cx)
        })
        .unwrap();
        settle(cx);
        if tab == "changes" {
            click(cx, window, ("file", 0usize));
        }
        pictures(cx, window, out, tab);
    }
    click(cx, window, ("job", 14201u64));
    pictures(cx, window, out, "job");
    cx.update_window(window, |_, w, cx| {
        detached_app::actions::dispatch(w, cx, "panel.pipelines")
    })
    .unwrap();
    settle(cx);
    click(cx, window, "pipelines.run");
    pictures(cx, window, out, "run");
    click(cx, window, "run.branch");
    pictures(cx, window, out, "run-branch");
    click(cx, window, ("run.branches.row", 0usize));
    click(cx, window, "run.cancel");
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx)));
    settle(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.within("mr.tabs").click(("option", 0usize), cx)
    })
    .unwrap();
    settle(cx);
    click(cx, window, "merge.open");
    pictures(cx, window, out, "merge");
    click(cx, window, "merge.cancel");
    // Beside a chat it has the narrow panel.
    cx.update_window(window, |_, w, cx| {
        detached_app::actions::dispatch(w, cx, "agent.chat")
    })
    .unwrap();
    settle(cx);
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx)));
    settle(cx);
    pictures(cx, window, out, "panel");

    cx.update_window(window, |_, w, cx| {
        detached_app::pages::open(detached_app::pages::MERGE_REQUESTS, w, cx)
    })
    .unwrap();
    click(cx, window, ("mr", 142u64));
    wait_until(cx, |cx| {
        shows(cx, window, "mr.title".into(), "Retry payments")
    });
    pictures(cx, window, out, "page");
    cx.update_window(window, |_, w, cx| {
        detached_app::actions::dispatch(w, cx, "nav.back")
    })
    .unwrap();
    wait_until(cx, |cx| {
        shows(cx, window, ("mr", 142u64).into(), "Retry payments")
    });
    pictures(cx, window, out, "list");
}
