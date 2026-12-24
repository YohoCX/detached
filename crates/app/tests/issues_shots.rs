//! Pictures of the page of issues, drawn by `PAGES=issues`.

use std::path::Path;

use crate::common;
use crate::shots::{save, shows, wait_until};

use detached_app::actions;
use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_forge_fake::{Forge, JiraSeed};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, HeadlessAppContext, px, size};
use kernel::ui_state;

fn settle(cx: &mut HeadlessAppContext) {
    (0..40).for_each(|_| common::tick(cx));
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
        save(cx, window, out, &format!("issues-{name}-{width}"));
    }
}

fn open(sb: &Sandbox) -> (HeadlessAppContext, AnyWindowHandle) {
    let (mut cx, window) = common::headless(sb, |cx| {
        if let Ok(mode) = std::env::var("MODE") {
            ui_state::set("theme.mode", mode, cx);
        }
    });
    settle(&mut cx);
    cx.update_window(window, |_, w, cx| actions::dispatch(w, cx, "panel.jira"))
        .unwrap();
    (cx, window)
}

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    let (mut cx, window) = open(&sb);
    wait_until(&mut cx, |cx| shows(cx, window, "jira.setup".into(), ""));
    pictures(&mut cx, window, out, "none");
    drop(cx);

    let sb = Sandbox::new();
    std::fs::create_dir(sb.path("repos")).unwrap();
    api::add_folder(&sb.state, None, sb.path("repos").display().to_string()).unwrap();
    let forge = Forge::start().unwrap();
    forge.seed_jira(JiraSeed::sample());
    let account = JiraAccountInput {
        id: None,
        flavor: JiraFlavor::Cloud,
        base_url: forge.jira_cloud(),
        email: "dev@example.com".into(),
        label: "Work Cloud".into(),
        token: Some("jira-cloud-token".into()),
    };
    jira::save_account(&sb.state, account).unwrap();
    let (mut cx, window) = open(&sb);
    let cx = &mut cx;
    let row = ("jira.row", 0usize);
    wait_until(cx, |cx| shows(cx, window, row.into(), ""));
    cx.update_window(window, |_, w, cx| w.click(row, cx))
        .unwrap();
    wait_until(cx, |cx| shows(cx, window, "jira.detail.summary".into(), ""));
    pictures(cx, window, out, "list");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.within("jira.mode").click(("option", 1usize), cx)
    })
    .unwrap();
    let card = "jira.board.card.DET-101";
    wait_until(cx, |cx| shows(cx, window, card.into(), ""));
    pictures(cx, window, out, "board");
    cx.update_window(window, |_, w, cx| w.click(card, cx))
        .unwrap();
    wait_until(cx, |cx| shows(cx, window, "jira.detail.summary".into(), ""));
    pictures(cx, window, out, "peek");
}
